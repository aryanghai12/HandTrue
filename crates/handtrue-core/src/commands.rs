//! Command & test tracking (§14): kind classification, signature, outcome,
//! failure excerpt and mentioned-path candidates. All pure.

use crate::model::{CommandKind, Outcome};
use crate::runner::{self, Reading};
use crate::shell::{command_words, exe_basename, is_env_assignment, split_subcommands, tokenize};
use crate::text::{collapse_whitespace, truncate_chars};

/// Result of classifying a full command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classified {
    pub kind: CommandKind,
    /// The subcommand that determined `kind` (the whole command for `other`).
    pub subcommand: String,
}

fn classify_words(words: &[String]) -> CommandKind {
    use CommandKind::*;
    let Some(first) = words.first() else {
        return Other;
    };
    let w0 = exe_basename(first);
    let arg = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    let has = |x: &str| words.iter().skip(1).any(|a| a == x);
    match w0.as_str() {
        "pytest" | "py.test" | "jest" | "vitest" | "mocha" | "rspec" | "phpunit" | "tox"
        | "nox" | "ctest" => Test,
        _ if is_python(&w0) => {
            if (arg(1) == "-m" && matches!(arg(2), "pytest" | "unittest"))
                || (arg(1).rsplit(['/', '\\']).next() == Some("manage.py") && arg(2) == "test")
            {
                Test
            } else if arg(1) == "-m" && LINTERS.contains(&arg(2)) {
                Lint
            } else {
                Other
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => match package_script(words) {
            Some((at, script)) => script_kind(&w0, runs_script(&words[1..at]), script),
            None => Other,
        },
        "deno" if arg(1) == "test" => Test,
        "node" if has("--test") => Test,
        "playwright" | "flutter" | "dart" | "bazel" | "bazelisk" if arg(1) == "test" => Test,
        "cypress" if arg(1) == "run" => Test,
        "bats" => Test,
        "cargo" => match arg(1 + usize::from(arg(1).starts_with('+'))) {
            "test" | "nextest" => Test,
            "build" | "check" => Build,
            "clippy" => Lint,
            _ => Other,
        },
        "go" => match arg(1) {
            "test" => Test,
            "build" | "vet" => Build,
            _ => Other,
        },
        "rails" if arg(1) == "test" => Test,
        "dotnet" => match arg(1) {
            "test" => Test,
            "build" => Build,
            _ => Other,
        },
        "mvn" | "mvnw" => {
            if has("test") {
                Test
            } else if has("compile") || has("package") {
                Build
            } else {
                Other
            }
        }
        "gradle" | "gradlew" => {
            // `test`, `:app:test`.
            if words
                .iter()
                .skip(1)
                .any(|a| a.rsplit(':').next() == Some("test"))
            {
                Test
            } else if words
                .iter()
                .skip(1)
                .any(|a| a.rsplit(':').next() == Some("build"))
            {
                Build
            } else {
                Other
            }
        }
        "mix" if arg(1) == "test" => Test,
        "swift" => match arg(1) {
            "test" => Test,
            "build" => Build,
            _ => Other,
        },
        "just" if arg(1) == "test" => Test,
        "make" => {
            if has("test") {
                return Test;
            }
            let targets: Vec<&String> = words
                .iter()
                .skip(1)
                .filter(|a| !a.starts_with('-') && !is_env_assignment(a))
                .collect();
            if targets.is_empty() || targets.iter().all(|t| *t == "all" || *t == "build") {
                Build
            } else {
                Other
            }
        }
        "tsc" => Build,
        // Formats, unless it is told to look only.
        "ruff" if arg(1) == "format" && !has("--check") => Other,
        w if LINTERS.contains(&w) => Lint,
        "prettier" if has("--check") => Lint,
        "git" => Git,
        _ => Other,
    }
}

const LINTERS: &[&str] = &[
    "eslint",
    "ruff",
    "flake8",
    "mypy",
    "pyright",
    "pylint",
    "golangci-lint",
    "rubocop",
    "biome",
];

/// Whether the words between a package manager and a name say it is a script.
pub(crate) fn runs_script(before: &[String]) -> bool {
    before.iter().any(|w| w == "run" || w == "run-script")
}

/// What a `package.json` script of this name does. `run`: named after `run`,
/// as npm wants it for any but its own few.
fn script_kind(manager: &str, run: bool, script: &str) -> CommandKind {
    let is = |name: &str| {
        script
            .strip_prefix(name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([':', '-', '_']))
    };
    if is("test") || (manager == "npm" && script == "t" && !run) {
        CommandKind::Test
    } else if script == "build" {
        CommandKind::Build
    } else if (run || manager != "npm")
        && (is("lint") || is("typecheck") || is("type-check"))
        && !script.contains("fix")
    {
        CommandKind::Lint
    } else {
        CommandKind::Other
    }
}

/// The script a package manager's command line runs, and where its name
/// stands: past `run` and the manager's own flags (`npm --prefix web test`,
/// `pnpm --filter web test`, `yarn workspace web test`).
pub(crate) fn package_script(words: &[String]) -> Option<(usize, &str)> {
    const WITH_VALUE: &[&str] = &[
        "--prefix",
        "-C",
        "--dir",
        "--cwd",
        "--filter",
        "-F",
        "-w",
        "--workspace",
    ];
    let mut i = 1;
    while let Some(w) = words.get(i).map(String::as_str) {
        i += match w {
            // pnpm's `-w` (the workspace root) takes no value.
            "-w" if exe_basename(&words[0]) == "pnpm" => 1,
            _ if WITH_VALUE.contains(&w) => 2,
            _ if w.starts_with('-') || matches!(w, "run" | "run-script") => 1,
            "workspace" if exe_basename(&words[0]) == "yarn" => 2,
            _ => return Some((i, w)),
        };
    }
    None
}

/// `python`, `python3`, `python3.12`, `py`.
fn is_python(exe: &str) -> bool {
    exe == "py"
        || exe
            .strip_prefix("python")
            .is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// `sub` without the brackets of a group it opens or closes: the parts of
/// `(cd web && npm test) > out.txt` are `(cd web` and `npm test) > out.txt`.
pub fn ungrouped(sub: &str) -> String {
    let sub = sub.trim_start_matches(['(', ' ']);
    let mut out = String::with_capacity(sub.len());
    let (mut depth, mut quote, mut escaped) = (0u32, None, false);
    for c in sub.chars() {
        if escaped {
            escaped = false;
        } else {
            match (quote, c) {
                (None | Some('"'), '\\') => escaped = true,
                (Some(q), _) if q == c => quote = None,
                (None, '"' | '\'') => quote = Some(c),
                (None, '(') => depth += 1,
                // Closes what an earlier part opened.
                (None, ')') if depth == 0 => {
                    out.truncate(out.trim_end().len());
                    continue;
                }
                (None, ')') => depth -= 1,
                _ => {}
            }
        }
        out.push(c);
    }
    out.truncate(out.trim_end().len());
    out
}

/// Classifies a command line. Across subcommands the highest-priority kind
/// wins (test > build > lint > git > other); ties keep the first subcommand.
pub fn classify(command: &str) -> Classified {
    let mut best: Option<(CommandKind, String)> = None;
    for sub in split_subcommands(command) {
        let sub = ungrouped(sub);
        let kind = classify_words(&command_words(&sub));
        if best.as_ref().is_none_or(|(k, _)| kind < *k) {
            best = Some((kind, sub));
        }
    }
    match best {
        Some((kind, sub)) if kind != CommandKind::Other => Classified {
            kind,
            subcommand: sub,
        },
        _ => Classified {
            kind: CommandKind::Other,
            subcommand: command.trim().to_string(),
        },
    }
}

/// `words` without output redirections (`2>&1`, `> out.txt`, `&>out.txt`):
/// where the output went is not part of what ran. A quoted argument that
/// holds a `>` stays.
pub fn without_redirections(words: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(words.len());
    let mut words = words.into_iter();
    while let Some(w) = words.next() {
        let target = w
            .strip_prefix('&')
            .unwrap_or_else(|| w.trim_start_matches(|c: char| c.is_ascii_digit()))
            .strip_prefix('>');
        match target {
            Some(t) if !w.contains(char::is_whitespace) => {
                if t.trim_start_matches(['>', '|', '&']).is_empty() {
                    words.next();
                }
            }
            _ => out.push(w),
        }
    }
    out
}

/// Signature: kind + normalized subcommand (whitespace collapsed, env
/// assignments stripped, `--color*` / `--reporter*` flags and output
/// redirections removed).
pub fn signature(kind: CommandKind, subcommand: &str) -> String {
    let words = without_redirections(tokenize(subcommand));
    let mut out: Vec<&str> = Vec::with_capacity(words.len());
    let mut i = 0;
    let mut leading = true;
    while i < words.len() {
        let w = words[i].as_str();
        if leading && is_env_assignment(w) {
            i += 1;
            continue;
        }
        leading = false;
        if w.starts_with("--color") || w.starts_with("--reporter") {
            // `--reporter dot` form: drop the value too.
            if (w == "--reporter" || w == "--reporters")
                && words.get(i + 1).is_some_and(|v| !v.starts_with('-'))
            {
                i += 1;
            }
            i += 1;
            continue;
        }
        out.push(w);
        i += 1;
    }
    let text = collapse_whitespace(&out.join(" "));
    format!("{}:{}", kind.as_str(), ungrouped(&text))
}

/// Parses Claude Code's `Exit code N` first line of a failed shell tool.
/// Returns the exit code and the remaining output.
pub fn parse_exit_code_prefix(error: &str) -> (Option<i64>, &str) {
    let (first, rest) = match error.split_once('\n') {
        Some((f, r)) => (f, r),
        None => (error, ""),
    };
    match first.trim().strip_prefix("Exit code ") {
        Some(n) => match n.trim().parse::<i64>() {
            Ok(code) => (Some(code), rest),
            Err(_) => (None, error),
        },
        None => (None, error),
    }
}

/// Neutralizes zero-count summaries ("0 failed", "0 errors") so they do not
/// read as failure markers.
fn without_zero_counts(output: &str) -> String {
    let mut s = output.to_string();
    for pat in [
        " 0 failed",
        " 0 failures",
        " 0 errors",
        " 0 error",
        "\t0 failed",
        "(0 failed",
        " 0 FAILED",
    ] {
        if s.contains(pat) {
            s = s.replace(pat, " ");
        }
    }
    if s.starts_with("0 failed") {
        s.replace_range(..8, "");
    }
    // `failed 0`, `failed: 0`.
    if s.contains("failed") {
        let lines: Vec<String> = s
            .lines()
            .map(|l| {
                let words: Vec<&str> = l.split_whitespace().collect();
                let zero = |i: usize| bare(words[i]) == "failed" && own_count(&words, i) == Some(0);
                if !(0..words.len()).any(zero) {
                    return l.to_string();
                }
                let kept: Vec<&str> = (0..words.len())
                    .filter(|i| !zero(*i))
                    .map(|i| words[i])
                    .collect();
                kept.join(" ")
            })
            .collect();
        s = lines.join("\n");
    }
    s
}

const STRONG_FAIL: &[&str] = &[
    "FAILED",
    "--- FAIL",
    "test result: FAILED",
    "error[",
    "error TS",
    "Traceback",
    "\u{2717}",
    "\u{2715}",
];
const WEAK_FAIL: &[&str] = &["FAIL ", "failed", "Error:", "ERRORS"];

/// A pass summary that outranks weak failure markers such as `Error:` in logs.
fn has_strong_pass_summary(s: &str) -> bool {
    s.contains("test result: ok")
        || s.lines().any(|l| {
            let t = l.trim();
            (t.starts_with("Tests:") && t.contains("passed") && !t.contains("failed"))
                || (t.contains(" passed") && !t.contains("failed") && !t.contains("error"))
        })
}

/// Inputs to [`outcome`].
#[derive(Debug, Clone, Copy)]
pub struct OutcomeInput<'a> {
    pub kind: CommandKind,
    /// The whole command line: whether its status is the runner's own is read
    /// from it (`crate::runner::line`).
    pub command: &'a str,
    /// Event was `PostToolUseFailure`.
    pub failure_event: bool,
    /// Event was `PostToolUse` (Claude Code reports non-zero exits as failures).
    pub success_event: bool,
    pub exit_code: Option<i64>,
    pub interrupted: bool,
    /// The call returned while the command was still running.
    pub background: bool,
    /// Combined output tail (stdout then stderr, or the failure text).
    pub output: &'a str,
}

/// The count a summary gives the word at `i`, "failed": the number after it
/// where the line puts labels first (`passed 7, failed 0`), else the nearest
/// one before it in its clause (`3 of 10 checks failed`).
fn own_count(words: &[&str], i: usize) -> Option<u64> {
    let number = |w: &str| bare(w).parse::<u64>().ok();
    let ends = |w: &str| w.ends_with([',', ';', '.', ')', '|']);
    let label = words
        .iter()
        .position(|w| matches!(bare(w), "passed" | "failed"))?;
    let labels_first = label == 0 || ends(words[label - 1]) || number(words[label - 1]).is_none();
    if labels_first && !ends(words[i]) {
        if let Some(n) = words.get(i + 1).and_then(|w| number(w)) {
            return Some(n);
        }
    }
    words[..i]
        .iter()
        .rev()
        .take(4)
        .take_while(|w| !ends(w))
        .find_map(|w| number(w))
}

fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| c.is_ascii_punctuation())
}

