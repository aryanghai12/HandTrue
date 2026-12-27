//! The ledger: the user's rules, captured from events by the real reducer and
//! schema, and the ranking of the files the work was in.

mod common;

use common::Log;
use handtrue_core::constraint;
use handtrue_core::snapshot::{self, FileStat};

// ---------------------------------------------------------------------------
// 1. CONSTRAINTS: capture and projection
// ---------------------------------------------------------------------------

/// A rule stated in a later sentence of a long first prompt is kept as a rule,
/// wherever the prompt itself is cut.
#[test]
fn a_rule_late_in_a_long_prompt_is_handed_over() {
    let mut log = Log::new();
    let filler = "We are working through the settlement engine this afternoon \
                  and I want the whole picture before anything changes. ";
    log.prompt(&format!(
        "{filler}{filler}{filler}Do not modify the public API of ledger.engine while you do it."
    ));
    log.command_fail("pytest -q", 1, "1 failed");

    let snap = log.snapshot();
    let root = snap.root.as_ref().expect("root captured");
    assert!(
        !root.text.is_empty(),
        "the whole prompt is the root objective"
    );

    let rules = log.handoff().rules;
    assert!(
        rules
            .iter()
            .any(|r| r == "Do not modify the public API of ledger.engine while you do it."),
        "{rules:?}"
    );
}

