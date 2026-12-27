//! Workspace identity across the two processes that must agree on it.
//!
//! The hook runs inside Claude Code, which sets `CLAUDE_PROJECT_DIR` to the
//! directory it was started in. `handtrue pickup` runs in a terminal, which has
//! no such variable. Every test here drives the real binary twice, in two
//! environments built separately: the hook with the variable, as Claude Code
//! runs it, and the CLI with the variable removed and only its working
//! directory to go on. A CLI given the variable would agree with the hook by
//! construction and prove nothing about its own discovery.
//!
//! What must agree, per workspace: the id events are recorded under (the
//! `sessions` row) and the workspace `handtrue pickup` lists.

mod common;

use common::Env;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

/// The hook as Claude Code runs it: started in `project_dir`.
fn hook(env: &Env, project_dir: &Path, event: &str, payload: Value) -> common::HookOutput {
    let out = env
        .cmd()
        .env("CLAUDE_PROJECT_DIR", project_dir)
        .current_dir(project_dir)
        .args(["hook", event])
        .write_stdin(payload.to_string())
        .output()
        .expect("run hook");
    common::HookOutput {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The CLI as a terminal runs it: no `CLAUDE_PROJECT_DIR`, only `cwd`.
fn cli(env: &Env, cwd: &Path, args: &[&str]) -> std::process::Output {
    env.cmd()
        .env_remove("CLAUDE_PROJECT_DIR")
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("run handtrue")
}

fn cli_json(env: &Env, cwd: &Path, args: &[&str]) -> Value {
    let out = cli(env, cwd, args);
    serde_json::from_str(&String::from_utf8_lossy(&out.stdout))
        .unwrap_or_else(|e| panic!("{args:?} from {}: {e}: {out:?}", cwd.display()))
}

/// A session recorded by the real hooks, started in `project_dir`, with a
/// prompt to pick up.
fn record_session(env: &Env, project_dir: &Path, session: &str, prompt: &str) {
    let base = json!({
        "session_id": session,
        "cwd": project_dir.to_string_lossy(),
        "transcript_path": env.dir.path().join(format!("{session}.jsonl")).to_string_lossy(),
    });
    let mut start = base.clone();
    start["hook_event_name"] = json!("SessionStart");
    start["source"] = json!("startup");
    assert_eq!(hook(env, project_dir, "session-start", start).code, 0);
    let mut submit = base;
    submit["hook_event_name"] = json!("UserPromptSubmit");
    submit["prompt"] = json!(prompt);
    assert_eq!(hook(env, project_dir, "user-prompt-submit", submit).code, 0);
}

/// The id the hook recorded a session under.
fn recorded_id(env: &Env, session: &str) -> String {
    env.drain_and_query(
        |r: &Option<String>| r.is_some(),
        |db| {
            db.conn
                .query_row(
                    "SELECT project_id FROM sessions WHERE session_id = ?1",
                    [session],
                    |r| r.get(0),
                )
                .ok()
        },
    )
    .expect("session recorded")
}

/// The root the hook recorded for a workspace.
fn recorded_root(env: &Env, id: &str) -> String {
    env.open_db()
        .conn
        .query_row(
            "SELECT root_path FROM projects WHERE project_id = ?1",
            [id],
            |r| r.get(0),
        )
        .expect("project recorded")
}

/// A repository with a package directory below its root.
fn repo(env: &Env) -> (PathBuf, PathBuf) {
    env.init_git("main", SHA);
    let pkg = env.project.join("packages/foo");
    std::fs::create_dir_all(pkg.join("src/deep")).expect("dirs");
    (env.project.clone(), pkg)
}

// ------------------------------------------------------------- 6D matrix

/// Claude Code started at the repository root; the terminal at the root, or
/// anywhere below it.
#[test]
fn claude_at_the_repository_root_and_the_cli_at_the_root_or_below_agree() {
    let env = Env::new();
    let (root, pkg) = repo(&env);
    record_session(&env, &root, "s-root", "fix the parser at the root");
    let hook_id = recorded_id(&env, "s-root");

    for cwd in [root.clone(), pkg.clone(), pkg.join("src/deep")] {
        let listed = cli_json(&env, &cwd, &["pickup", "--list", "--json"]);
        assert_eq!(
            listed["workspace_root"],
            recorded_root(&env, &hook_id),
            "from {}",
            cwd.display()
        );
        let ids: Vec<&str> = listed["sessions"]
            .as_array()
            .expect("sessions")
            .iter()
            .filter_map(|s| s["session_id"].as_str())
            .collect();
        assert_eq!(ids, ["s-root"], "from {}", cwd.display());
    }
}

/// The case the shared mapping got wrong: Claude Code started in a package of
/// the repository records the package as the workspace, and a terminal in the
/// package resolved to the repository root.
#[test]
fn claude_in_a_repository_subdirectory_and_the_cli_there_agree() {
    let env = Env::new();
    let (root, pkg) = repo(&env);
    record_session(&env, &root, "s-root", "tidy the tokenizer at the root");
    record_session(&env, &pkg, "s-pkg", "fix the package's parser");
    let root_id = recorded_id(&env, "s-root");
    let pkg_id = recorded_id(&env, "s-pkg");
    assert_ne!(
        root_id, pkg_id,
        "two workspaces, as Claude Code started them"
    );

    for cwd in [pkg.clone(), pkg.join("src/deep")] {
        let listed = cli_json(&env, &cwd, &["pickup", "--list", "--json"]);
        assert_eq!(
            listed["workspace_root"],
            recorded_root(&env, &pkg_id),
            "from {}",
            cwd.display()
        );
        assert_eq!(listed["sessions"][0]["session_id"], "s-pkg");
    }
    // The root is still the root's.
    let listed = cli_json(&env, &root, &["pickup", "--list", "--json"]);
    assert_eq!(listed["workspace_root"], recorded_root(&env, &root_id));
    assert_eq!(listed["sessions"][0]["session_id"], "s-root");

    // One workspace's work is not handed to another, not even by its id.
    let refused = cli_json(&env, &root, &["pickup", "s-pkg", "--json"]);
    assert!(refused["handoff"]
        .as_str()
        .is_none_or(|h| !h.contains("fix the package")));
    let own = cli_json(&env, &pkg.join("src/deep"), &["pickup", "s-pkg", "--json"]);
    assert!(own["handoff"]
        .as_str()
        .is_some_and(|h| h.contains("fix the package")));
}

/// With `CLAUDE_PROJECT_DIR` in the CLI's environment -- `handtrue pickup` run
/// by the agent through Claude Code's shell -- the variable decides, exactly
/// as in the hook.
#[test]
fn a_cli_given_the_variable_uses_it() {
    let env = Env::new();
    let (root, pkg) = repo(&env);
    record_session(&env, &pkg, "s-pkg", "fix the package");
    let pkg_id = recorded_id(&env, "s-pkg");
    let out = env
        .cmd()
        .env("CLAUDE_PROJECT_DIR", &pkg)
        .current_dir(&root)
        .args(["pickup", "--list", "--json"])
        .output()
        .expect("run handtrue");
    let v: Value = serde_json::from_str(&String::from_utf8_lossy(&out.stdout)).expect("json");
    assert_eq!(v["workspace_root"], recorded_root(&env, &pkg_id));
}

/// Outside a repository nothing bounds a search upwards: a terminal in a
/// subdirectory of a plain directory Claude Code was started in resolves to
/// the subdirectory, and says so rather than staging somewhere nothing reads.
#[test]
fn outside_a_repository_a_subdirectory_says_which_workspace_it_is() {
    let env = Env::new();
    let plain = env.project.clone();
    let sub = plain.join("src");
    std::fs::create_dir_all(&sub).expect("dirs");
    record_session(&env, &plain, "s-plain", "tidy the scripts");
    let plain_id = recorded_id(&env, "s-plain");

    let at_root = cli_json(&env, &plain, &["pickup", "--list", "--json"]);
    assert_eq!(at_root["workspace_root"], recorded_root(&env, &plain_id));

    let below = cli_json(&env, &sub, &["pickup", "--list", "--json"]);
    assert_ne!(below["workspace_root"], at_root["workspace_root"]);
    let out = cli(&env, &sub, &["pickup", "--list"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let sub_root = below["workspace_root"].as_str().expect("root");
    assert!(
        text.contains("No earlier work is recorded") && text.contains(sub_root),
        "{text}"
    );
}