/// Whether a line reports failures by number. The number has to be the
/// failures' own: `passed 722, failed 0` reports none (DECISIONS D164).
fn counts_failures(line: &str) -> bool {
    let words: Vec<&str> = line.split_whitespace().collect();
    (0..words.len())
        .any(|i| bare(words[i]) == "failed" && own_count(&words, i).is_some_and(|n| n > 0))
}

/// Outcome per §14, with zero-count neutralization, and a pass only where one
/// was seen: from the runner's own exit status or its own summary
/// (`crate::runner`, DECISIONS D151). A run whose result cannot be read is
/// `Unknown`.
pub fn outcome(i: OutcomeInput<'_>) -> Outcome {
    if i.interrupted {
        return Outcome::Interrupted;
    }
    let failed = i.failure_event || i.exit_code.is_some_and(|c| c != 0);
    let runner = matches!(
        i.kind,
        CommandKind::Test | CommandKind::Build | CommandKind::Lint
    );
    if !runner {
        return if failed {
            Outcome::Fail
        } else {
            Outcome::Unknown
        };
    }
    let line = runner::line(i.command, i.kind);
    let reading = (i.kind == CommandKind::Test)
        .then(|| runner::read(i.output, i.command, &line))
        .flatten();
    if failed && line.fail_proves {
        // A line that failed without a single test running says nothing about
        // the tests.
        let nothing_ran = reading == Some(Reading::NothingRan)
            || (reading.is_none() && runner::never_started(i.output, i.exit_code));
        return if nothing_ran {
            Outcome::Unknown
        } else {
            Outcome::Fail
        };
    }
    if i.background || line.no_run {
        return Outcome::Unknown;
    }
    match reading {
        Some(Reading::Passed) => return Outcome::Pass,
        Some(Reading::Failed) => return Outcome::Fail,
        Some(Reading::NothingRan) => return Outcome::Unknown,
        // Whatever the output holds may be the earlier command's.
        None if failed && line.gated => return Outcome::Unknown,
        None => {}
    }
    let text = without_zero_counts(i.output);
    let strong_fail =
        STRONG_FAIL.iter().any(|m| text.contains(m)) || text.lines().any(counts_failures);
    let weak_fail = WEAK_FAIL.iter().any(|m| text.contains(m));
    let exit_ok = !failed && line.ok_proves && (i.exit_code == Some(0) || i.success_event);
    if strong_fail {
        return Outcome::Fail;
    }
    if !exit_ok {
        // A weak marker may be another command's; the run itself said nothing.
        return if i.kind != CommandKind::Test && CLEAN.iter().any(|m| text.contains(m)) {
            Outcome::Pass
        } else {
            Outcome::Unknown
        };
    }
    if weak_fail && !has_strong_pass_summary(&text) {
        return Outcome::Fail;
    }
    // The status alone cannot tell a run that passed from one that skipped or
    // matched nothing, and what would have told was discarded or filtered
    // out. No output at all is a run that has not finished, or not started.
    if i.kind == CommandKind::Test && (i.output.trim().is_empty() || line.hides_output()) {
        return Outcome::Unknown;
    }
    Outcome::Pass
}

