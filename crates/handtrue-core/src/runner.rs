//! What a test run's result rests on: whether the command line's exit status
//! is the runner's own, and what the runner's summary says. All pure.
//!
//! # Why this exists
//!
//! An agent rarely runs a test command on its own. It writes `pytest | tail -5`
//! or `cargo test; echo done`, and the status Claude Code reports is then the
//! last command's. Until this module such a call was a PASS unless its output
//! held a failure marker: `2 warnings, 1 error in 1.44s` was stored as a
//! passing run (DECISIONS D151).
//!
//! A run is a PASS on one of two grounds only:
//!
//! 1. the command line can only have succeeded if the runner did
//!    ([`Line::ok_proves`]), or
//! 2. the runner's own final summary is in the output, says tests passed and
//!    none failed, and nothing on the line could have hidden a failure from it
//!    ([`read`]).
//!
//! Anything else is unknown. Unknown is the ordinary answer to an unreadable
//! run, not an error.

use crate::commands::classify;
use crate::model::CommandKind;
use crate::shell::{command_words, exe_basename, is_setup_only, subcommand_ranges};

/// What a runner's own summary says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// At least one test passed and none failed.
    Passed,
    /// The runner reported a failure or an error.
    Failed,
    /// The runner finished without running a test: a filter that matched
    /// nothing, or every test skipped.
    NothingRan,
}

/// What stands between the runner's output and what was captured.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Filter {
    /// Nothing, or a filter that keeps the end of the output (`tail`).
    Whole,
    /// `grep`-like: only matching lines. The alternatives of its pattern, and
    /// whether case is ignored.
    Match(Vec<String>, bool),
    /// Anything else: the end of the output may be gone.
    Lossy,
}

/// How a command line runs its test, build or lint command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The whole line succeeding means the runner succeeded.
    pub ok_proves: bool,
    /// The whole line failing means the runner failed, or never started
    /// ([`never_started`]).
    pub fail_proves: bool,
    /// Another command that does work of its own (`npm run lint && npm test`)
    /// must succeed before the runner starts: the line may have failed there.
    pub gated: bool,
    /// The runner was only asked to list, build or describe itself.
    pub no_run: bool,
    /// Its output goes to a file or is discarded.
    redirected: bool,
    /// Test commands on the line.
    runs: usize,
    filters: Vec<Filter>,
    /// The line prints a log it did not write itself.
    foreign_log: bool,
    /// `cargo test --no-fail-fast`: a later target's `ok` says nothing about
    /// an earlier one.
    runs_past_failure: bool,
}

/// Flags with which a runner executes no test.
const NO_RUN_FLAGS: &[&str] = &[
    "--version",
    "-V",
    "--help",
    "--collect-only",
    "--co",
    "--no-run",
    "--list",
    "-list",
    "--listTests",
    "--list-tests",
    "--setup-plan",
    "--dry-run",
];

