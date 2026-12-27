//! Selects what one epoch of a session was about from the ledger's tables,
//! for the handoff (`crate::handoff`).

use crate::event::PathMention;
use crate::git::{self, GitInfo};
use crate::model::{CommandKind, IntentLevel, Mechanism, Outcome};
use crate::paths;
use crate::reducer::project_root;
use crate::shell;
use crate::testids;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentView {
    pub id: i64,
    pub text: String,
    pub ts_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureView {
    pub id: i64,
    pub kind: CommandKind,
    pub command: String,
    pub exit_code: Option<i64>,
    pub excerpt: Vec<String>,
    pub ts_ms: i64,
    /// The workspace files its output names.
    pub mentions: Vec<PathMention>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRef {
    pub id: i64,
    pub command: String,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeadEndView {
    pub id: i64,
    pub path: String,
    pub subagent: bool,
    pub edit_ids: Vec<i64>,
    pub mechanism: Mechanism,
    pub command: Option<String>,
    pub resolved_ms: i64,
    /// Excerpt lines (without the `- ` / `+ ` markers); `None` for sensitive paths.
    pub minus: Option<String>,
    pub plus: Option<String>,
    /// The edit `minus`/`plus` were taken from ([`dead_end_evidence`]).
    pub excerpt_edit: Option<i64>,
    pub observed_after: Option<CommandRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingFileView {
    pub path: String,
    pub edits: u32,
    pub reads: u32,
    pub in_failure: bool,
}

/// One test's status across the session's runs (see `crate::testids`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestStatusView {
    /// Exact identifier as the runner printed it, e.g. `tests/x.py::test_y`.
    pub id: String,
    /// The latest run that covered it reported it failing.
    pub failing: bool,
    /// The runner's one-line reason from the most recent failure.
    pub detail: Option<String>,
    /// The most recent run that reported it failing.
    pub last_fail: CommandRef,
    pub last_fail_ms: i64,
    /// When no longer failing: the passing run that covered it.
    pub passed: Option<CommandRef>,
    pub passed_ms: Option<i64>,
}

/// What one epoch of a session was about, already selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub root: Option<IntentView>,
    pub latest: Option<IntentView>,
    pub git: Option<GitInfo>,
    /// The most recent failing check nothing has cleared.
    pub failure: Option<FailureView>,
    /// Per-test status, highest focus first ([`test_statuses`]).
    pub tests: Vec<TestStatusView>,
    /// At most [`DEAD_ENDS_MAX`], most recent first ([`pick_dead_ends`]).
    pub dead_ends: Vec<DeadEndView>,
    /// Highest rank first ([`rank`]).
    pub working_files: Vec<WorkingFileView>,
}

const DEAD_ENDS_MAX: usize = 4;
const WORKING_MAX: usize = 8;
/// Tests carried into a snapshot.
pub const TESTS_MAX: usize = 6;
fn session_project(conn: &Connection, session_id: &str) -> rusqlite::Result<Option<String>> {
    let from_sessions = conn
        .prepare_cached("SELECT project_id FROM sessions WHERE session_id = ?1")?
        .query_row([session_id], |r| r.get::<_, String>(0))
        .optional()?;
    if from_sessions.is_some() {
        return Ok(from_sessions);
    }
    conn.prepare_cached(
        "SELECT project_id FROM events WHERE session_id = ?1 ORDER BY id DESC LIMIT 1",
    )?
    .query_row([session_id], |r| r.get(0))
    .optional()
}

fn command_ref(conn: &Connection, id: i64) -> rusqlite::Result<Option<CommandRef>> {
    conn.prepare_cached("SELECT command_text, outcome FROM commands WHERE id = ?1")?
        .query_row([id], |r| {
            let outcome: String = r.get(1)?;
            let command: String = r.get(0)?;
            Ok(CommandRef {
                id,
                command: shell::display_command(&command).to_string(),
                outcome: Outcome::parse(&outcome).unwrap_or(Outcome::Unknown),
            })
        })
        .optional()
}

/// One `file_stats` row plus whether the capsule already names the file.
///
/// Public because the ranking derived from it is a documented, tested property
/// of the ledger rather than a private detail of one query.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileStat {
    pub path: String,
    pub edits: u32,
    pub reads: u32,
    pub in_failure: bool,
    pub first_touch_ms: i64,
    /// Named by a dead end, a live attempt, or the failing output.
    pub pinned: bool,
    /// Stored as an absolute path, i.e. outside the workspace root: an agent's
    /// own notes, a global config file, a sibling checkout.
    pub outside: bool,
    /// In an installed, generated or cache directory ([`is_incidental`]).
    pub incidental: bool,
}

/// Whether a stored path lies outside the workspace. The reducer stores
/// in-workspace paths relative to the root, so anything absolute or climbing
/// out with `..` is outside it.
pub fn is_outside_workspace(path: &str) -> bool {
    paths::is_absolute_str(path) || path.starts_with("../") || path.starts_with("..\\")
}

/// Rank of a file in the file list, highest first.
///
/// ```text
/// score = 6*pinned + 4*in_failure + 3*min(edits,3) + 2*[reads>=2] + min(reads,3)
/// ```
///
/// The weights separate scarce evidence from abundant evidence. Editing a file
/// or seeing it named in a failing test's output happens to a handful of files
/// per task; reading one happens to dozens, and a single read is the weakest
/// thing the log records — it is what a breadth-first sweep leaves behind.
/// Coming *back* to a file is worth more than the second read itself, because
/// that is the difference between skimming and working. Every term saturates,
/// so no single signal can be farmed: forty reads of one file rank it exactly
/// as three reads do.
///
/// The range is 0..=24 (6 + 4 + 9 + 2 + 3). Ties are broken, in order, by edits, then reads, then
/// *earliest* first touch, then path — see [`rank`].
pub fn working_score(s: &FileStat) -> u32 {
    6 * u32::from(s.pinned)
        + 4 * u32::from(s.in_failure)
        + 3 * s.edits.min(3)
        + 2 * u32::from(s.reads >= 2)
        + s.reads.min(3)
}

/// Sorts `stats` into the file list order, highest rank first.
///
/// Files inside the workspace always rank above files outside it. In the
/// v0.1.2 Token-Burn qualification the agent wrote Claude Code memory notes
/// under `~/.claude/projects/…/memory/` in six of eight source sessions, and
/// those notes took two of the eight working-file slots and both surviving
/// `[RECENT_EDITS]` slots from the source files the task was about. They are
/// still listed, below every workspace file.
///
/// Within the workspace, files in an installed, generated or cache directory
/// ([`is_incidental`]: `node_modules`, a virtualenv, `target/debug`) rank
/// below every project file: ten dependency files read three times each
/// otherwise outscored the test and the module the task was about.
///
/// Recency decides nothing but the very last tie, and deliberately in the
/// *older* direction. Ranking ties by "most recently touched" hands the whole
/// list to whatever the agent did last: in the v0.1 benchmark an audit sweep
/// across 84 unrelated modules, each read exactly once, filled the section and
/// pushed out the two files the failing test ran through. Among files with
/// equally thin evidence the ones the session opened with are the ones that
/// framed it, so first touch wins (D59).
///
/// A pure function of the rows, so the ordering is reproducible from the ledger
/// alone and can be tested without a database.
pub fn rank(stats: &mut [FileStat]) {
    stats.sort_by(|a, b| {
        a.outside
            .cmp(&b.outside)
            .then(a.incidental.cmp(&b.incidental))
            .then(working_score(b).cmp(&working_score(a)))
            .then(b.edits.cmp(&a.edits))
            .then(b.reads.cmp(&a.reads))
            .then(a.first_touch_ms.cmp(&b.first_touch_ms))
            .then(a.path.cmp(&b.path))
    });
}

/// Splits a stored `- old\n+ new` excerpt into its two lines.
pub fn split_excerpt(excerpt: &str) -> (Option<String>, Option<String>) {
    let mut minus = None;
    let mut plus = None;
    for line in excerpt.lines() {
        if let Some(m) = line.strip_prefix("- ") {
            minus.get_or_insert_with(|| m.to_string());
        } else if let Some(p) = line.strip_prefix("+ ") {
            plus.get_or_insert_with(|| p.to_string());
        }
    }
    (minus, plus)
}

/// Per-test status across the epoch's test runs, highest focus first, at most
/// [`TESTS_MAX`].
///
/// Runs are replayed in order. A failing run sets every test its output names
/// to failing; a passing run clears every tracked test it covers
/// ([`testids::run_covers`]). The result is the one fact the capsule used to
/// lose: which *tests* were failing, which of them the session got passing, and
/// their exact identifiers — independent of which command happened to run last.
///
/// Ranking is by focus: each run that observed a test adds 2 when the run
/// named it (its file, its node id, a filter it matches) and 1 when it only
/// covered it through a directory or the whole suite ([`testids::run_names`]). A test the session kept running on purpose therefore
/// outranks a pre-existing failure that only shows up in full-suite runs.
/// Ties go to the test still failing, then the most recent failure, then the
/// first one seen.
pub fn test_statuses(
    conn: &Connection,
    session_id: &str,
    epoch: i64,
) -> rusqlite::Result<Vec<TestStatusView>> {
    struct Acc {
        view: TestStatusView,
        runner: String,
        focus: u32,
        first_seen: usize,
    }
    let rows: Vec<(i64, String, String, Option<String>, i64)> = conn
        .prepare_cached(
            "SELECT id, command_text, outcome, excerpt, ts_ms FROM commands \
             WHERE session_id = ?1 AND epoch = ?2 AND kind = 'test' ORDER BY ts_ms, id",
        )?
        .query_map(params![session_id, epoch], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<rusqlite::Result<_>>()?;

    let mut acc: Vec<Acc> = Vec::new();
    for (id, command, outcome, excerpt, ts_ms) in rows {
        let Some(run) = testids::test_run(&command) else {
            continue;
        };
        let reference = CommandRef {
            id,
            command: shell::display_command(&command).to_string(),
            outcome: Outcome::parse(&outcome).unwrap_or(Outcome::Unknown),
        };
        match reference.outcome {
            Outcome::Fail => {
                let lines: Vec<&str> = excerpt.as_deref().unwrap_or("").lines().collect();
                for t in testids::failing_tests(&lines) {
                    let slot = match acc.iter().position(|a| a.view.id == t.id) {
                        Some(i) => i,
                        None => {
                            acc.push(Acc {
                                view: TestStatusView {
                                    id: t.id.clone(),
                                    failing: true,
                                    detail: None,
                                    last_fail: reference.clone(),
                                    last_fail_ms: ts_ms,
                                    passed: None,
                                    passed_ms: None,
                                },
                                runner: run.runner.clone(),
                                focus: 0,
                                first_seen: acc.len(),
                            });
                            acc.len() - 1
                        }
                    };
                    let a = &mut acc[slot];
                    a.view.failing = true;
                    if t.detail.is_some() {
                        a.view.detail = t.detail;
                    }
                    a.view.last_fail = reference.clone();
                    a.view.last_fail_ms = ts_ms;
                    a.view.passed = None;
                    a.view.passed_ms = None;
                    a.runner = run.runner.clone();
                    a.focus += if testids::run_names(&run, &run.runner, &t.id) {
                        2
                    } else {
                        1
                    };
                }
            }
            Outcome::Pass => {
                for a in acc.iter_mut() {
                    if testids::run_covers(&run, &a.runner, &a.view.id) {
                        a.view.failing = false;
                        a.view.passed = Some(reference.clone());
                        a.view.passed_ms = Some(ts_ms);
                        a.focus += if testids::run_names(&run, &a.runner, &a.view.id) {
                            2
                        } else {
                            1
                        };
                    }
                }
            }
            Outcome::Interrupted | Outcome::Unknown => {}
        }
    }
    acc.sort_by(|a, b| {
        b.focus
            .cmp(&a.focus)
            .then(b.view.failing.cmp(&a.view.failing))
            .then(b.view.last_fail_ms.cmp(&a.view.last_fail_ms))
            .then(a.first_seen.cmp(&b.first_seen))
    });
    Ok(acc.into_iter().take(TESTS_MAX).map(|a| a.view).collect())
}

/// Which dead ends a snapshot carries, given their paths most recent first:
/// indices into `paths`, in the same order, at most `max`.
///
/// Every distinct file gets a slot before any file gets a second one. The
/// capsule's promise about dead ends is that a rejected route is not taken
/// again, and a route is identified by the file it changed; a fourth retry of
/// one file tells the next session less than a single revert of another file
/// it has never heard of. Until v0.1.2 this was simply "the `max` most recent",
/// so a file reverted four times in a row hid every earlier dead end while
/// `dead_end_total` still counted it. Within that, recency decides.
pub fn pick_dead_ends(paths: &[&str], max: usize) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        if chosen.len() < max && !chosen.iter().any(|&c| paths[c] == *p) {
            chosen.push(i);
        }
    }
    for i in 0..paths.len() {
        if chosen.len() >= max {
            break;
        }
        if !chosen.contains(&i) {
            chosen.push(i);
        }
    }
    chosen.sort_unstable();
    chosen
}