/// What a build or lint run prints only when it succeeded.
const CLEAN: &[&str] = &[
    "Finished `",
    "All checks passed!",
    "Success: no issues found",
];

fn excerpt_match(line: &str) -> bool {
    line.starts_with("E  ")
        || [
            "FAIL",
            "Error",
            "error:",
            "Expected",
            "Received",
            "expected",
            "assert",
            "panicked",
            "AssertionError",
            "Traceback",
        ]
        .iter()
        .any(|m| line.contains(m))
}

/// Up to 8 lines matching failure patterns (preferring the last occurrences),
/// else the last 6 non-empty lines; original order; each ≤ 200 chars.
pub fn failure_excerpt(output: &str) -> Vec<String> {
    let lines: Vec<&str> = output.lines().map(str::trim_end).collect();
    let matched: Vec<usize> = (0..lines.len())
        .filter(|&i| !lines[i].trim().is_empty() && excerpt_match(lines[i]))
        .collect();
    let chosen: Vec<usize> = if matched.is_empty() {
        let non_empty: Vec<usize> = (0..lines.len())
            .filter(|&i| !lines[i].trim().is_empty())
            .collect();
        non_empty[non_empty.len().saturating_sub(6)..].to_vec()
    } else {
        matched[matched.len().saturating_sub(8)..].to_vec()
    };
    chosen
        .into_iter()
        .map(|i| truncate_chars(lines[i].trim(), 200).into_owned())
        .collect()
}

