//! What was checked, when, and what changed since: facts read from the
//! ledger and the disk, in the words the product uses for them.
//!
//! Nothing here says "done" or "proven". A check is a command, a time, the
//! result that was seen and the files that changed afterwards; which of the
//! work it covers is left to the reader, who gets the command as its scope
//! (DECISIONS D158).

use crate::changes::{self, Changes};
use crate::commands::{self, classify, ungrouped, without_redirections};
use crate::model::{CommandKind, Outcome};
use crate::text::truncate_chars;
use crate::{hash, paths, shell, snapshot, testids, time};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// The latest run of one check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub kind: CommandKind,
    pub signature: String,
    /// What ran, as typed, without its setup and redirections.
    pub scope: String,
    pub outcome: Outcome,
    pub ts_ms: i64,
    /// The same check's last failure before this pass.
    pub failed_before_ms: Option<i64>,
    /// Why a pass may say less than it seems to.
    pub weak: Vec<String>,
    /// Files changed since, or `None` when that is not known.
    pub changed: Option<Vec<String>>,
    /// Which session ran it: 0 for the one asked about, 1 for the one it was
    /// picked up from, and so on.
    pub generation: usize,
}

/// The command that ran, short enough to read: `pytest tests -q` for
/// `cd /repo && pytest tests -q 2>&1 | tail -5`.
pub fn scope(command: &str) -> String {
    let sub = classify(command).subcommand;
    let out: Vec<String> = without_redirections(shell::command_words(&sub))
        .into_iter()
        .map(|w| {
            if w.contains(char::is_whitespace) {
                format!("'{w}'")
            } else {
                w
            }
        })
        .collect();
    let text = if out.is_empty() { sub } else { out.join(" ") };
    truncate_chars(&ungrouped(&text), 100).into_owned()
}

/// [`scope`] of a stored check. The stored command line is cut to a length,
/// and when what ran lies past the cut, only the signature still names it.
fn stored_scope(kind: CommandKind, command: &str, signature: &str) -> String {
    if classify(command).kind == kind {
        return scope(command);
    }
    let ran = signature
        .strip_prefix(kind.as_str())
        .and_then(|s| s.strip_prefix(':'))
        .unwrap_or(command);
    truncate_chars(ran, 100).into_owned()
}

/// A short name for the evidence line: the one test a run named, or else what
/// ran.
pub fn name(scope: &str) -> String {
    if let Some(run) = testids::test_run(scope) {
        if let ([one], []) = (run.positionals.as_slice(), run.selections.as_slice()) {
            if let Some((_, test)) = one.rsplit_once("::").filter(|(_, t)| !t.is_empty()) {
                return test.to_string();
            }
        }
    }
    truncate_chars(scope, 60).into_owned()
}

