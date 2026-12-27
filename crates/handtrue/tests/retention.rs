//! What a session under pressure hands over: its exact identifiers, and not the
//! noise around them (D64).
//!
//! The sessions here are about something else than any benchmark's fixture, so
//! the tests pin the general behaviour.

mod common;

use common::Log;
use handtrue_core::handoff::BUDGET_TOKENS;
use handtrue_core::text::estimate_tokens;

/// A session under real budget pressure: a long objective, three stated
/// constraints, reverted attempts on two files, edits, a wide read sweep and a
/// noisy failing suite.
fn busy_session(log: &mut Log) {
    for (f, v) in [
        ("src/http/codec.rs", "fn parse_header() {}\n"),
        ("src/http/limits.rs", "const MAX: usize = 8192;\n"),
        ("src/http/server.rs", "fn serve() {}\n"),
        ("tests/test_codec.py", "def test_x(): ...\n"),
    ] {
        log.env.write_file(f, v);
    }
    log.prompt(
        "The HTTP codec rejects valid chunked bodies under load. Find out why the \
         chunk-size parser disagrees with the spec and fix it without touching the \
         public API of the server module.",
    );
    log.prompt(
        "Two rules. Never raise MAX globally, other services depend on it. \
         Constraint: the parser must stay allocation-free on the hot path. \
         Do not add a dependency for this.",
    );
    log.read("src/http/codec.rs");
    log.read("src/http/server.rs");
    log.command_fail(
        "python -m pytest -q",
        1,
        "E       AssertionError: chunk size 0x1f parsed as 1\n\
         E        +  where 1 = parse_chunk_size(b'1f\\r\\n')\n\
         tests/test_codec.py:41: AssertionError\n\
         E       assert 413 == 200\n\
         tests/test_limits.py:12: AssertionError\n\
         FAILED tests/test_codec.py::test_chunk_size_is_hex - AssertionError: chunk size 0x1f parsed as 1\n\
         FAILED tests/test_limits.py::test_large_header_accepted - assert 413 == 200\n\
         2 failed, 30 passed",
    );
    // A rejected approach on each of two files.
    log.edit("src/http/limits.rs", "const MAX: usize = 65536;\n");
    log.git_restore(
        "git restore src/http/limits.rs",
        &[("src/http/limits.rs", "const MAX: usize = 8192;\n")],
    );
    log.edit("src/http/server.rs", "fn serve() { buffer_all(); }\n");
    log.edit("src/http/server.rs", "fn serve() {}\n");
    // A wide sweep of unrelated reads.
    for i in 0..30 {
        let path = format!("src/misc/module_{i:02}.rs");
        log.env.write_file(&path, "x\n");
        log.read(&path);
    }
}

/// The goal, the rules, the failure, the rejected route and the files, by
/// their exact names, within the budget.
#[test]
fn every_exact_identifier_is_handed_over() {
    let mut log = Log::new();
    busy_session(&mut log);
    log.prompt("Next, look at parse_chunk_size in src/http/codec.rs. Don't change it yet.");
    let text = log.text();
    for m in [
        "The HTTP codec rejects valid chunked bodies",
        "Never raise MAX globally",
        "FAILED `python -m pytest -q`",
        "parse_chunk_size",
        "src/http/limits.rs: changed `const MAX: usize = 8192;` to `const MAX: usize = 65536;`",
        "undone by `git restore src/http/limits.rs`",
        "tests/test_codec.py (1 lines; named by a check that still fails)",
    ] {
        assert!(text.contains(m), "{m} missing:\n{text}");
    }
    assert!(estimate_tokens(&text) <= BUDGET_TOKENS);
}