/// Reads how `command` runs the subcommand of `kind` that classified it.
pub fn line(command: &str, kind: CommandKind) -> Line {
    let ranges = subcommand_ranges(command);
    let subs: Vec<&str> = ranges.iter().map(|&(a, b)| &command[a..b]).collect();
    // The separator before part `i`, without its whitespace and brackets.
    let separator = |i: usize| -> &str {
        if i == 0 || i >= ranges.len() {
            return "";
        }
        let s = command[ranges[i - 1].1..ranges[i].0].trim_matches([' ', '\t', '\\']);
        if s.starts_with("&&") {
            "&&"
        } else if s.starts_with("||") {
            "||"
        } else if s.starts_with('|') {
            "|"
        } else {
            ";"
        }
    };
    let at = subs
        .iter()
        .position(|s| classify(s).kind == kind)
        .unwrap_or(0);
    let sub = subs.get(at).copied().unwrap_or("");
    let runner = classify(sub).subcommand;
    let words = command_words(&runner);
    let pipefail = subs[..at].iter().any(|s| {
        let w = command_words(s);
        w.first().is_some_and(|w| w == "set") && w.iter().any(|w| w == "pipefail")
    });
    let backgrounded = words
        .iter()
        .skip(1)
        .any(|w| w == "&" || (w.ends_with('&') && !w.ends_with(">&")))
        || command.trim_end().ends_with(" &");

    // After the runner. `a && b`: the line succeeds only if `a` did. `a | b`
    // takes `b`'s status unless `pipefail`. After anything else the line goes
    // on whatever `a` did. A pipe that follows an `&&` binds to what it joins.
    let mut ok_proves = !backgrounded && separator(at) != "||";
    let mut fail_proves = !backgrounded;
    let mut past_and = false;
    for i in at + 1..subs.len() {
        match separator(i) {
            "&&" => {
                past_and = true;
                fail_proves = false;
            }
            "|" if pipefail || (past_and && !subs[i - 1].ends_with(')')) => {}
            _ => {
                ok_proves = false;
                fail_proves = false;
                break;
            }
        }
    }

    // Before the runner, `a && b` never starts `b` when `a` fails.
    let gated = (1..=at)
        .rev()
        .take_while(|&i| matches!(separator(i), "&&" | "|"))
        .any(|i| separator(i) == "&&" && !is_preparation(subs[i - 1]));

    let mut filters = Vec::new();
    let mut i = at + 1;
    while i < subs.len() && separator(i) == "|" {
        filters.push(filter(&command_words(subs[i])));
        i += 1;
    }
    let written = outputs(command);
    let mut foreign_log = false;
    for (j, s) in subs.iter().enumerate() {
        if j == at || separator(j) == "|" {
            continue;
        }
        let w = command_words(s);
        let logs: Vec<&String> = w.iter().skip(1).filter(|a| is_log(a)).collect();
        if logs.is_empty() || !is_reader(&w) {
            continue;
        }
        if j > at && logs.iter().all(|l| written.contains(l)) {
            // `pytest > out.txt; tail out.txt`: the same as a pipe.
            filters.push(filter(&w));
        } else {
            foreign_log = true;
        }
    }
    Line {
        ok_proves,
        fail_proves: fail_proves && !gated,
        gated,
        no_run: words
            .iter()
            .skip(1)
            .any(|w| NO_RUN_FLAGS.contains(&w.as_str())),
        redirected: sub.contains('>') && !outputs(sub).is_empty(),
        runs: subs
            .iter()
            .filter(|s| classify(s).kind == CommandKind::Test)
            .count(),
        filters,
        foreign_log,
        runs_past_failure: words.iter().any(|w| w == "--no-fail-fast"),
    }
}

/// A command that only gets ready for the runner and names itself, or its
/// shell, when it fails: see [`never_started`].
fn is_preparation(sub: &str) -> bool {
    is_setup_only(sub)
        || command_words(sub).first().is_some_and(|w| {
            matches!(
                exe_basename(w).as_str(),
                "echo"
                    | "printf"
                    | "sleep"
                    | "true"
                    | "mkdir"
                    | "touch"
                    | "rm"
                    | "cp"
                    | "mv"
                    | "ls"
                    | "pwd"
                    | "which"
                    | "chmod"
                    | "ln"
            )
        })
}

/// Whether a failed line's output says the runner never ran: the shell could
/// not find it or the directory, or the tool has no tests to start. Nothing
/// was checked then, which is not a failing test (D154).
pub fn never_started(output: &str, exit_code: Option<i64>) -> bool {
    // The shell's own codes: found but not executable, and not found.
    if matches!(exit_code, Some(126 | 127)) {
        return true;
    }
    output.lines().any(|raw| {
        let l = raw.trim();
        let shell = [
            "bash: ",
            "/bin/bash: ",
            "/usr/bin/bash: ",
            "sh: ",
            "/bin/sh: ",
            "zsh:",
            "(eval):",
            "cd:",
        ]
        .iter()
        .any(|p| l.starts_with(p));
        let tool = [
            "mkdir: ", "touch: ", "rm: ", "cp: ", "mv: ", "ls: ", "chmod: ", "ln: ",
        ]
        .iter()
        .any(|p| l.starts_with(p));
        let lower = l.to_ascii_lowercase();
        ((shell || tool)
            && [
                "not found",
                "no such file",
                "not a directory",
                "permission denied",
                "cannot ",
            ]
            .iter()
            .any(|m| lower.contains(m)))
            || lower.contains("missing script: ")
            || lower.starts_with("no tests found")
            || lower.starts_with("error: could not find `cargo.toml`")
            || lower.ends_with(": no module named pytest")
            || (lower.contains("is not recognized as ") && lower.contains("command"))
            || lower.starts_with("set-location")
    })
}