/// A `path(:line(:col)?)?` token found in command output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathToken {
    pub raw: String,
    pub path: String,
    pub line: Option<u32>,
}

fn split_path_line(tok: &str) -> (String, Option<u32>) {
    // Keep a Windows drive prefix intact.
    let (drive, rest) =
        if tok.len() >= 3 && tok.as_bytes()[1] == b':' && tok.as_bytes()[0].is_ascii_alphabetic() {
            tok.split_at(2)
        } else {
            ("", tok)
        };
    let mut pieces = rest.split(':');
    let path = pieces.next().unwrap_or("");
    let line = pieces.next().and_then(|l| l.parse::<u32>().ok());
    (format!("{drive}{path}"), line)
}

/// Candidate path tokens in `text`, in order of appearance, de-duplicated,
/// at most `limit`. Resolution against the filesystem is the caller's job.
pub fn path_tokens(text: &str, limit: usize) -> Vec<PathToken> {
    let mut out: Vec<PathToken> = Vec::new();
    let seps = |c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '<'
                    | '>'
                    | '{'
                    | '}'
                    | ','
                    | ';'
                    | '`'
                    | '|'
                    | '='
            )
    };
    for raw in text.split(seps) {
        if out.len() >= limit {
            break;
        }
        let tok = raw.trim_end_matches(['.', ':']).trim_start_matches("./");
        if tok.len() < 3
            || tok.len() > 300
            || tok.starts_with("http:")
            || tok.starts_with("https:")
            || tok.starts_with('-')
        {
            continue;
        }
        let (path, line) = split_path_line(tok);
        let looks_like_file = path.contains('/')
            || path.contains('\\')
            || path.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && !ext.is_empty()
                    && ext.len() <= 8
                    && ext.chars().all(|c| c.is_ascii_alphanumeric())
            });
        if !looks_like_file || path.chars().all(|c| c.is_ascii_digit() || c == '.') {
            continue;
        }
        if out.iter().any(|t| t.path == path && t.line == line) {
            continue;
        }
        out.push(PathToken {
            raw: tok.to_string(),
            path,
            line,
        });
    }
    out
}