/// A rule stated in turn 7, long after the objective was set, is captured too.
/// The intent rules would classify that prompt as nothing more than LATEST.
#[test]
fn a_constraint_stated_mid_session_is_captured_with_its_turn() {
    let mut log = Log::new();
    log.prompt("Work through the failing settlement test and tell me what you find.");
    log.prompt("What does rules.discount_for actually round to?");
    log.prompt("One more thing: never change the database schema for this.");

    assert_eq!(
        log.handoff().rules,
        ["One more thing: never change the database schema for this."]
    );
    let row: (String, String, i64) = log
        .db
        .conn
        .query_row(
            "SELECT kind, cue, prompt_ordinal FROM constraints",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("one row");
    // The third prompt of the session.
    assert_eq!(row, ("prohibition".into(), "never ".into(), 2));
}

/// HandTrue quotes, it does not paraphrase. Whatever is handed over is a
/// substring of something the user actually typed.
#[test]
fn a_rule_is_a_substring_of_the_prompt_that_produced_it() {
    let prompts = [
        "Refactor the importers. You must not rename any public symbol.",
        "Keep the retry loop exactly where it is; ops depends on the log lines.",
        "Constraint: preserve backward compatibility for every v1 client.",
    ];
    let mut log = Log::new();
    for p in prompts {
        log.prompt(p);
    }
    let rules = log.handoff().rules;
    assert!(!rules.is_empty());
    for r in &rules {
        assert!(
            prompts.iter().any(|p| p.contains(r)),
            "{r:?} is not verbatim from any prompt"
        );
    }
}

/// Re-reducing the same events produces the same ledger. `INSERT OR IGNORE`
/// against the unique index is what makes the projection idempotent.
#[test]
fn constraint_capture_is_idempotent_across_reductions() {
    let mut log = Log::new();
    log.prompt("Do not change the database schema. Do not rename the CLI flags.");
    let first: Vec<String> = log.handoff().rules;
    assert_eq!(first.len(), 2);

    // Rewind the cursor and reduce the whole log again.
    log.db
        .conn
        .execute(
            "UPDATE reducer_cursor SET last_event_id = 0 WHERE id = 1",
            [],
        )
        .expect("rewind");
    log.reduce();

    let again: Vec<String> = log.handoff().rules;
    assert_eq!(first, again, "re-reducing must not duplicate constraints");
}

// ---------------------------------------------------------------------------
// 2. WORKING SET: the ranking formula
// ---------------------------------------------------------------------------

fn stat(path: &str, reads: u32, edits: u32) -> FileStat {
    FileStat {
        path: path.into(),
        reads,
        edits,
        ..Default::default()
    }
}

/// The documented formula, term by term:
/// `6*pinned + 4*in_failure + 3*min(edits,3) + 2*[reads>=2] + min(reads,3)`.
#[test]
fn working_score_matches_its_documented_formula() {
    let cases: [(FileStat, u32); 8] = [
        (FileStat::default(), 0),
        (stat("a", 1, 0), 1),
        (stat("a", 2, 0), 4), // 2*[reads>=2] + min(2,3)
        (stat("a", 9, 0), 5), // reads saturate at 3
        (stat("a", 0, 1), 3),
        (stat("a", 0, 9), 9), // edits saturate at 3
        (
            FileStat {
                in_failure: true,
                ..stat("a", 0, 0)
            },
            4,
        ),
        (
            FileStat {
                pinned: true,
                in_failure: true,
                ..stat("a", 9, 9)
            },
            6 + 4 + 9 + 2 + 3,
        ),
    ];
    for (s, expected) in cases {
        assert_eq!(
            snapshot::working_score(&s),
            expected,
            "score of {s:?} should be {expected}"
        );
    }
}

/// Every term saturates, so no single signal can be farmed into the top slot.
#[test]
fn no_signal_can_be_farmed_past_its_cap() {
    assert_eq!(
        snapshot::working_score(&stat("a", 3, 0)),
        snapshot::working_score(&stat("a", 4_000, 0))
    );
    assert_eq!(
        snapshot::working_score(&stat("a", 0, 3)),
        snapshot::working_score(&stat("a", 0, 4_000))
    );
    // And the whole range is bounded, so the list cannot be dominated by one
    // pathological row.
    assert_eq!(
        snapshot::working_score(&FileStat {
            pinned: true,
            in_failure: true,
            ..stat("a", u32::MAX, u32::MAX)
        }),
        24
    );
}

/// A read sweep across a hundred modules cannot evict the two files the task
/// ran through. This is the ranking's whole reason for existing.
#[test]
fn a_read_sweep_cannot_evict_the_files_the_task_ran_through() {
    let mut stats: Vec<FileStat> = (0..100)
        .map(|i| FileStat {
            first_touch_ms: 9_000 + i,
            ..stat(&format!("src/noise/module{i:03}.py"), 1, 0)
        })
        .collect();
    stats.push(FileStat {
        first_touch_ms: 10,
        in_failure: true,
        pinned: true,
        ..stat("src/ledger/engine.py", 2, 1)
    });
    stats.push(FileStat {
        first_touch_ms: 20,
        in_failure: true,
        ..stat("tests/test_engine.py", 3, 0)
    });
    snapshot::rank(&mut stats);

    let top: Vec<&str> = stats.iter().take(2).map(|s| s.path.as_str()).collect();
    assert_eq!(top, vec!["src/ledger/engine.py", "tests/test_engine.py"]);
}

/// Ties break towards the file the session opened with, not the one it touched
/// last (D59).
#[test]
fn equally_thin_evidence_breaks_towards_the_earlier_file() {
    let mut stats = vec![
        FileStat {
            first_touch_ms: 500,
            ..stat("src/late.py", 1, 0)
        },
        FileStat {
            first_touch_ms: 100,
            ..stat("src/early.py", 1, 0)
        },
    ];
    snapshot::rank(&mut stats);
    assert_eq!(stats[0].path, "src/early.py");
}

/// The ordering is total: no two distinct rows compare equal, so the list is
/// reproducible from the ledger alone rather than depending on sort stability.
#[test]
fn the_ranking_is_a_total_order_on_distinct_paths() {
    let mut a: Vec<FileStat> = (0..40)
        .map(|i| FileStat {
            first_touch_ms: i64::from(i % 5),
            in_failure: i % 3 == 0,
            pinned: i % 7 == 0,
            ..stat(&format!("src/f{i:02}.py"), i % 4, i % 3)
        })
        .collect();
    let mut b = a.clone();
    b.reverse();
    snapshot::rank(&mut a);
    snapshot::rank(&mut b);
    let paths = |v: &[FileStat]| v.iter().map(|s| s.path.clone()).collect::<Vec<_>>();
    assert_eq!(
        paths(&a),
        paths(&b),
        "the input order must not affect the result"
    );
}

// ---------------------------------------------------------------------------

/// A time-scoped instruction must never become a durable constraint: replayed
/// after a compaction it would tell the next agent not to do the thing it has
/// just been asked to do.
#[test]
fn a_do_not_change_anything_yet_is_not_a_rule() {
    let mut log = Log::new();
    log.prompt(
        "Run `python -m pytest -q` and tell me exactly which test fails. \
         Do not change any code yet.",
    );
    log.command_fail("pytest -q", 1, "1 failed");
    let rules = log.handoff().rules;
    assert!(rules.is_empty(), "{rules:?}");
    assert!(constraint::extract("Do not change any code yet.").is_empty());
}