/// A failing test, build or lint run not followed by a pass of its own
/// signature.
struct OpenFailureRow {
    id: i64,
    kind: String,
    command: String,
    exit_code: Option<i64>,
    excerpt: Option<String>,
    ts_ms: i64,
    mentions: Option<String>,
}

/// Whether a later passing test run, of any signature, ran every test the
/// failure names (`testids::run_covers`) -- the full suite passing after a
/// focused run failed. A failure that names no test, or a run whose runner is
/// not recognised, is only ever closed by a pass of its own signature.
fn closed_by_covering_pass(f: &OpenFailureRow, passes: &[(i64, String, i64)]) -> bool {
    f.kind == CommandKind::Test.as_str()
        && passed_since(
            &f.command,
            f.excerpt.as_deref().unwrap_or(""),
            (f.ts_ms, f.id),
            passes,
        )
}

/// Whether one of `passes` (`(id, command, ts_ms)`) that came after `failed`
/// (`(ts_ms, id)`) ran every test the failing run named.
pub(crate) fn passed_since(
    command: &str,
    excerpt: &str,
    failed: (i64, i64),
    passes: &[(i64, String, i64)],
) -> bool {
    let Some(run) = testids::test_run(command) else {
        return false;
    };
    let lines: Vec<&str> = excerpt.lines().collect();
    let ids: Vec<String> = testids::failing_tests(&lines)
        .into_iter()
        .map(|t| t.id)
        .collect();
    if ids.is_empty() {
        return false;
    }
    passes
        .iter()
        .filter(|(id, _, ts)| (*ts, *id) > failed)
        .filter_map(|(_, command, _)| testids::test_run(command))
        .any(|pass| {
            ids.iter()
                .all(|t| testids::run_covers(&pass, &run.runner, t))
        })
}