/// Mentioned paths kept per command.
pub const MENTION_LIMIT: usize = 16;

/// Directory names whose files are installed or generated, not the project's
/// own source. A traceback that runs through the test runner or a dependency
/// names them before the project's file, and a virtualenv or `node_modules`
/// usually lives inside the workspace.
const THIRD_PARTY_DIRS: &[&str] = &[
    "node_modules",
    "bower_components",
    "site-packages",
    "dist-packages",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".gradle",
    ".git",
];

/// Whether a project-relative path lies in an installed or generated
/// directory ([`THIRD_PARTY_DIRS`]).
pub fn is_third_party(rel: &str) -> bool {
    rel.split(['/', '\\'])
        .any(|c| THIRD_PARTY_DIRS.iter().any(|d| c.eq_ignore_ascii_case(d)))
}

/// The output a shell event stored, as the reducer reads it: a failed call's
/// error text after its `Exit code N` line, else stdout then stderr; and the
/// exit code the event reports.
pub fn stored_output(p: &crate::event::Payload, failure: bool) -> (Option<i64>, String) {
    if failure {
        let err = p.error.as_deref().unwrap_or("");
        let (code, rest) = parse_exit_code_prefix(err);
        (p.exit_code.or(code), rest.to_string())
    } else {
        let mut out = p.stdout_tail.clone().unwrap_or_default();
        if let Some(e) = p.stderr_tail.as_deref().filter(|e| !e.is_empty()) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(e);
        }
        (p.exit_code, out)
    }
}