/// The checks of one epoch, newest first: the latest run of each command, with
/// failures left out once a later pass ran the same tests.
pub fn checks(
    conn: &Connection,
    session_id: &str,
    epoch: i64,
    root: Option<&Path>,
    seen: &Changes,
) -> rusqlite::Result<Vec<Check>> {
    struct Row {
        id: i64,
        kind: CommandKind,
        signature: String,
        command: String,
        outcome: Outcome,
        excerpt: String,
        ts_ms: i64,
    }
    let rows: Vec<Row> = conn
        .prepare_cached(
            "SELECT id, kind, signature, command_text, outcome, COALESCE(excerpt, ''), ts_ms \
             FROM commands WHERE session_id = ?1 AND epoch = ?2 \
             AND kind IN ('test', 'build', 'lint') ORDER BY ts_ms, id",
        )?
        .query_map(params![session_id, epoch], |r| {
            let kind = CommandKind::parse(&r.get::<_, String>(1)?).unwrap_or(CommandKind::Other);
            let stored: String = r.get(2)?;
            Ok(Row {
                id: r.get(0)?,
                kind,
                // Again, for rows an older build wrote with redirections.
                signature: match stored.split_once(':') {
                    Some((_, ran)) => commands::signature(kind, ran),
                    None => stored,
                },
                command: r.get(3)?,
                outcome: Outcome::parse(&r.get::<_, String>(4)?).unwrap_or(Outcome::Unknown),
                excerpt: r.get(5)?,
                ts_ms: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let passes: Vec<(i64, String, i64)> = rows
        .iter()
        .filter(|r| r.outcome == Outcome::Pass && r.kind == CommandKind::Test)
        .map(|r| (r.id, r.command.clone(), r.ts_ms))
        .collect();
    let mut out: Vec<Check> = Vec::new();
    let mut seen_signatures: Vec<&str> = Vec::new();
    for (i, r) in rows.iter().enumerate().rev() {
        if seen_signatures.contains(&r.signature.as_str()) {
            continue;
        }
        seen_signatures.push(&r.signature);
        if r.outcome == Outcome::Fail
            && (snapshot::passed_since(&r.command, &r.excerpt, (r.ts_ms, r.id), &passes)
                || suite_passed_since(&r.command, (r.ts_ms, r.id), &passes))
        {
            continue;
        }
        let failed_before_ms = (r.outcome == Outcome::Pass)
            .then(|| {
                rows[..i]
                    .iter()
                    .rev()
                    .find(|p| p.signature == r.signature && p.outcome == Outcome::Fail)
                    .map(|p| p.ts_ms)
            })
            .flatten();
        let mut weak = Vec::new();
        if r.outcome == Outcome::Pass {
            let ran = ran(&r.excerpt);
            let before = rows[..i]
                .iter()
                .rev()
                .filter(|p| p.signature == r.signature)
                .find_map(|p| self::ran(&p.excerpt));
            if let Some((_, skipped @ 1..)) = ran {
                weak.push(format!("{skipped} skipped"));
            }
            if let (Some((now, _)), Some((then, _))) = (ran, before) {
                if now < then {
                    weak.push(format!(
                        "fewer tests ran than last time ({now}, was {then})"
                    ));
                }
            }
        }
        out.push(Check {
            weak,
            kind: r.kind,
            signature: r.signature.clone(),
            scope: stored_scope(r.kind, &r.command, &r.signature),
            outcome: r.outcome,
            ts_ms: r.ts_ms,
            failed_before_ms,
            changed: changed_after(conn, session_id, root, seen, r.ts_ms)?,
            generation: 0,
        });
    }
    Ok(out)
}

/// `(tests run, tests skipped)` from the one summary in `output`. `None` when
/// there is none or more than one: the stored output may be cut, and a sum
/// over part of it is not a count.
fn ran(output: &str) -> Option<(u64, u64)> {
    let mut found = None;
    for l in output.lines() {
        let words: Vec<&str> = l
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let count = |names: &[&str]| -> Option<u64> {
            words
                .windows(2)
                .filter(|w| names.contains(&w[1]))
                .find_map(|w| w[0].parse().ok())
        };
        let Some(passed) = count(&["passed", "passing"]) else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        let skipped = count(&["skipped", "ignored", "pending"]).unwrap_or(0);
        found = Some((passed + count(&["failed", "failing"]).unwrap_or(0), skipped));
    }
    found
}

/// Whether the whole suite of the failing run's runner passed after it: a run
/// that selects nothing ran whatever failed, named in the output or not.
fn suite_passed_since(command: &str, failed: (i64, i64), passes: &[(i64, String, i64)]) -> bool {
    let Some(run) = testids::test_run(command) else {
        return false;
    };
    passes
        .iter()
        .filter(|(id, _, ts)| (*ts, *id) > failed)
        .filter_map(|(_, c, _)| testids::test_run(c))
        .any(|p| p.runner == run.runner && p.positionals.is_empty() && p.selections.is_empty())
}

/// Whether the whole suite passed in `later` after `failed` did not. For checks
/// of two sessions, of which only the scopes are at hand.
pub fn cleared_by(failed: &Check, later: &[Check]) -> bool {
    let passes: Vec<(i64, String, i64)> = later
        .iter()
        .filter(|c| c.outcome == Outcome::Pass && c.kind == CommandKind::Test)
        .map(|c| (0, c.scope.clone(), c.ts_ms))
        .collect();
    failed.outcome == Outcome::Fail && suite_passed_since(&failed.scope, (failed.ts_ms, 0), &passes)
}

/// The hash `path` had at `ts_ms`, where one was recorded: by an edit tool's
/// event, or by looking at the disk (`changes::remember`).
fn held_at(
    conn: &Connection,
    session_id: &str,
    path: &str,
    ts_ms: i64,
) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached(
        "SELECT content_hash FROM ( \
           SELECT content_hash, ts_ms AS at, id FROM file_versions \
             WHERE session_id = ?1 AND path = ?2 AND ts_ms <= ?3 \
           UNION ALL \
           SELECT content_hash, changed_ms, 0 FROM disk_versions \
             WHERE project_id = (SELECT project_id FROM sessions WHERE session_id = ?1) \
             AND path = ?2 AND changed_ms <= ?3) \
         ORDER BY at DESC, id DESC LIMIT 1",
    )?
    .query_row(params![session_id, path, ts_ms], |r| r.get(0))
    .optional()
}

/// Whether `path` is known to hold now what it held at `ts_ms`. A file that
/// came later and is gone again counts: it was not there then either.
pub fn holds_what_it_held(
    conn: &Connection,
    session_id: &str,
    root: &Path,
    path: &str,
    ts_ms: i64,
) -> rusqlite::Result<bool> {
    let then = held_at(conn, session_id, path, ts_ms)?;
    let now = hash::hash_file(&root.join(path)).0;
    Ok(then.map_or(now == hash::ABSENT, |then| now == then))
}

/// A file a command changed and that was then put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    pub path: String,
    pub by: String,
    pub back_by: Option<String>,
    pub back_ms: i64,
}

/// Whether a command line has Git replace files: a switched branch, a merge, a
/// stash. What changed then is not something the agent tried.
fn moves_the_tree(command: &str) -> bool {
    const VERBS: &[&str] = &[
        "checkout",
        "switch",
        "merge",
        "rebase",
        "pull",
        "stash",
        "reset",
        "cherry-pick",
        "revert",
    ];
    shell::split_subcommands(command).iter().any(|sub| {
        shell::parse_git(&shell::command_words(sub))
            .is_some_and(|g| VERBS.contains(&g.sub.as_str()))
    })
}

/// The attempts of one epoch that no edit tool shows: a file that a command
/// changed and that later held again what it held before. An agent edits
/// through the shell as often as through its tools. Only what is attributed to
/// a command is an attempt; a branch switched by Git is not one.
pub fn undone_through_the_shell(
    conn: &Connection,
    session_id: &str,
    epoch: i64,
) -> rusqlite::Result<Vec<Undone>> {
    /// Longest a command runs between writing a file and being recorded.
    const RAN_MAX_MS: i64 = 10 * 60 * 1000;
    let ran = |at: i64| -> rusqlite::Result<Option<(String, String)>> {
        conn.prepare_cached(
            "SELECT kind, command_text FROM commands WHERE session_id = ?1 AND epoch = ?2 \
             AND ts_ms BETWEEN ?3 AND ?4 ORDER BY ts_ms, id LIMIT 1",
        )?
        .query_row(params![session_id, epoch, at, at + RAN_MAX_MS], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()
    };
    let rows: Vec<(String, i64, String)> = conn
        .prepare_cached(
            "SELECT path, changed_ms, content_hash FROM disk_versions \
             WHERE project_id = (SELECT project_id FROM sessions WHERE session_id = ?1) \
             AND changed_ms <= (SELECT last_event_ms FROM sessions WHERE session_id = ?1) \
             AND path NOT IN (SELECT path FROM edits WHERE session_id = ?1) \
             AND path IN (SELECT path FROM disk_versions WHERE changed_ms >= \
               (SELECT started_ms FROM sessions WHERE session_id = ?1)) \
             ORDER BY path, changed_ms",
        )?
        .query_map([session_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for versions in rows.chunk_by(|a, b| a.0 == b.0) {
        // The last return to an earlier content.
        let back = (2..versions.len()).rev().find_map(|j| {
            if versions[j].2 == hash::ABSENT {
                return None; // Gone again is not put back.
            }
            let i = (0..j - 1).rev().find(|&i| versions[i].2 == versions[j].2)?;
            versions[i + 1..j]
                .iter()
                .any(|v| v.2 != versions[j].2)
                .then_some((i + 1, j))
        });
        let Some((away, back)) = back else { continue };
        let Some((kind, by)) = ran(versions[away].1)? else {
            continue;
        };
        if kind == CommandKind::Git.as_str()
            || moves_the_tree(&by)
            || snapshot::is_incidental(&versions[0].0)
        {
            continue;
        }
        out.push(Undone {
            path: versions[0].0.clone(),
            by,
            back_by: ran(versions[back].1)?.map(|(_, command)| command),
            back_ms: versions[back].1,
        });
    }
    out.sort_by_key(|u| std::cmp::Reverse(u.back_ms));
    Ok(out)
}

/// The files changed after `ts_ms`: what the disk shows, without the files
/// whose content is what it was then, and with the files the session worked
/// on that are gone.
pub fn changed_after(
    conn: &Connection,
    session_id: &str,
    root: Option<&Path>,
    seen: &Changes,
    ts_ms: i64,
) -> rusqlite::Result<Option<Vec<String>>> {
    let Some(root) = root else { return Ok(None) };
    let mut out: Vec<String> = Vec::new();
    let found = seen.after(ts_ms);
    for path in found.iter().flatten() {
        if !holds_what_it_held(conn, session_id, root, path, ts_ms)? {
            out.push(path.to_string());
        }
    }
    let known: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT path FROM file_versions WHERE session_id = ?1 AND ts_ms <= ?2",
        )?
        .query_map(params![session_id, ts_ms], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for path in known {
        if snapshot::is_outside_workspace(&path) || out.contains(&path) {
            continue;
        }
        let file = paths::resolve(&path, root);
        if !file.exists()
            && held_at(conn, session_id, &path, ts_ms)? != Some(hash::hash_file(&file).0)
        {
            out.push(path);
        }
    }
    out.sort();
    Ok((found.is_some() || !out.is_empty()).then_some(out))
}

/// `14:31`, or `2026-12-25 14:31` when that was another day than `now_ms`.
pub fn when(ts_ms: i64, now_ms: i64, tz: i32) -> String {
    let day = |ms: i64| (ms + i64::from(tz) * 1000).div_euclid(86_400_000);
    if day(ts_ms) == day(now_ms) {
        return time::hh_mm(ts_ms, tz);
    }
    let local = time::rfc3339_utc(ts_ms + i64::from(tz) * 1000);
    format!("{} {}", &local[..10], &local[11..16])
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `ledger.py`, `ledger.py and api.py`, `ledger.py and 3 more files`.
fn listed(files: &[&str]) -> String {
    match files {
        [] => String::new(),
        [a] => base(a).to_string(),
        [a, b] => format!("{} and {}", base(a), base(b)),
        [a, rest @ ..] => format!("{} and {} more files", base(a), rest.len()),
    }
}

/// The check a line about the work leads with: a test failure nothing has
/// cleared, else a build or lint failure newer than every test run, else the
/// latest test run, else the latest other check.
fn leading(checks: &[Check]) -> Option<&Check> {
    let test = |c: &&Check| c.kind == CommandKind::Test;
    let failed = |c: &&Check| c.outcome == Outcome::Fail;
    let last_test = checks.iter().find(test);
    checks
        .iter()
        .filter(test)
        .find(failed)
        .or_else(|| {
            checks
                .iter()
                .find(|c| failed(c) && last_test.is_none_or(|t| c.ts_ms > t.ts_ms))
        })
        .or(last_test)
        .or_else(|| checks.first())
}

/// The one line shown to the user when a turn that worked on code ends.
/// `changed` are the files the turn changed; `None` when the turn was not
/// about code.
pub fn line(
    checks: &[Check],
    changed: &[&str],
    turn_start_ms: i64,
    claims_done: bool,
    now_ms: i64,
    tz: i32,
) -> Option<String> {
    let code: Vec<&str> = changed
        .iter()
        .copied()
        .filter(|p| !changes::is_doc(p))
        .collect();
    let checked_now = checks.iter().any(|c| c.ts_ms >= turn_start_ms);
    if code.is_empty() && !checked_now {
        return None;
    }
    let Some(c) = leading(checks) else {
        let files = match code.len() {
            1 => format!("{} changed", base(code[0])),
            n => format!("{n} files changed"),
        };
        return Some(if claims_done {
            format!("HandTrue: {files} \u{b7} the agent says it is done \u{b7} no check seen")
        } else {
            format!("HandTrue: {files} \u{b7} no check seen")
        });
    };
    let name = name(&c.scope);
    let at = when(c.ts_ms, now_ms, tz);
    let since = c.changed.as_ref().map(|f| {
        let code: Vec<&str> = f
            .iter()
            .map(String::as_str)
            .filter(|p| !changes::is_doc(p))
            .collect();
        (listed(&code), f.is_empty())
    });
    Some(match c.outcome {
        Outcome::Pass => {
            let since = match since {
                None => "changes since not checked".to_string(),
                Some((_, true)) => "no changes since".to_string(),
                Some((code, _)) if code.is_empty() => "only docs changed since".to_string(),
                Some((code, _)) => format!("{code} changed since, not re-checked"),
            };
            format!("HandTrue: {name} passed {at} \u{b7} {since}")
        }
        Outcome::Fail => match since {
            Some((code, _)) if !code.is_empty() => {
                format!("HandTrue: {name} failed {at} \u{b7} {code} changed since, not re-run")
            }
            _ => format!("HandTrue: {name} failed {at}"),
        },
        Outcome::Interrupted => format!("HandTrue: {name} was interrupted {at} \u{b7} no result"),
        Outcome::Unknown => format!("HandTrue: ran {name} {at} \u{b7} result unclear"),
    })
}

/// [`line`] for the turn that just ended, from the ledger. `None` when the
/// agent used no tool that can change a file or run a check in it: a file the
/// user saved meanwhile is not the agent's work.
pub fn turn_line(
    conn: &Connection,
    session_id: &str,
    root: &Path,
    seen: &Changes,
    now_ms: i64,
    tz: i32,
) -> rusqlite::Result<Option<String>> {
    let start: Option<i64> = conn
        .prepare_cached(
            "SELECT MAX(ts_ms) FROM events WHERE session_id = ?1 AND hook_event = 'UserPromptSubmit'",
        )?
        .query_row([session_id], |r| r.get(0))?;
    let Some(start) = start else { return Ok(None) };
    let worked: bool = conn
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM events WHERE session_id = ?1 AND ts_ms >= ?2 \
             AND hook_event IN ('PostToolUse', 'PostToolUseFailure') AND tool_name IN \
             ('Write', 'Edit', 'MultiEdit', 'NotebookEdit', 'Bash', 'PowerShell'))",
        )?
        .query_row(params![session_id, start], |r| r.get(0))?;
    if !worked {
        return Ok(None);
    }
    let message: Option<String> = conn
        .prepare_cached(
            "SELECT payload FROM events WHERE session_id = ?1 AND hook_event = 'Stop' \
             ORDER BY ts_ms DESC, id DESC LIMIT 1",
        )?
        .query_row([session_id], |r| r.get(0))
        .optional()?
        .and_then(|p: String| crate::event::Payload::from_json(&p).agent_message);
    let epoch = crate::reducer::session_epoch(conn, session_id)?;
    let mut changed: Vec<String> = conn
        .prepare_cached(
            "SELECT DISTINCT path FROM edits WHERE session_id = ?1 AND epoch = ?2 AND ts_ms >= ?3",
        )?
        .query_map(params![session_id, epoch, start], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    changed.retain(|p| !snapshot::is_outside_workspace(p));
    for p in seen.after(start).unwrap_or_default() {
        if !changed.iter().any(|c| c == p) {
            changed.push(p.to_string());
        }
    }
    let changed: Vec<&str> = changed.iter().map(String::as_str).collect();
    let checks = checks(conn, session_id, epoch, Some(root), seen)?;
    let claims = message.as_deref().is_some_and(claims_done);
    Ok(line(&checks, &changed, start, claims, now_ms, tz))
}

/// One check as a fact, for the handoff and the state file.
pub fn fact(c: &Check, now_ms: i64, tz: i32) -> String {
    let at = when(c.ts_ms, now_ms, tz);
    let changed = match &c.changed {
        None => "changes since: not checked".to_string(),
        Some(f) if f.is_empty() => "no changes since".to_string(),
        Some(f) => {
            let shown: Vec<&str> = f.iter().take(4).map(String::as_str).collect();
            let more = f.len() - shown.len();
            let more = if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            };
            format!("changed since: {}{more}", shown.join(", "))
        }
    };
    match c.outcome {
        Outcome::Pass => {
            let before = c
                .failed_before_ms
                .map(|t| format!(". It failed at {} before that", when(t, now_ms, tz)))
                .unwrap_or_default();
            let weak = match c.weak.as_slice() {
                [] => String::new(),
                w => format!(" \u{b7} note: {}", w.join(", ")),
            };
            format!(
                "PASSED `{}` \u{b7} {at} \u{b7} {changed}{weak}{before}",
                c.scope
            )
        }
        Outcome::Fail => format!("FAILED `{}` \u{b7} {at} \u{b7} {changed}", c.scope),
        Outcome::Interrupted => format!("INTERRUPTED `{}` \u{b7} {at} \u{b7} no result", c.scope),
        Outcome::Unknown => format!("RAN `{}` \u{b7} {at} \u{b7} result unclear", c.scope),
    }
}

/// `last check passed, 1 file changed since`, for the session list.
pub fn brief(checks: &[Check]) -> String {
    let Some(c) = leading(checks) else {
        return "no check seen".to_string();
    };
    let word = match c.outcome {
        Outcome::Pass => "last check passed",
        Outcome::Fail => "last check failed",
        Outcome::Interrupted => "last check interrupted",
        Outcome::Unknown => "last check unclear",
    };
    match c.changed.as_ref().map(Vec::len) {
        Some(1) => format!("{word}, 1 file changed since"),
        Some(n) if n > 1 => format!("{word}, {n} files changed since"),
        Some(_) if c.outcome == Outcome::Pass => format!("{word}, no changes since"),
        _ => word.to_string(),
    }
}

/// Whether the agent's message claims the work is finished. Only ever used to
/// say that it claimed so; a sentence that also names what is missing does
/// not count.
pub fn claims_done(message: &str) -> bool {
    const CLAIMS: &[&str] = &[
        "done",
        "fixed",
        "complete",
        "completed",
        "implemented",
        "finished",
        "resolved",
    ];
    const DOUBTS: &[&str] = &[
        "not",
        "isn't",
        "aren't",
        "haven't",
        "hasn't",
        "wasn't",
        "couldn't",
        "can't",
        "once",
        "remaining",
        "todo",
        "next",
        "if",
        "when",
        "until",
        "should",
        "partially",
        "almost",
    ];
    message
        .split_inclusive(['.', '!', '?', '\n'])
        .any(|sentence| {
            if sentence.ends_with('?') {
                return false;
            }
            let words: Vec<String> = sentence
                .to_lowercase()
                .split(|c: char| !c.is_alphanumeric() && c != '\'')
                .map(str::to_string)
                .collect();
            let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
            any(CLAIMS) && !any(DOUBTS)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_789_207_445_000; // 10:04:05Z

    fn check(outcome: Outcome, scope: &str, changed: Option<&[&str]>) -> Check {
        Check {
            kind: classify(scope).kind,
            signature: scope.into(),
            scope: scope.into(),
            outcome,
            ts_ms: T,
            failed_before_ms: None,
            weak: Vec::new(),
            changed: changed.map(|c| c.iter().map(|s| s.to_string()).collect()),
            generation: 0,
        }
    }

    fn say(checks: &[Check], changed: &[&str]) -> Option<String> {
        line(checks, changed, T - 1, false, T, 0)
    }

    #[test]
    fn scope_and_name_say_what_ran() {
        assert_eq!(
            scope("cd /r && FOO=1 pytest tests -q 2>&1 | tail -5"),
            "pytest tests -q"
        );
        assert_eq!(scope("npm test > out.txt"), "npm test");
        assert_eq!(scope("(cd a; npm test) > out.txt 2>&1"), "npm test");
        assert_eq!(scope("pytest -k 'a > b'"), "pytest -k 'a > b'");
        // Cut before the command that ran.
        assert_eq!(
            stored_scope(CommandKind::Test, "git add -A && cat > x", "test:pytest -q"),
            "pytest -q"
        );
        assert_eq!(name("pytest tests/test_a.py::test_retry -q"), "test_retry");
        assert_eq!(name("pytest tests -q"), "pytest tests -q");
        assert_eq!(name("pytest a.py::x b.py::y"), "pytest a.py::x b.py::y");
    }

    #[test]
    fn the_line_states_facts() {
        let pass = |c: Option<&[&str]>| [check(Outcome::Pass, "pytest a.py::test_retry", c)];
        let cases: &[(Option<&[&str]>, &str)] = &[
            (Some(&[]), "HandTrue: test_retry passed 10:04 \u{b7} no changes since"),
            (
                Some(&["src/ledger.py"]),
                "HandTrue: test_retry passed 10:04 \u{b7} ledger.py changed since, not re-checked",
            ),
            (
                Some(&["a.py", "b.py", "c.py"]),
                "HandTrue: test_retry passed 10:04 \u{b7} a.py and 2 more files changed since, not re-checked",
            ),
            (Some(&["README.md"]), "HandTrue: test_retry passed 10:04 \u{b7} only docs changed since"),
            (None, "HandTrue: test_retry passed 10:04 \u{b7} changes since not checked"),
        ];
        for (changed, want) in cases {
            assert_eq!(
                say(&pass(*changed), &["src/ledger.py"]).as_deref(),
                Some(*want)
            );
        }
        assert_eq!(
            say(&[check(Outcome::Unknown, "npm test", Some(&[]))], &["a.js"]).as_deref(),
            Some("HandTrue: ran npm test 10:04 \u{b7} result unclear")
        );
        // A failure nothing cleared leads, even when a later run passed.
        let mixed = [
            check(Outcome::Pass, "pytest a.py", Some(&[])),
            check(Outcome::Fail, "pytest b.py", Some(&[])),
        ];
        assert_eq!(
            say(&mixed, &["a.py"]).as_deref(),
            Some("HandTrue: pytest b.py failed 10:04")
        );
    }

    #[test]
    fn the_line_is_only_about_code() {
        assert_eq!(say(&[], &[]), None);
        assert_eq!(say(&[], &["README.md"]), None);
        assert_eq!(
            say(&[], &["a.py"]).as_deref(),
            Some("HandTrue: a.py changed \u{b7} no check seen")
        );
        assert_eq!(
            line(&[], &["a.py", "b.py"], 0, true, T, 0).as_deref(),
            Some("HandTrue: 2 files changed \u{b7} the agent says it is done \u{b7} no check seen")
        );
        // An old check, and a turn that changed nothing.
        let old = [check(Outcome::Pass, "pytest", Some(&[]))];
        assert_eq!(line(&old, &[], T + 1, false, T, 0), None);
    }

    #[test]
    fn one_summary_is_a_count_and_two_are_not() {
        assert_eq!(ran("== 12 passed, 3 skipped in 0.1s =="), Some((12, 3)));
        assert_eq!(ran("== 1 failed, 12 passed in 0.1s =="), Some((13, 0)));
        assert_eq!(
            ran("test result: ok. 4 passed; 0 failed; 1 ignored; 0 measured"),
            Some((4, 1))
        );
        assert_eq!(ran("4 passed\n5 passed"), None);
        assert_eq!(ran("ok"), None);
    }

    #[test]
    fn times_name_the_day_when_it_is_not_today() {
        assert_eq!(when(T, T + 1000, 0), "10:04");
        assert_eq!(when(T, T + 86_400_000, 0), "2026-09-12 10:04");
        assert_eq!(when(T, T, 19_800), "15:34");
    }

    #[test]
    fn a_claim_is_a_claim_only_without_a_doubt() {
        for m in [
            "The retry bug is fixed.",
            "All done!",
            "I've implemented it. Tests next.",
        ] {
            assert!(claims_done(m), "{m}");
        }
        for m in [
            "It is not done yet.",
            "Is it fixed?",
            "Next, finish the timeouts.",
            "Once that is done, run it.",
            "I looked at the code.",
        ] {
            assert!(!claims_done(m), "{m}");
        }
    }
}