/// The excerpt a dead end is shown with, from its edits' `(id, excerpt)` in
/// order: `(edit id, minus, plus)`.
///
/// An edit whose added line a later edit of the same dead end took out again
/// was a step on the way, not the change that was rejected: in "tweak the
/// line, then rewrite it" the first edit's `+` line is gone before the revert.
/// The evidence is the first edit whose added line survived to the revert, and
/// its `-` side is traced back through the steps it replaced to the line the
/// attempt started from -- so the pair reads original -> rejected. Independent
/// edits (the approach, then a touch-up elsewhere) replace nothing, and the
/// first -- the approach -- is kept, as before.
///
/// Pure; `None` when no edit has an excerpt.
pub fn dead_end_evidence(
    edits: &[(i64, Option<String>)],
) -> Option<(i64, Option<String>, Option<String>)> {
    let parts: Vec<(i64, Option<String>, Option<String>)> = edits
        .iter()
        .filter_map(|(id, e)| {
            let (m, p) = split_excerpt(e.as_deref()?);
            (m.is_some() || p.is_some()).then_some((*id, m, p))
        })
        .collect();
    let replaced =
        |i: usize| parts[i].2.is_some() && parts[i + 1..].iter().any(|later| later.1 == parts[i].2);
    let k = (0..parts.len()).find(|&i| !replaced(i))?;
    let (id, mut minus, plus) = parts[k].clone();
    // Walk back through the steps this edit replaced.
    let mut at = k;
    while let Some(j) = (0..at)
        .rev()
        .find(|&j| parts[j].2.is_some() && parts[j].2 == minus)
    {
        minus = parts[j].1.clone();
        at = j;
    }
    Some((id, minus, plus))
}