/// The workspace files `output` names, in order of appearance, at most
/// [`MENTION_LIMIT`]: each candidate token ([`path_tokens`]) that is a file on
/// disk *now*, inside `root`, and not in an installed or generated directory
/// ([`is_third_party`]).
///
/// "Now" is the point: this is called by the hook as the command returns, and
/// what it finds is carried in the event (`Payload::mentioned`). Checked by the
/// reducer instead, whenever it happened to run, a file created after the
/// command read as named by its failure, and one deleted after it did not.
pub fn mentioned_files(
    output: &str,
    cwd: Option<&std::path::Path>,
    root: &std::path::Path,
) -> Vec<crate::event::PathMention> {
    use crate::paths;
    use std::path::PathBuf;
    let root_str = root.to_string_lossy().into_owned();
    let mut out: Vec<crate::event::PathMention> = Vec::new();
    for tok in path_tokens(output, 40) {
        if out.len() >= MENTION_LIMIT {
            break;
        }
        let candidates: Vec<PathBuf> = if paths::is_absolute_str(&tok.path) {
            vec![PathBuf::from(&tok.path)]
        } else {
            cwd.map(|c| c.join(&tok.path))
                .into_iter()
                .chain(std::iter::once(root.join(&tok.path)))
                .collect()
        };
        let Some(found) = candidates.into_iter().find(|c| c.is_file()) else {
            continue;
        };
        // `tests/../src/a.rs` is `src/a.rs`, and `../x` may lie outside.
        let dotted = tok.path.split(['/', '\\']).any(|c| c == "..");
        let found = match paths::canonical(&found) {
            Some(c) if dotted => c,
            _ => found,
        };
        let rel = paths::relative_to_root_resolved(&found.to_string_lossy(), &root_str);
        if paths::is_absolute_str(&rel) {
            continue; // outside the project root
        }
        let rel = rel.replace("/./", "/");
        if is_third_party(&rel) {
            continue;
        }
        if out.iter().any(|m| m.path == rel && m.line == tok.line) {
            continue;
        }
        out.push(crate::event::PathMention {
            path: rel,
            line: tok.line,
            raw: tok.raw,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed_run(command: &str, code: i64, output: &str) -> Outcome {
        outcome(OutcomeInput {
            kind: classify(command).kind,
            command,
            failure_event: true,
            success_event: false,
            exit_code: Some(code),
            interrupted: false,
            background: false,
            output,
        })
    }

    #[test]
    fn where_the_output_went_is_not_part_of_the_signature() {
        let sig = |c: &str| {
            let k = classify(c);
            signature(k.kind, &k.subcommand)
        };
        for c in [
            "cargo test -q",
            "cargo test -q 2>&1",
            "cargo test -q > out.txt 2>&1",
            "cargo test -q &>out.txt",
            "(cd a; cargo test -q) >> out.txt 2>&1",
        ] {
            assert_eq!(sig(c), "test:cargo test -q", "{c}");
        }
        assert_eq!(sig("pytest -k 'a > b'"), "test:pytest -k a > b");
    }

    #[test]
    fn a_group_with_its_output_redirected_is_still_a_test_run() {
        for c in [
            "(cd a; npm test) > out.txt 2>&1",
            "(cd a && npm test )",
            "( npm test ) | tail -3",
        ] {
            assert_eq!(classify(c).kind, CommandKind::Test, "{c}");
        }
        for (sub, want) in [
            ("npm test) > o", "npm test > o"),
            ("echo $(date) x)", "echo $(date) x"),
            ("pytest -k 'a)'", "pytest -k 'a)'"),
            ("echo a\\)", "echo a\\)"),
        ] {
            assert_eq!(ungrouped(sub), want);
        }
    }

    #[test]
    fn a_mentioned_path_is_named_once_and_never_from_outside() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("r");
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "").unwrap();
        std::fs::write(d.path().join("out.rs"), "").unwrap();
        let got = mentioned_files(
            "tests/../src/a.rs:3 src/a.rs:3 tests/../../out.rs:1",
            Some(&root),
            &root,
        );
        let got: Vec<&str> = got.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(got, ["src/a.rs"]);
    }

    #[test]
    fn a_number_counts_only_when_it_is_the_failures_own() {
        for l in [
            "2 failed, 3 passed",
            "3 of 10 checks failed",
            "Tasks: 4 passed, 1 failed",
            "passed 7, failed: 2",
            "1 test file failed",
            "2 failed 0 skipped",
        ] {
            assert!(counts_failures(l), "{l}");
        }
        for l in [
            "32 binaries, passed 722, failed 0, ignored 8",
            "passed: 12 failed: 0",
            "passed 7 failed 0 ignored 8",
            "12 passed, none failed",
            "retry 3, then it failed",
        ] {
            assert!(!counts_failures(l), "{l}");
        }
        let input = |output| OutcomeInput {
            kind: CommandKind::Build,
            command: "cargo build --release",
            exit_code: None,
            success_event: true,
            failure_event: false,
            interrupted: false,
            background: false,
            output,
        };
        assert_eq!(outcome(input("built; passed 722, failed 0")), Outcome::Pass);
        assert_eq!(outcome(input("built; 2 failed")), Outcome::Fail);
    }

    #[test]
    fn a_line_that_failed_before_its_tests_is_not_a_failing_test() {
        use Outcome::{Fail, Unknown};
        for (command, code, output, want) in [
            (
                "npm run lint && npm test",
                1,
                "2 problems (2 errors)",
                Unknown,
            ),
            (
                "tsc --noEmit && npx jest",
                2,
                "a.ts(1,2): error TS2322: no",
                Unknown,
            ),
            (
                "npm run lint && pytest",
                1,
                "1 failed, 2 passed in 0.10s",
                Fail,
            ),
            (
                "cd nope && pytest",
                1,
                "bash: line 1: cd: nope: No such file or directory",
                Unknown,
            ),
            (
                "cd nope && pytest",
                1,
                "(eval):cd:1: no such file or directory: nope",
                Unknown,
            ),
            ("cd web && npm test", 1, "expected 1 to be 2", Fail),
            ("make build; pytest", 1, "boom", Fail),
            ("pytest", 127, "bash: pytest: command not found", Unknown),
            ("npm test", 1, "npm error Missing script: \"test\"", Unknown),
            (
                "python3 -m pytest",
                1,
                "/usr/bin/python3: No module named pytest",
                Unknown,
            ),
            ("pytest -k nope", 5, "3 deselected in 0.01s", Unknown),
            ("pytest gone.py", 4, "no tests ran in 0.00s", Unknown),
            (
                "pytest",
                1,
                "1 failed in 0.10s\nbash: x: command not found",
                Fail,
            ),
            ("cargo test", 101, "error: could not compile `x`", Fail),
        ] {
            assert_eq!(
                failed_run(command, code, output),
                want,
                "{command}: {output}"
            );
        }
    }

    #[test]
    fn more_spellings_of_a_test_run() {
        for c in [
            "python3.12 -m pytest -q",
            "cargo +nightly test",
            "npm run test:unit",
            "python manage.py test app",
            "xvfb-run -a pytest",
            "just test",
        ] {
            assert_eq!(classify(c).kind, CommandKind::Test, "{c}");
        }
        for c in [
            "cat > run.sh <<'EOF'\npytest -q\nEOF",
            "python3 test.py",
            "npm run testimonials",
        ] {
            assert_eq!(classify(c).kind, CommandKind::Other, "{c}");
        }
    }

    use CommandKind::*;

    #[test]
    fn third_party_directories() {
        for p in [
            "node_modules/x/index.js",
            ".venv/lib/python3.12/site-packages/_pytest/python.py",
            "venv/Lib/Site-Packages/a.py",
            "src/__pycache__/a.cpython-312.pyc",
            ".tox/py312/lib/a.py",
        ] {
            assert!(is_third_party(p), "{p}");
        }
        for p in [
            "src/pay.py",
            "tests/test_pay.py",
            "packages/site/a.ts",
            "node_modules_shim.js",
        ] {
            assert!(!is_third_party(p), "{p}");
        }
    }

    fn kind(c: &str) -> CommandKind {
        classify(c).kind
    }

    #[test]
    fn kinds() {
        for c in [
            "pytest -x",
            "python -m pytest tests",
            "python3 -m unittest",
            "npx jest",
            "vitest run",
            "npm test",
            "npm run test",
            "pnpm test",
            "yarn test",
            "bun test",
            "deno test",
            "node --test",
            "cargo test",
            "cargo nextest run",
            "go test ./...",
            "bundle exec rspec",
            "rails test",
            "phpunit",
            "dotnet test",
            "mvn -q test",
            "./gradlew test",
            "mix test",
            "swift test",
            "ctest",
            "make test",
            "tox",
            "nox",
            "cd web && FOO=1 npm test",
            "(cd web && npm test)",
            "timeout 60 pytest",
            "timeout -k 5 1.5m cargo test",
        ] {
            assert_eq!(kind(c), Test, "{c}");
        }
        for c in [
            "tsc -p .",
            "cargo build",
            "cargo check",
            "go vet ./...",
            "npm run build",
            "mvn package",
            "gradle build",
            "dotnet build",
            "make",
            "make -j8 all",
            "swift build",
        ] {
            assert_eq!(kind(c), Build, "{c}");
        }
        for c in [
            "eslint .",
            "ruff check",
            "flake8",
            "mypy src",
            "pyright",
            "cargo clippy",
            "golangci-lint run",
            "rubocop",
            "biome check",
            "prettier --check .",
        ] {
            assert_eq!(kind(c), Lint, "{c}");
        }
        assert_eq!(kind("git status"), Git);
        assert_eq!(kind("ls -la"), Other);
        assert_eq!(kind("make install"), Other);
        let c = classify("git stash && npm test");
        assert_eq!((c.kind, c.subcommand.as_str()), (Test, "npm test"));
    }

    #[test]
    fn signatures() {
        assert_eq!(
            signature(Test, "CI=1  npm   test --color=always"),
            "test:npm test"
        );
        assert_eq!(
            signature(Test, "jest --reporter dot -t x"),
            "test:jest -t x"
        );
    }

    #[test]
    fn exit_prefix() {
        assert_eq!(
            parse_exit_code_prefix("Exit code 2\nboom"),
            (Some(2), "boom")
        );
        assert_eq!(
            parse_exit_code_prefix("spawn failed"),
            (None, "spawn failed")
        );
    }

    fn oc(
        kind: CommandKind,
        success: bool,
        failure: bool,
        exit: Option<i64>,
        out: &str,
    ) -> Outcome {
        outcome(OutcomeInput {
            kind,
            command: match kind {
                Test => "cargo test",
                Build => "cargo build",
                Lint => "cargo clippy",
                _ => "ls",
            },
            background: false,
            failure_event: failure,
            success_event: success,
            exit_code: exit,
            interrupted: false,
            output: out,
        })
    }

    #[test]
    fn outcomes() {
        assert_eq!(oc(Test, false, true, Some(1), "x"), Outcome::Fail);
        assert_eq!(
            oc(
                Test,
                true,
                false,
                None,
                "test result: ok. 3 passed; 0 failed;"
            ),
            Outcome::Pass
        );
        assert_eq!(
            oc(Test, true, false, None, "=== 2 failed, 3 passed ==="),
            Outcome::Fail
        );
        assert_eq!(
            oc(Test, true, false, None, "FAILED tests/test_a.py::test_x"),
            Outcome::Fail
        );
        assert_eq!(
            oc(
                Test,
                true,
                false,
                None,
                "Error: expected\nTests: 5 passed, 5 total"
            ),
            Outcome::Pass
        );
        assert_eq!(oc(Build, true, false, None, ""), Outcome::Pass);
        assert_eq!(oc(Test, false, false, None, "nothing"), Outcome::Unknown);
        assert_eq!(oc(Other, true, false, None, "FAILED"), Outcome::Unknown);
        assert_eq!(
            outcome(OutcomeInput {
                kind: Test,
                command: "cargo test",
                background: false,
                failure_event: true,
                success_event: false,
                exit_code: None,
                interrupted: true,
                output: ""
            }),
            Outcome::Interrupted
        );
    }

    #[test]
    fn excerpts() {
        let out = "running 3 tests\ntest a ... ok\n\nthread 'b' panicked at src/lib.rs:10:5:\nassertion failed: x == 2\n  left: 1\n right: 2\ntest result: FAILED. 2 passed; 1 failed";
        assert_eq!(
            failure_excerpt(out),
            vec![
                "thread 'b' panicked at src/lib.rs:10:5:",
                "assertion failed: x == 2",
                "test result: FAILED. 2 passed; 1 failed"
            ]
        );
        assert_eq!(failure_excerpt("a\nb\n\nc"), vec!["a", "b", "c"]);
    }

    #[test]
    fn path_candidates() {
        let toks = path_tokens("  at Object.<anonymous> (src/foo.test.js:12:5)\nthread panicked at src/lib.rs:10:5:\nFile \"C:\\p\\x.py\", line 3\nsee https://x.io/a.js", 10);
        let paths: Vec<(&str, Option<u32>)> =
            toks.iter().map(|t| (t.path.as_str(), t.line)).collect();
        assert!(paths.contains(&("src/foo.test.js", Some(12))));
        assert!(paths.contains(&("src/lib.rs", Some(10))));
        assert!(paths.contains(&("C:\\p\\x.py", None)));
        assert!(!paths.iter().any(|(p, _)| p.contains("x.io")));
    }
}
