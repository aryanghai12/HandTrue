//! The user-facing CLI's output contract (Phase 9).
//!
//! `docs/CLI.md`: human output goes to stdout; `--json` output is JSON on
//! stdout; a usage error exits 2. What these tests pin is the part a script
//! depends on:
//!
//! * with `--json`, stdout is one JSON document whatever happened, an error
//!   included (`{"error": …}`, exit 1), and a warning never shares it;
//! * a reader that goes away (`handtrue status | head -1`) ends the output, not
//!   the process with a panic.

mod common;

use common::{Env, Log};
use serde_json::Value;
use std::process::{Command, Stdio};

fn run(env: &Env, args: &[&str]) -> std::process::Output {
    env.cmd()
        .env("HANDTRUE_CLAUDE_VERSION", "2.1.269")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .expect("run handtrue")
}

/// Stdout parsed as one JSON document, or a failure that shows what it was.
fn json_stdout(out: &std::process::Output, what: &str) -> Value {
    let text = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "{what}: stdout is not one JSON document ({e}):\n{text}\n--- stderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// A workspace with one recorded session, reduced, and one event after it
/// that is not, so that a command catching the reducer up has work to do.
fn unreduced_workspace() -> Env {
    let mut log = Log::new();
    log.env.write_file("src/a.py", "v0\n");
    log.prompt("fix the retry test in tests/test_retry.py without touching the API");
    log.edit("src/a.py", "v1\n");
    log.command_fail(
        "python -m pytest tests/test_retry.py",
        1,
        "FAILED tests/test_retry.py::test_retry - AssertionError\n1 failed",
    );
    log.reduce();
    log.prompt("and keep the retry budget where it is");
    log.into_env()
}

/// The CLI catches the reducer up before it reads. When that fails -- here
/// another process holds the write lock -- it says so and carries on. With
/// `--json` the remark must not share stdout with the document.
#[test]
fn a_warning_never_shares_stdout_with_json() {
    let env = unreduced_workspace();
    let session = env.session.clone();
    let blocker = env.open_db();
    blocker
        .conn
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold the write lock");
    for args in [
        vec!["pickup", "--json"],
        vec!["pickup", "--list", "--json"],
        vec!["pickup", &session, "--json"],
    ] {
        let out = run(&env, &args);
        let value = json_stdout(&out, &args.join(" "));
        assert!(value.is_object(), "{args:?}: {value}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Could not catch up the reducer"),
            "{args:?}: the warning is still reported, on stderr: {stderr}"
        );
    }
    blocker.conn.execute_batch("ROLLBACK").expect("release");
}

/// Every failure a `--json` command can report is itself JSON: an `error`
/// string on stdout, exit 1. A session the ledger never
/// recorded is one of those failures.
#[test]
fn a_json_command_that_fails_says_so_in_json() {
    // No database at all.
    let empty = Env::new();
    for args in [
        vec!["pickup", "--json"],
        vec!["pickup", "--list", "--json"],
        vec!["pickup", "s", "--json"],
    ] {
        let out = run(&empty, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let value = json_stdout(&out, &args.join(" "));
        assert!(
            value["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{args:?}: {value}"
        );
    }

    let env = unreduced_workspace();
    for args in [
        vec!["pickup", "9", "--json"],
        vec!["pickup", "0123abcd", "--json"],
    ] {
        let out = run(&env, &args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let value = json_stdout(&out, &args.join(" "));
        assert!(
            value["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{args:?}: {value}"
        );
    }
}

/// A human-mode failure still reports on stdout, as documented, with the
/// exit status saying it failed; a usage error is clap's, exit 2.
#[test]
fn human_output_and_exit_codes_are_unchanged() {
    let env = Env::new();
    let out = run(&env, &["pickup"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("No HandTrue database yet"));
    assert!(out.stderr.is_empty());
    let out = run(&env, &["pickup", "--no-such-flag"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!out.stderr.is_empty());
}

/// `handtrue doctor | head -1`: the reader leaves after one line. Writing the
/// rest failed with a broken pipe, which `println!` turns into a panic --
/// `thread 'main' panicked … failed printing to stdout` on stderr and exit
/// 101 -- on every platform (Rust ignores SIGPIPE, so the write returns the
/// error rather than ending the process).
#[test]
fn a_reader_that_goes_away_ends_the_output_not_the_process() {
    let env = unreduced_workspace();
    for args in [
        vec!["doctor"],
        vec!["status"],
        vec!["pickup"],
        vec!["pickup", "--json"],
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_handtrue"));
        cmd.env("HANDTRUE_HOME", &env.home)
            .env("CLAUDE_CONFIG_DIR", &env.config)
            .env("CLAUDE_PROJECT_DIR", &env.project)
            .env("HANDTRUE_CLAUDE_VERSION", "2.1.269")
            .env_remove("HANDTRUE_DISABLE")
            .env_remove("HANDTRUE_LOG")
            .current_dir(&env.project)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("spawn handtrue");
        // Close the read end before the child has written anything.
        drop(child.stdout.take());
        let out = child.wait_with_output().expect("wait");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("panicked"), "{args:?}: {stderr}");
        assert_ne!(out.status.code(), Some(101), "{args:?}: {stderr}");
    }
}