/// Files in an installed, generated or cache directory: a dependency's
/// source, a virtualenv, a build tree; and lock files. Reading them is how an agent looks
/// something up, not what the task is about, and they rank below every
/// project file (`rank`).
pub fn is_incidental(path: &str) -> bool {
    if crate::commands::is_third_party(path) {
        return true;
    }
    let comps: Vec<&str> = path.split(['/', '\\']).collect();
    const LOCKS: &[&str] = &[
        "Cargo.lock",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "poetry.lock",
        "uv.lock",
        "go.sum",
        "Gemfile.lock",
        "composer.lock",
    ];
    comps.last().is_some_and(|name| LOCKS.contains(name))
        || comps.contains(&".venv")
        || comps
            .windows(2)
            .any(|w| w[0] == "target" && matches!(w[1], "debug" | "release" | "doc" | "tmp"))
}

/// One `intents` row as the snapshot reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentRow {
    pub id: i64,
    pub level: Option<IntentLevel>,
    /// As stored. Rows written before v0.1.2 may still carry injected context.
    pub text: String,
    pub ts_ms: i64,
    /// Not superseded.
    pub live: bool,
}

/// The messages a snapshot carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Intents {
    pub root: Option<IntentView>,
    pub latest: Option<IntentView>,
}

/// The user's own words of a stored intent: injected context removed
/// (`crate::prompt`) and whitespace collapsed as the reducer does.
///
/// The reducer has classified only authored text since v0.1.2, so for rows it
/// wrote this is the identity. It matters for ledgers reduced earlier, where a
/// VS Code session's ROOT begins with the editor's `<ide_opened_file>` block and
/// a background task's `<task-notification>` can be the ROOT or the LATEST
/// message outright. The ledger is not rewritten; the snapshot reads through
/// it, so an existing session restores correctly without a migration.
pub fn user_text(stored: &str) -> String {
    crate::intent::normalize_prompt(&crate::prompt::typed_first(crate::prompt::authored(stored)))
}