fn is_log(arg: &str) -> bool {
    let a = arg.to_ascii_lowercase();
    !a.starts_with('-') && [".log", ".txt", ".out"].iter().any(|e| a.ends_with(e))
}

fn is_reader(words: &[String]) -> bool {
    words.first().is_some_and(|w| {
        matches!(
            exe_basename(w).as_str(),
            "cat"
                | "tail"
                | "head"
                | "less"
                | "more"
                | "grep"
                | "egrep"
                | "rg"
                | "sed"
                | "awk"
                | "type"
                | "gc"
                | "get-content"
                | "select-string"
        )
    })
}

/// The files `command` writes: redirection targets, and `tee`'s arguments.
fn outputs(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (a, b) in subcommand_ranges(command) {
        let words = command_words(&command[a..b]);
        if words.first().is_some_and(|w| exe_basename(w) == "tee") {
            out.extend(
                words
                    .iter()
                    .skip(1)
                    .filter(|w| !w.starts_with('-'))
                    .cloned(),
            );
        }
        for (i, w) in words.iter().enumerate() {
            let Some(p) = w.rfind('>') else { continue };
            let target = match &w[p + 1..] {
                "" => words.get(i + 1).cloned().unwrap_or_default(),
                t => t.to_string(),
            };
            if !target.is_empty() && !target.starts_with('&') {
                out.push(target);
            }
        }
    }
    out
}

fn filter(words: &[String]) -> Filter {
    let Some(first) = words.first() else {
        return Filter::Lossy;
    };
    let exe = exe_basename(first);
    let flag = |f: &str| {
        words
            .iter()
            .skip(1)
            .any(|w| w.eq_ignore_ascii_case(f) || (f.len() > 3 && starts_ignoring_case(w, f)))
    };
    match exe.as_str() {
        "tee" | "tee-object" | "cat" | "out-string" | "tail" => Filter::Whole,
        "get-content" | "gc" | "type" if !flag("-totalcount") && !flag("-head") => Filter::Whole,
        "select-object" | "select" if flag("-last") && !flag("-first") => Filter::Whole,
        "grep" | "egrep" | "rg" | "findstr" => {
            let short = |c: char| {
                words
                    .iter()
                    .skip(1)
                    .any(|w| w.starts_with('-') && !w.starts_with("--") && w.contains(c))
            };
            // Inverted, or only parts of lines, or cut short.
            if short('v') || short('o') || short('m') || short('c') || short('q') || short('l') {
                return Filter::Lossy;
            }
            let mut pattern = None;
            let mut i = 1;
            while i < words.len() {
                let w = words[i].as_str();
                if w.starts_with('-') && w.len() > 1 {
                    // `-e PATTERN`, `-iE PATTERN`: the next word is it anyway.
                    // `-A 3`, `-C 2`: a count follows.
                    if matches!(w, "-A" | "-B" | "-C") {
                        i += 1;
                    }
                } else {
                    pattern = Some(w);
                    break;
                }
                i += 1;
            }
            match pattern {
                Some(p) => Filter::Match(
                    p.replace("\\|", "|")
                        .split('|')
                        .map(|a| {
                            a.trim_start_matches(['^', '('])
                                .trim_end_matches(['$', ')'])
                                .to_string()
                        })
                        .filter(|a| !a.is_empty())
                        .collect(),
                    short('i'),
                ),
                None => Filter::Lossy,
            }
        }
        _ => Filter::Lossy,
    }
}

