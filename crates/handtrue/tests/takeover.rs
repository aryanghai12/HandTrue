//! `handtrue enable` on a machine set up by Velra, the earlier name (D175).

use assert_cmd::Command;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A home directory with Velra in it, as 0.2.0 leaves it.
struct Machine {
    dir: tempfile::TempDir,
    repo: PathBuf,
}

const MINE: &str = "{\n  // mine\n  \"model\": \"opus\"\n}\n";

impl Machine {
    fn new() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git/refs/heads")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(dir.path().join(".claude")).unwrap();
        let m = Machine { dir, repo };
        std::fs::write(m.settings(), MINE).unwrap();
        m
    }

    /// Records a session with today's binary and gives everything it leaves
    /// the names Velra used, which is all that differs.
    fn with_velra() -> (Machine, String) {
        let m = Machine::new();
        m.ok(&["enable"]);
        m.ok(&["set", "plan-suggestion", "off"]);
        m.session("old", "keep the retry key a pure function of the request");
        let enabled = m.read(&m.settings());
        let old = m.home(".velra");
        std::fs::rename(m.home(".handtrue"), &old).unwrap();
        for f in ["", "-wal", "-shm"] {
            let from = old.join(format!("handtrue.db{f}"));
            if from.exists() {
                std::fs::rename(from, old.join(format!("velra.db{f}"))).unwrap();
            }
        }
        std::fs::rename(m.repo.join(".handtrue"), m.repo.join(".velra")).unwrap();
        for file in [
            m.settings(),
            m.skill(),
            m.exclude(),
            old.join("state.json"),
            m.repo.join(".velra/STATE.md"),
        ] {
            let text = m.read(&file);
            let text = text
                .replace("handtrue", "velra")
                .replace("HandTrue", "Velra");
            std::fs::write(&file, text).unwrap();
        }
        (m, enabled)
    }

    fn home(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }
    fn settings(&self) -> PathBuf {
        self.home(".claude/settings.json")
    }
    fn skill(&self) -> PathBuf {
        self.home(".claude/skills/pickup/SKILL.md")
    }
    fn exclude(&self) -> PathBuf {
        self.repo.join(".git/info/exclude")
    }
    fn read(&self, path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::cargo_bin("handtrue").unwrap();
        for name in [
            "HANDTRUE_HOME",
            "HANDTRUE_DISABLE",
            "VELRA_HOME",
            "VELRA_DISABLE",
        ] {
            cmd.env_remove(name);
        }
        cmd.env("HOME", self.dir.path())
            .env("USERPROFILE", self.dir.path())
            .env("CLAUDE_CONFIG_DIR", self.home(".claude"))
            .env("CLAUDE_PROJECT_DIR", &self.repo)
            .env("HANDTRUE_CLAUDE_VERSION", "2.1.269")
            .env("HANDTRUE_TEST_WATCHDOG_MS", "60000")
            .env("NO_COLOR", "1")
            .env("TZ", "UTC")
            .current_dir(&self.repo);
        cmd
    }

    fn run(&self, args: &[&str], stdin: &str) -> (i32, String) {
        let out = self.cmd().args(args).write_stdin(stdin).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        (out.status.code().unwrap_or(-1), text)
    }

    fn ok(&self, args: &[&str]) -> String {
        let (code, out) = self.run(args, "");
        assert_eq!(code, 0, "{args:?}: {out}");
        out
    }

    fn hook(&self, name: &str, session: &str, more: Value) -> String {
        let mut p = json!({
            "session_id": session,
            "cwd": self.repo.to_string_lossy(),
            "transcript_path": self.home("t.jsonl").to_string_lossy(),
        });
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        self.run(&["hook", name], &p.to_string()).1
    }

    fn session(&self, id: &str, prompt: &str) {
        self.hook(
            "user-prompt-submit",
            id,
            json!({"hook_event_name": "UserPromptSubmit", "prompt_id": id, "prompt": prompt}),
        );
        let file = self.repo.join("retry.py");
        std::fs::write(&file, format!("# {id}\n")).unwrap();
        self.hook(
            "post-tool-use",
            id,
            json!({"hook_event_name": "PostToolUse", "tool_name": "Write", "tool_use_id": id,
                   "tool_input": {"file_path": file, "content": format!("# {id}\n")},
                   "tool_response": {"filePath": file}}),
        );
        self.hook("stop", id, json!({"hook_event_name": "Stop"}));
        self.run(&["reduce"], "{}");
        assert!(self.repo.join(".handtrue/STATE.md").exists());
    }
}