/// Selects the objective and the latest message from an epoch's
/// intent rows (all of them, superseded included, in id order).
///
/// For rows the current reducer wrote, this is exactly "the live row of each
/// level". The fallbacks exist for rows whose stored text turns out to be
/// nothing but injected context:
///
/// * **objective** -- the first live ROOT that has text of its own; failing
///   that, the earliest message of the epoch long enough to have become ROOT
///   under the intent rules (`intent::ROOT_MIN_CHARS`). That is the message the
///   reducer would have chosen had the injected prompt never arrived.
/// * **latest** -- the most recent LATEST row with text of its own, superseded
///   or not: a notification that superseded the user's message did not replace
///   what the user last said.
///
/// Pure, so the rule is tested without a database.
pub fn select_intents(rows: &[IntentRow]) -> Intents {
    let view = |r: &IntentRow| IntentView {
        id: r.id,
        text: user_text(&r.text),
        ts_ms: r.ts_ms,
    };
    let of = |level: IntentLevel| {
        rows.iter()
            .filter(move |r| r.level == Some(level))
            .map(move |r| (r, view(r)))
    };
    let root = of(IntentLevel::Root)
        .find(|(r, v)| r.live && !v.text.is_empty())
        .map(|(_, v)| v)
        .or_else(|| {
            rows.iter()
                .filter(|r| matches!(r.level, Some(IntentLevel::Root | IntentLevel::Latest)))
                .map(view)
                .find(|v| v.text.chars().count() >= crate::intent::ROOT_MIN_CHARS)
        });
    let latest = of(IntentLevel::Latest)
        .filter(|(_, v)| v.text.chars().count() >= crate::intent::LATEST_MIN_CHARS)
        .map(|(_, v)| v)
        .next_back();
    Intents { root, latest }
}