fn starts_ignoring_case(w: &str, prefix: &str) -> bool {
    w.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

impl Line {
    /// Whether some of what the runner printed was filtered out or sent
    /// elsewhere.
    pub fn hides_output(&self) -> bool {
        self.redirected || !self.filters.is_empty()
    }

    /// Whether every filter lets a failure line like `probe` through.
    fn shows(&self, probe: &str) -> bool {
        self.filters.iter().all(|f| match f {
            Filter::Whole => true,
            Filter::Lossy => false,
            Filter::Match(alternatives, ignore_case) => alternatives.iter().any(|a| {
                if *ignore_case {
                    probe.to_lowercase().contains(&a.to_lowercase())
                } else {
                    probe.contains(a.as_str())
                }
            }),
        })
    }
}

/// `text` without terminal colour sequences.
fn plain(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\u{1b}') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out.into()
}

/// `(count, word)` pairs of a summary such as `1 failed, 3 passed` or
/// `1 failed | 3 passed (4)`.
fn counts(s: &str) -> impl Iterator<Item = (u64, &str)> {
    s.split([',', '|', ';']).filter_map(|part| {
        let mut w = part.split_whitespace();
        Some((w.next()?.parse().ok()?, w.next()?))
    })
}

fn total(s: &str, words: &[&str]) -> u64 {
    counts(s)
        .filter(|(_, w)| words.contains(w))
        .map(|(n, _)| n)
        .sum()
}

/// `1.44s`, or `61.20s (0:01:01)`.
fn is_duration(s: &str) -> bool {
    s.split_whitespace()
        .next()
        .and_then(|w| w.strip_suffix('s'))
        .is_some_and(|n| n.contains('.') && n.parse::<f64>().is_ok())
}

/// What was seen of one summary format.
#[derive(Default)]
struct Tally {
    /// A summary was found.
    seen: bool,
    passed: u64,
    failed: bool,
    /// Tests that failed or could not run, where the summary counts them.
    failures: u64,
    skipped: u64,
    /// Summaries that count tests (`go test` only names packages).
    counted: usize,
    /// Final summaries that state failures as well as passes on what was
    /// seen, so a filter cannot have hidden one.
    complete: usize,
    /// Results printed a line at a time (`cargo`, `go`, `mocha`): a failure
    /// has a line of its own, which must have been able to reach us.
    partial: Vec<&'static str>,
    /// pytest's failure details, for when its summary was filtered out.
    detail: bool,
}

/// Reads the runner's own summary out of `output`, or `None` when it holds
/// none that settles the run.
///
/// Lines the command itself spells out are not read: `echo "3 passed in 1s"`
/// is not a runner.
pub fn read(output: &str, command: &str, line: &Line) -> Option<Reading> {
    let t = tally(output, command);
    if t.failed || (t.detail && !t.seen) {
        return Some(Reading::Failed);
    }
    if !t.seen {
        return None;
    }
    if t.passed == 0 {
        return Some(Reading::NothingRan);
    }
    if line.ok_proves {
        return Some(Reading::Passed);
    }
    // The status says nothing, so the summary must: every run's, whole.
    let hidden = line.foreign_log
        || (!t.partial.is_empty()
            && (line.runs > 1
                || !t.partial.iter().all(|p| line.shows(p))
                || (line.runs_past_failure && !line.filters.is_empty())))
        || (t.partial.is_empty() && t.complete < line.runs);
    (!hidden).then_some(Reading::Passed)
}

/// How many tests a run executed and how that went, by its own summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Tests that ran: passed or failed.
    pub ran: u64,
    pub failed: u64,
    pub skipped: u64,
}

/// The counts in `output`, or `None` when they are not known to be all of
/// them: no summary that counts tests, more than one run on the line, or part
/// of the output missing where the runner prints a summary for each target.
/// `cut`: the stored output may lack its beginning.
pub fn counts_of(output: &str, command: &str, line: &Line, cut: bool) -> Option<Counts> {
    let t = tally(output, command);
    if t.counted == 0 || line.runs > 1 || line.foreign_log || line.filters.contains(&Filter::Lossy)
    {
        return None;
    }
    // One summary closes the run (pytest, unittest, Node, Jest, Vitest): its
    // end is enough. `cargo` prints one for each target.
    let one = t.partial.is_empty() && t.counted == 1;
    if !one && (cut || line.redirected || !line.filters.is_empty()) {
        return None;
    }
    if t.partial.is_empty() && t.counted > 1 {
        return None;
    }
    Some(Counts {
        ran: t.passed + t.failures,
        failed: t.failures,
        skipped: t.skipped,
    })
}