/// CURRENT_TASK, and root cause 2: a test the session fixed keeps its identity
/// and its truthful status after a newer run of the same command fails on
/// something else.
#[test]
fn a_fixed_target_test_keeps_its_exact_identity_and_status() {
    let mut log = Log::new();
    log.env.write_file("src/http/codec.rs", "int(s)\n");
    log.prompt("fix the chunked-body parsing bug in the HTTP codec, nothing else");
    log.command_fail(
        "python -m pytest tests/ -q",
        1,
        "FAILED tests/test_codec.py::test_chunk_size_is_hex - AssertionError\n\
         FAILED tests/test_limits.py::test_large_header_accepted - assert 413 == 200\n\
         2 failed, 30 passed",
    );
    log.edit("src/http/codec.rs", "int(s, 16)\n");
    log.command_ok(
        "python -m pytest tests/test_codec.py -q",
        "5 passed in 0.02s",
    );
    // The same command as the first run fails again -- on the other test only.
    log.command_fail(
        "python -m pytest tests/ -q",
        1,
        "FAILED tests/test_limits.py::test_large_header_accepted - assert 413 == 200\n\
         1 failed, 31 passed",
    );
    let snap = log.snapshot();
    let fixed = snap
        .tests
        .iter()
        .find(|t| t.id == "tests/test_codec.py::test_chunk_size_is_hex")
        .expect("the fixed test is still tracked");
    assert!(!fixed.failing, "{fixed:?}");
    let c = log.text();
    assert!(
        c.contains("- tests/test_codec.py::test_chunk_size_is_hex failed "),
        "{c}"
    );
    assert!(c.contains("FAILED `python -m pytest tests/ -q`"), "{c}");
    // Focus: the test the session worked on ranks first.
    assert_eq!(
        snap.tests[0].id,
        "tests/test_codec.py::test_chunk_size_is_hex"
    );
}

// ---------------------------------------------------- noise still discarded

/// The other side of the trade: prioritisation must still discard low-value
/// content. An unrelated read sweep, an edit outside the workspace, and old
/// messages that name nothing do not displace the task's state.
#[test]
fn genuinely_low_value_noise_is_still_discarded() {
    let mut log = Log::new();
    busy_session(&mut log);
    // A live workspace edit, older than the note written after it.
    log.edit("src/http/codec.rs", "fn parse_header() { strict(); }\n");
    let outside = log
        .env
        .project
        .parent()
        .expect("temp dir")
        .join("agent-notes")
        .join("MEMORY.md");
    let outside = outside.to_string_lossy().replace('\\', "/");
    log.edit(&outside, "- remember the codec rule\n");
    log.prompt("Next, look at parse_chunk_size in src/http/codec.rs.");
    // By path: the fixture's clock makes every file "changed since".
    let files: Vec<String> = log.handoff().files.into_iter().map(|f| f.path).collect();
    assert!(
        !files
            .iter()
            .any(|f| f.contains("src/misc/module_") || f.contains("agent-notes")),
        "neither the read sweep nor the note outside the workspace: {files:?}"
    );
    assert!(files.iter().any(|f| f == "src/http/codec.rs"), "{files:?}");

    // And at full detail the note ranks below every workspace file.
    let snap = log.snapshot();
    let pos = |p: &str| snap.working_files.iter().position(|w| w.path.contains(p));
    if let Some(note) = pos("agent-notes") {
        for w in &snap.working_files[..note] {
            assert!(!handtrue_core::snapshot::is_outside_workspace(&w.path));
        }
    }
}

/// A whole-suite pass clears every tracked failure; a narrowed pass does not.
#[test]
fn only_a_run_that_covers_a_test_changes_its_status() {
    let mut log = Log::new();
    log.prompt("get the storage client tests green again");
    log.command_fail(
        "pytest -q",
        1,
        "FAILED tests/test_upload.py::test_retry - boom\n1 failed, 9 passed",
    );
    log.command_ok("pytest -q -k download", "3 passed, 7 deselected");
    assert!(log.snapshot().tests[0].failing, "a -k run that excludes it");
    log.command_ok("pytest tests/test_download.py", "3 passed");
    assert!(log.snapshot().tests[0].failing, "a run of another file");
    log.command_ok("pytest -q", "10 passed");
    assert!(!log.snapshot().tests[0].failing, "the whole suite passed");
}