/// Every file below `dir` with its bytes.
fn tree(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
            } else {
                out.insert(e.path(), std::fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

#[test]
fn enable_takes_over_record_choices_hooks_skill_and_state_files() {
    let (m, enabled) = Machine::with_velra();
    let old = m.home(".velra");
    let db = std::fs::read(old.join("velra.db")).unwrap();
    let (code, status) = m.run(&["status"], "");
    assert!(code != 0 && status.contains("Velra"), "{status}");

    let out = m.ok(&["enable"]);
    assert!(out.contains("Took over from Velra"), "{out}");

    // One set of hooks, where Velra's were, and the skill.
    assert_eq!(m.read(&m.settings()), enabled);
    assert!(!m.read(&m.skill()).contains("by Velra"));
    // What was turned off stays off.
    assert!(m.ok(&["status"]).contains("off here: plan-suggestion"));
    // The earlier session can be picked up.
    let handoff = m.ok(&["pickup", "old"]);
    assert!(
        handoff.contains("keep the retry key a pure function"),
        "{handoff}"
    );
    assert!(m.ok(&["doctor"]).contains("database: WAL"));
    // The repository holds nothing of Velra's.
    assert!(!m.repo.join(".velra").exists());
    assert!(!m.read(&m.exclude()).to_lowercase().contains("velra"));
    // Velra's own directory keeps its record.
    assert_eq!(std::fs::read(old.join("velra.db")).unwrap(), db);

    // And only once: what Velra records later does not replace anything.
    m.session("new", "a later request");
    assert!(!m.ok(&["enable"]).contains("Took over"));
    assert!(m.ok(&["pickup", "new"]).contains("a later request"));

    // Leaves no trace, as if Velra had been disabled.
    m.ok(&["disable"]);
    assert_eq!(m.read(&m.settings()), MINE);
    assert!(!m.skill().exists() && !m.repo.join(".handtrue").exists());

    // A purge with nothing left to delete is not a failure.
    let m2 = Machine::with_velra().0;
    let out = m2.ok(&["disable", "--purge", "--yes"]);
    assert!(!out.contains("Could not"), "{out}");

    // A purged record does not come back.
    let out = m.ok(&["disable", "--purge", "--yes"]);
    assert!(out.contains(".velra"), "{out}");
    assert!(!m.ok(&["enable"]).contains("Took over"));
}

#[test]
fn nothing_is_written_by_a_dry_run_or_a_refused_setup() {
    let (m, _) = Machine::with_velra();
    let before = tree(m.dir.path());
    let out = m.ok(&["enable", "--dry-run"]);
    assert!(out.contains("new name of Velra"), "{out}");
    let (code, out) = m.run(&["setup"], "");
    assert!(code == 1 && out.contains("new name of Velra"), "{out}");
    assert_eq!(tree(m.dir.path()), before);
}

#[test]
fn settings_that_cannot_be_edited_leave_velra_in_charge() {
    let (m, _) = Machine::with_velra();
    std::fs::write(m.settings(), "{ not json").unwrap();
    let before = tree(m.dir.path());
    let (code, out) = m.run(&["enable"], "");
    assert_eq!(code, 1, "{out}");
    assert_eq!(tree(m.dir.path()), before);
}

#[test]
fn a_record_that_cannot_be_read_stops_enable_before_the_settings() {
    let (m, _) = Machine::with_velra();
    let settings = m.read(&m.settings());
    let garbage = "not a database".repeat(400);
    std::fs::write(m.home(".velra/velra.db"), garbage).unwrap();
    let (code, out) = m.run(&["enable"], "");
    assert!(code == 1 && out.contains("Could not copy"), "{out}");
    assert_eq!(m.read(&m.settings()), settings);
    assert!(!m.home(".handtrue/handtrue.db").exists());
    // The way out that the message names.
    std::fs::rename(m.home(".velra"), m.home("away")).unwrap();
    assert!(m.ok(&["enable"]).contains("enabled"));
}

#[test]
fn disable_undoes_velra_without_a_takeover() {
    let (m, _) = Machine::with_velra();
    m.ok(&["disable"]);
    assert_eq!(m.read(&m.settings()), MINE);
    assert!(!m.skill().exists() && !m.repo.join(".velra").exists());
}

#[test]
fn a_home_of_ones_own_takes_nothing_over_unless_pointed_at_it() {
    let (m, _) = Machine::with_velra();
    let own = m.home("own");
    let out = m
        .cmd()
        .env("HANDTRUE_HOME", &own)
        .args(["enable"])
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Took over"));
    assert!(m.repo.join(".velra/STATE.md").exists());
    let out = m
        .cmd()
        .env("HANDTRUE_HOME", &own)
        .env("VELRA_HOME", m.home(".velra"))
        .args(["enable"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Took over"));
    assert!(own.join("handtrue.db").exists());
}

#[test]
fn the_old_kill_switches_still_work() {
    let (m, _) = Machine::with_velra();
    std::fs::write(m.home(".velra/disabled"), "").unwrap();
    m.ok(&["enable"]);
    assert!(m.home(".handtrue/disabled").exists());
    std::fs::remove_file(m.home(".handtrue/disabled")).unwrap();
    let prompt = json!({"session_id": "s", "cwd": m.repo.to_string_lossy(), "prompt_id": "p",
        "hook_event_name": "UserPromptSubmit", "prompt": "not to be recorded"});
    let out = m
        .cmd()
        .env("VELRA_DISABLE", "1")
        .args(["hook", "user-prompt-submit"])
        .write_stdin(prompt.to_string())
        .output()
        .unwrap();
    assert!(out.status.success());
    m.run(&["reduce"], "{}");
    let status: Value = serde_json::from_str(&m.ok(&["status", "--json"])).unwrap();
    assert_eq!(status["sessions"], 1);
}

#[test]
fn events_waiting_in_velras_spool_come_along() {
    let (m, _) = Machine::with_velra();
    // An event as a hook leaves it when the database is busy.
    let spool = m.home(".velra/spool");
    std::fs::create_dir_all(&spool).unwrap();
    let project = {
        let v: Value = serde_json::from_str(&m.run(&["status", "--json"], "").1).unwrap();
        v["workspace_root"].as_str().unwrap().to_string()
    };
    let ev = handtrue_core::event::NewEvent {
        session_id: "waiting".into(),
        ts_ms: handtrue_core::time::now_ms(),
        hook_event: "UserPromptSubmit".into(),
        dedupe_key: "waiting-1".into(),
        project_id: handtrue_core::workspace::id(&project),
        payload: json!({"prompt": "said while it was busy"}).to_string(),
        agent_id: None,
        tool_name: None,
        tool_use_id: None,
        project: None,
    };
    handtrue_core::spool::write(&spool, &ev).unwrap();
    m.ok(&["enable"]);
    m.run(&["reduce"], "{}");
    let status: Value = serde_json::from_str(&m.ok(&["status", "--json"])).unwrap();
    assert_eq!(status["sessions"], 2, "{status}");
}