fn tally(output: &str, command: &str) -> Tally {
    let text = plain(output);
    let mut t = Tally::default();
    let mut seen = false;
    let mut unittest_ran: Option<u64> = None;
    let (mut node_pass, mut node_fail, mut node_skipped) = (None, None, 0);
    let (mut suites, mut tests) = (None, None);

    for raw in text.lines() {
        let l = raw.trim();
        if l.is_empty() || (l.len() > 3 && command.contains(l)) {
            continue;
        }
        t.detail |= raw.starts_with("E   ")
            || l.strip_prefix("ERROR ")
                .is_some_and(|r| r.split([' ', ':']).next().unwrap_or("").ends_with(".py"));
        // pytest: `=== 1 failed, 3 passed, 2 warnings in 0.12s ===`
        let bare = l.trim_matches(['=', ' ']);
        if let Some((summary, time)) = bare.rsplit_once(" in ") {
            if is_duration(time)
                && (counts(summary).next().is_some() || summary == "no tests ran")
                && !summary.contains("collected")
                && summary
                    .split(',')
                    .all(|p| p.split_whitespace().count() <= 3)
            {
                seen = true;
                t.complete += 1;
                t.passed += total(summary, &["passed"]);
                t.failures += total(summary, &["failed", "error", "errors"]);
                t.failed |= t.failures > 0;
                t.skipped += total(summary, &["skipped"]);
                t.counted += 1;
                continue;
            }
        }
        // cargo test
        if let Some(rest) = l.strip_prefix("test result: ") {
            seen = true;
            t.failed |= rest.starts_with("FAILED");
            t.counted += 1;
            if let Some((_, c)) = rest.split_once(". ") {
                t.failures += total(c, &["failed"]);
                t.skipped += total(c, &["ignored"]);
                if !rest.starts_with("ok. ") {
                    t.passed += total(c, &["passed"]);
                }
            }
            if let Some(c) = rest.strip_prefix("ok. ") {
                t.passed += total(c, &["passed"]);
                t.failed |= total(c, &["failed"]) > 0;
                t.partial.push("test result: FAILED. 1 passed; 1 failed;");
            }
            continue;
        }
        if l.starts_with("error: test failed, to rerun")
            || l.starts_with("error: could not compile")
            || (l.starts_with("error: ") && l.ends_with("failed:") && l.contains(" target"))
        {
            seen = true;
            t.failed = true;
            continue;
        }
        // go test
        if l == "FAIL" || l.starts_with("FAIL\t") || l.starts_with("--- FAIL: ") {
            seen = true;
            t.failed = true;
            continue;
        }
        if let Some(rest) = l.strip_prefix("ok").filter(|r| r.contains('\t')) {
            if rest.starts_with([' ', '\t']) {
                seen = true;
                t.passed += u64::from(!rest.contains("[no tests to run]"));
                t.partial.push("FAIL\tpkg\t0.1s");
                continue;
            }
        }
        if l.starts_with("?   \t") && l.contains("[no test files]") {
            seen = true;
            continue;
        }
        // unittest
        if let Some(rest) = l.strip_prefix("Ran ") {
            let mut w = rest.split_whitespace();
            if let (Some(n), Some("test" | "tests"), Some("in")) = (
                w.next().and_then(|n| n.parse::<u64>().ok()),
                w.next(),
                w.next(),
            ) {
                unittest_ran = Some(n);
                continue;
            }
        }
        if let Some(n) = unittest_ran {
            if l == "OK" || l.starts_with("OK (") {
                let skipped = l
                    .split_once("skipped=")
                    .and_then(|(_, s)| s.trim_end_matches(')').split(',').next()?.parse().ok())
                    .unwrap_or(0);
                seen = true;
                t.complete += 1;
                t.passed += n.saturating_sub(skipped);
                t.skipped += skipped;
                t.counted += 1;
                unittest_ran = None;
                continue;
            }
            if l.starts_with("FAILED (") || l == "NO TESTS RAN" {
                seen = true;
                t.complete += 1;
                let of = |what: &str| -> u64 {
                    l.split(['(', ',', ')', ' '])
                        .filter_map(|p| {
                            p.strip_prefix(what)?.strip_prefix('=')?.parse::<u64>().ok()
                        })
                        .sum()
                };
                let failures = of("failures") + of("errors") + of("unexpectedSuccesses");
                t.failures += failures;
                t.skipped += of("skipped");
                t.passed += n.saturating_sub(failures + of("skipped"));
                t.counted += 1;
                t.failed |= l != "NO TESTS RAN";
                unittest_ran = None;
                continue;
            }
        }
        // node --test: `ℹ pass 2` / `# pass 2`
        if let Some(rest) = l
            .strip_prefix('\u{2139}')
            .or_else(|| l.strip_prefix('#'))
            .map(str::trim)
        {
            if let Some((word, n)) = rest.split_once(' ') {
                if let Ok(n) = n.parse::<u64>() {
                    match word {
                        "pass" => node_pass = Some(n),
                        "fail" => node_fail = Some(n),
                        "skipped" | "todo" => node_skipped += n,
                        "cancelled" => t.failed |= n > 0,
                        _ => {}
                    }
                    continue;
                }
            }
        }
        // jest and vitest: `Tests: 1 failed, 2 passed` / `Tests  2 passed (2)`
        if let Some(rest) = l
            .strip_prefix("Test Suites:")
            .or_else(|| l.strip_prefix("Test Files "))
        {
            suites = Some(total(rest, &["failed"]));
            continue;
        }
        if let Some(rest) = l
            .strip_prefix("Tests:")
            .or_else(|| l.strip_prefix("Tests "))
            .filter(|r| counts(r).next().is_some())
        {
            tests = Some((total(rest, &["passed"]), total(rest, &["failed"])));
            t.skipped += total(rest, &["skipped", "todo", "pending"]);
            continue;
        }
        if l.strip_prefix("Errors ")
            .is_some_and(|r| total(r, &["error", "errors"]) > 0)
        {
            t.failed = true;
            seen = true;
            continue;
        }
        // mocha: `2 passing (5ms)` / `1 failing` / `1 pending`
        // playwright: `2 passed (5.1s)` / `1 failed` / `1 skipped`
        let mut w = l.split_whitespace();
        if let (Some(Ok(n)), Some(word)) = (w.next().map(str::parse::<u64>), w.next()) {
            let last = w.next().is_none();
            if matches!(word, "passing" | "passed") && l.ends_with(')') && !last {
                seen = true;
                t.passed += n;
                t.counted += 1;
                t.partial.push(if word == "passed" {
                    "  1 failed"
                } else {
                    "  1 failing"
                });
            } else if matches!(word, "failing" | "failed") && last {
                seen = true;
                t.failed |= n > 0;
                t.failures += n;
            } else if matches!(word, "pending" | "skipped") && last {
                t.skipped += n;
            }
        }
    }
    if let (Some(p), Some(f)) = (node_pass, node_fail) {
        seen = true;
        t.complete += 1;
        t.passed += p;
        t.failed |= f > 0;
        t.failures += f;
        t.skipped += node_skipped;
        t.counted += 1;
    } else if node_fail.is_some_and(|f| f > 0) {
        seen = true;
        t.failed = true;
    }
    if let Some((p, f)) = tests {
        t.counted += 1;
        t.failures += f;
        if suites.is_some() {
            t.passed += p;
        }
    }
    if suites.is_some_and(|f| f > 0) || tests.is_some_and(|(_, f)| f > 0) {
        seen = true;
        t.failed = true;
    } else if suites.is_some() && tests.is_some() {
        seen = true;
        t.complete += 1;
    }
    t.seen = seen;
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use CommandKind::Test;

    fn proves(c: &str) -> (bool, bool) {
        let l = line(c, Test);
        (l.ok_proves, l.fail_proves)
    }

    #[test]
    fn whose_exit_status_it_is() {
        for c in [
            "pytest",
            "cd web && npm test",
            "cd web; npm test",
            "pytest -q 2>&1",
            "set -o pipefail; pytest | tail -3",
        ] {
            assert_eq!(proves(c), (true, true), "{c}");
        }
        for c in ["pytest && git push", "pytest && git log | head"] {
            assert_eq!(proves(c), (true, false), "{c}");
        }
        for c in [
            "pytest | tail -5",
            "pytest; echo done",
            "pytest\necho done",
            "pytest || true",
            "pytest | tail && echo ok",
            "pytest && a; b",
            "(cd x && pytest) | tail",
            "(pytest && echo ok) | tail",
            "test -f x || pytest",
            "pytest &",
            "pytest > out.txt 2>&1 &",
        ] {
            assert!(!proves(c).0, "{c}");
        }
    }

    fn r(out: &str, cmd: &str) -> Option<Reading> {
        read(out, cmd, &line(cmd, Test))
    }

    #[test]
    fn a_summary_counts_only_when_a_failure_would_show() {
        let ok = "test result: ok. 3 passed; 0 failed; 0 ignored;";
        assert_eq!(r(ok, "cargo test | tail -3"), Some(Reading::Passed));
        assert_eq!(
            r(ok, "cargo test | grep 'test result'"),
            Some(Reading::Passed)
        );
        assert_eq!(
            r(ok, "cargo test | grep -E 'result|panicked'"),
            Some(Reading::Passed)
        );
        assert_eq!(r(ok, "cargo test | grep 'result: ok'"), None);
        assert_eq!(r(ok, "cargo test | grep -v FAILED"), None);
        assert_eq!(r(ok, "cargo test | head -20"), None);
        assert_eq!(r(ok, "cargo test --no-fail-fast 2>/dev/null | tail"), None);
        assert_eq!(r(ok, "cargo test -p a | tail; cargo test -p b"), {
            // The last run's status is not the first's.
            None
        });
        let py = "3 passed in 0.10s";
        assert_eq!(r(py, "pytest a | tail -1; pytest b | tail -1"), None);
        assert_eq!(
            r(
                &format!("{py}\n{py}"),
                "pytest a | tail -1; pytest b | tail -1"
            ),
            Some(Reading::Passed)
        );
        assert_eq!(r("3 passed", "pytest | grep -o '[0-9]* passed'"), None);
    }

    #[test]
    fn text_that_is_not_this_run() {
        let py = "3 passed in 0.10s";
        assert_eq!(
            r(py, "pytest | head -1; echo '3 passed in 0.10s'; true"),
            None
        );
        assert_eq!(r(py, "pytest | head -1; cat old.log"), None);
        assert_eq!(
            r(py, "pytest > new.log 2>&1; tail -3 new.log"),
            Some(Reading::Passed)
        );
    }

    #[test]
    fn a_failure_whose_summary_was_filtered_out() {
        let cmd = "pytest -q | grep -E '^E |Error'";
        assert_eq!(
            r("E       AssertionError: assert 1 == 2", cmd),
            Some(Reading::Failed)
        );
        assert_eq!(r("ERROR tests/test_api.py", cmd), Some(Reading::Failed));
        assert_eq!(r("ERROR could not connect", cmd), None);
    }

    /// Written from Jest's documented format: no Jest was available to record.
    #[test]
    fn jest() {
        let out = |suites: &str| {
            format!("Test Suites: {suites}, 2 total\nTests:       5 passed, 5 total\nSnapshots:   0 total\nTime:        1 s")
        };
        let cmd = "npx jest 2>&1 | tail -5";
        assert_eq!(r(&out("2 passed"), cmd), Some(Reading::Passed));
        assert_eq!(r(&out("1 failed, 1 passed"), cmd), Some(Reading::Failed));
        assert_eq!(
            r("Tests:       5 passed, 5 total", "npx jest | grep Tests:"),
            None
        );
    }

    #[test]
    fn coloured_output() {
        assert_eq!(
            r(
                "\u{1b}[32m3 passed\u{1b}[0m in 0.10s",
                "pytest --color=yes | tail"
            ),
            Some(Reading::Passed)
        );
    }
}