/// Builds the snapshot for one epoch of `session_id`.
// Row tuples are wide by nature here; naming each one would not make the
// selection rules clearer.
#[allow(clippy::type_complexity)]
pub fn build(
    conn: &Connection,
    session_id: &str,
    epoch: i64,
    now_ms: i64,
) -> rusqlite::Result<Snapshot> {
    let project_id = session_project(conn, session_id)?.unwrap_or_default();
    let root_path: Option<PathBuf> = project_root(conn, &project_id)?;
    let sid = session_id;

    // Intents.
    let rows: Vec<IntentRow> = conn
        .prepare_cached(
            "SELECT id, level, text, created_ms, superseded_ms IS NULL FROM intents \
             WHERE session_id = ?1 AND epoch = ?2 ORDER BY id",
        )?
        .query_map(params![sid, epoch], |r| {
            let level: String = r.get(1)?;
            Ok(IntentRow {
                id: r.get(0)?,
                level: IntentLevel::parse(&level),
                text: r.get(2)?,
                ts_ms: r.get(3)?,
                live: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let Intents { root, latest } = select_intents(&rows);

    let git = root_path.as_deref().and_then(git::head_info);
    // Active failure: most recent FAIL not followed by a PASS of the same signature.
    const OPEN_FAILURE: &str = "FROM commands c WHERE c.session_id = ?1 AND c.epoch = ?2 \
         AND c.kind IN ('test', 'build', 'lint') AND c.outcome = 'FAIL' \
         AND NOT EXISTS (SELECT 1 FROM commands d WHERE d.session_id = c.session_id AND d.epoch = c.epoch \
           AND d.signature = c.signature AND d.outcome = 'PASS' \
           AND (d.ts_ms > c.ts_ms OR (d.ts_ms = c.ts_ms AND d.id > c.id)))";
    let open_rows: Vec<OpenFailureRow> = conn
        .prepare_cached(&format!(
            "SELECT c.id, c.kind, c.command_text, c.exit_code, c.excerpt, c.ts_ms, c.mentioned_paths \
             {OPEN_FAILURE} ORDER BY c.ts_ms DESC, c.id DESC"
        ))?
        .query_map(params![sid, epoch], |r| {
            Ok(OpenFailureRow {
                id: r.get(0)?,
                kind: r.get(1)?,
                command: r.get(2)?,
                exit_code: r.get(3)?,
                excerpt: r.get(4)?,
                ts_ms: r.get(5)?,
                mentions: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    // A run of another signature can still have run the failing tests: the
    // full suite after a focused run. The test statuses already count such a
    // run as covering them (`testids::run_covers`); the failure agrees.
    let passes: Vec<(i64, String, i64)> = conn
        .prepare_cached(
            "SELECT id, command_text, ts_ms FROM commands WHERE session_id = ?1 AND epoch = ?2 \
             AND kind = 'test' AND outcome = 'PASS' ORDER BY ts_ms, id",
        )?
        .query_map(params![sid, epoch], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let open_rows: Vec<OpenFailureRow> = open_rows
        .into_iter()
        .filter(|f| !closed_by_covering_pass(f, &passes))
        .collect();
    let failure = open_rows.into_iter().next().map(|f| FailureView {
        id: f.id,
        kind: CommandKind::parse(&f.kind).unwrap_or(CommandKind::Test),
        command: shell::display_command(&f.command).to_string(),
        exit_code: f.exit_code,
        excerpt: f
            .excerpt
            .map(|e| e.lines().map(str::to_string).collect())
            .unwrap_or_default(),
        ts_ms: f.ts_ms,
        mentions: f
            .mentions
            .and_then(|m| serde_json::from_str(&m).ok())
            .unwrap_or_default(),
    });

    let tests = test_statuses(conn, sid, epoch)?;

    // Dead ends.
    let dead_rows: Vec<(i64, String, String, String, Option<String>, i64, Option<i64>)> = conn
        .prepare_cached(
            "SELECT id, path, edit_ids, mechanism, command_text, resolved_ms, observed_after_command_id \
             FROM dead_ends WHERE session_id = ?1 AND epoch = ?2 AND reapplied = 0 \
             AND resolved_ms <= ?3 ORDER BY resolved_ms DESC, id DESC",
        )?
        .query_map(params![sid, epoch, now_ms], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let chosen = pick_dead_ends(
        &dead_rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        DEAD_ENDS_MAX,
    );
    let dead_rows: Vec<_> = dead_rows
        .into_iter()
        .enumerate()
        .filter(|(i, _)| chosen.contains(i))
        .map(|(_, row)| row)
        .collect();
    let mut dead_ends = Vec::new();
    for (id, path, edit_ids, mechanism, command, resolved_ms, observed) in dead_rows {
        let edit_ids: Vec<i64> = serde_json::from_str(&edit_ids).unwrap_or_default();
        let mut subagent = false;
        let mut excerpts: Vec<(i64, Option<String>)> = Vec::with_capacity(edit_ids.len());
        let mut stmt = conn.prepare_cached("SELECT agent_id, excerpt FROM edits WHERE id = ?1")?;
        for eid in &edit_ids {
            if let Some((agent, excerpt)) = stmt
                .query_row([eid], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                })
                .optional()?
            {
                subagent |= agent.is_some();
                excerpts.push((*eid, excerpt));
            }
        }
        let (excerpt_edit, minus, plus) = if paths::is_sensitive(&path) {
            (None, None, None)
        } else {
            match dead_end_evidence(&excerpts) {
                Some((e, m, p)) => (Some(e), m, p),
                None => (None, None, None),
            }
        };
        let observed_after = match observed {
            Some(cid) => command_ref(conn, cid)?,
            None => None,
        };
        dead_ends.push(DeadEndView {
            id,
            path,
            subagent,
            edit_ids,
            mechanism: Mechanism::parse(&mechanism).unwrap_or(Mechanism::External),
            command: command.map(|c| shell::display_command(&c).to_string()),
            resolved_ms,
            minus,
            plus,
            excerpt_edit,
            observed_after,
        });
    }

    // Working files. Evidence comes first: a file with a dead end or a live
    // edit, or named by the check that still fails, is pinned, and the rest
    // are ranked by `working_score`.
    let live: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT path FROM edits WHERE session_id = ?1 AND epoch = ?2 AND status = 'ACTIVE'",
        )?
        .query_map(params![sid, epoch], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    // Only the failure nothing has cleared: a file that a check named hours
    // ago and that has passed since is not where the work is (D170).
    let failing: std::collections::HashSet<&str> = failure
        .iter()
        .flat_map(|f| f.mentions.iter().map(|m| m.path.as_str()))
        .collect();
    let pinned: std::collections::HashSet<&str> = dead_ends
        .iter()
        .map(|d| d.path.as_str())
        .chain(live.iter().map(String::as_str))
        .chain(failing.iter().copied())
        .collect();
    let mut stats: Vec<FileStat> = conn
        .prepare_cached(
            "SELECT path, edits, reads, first_touch_ms \
             FROM file_stats WHERE session_id = ?1 AND epoch = ?2",
        )?
        .query_map(params![sid, epoch], |r| {
            Ok(FileStat {
                path: r.get(0)?,
                edits: r.get::<_, i64>(1)? as u32,
                reads: r.get::<_, i64>(2)? as u32,
                in_failure: false,
                first_touch_ms: r.get(3)?,
                pinned: false,
                outside: false,
                incidental: false,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(root) = &root_path {
        stats.retain(|s| paths::resolve(&s.path, root).exists());
    }
    for s in &mut stats {
        s.in_failure = failing.contains(s.path.as_str());
        s.pinned = pinned.contains(s.path.as_str());
        s.outside = is_outside_workspace(&s.path);
        s.incidental = is_incidental(&s.path);
    }
    rank(&mut stats);
    let working_files: Vec<WorkingFileView> = stats
        .into_iter()
        .take(WORKING_MAX)
        .map(|s| WorkingFileView {
            path: s.path,
            edits: s.edits,
            reads: s.reads,
            in_failure: s.in_failure,
        })
        .collect();

    Ok(Snapshot {
        root,
        latest,
        git,
        failure,
        tests,
        dead_ends,
        working_files,
    })
}

/// Whether an epoch holds anything worth handing over: a ROOT, a stated
/// constraint, a command, or an edit.
pub fn epoch_has_state(conn: &Connection, session_id: &str, epoch: i64) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM intents WHERE session_id = ?1 AND epoch = ?2 AND level = 'ROOT' AND superseded_ms IS NULL) \
             OR EXISTS (SELECT 1 FROM constraints WHERE session_id = ?1 AND epoch = ?2 AND superseded_ms IS NULL) \
             OR EXISTS (SELECT 1 FROM commands WHERE session_id = ?1 AND epoch = ?2) \
             OR EXISTS (SELECT 1 FROM edits WHERE session_id = ?1 AND epoch = ?2)",
    )?
    .query_row(params![session_id, epoch], |r| r.get(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(id: i64, minus: &str, plus: &str) -> (i64, Option<String>) {
        (id, Some(format!("- {minus}\n+ {plus}")))
    }

    #[test]
    fn dead_end_evidence_is_the_surviving_change_from_where_it_started() {
        // One edit.
        assert_eq!(
            dead_end_evidence(&[ex(1, "a", "b")]),
            Some((1, Some("a".into()), Some("b".into())))
        );
        // A chain: each edit rewrites the line the previous one added.
        assert_eq!(
            dead_end_evidence(&[ex(1, "a", "b"), ex(2, "b", "c"), ex(3, "c", "d")]),
            Some((3, Some("a".into()), Some("d".into())))
        );
        // Independent edits: the first is the approach.
        assert_eq!(
            dead_end_evidence(&[ex(1, "a", "b"), ex(2, "x", "y")]),
            Some((1, Some("a".into()), Some("b".into())))
        );
        // A step replaced after an unrelated edit in between.
        assert_eq!(
            dead_end_evidence(&[ex(1, "a", "b"), ex(2, "x", "y"), ex(3, "b", "c")]),
            Some((2, Some("x".into()), Some("y".into())))
        );
        // A pure deletion (no `+` line) is evidence too.
        assert_eq!(
            dead_end_evidence(&[(1, Some("- gone".into()))]),
            Some((1, Some("gone".into()), None))
        );
        // Edits without excerpts are skipped; none at all is none.
        assert_eq!(
            dead_end_evidence(&[(1, None), ex(2, "a", "b")]),
            Some((2, Some("a".into()), Some("b".into())))
        );
        assert_eq!(
            dead_end_evidence(&[(1, None), (2, Some(String::new()))]),
            None
        );
        assert_eq!(dead_end_evidence(&[]), None);
    }

    #[test]
    fn incidental_paths() {
        for p in [
            "node_modules/x/index.js",
            ".venv/lib/python3.12/site-packages/a.py",
            ".venv/bin/python",
            "target/debug/build/out.rs",
            "crates/x/target/release/deps/a.d",
            "src/__pycache__/a.pyc",
        ] {
            assert!(is_incidental(p), "{p}");
        }
        for p in [
            "src/target.py",
            "target/README.md",
            "src/venv_utils.py",
            "tests/test_a.py",
        ] {
            assert!(!is_incidental(p), "{p}");
        }
    }

    #[test]
    fn incidental_files_rank_below_every_project_file_but_above_outside_ones() {
        let mut stats = vec![
            FileStat {
                path: "/home/u/.claude/memory/n.md".into(),
                edits: 3,
                outside: true,
                ..Default::default()
            },
            FileStat {
                path: "node_modules/a.js".into(),
                reads: 3,
                incidental: true,
                ..Default::default()
            },
            FileStat {
                path: "src/a.py".into(),
                reads: 1,
                ..Default::default()
            },
        ];
        rank(&mut stats);
        let order: Vec<&str> = stats.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            order,
            [
                "src/a.py",
                "node_modules/a.js",
                "/home/u/.claude/memory/n.md"
            ]
        );
    }

    #[test]
    fn every_file_gets_a_dead_end_slot_before_any_file_gets_a_second() {
        let paths = ["a", "a", "a", "a", "b", "c"];
        assert_eq!(pick_dead_ends(&paths, 4), [0, 1, 4, 5]);
        assert_eq!(pick_dead_ends(&["a", "b"], 4), [0, 1]);
        assert_eq!(pick_dead_ends(&["a", "a", "a"], 2), [0, 1]);
        let many = ["a", "b", "c", "d", "e"];
        assert_eq!(pick_dead_ends(&many, 4), [0, 1, 2, 3]);
        assert!(pick_dead_ends(&[], 4).is_empty());
    }

    #[test]
    fn intent_selection_is_the_live_row_for_rows_the_reducer_writes_now() {
        let row = |id: i64, level: IntentLevel, text: &str, live: bool| IntentRow {
            id,
            level: Some(level),
            text: text.into(),
            ts_ms: id,
            live,
        };
        let rows = [
            row(
                1,
                IntentLevel::Root,
                "fix the rounding bug in the ledger",
                true,
            ),
            row(2, IntentLevel::Latest, "first look at src/ledger.rs", false),
            row(3, IntentLevel::Subtask, "write the regression test", true),
            row(4, IntentLevel::Latest, "then run   the suite", true),
        ];
        let got = select_intents(&rows);
        assert_eq!(got.root.map(|r| r.id), Some(1));
        let latest = got.latest.expect("latest");
        assert_eq!((latest.id, latest.text.as_str()), (4, "then run the suite"));
        assert_eq!(select_intents(&[]), Intents::default());
    }

    #[test]
    fn user_text_strips_injected_context_and_is_idempotent() {
        let raw =
            "<ide_opened_file>The user opened the file x in the IDE.</ide_opened_file> fix  it";
        assert_eq!(user_text(raw), "fix it");
        assert_eq!(user_text(&user_text(raw)), "fix it");
    }
}
