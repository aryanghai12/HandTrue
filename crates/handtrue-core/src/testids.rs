//! Exact test identifiers: which tests a run reported as failing, and whether a
//! later passing run covered them. All pure.
//!
//! A command's outcome belongs to the *command*. What a session continues from
//! is usually a *test*: `tests/test_reconcile.py::test_march_window_totals`,
//! not "`pytest -q` failed". Before this module the ledger kept test names only
//! as lines of a failure excerpt, so they were handed over only while the
//! renderer could afford excerpt lines, and a test that failed and was then
//! fixed vanished entirely once a newer run of the same command failed on
//! something else. The v0.1.2 Token-Burn qualification lost the target test of
//! all four of its restores that way (see DECISIONS.md, D64).
//!
//! Nothing here reads the database. The snapshot feeds it stored excerpts and
//! command lines, which is why the parsing is deliberately literal: it
//! recognises the summary line each common runner prints for a failed test and
//! nothing else.

use crate::commands::{classify, package_script, runs_script, without_redirections};
use crate::model::CommandKind;
use crate::paths::to_slash;
use crate::shell::{command_words, exe_basename};
use crate::text::truncate_chars;

/// Longest identifier kept. Real ones are far shorter; this only bounds junk.
const ID_MAX_CHARS: usize = 200;
/// Longest one-line reason kept from the runner's summary line.
const DETAIL_MAX_CHARS: usize = 120;

/// One test a runner reported as failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailingTest {
    /// The identifier exactly as the runner printed it (slashes normalised).
    pub id: String,
    /// The runner's own one-line reason, when the summary line carries one.
    pub detail: Option<String>,
}

fn clean_id(raw: &str) -> Option<String> {
    let id = raw.trim().trim_end_matches([':', ',']);
    if id.is_empty() || id.chars().count() > ID_MAX_CHARS {
        return None;
    }
    Some(to_slash(id))
}

fn clean_detail(raw: &str) -> Option<String> {
    let d = raw.trim();
    (!d.is_empty()).then(|| truncate_chars(d, DETAIL_MAX_CHARS).into_owned())
}

/// pytest: `FAILED <nodeid> - <reason>` / `ERROR <nodeid>` in the short summary,
/// or `<nodeid> FAILED [ 33%]` in verbose output.
fn pytest(line: &str) -> Option<FailingTest> {
    for prefix in ["FAILED ", "ERROR "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            let (id, detail) = match rest.split_once(" - ") {
                Some((id, d)) => (id, clean_detail(d)),
                None => (rest, None),
            };
            let id = id.trim();
            let looks_like_node =
                id.contains("::") || id.contains('/') || id.contains('\\') || id.ends_with(".py");
            if looks_like_node && !id.contains(' ') {
                return Some(FailingTest {
                    id: clean_id(id)?,
                    detail,
                });
            }
        }
    }
    let (id, rest) = line.split_once(' ')?;
    if id.contains("::") && rest.trim_start().starts_with("FAILED") {
        return Some(FailingTest {
            id: clean_id(id)?,
            detail: None,
        });
    }
    None
}

/// cargo test: `test <path> ... FAILED`.
fn cargo(line: &str) -> Option<FailingTest> {
    let rest = line.strip_prefix("test ")?;
    let id = rest.strip_suffix("... FAILED")?.trim();
    (!id.is_empty() && !id.contains(' ')).then(|| FailingTest {
        id: id.to_string(),
        detail: None,
    })
}

/// go test: `--- FAIL: TestName (0.00s)`.
fn go(line: &str) -> Option<FailingTest> {
    let rest = line.strip_prefix("--- FAIL: ")?;
    let id = rest.split_whitespace().next()?;
    Some(FailingTest {
        id: clean_id(id)?,
        detail: None,
    })
}

/// unittest: `FAIL: test_x (pkg.mod.Class.test_x)` / `ERROR: ...`.
fn unittest(line: &str) -> Option<FailingTest> {
    let rest = line
        .strip_prefix("FAIL: ")
        .or_else(|| line.strip_prefix("ERROR: "))?;
    let (name, qualified) = match rest.split_once(" (") {
        Some((n, q)) => (n.trim(), q.trim_end_matches(')').trim()),
        None => (rest.trim(), ""),
    };
    let id = if qualified.contains('.') && !qualified.contains(' ') {
        qualified
    } else {
        name
    };
    (!id.is_empty() && !id.contains(' ')).then(|| FailingTest {
        id: id.to_string(),
        detail: None,
    })
}

/// jest / vitest: `✕ name (3 ms)` or `× name`.
fn jest(line: &str) -> Option<FailingTest> {
    let rest = line
        .strip_prefix('\u{2715}')
        .or_else(|| line.strip_prefix('\u{00d7}'))?
        .trim();
    let name = match rest.rsplit_once(" (") {
        Some((n, t)) if t.ends_with("ms)") || t.ends_with(" s)") => n,
        _ => rest,
    };
    Some(FailingTest {
        id: truncate_chars(name.trim(), ID_MAX_CHARS).into_owned(),
        detail: None,
    })
    .filter(|t| !t.id.is_empty())
}

/// rspec: `rspec ./spec/x_spec.rb:12 # description`.
fn rspec(line: &str) -> Option<FailingTest> {
    let rest = line.strip_prefix("rspec ")?;
    let (loc, desc) = match rest.split_once(" # ") {
        Some((l, d)) => (l, clean_detail(d)),
        None => (rest, None),
    };
    let loc = loc.trim().trim_start_matches("./");
    loc.contains(':').then(|| FailingTest {
        id: to_slash(loc),
        detail: desc,
    })
}

/// dotnet test: `Failed Namespace.Class.Method [12 ms]`.
fn dotnet(line: &str) -> Option<FailingTest> {
    let rest = line.strip_prefix("Failed ")?;
    let id = rest.split(" [").next()?.trim();
    (id.contains('.') && !id.contains(' ')).then(|| FailingTest {
        id: id.to_string(),
        detail: None,
    })
}

/// Every failing test named in `lines`, in order of first appearance, without
/// duplicates. A later line naming the same test only fills in a missing
/// detail.
pub fn failing_tests<S: AsRef<str>>(lines: &[S]) -> Vec<FailingTest> {
    let mut out: Vec<FailingTest> = Vec::new();
    for line in lines {
        let line = line.as_ref().trim();
        let parsed = pytest(line)
            .or_else(|| cargo(line))
            .or_else(|| go(line))
            .or_else(|| unittest(line))
            .or_else(|| jest(line))
            .or_else(|| rspec(line))
            .or_else(|| dotnet(line));
        let Some(t) = parsed else { continue };
        match out.iter_mut().find(|o| o.id == t.id) {
            Some(existing) => {
                if existing.detail.is_none() {
                    existing.detail = t.detail;
                }
            }
            None => out.push(t),
        }
    }
    out
}

/// What a flag does to the set of tests a run executes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Nothing: how the run prints, how fast it goes, when it gives up.
    Neutral,
    /// Keeps the tests whose name holds the value (`-k retry`).
    Selects,
    /// Leaves tests out in a way their names do not show (`--lib`,
    /// `--ignore=tests/a.py`).
    Narrows,
    /// Adds tests a run without it leaves out (`--workspace`).
    Widens,
}

/// Runners that share a set of flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Pytest,
    Cargo,
    Go,
    Js,
    /// Runners whose positional arguments are targets, not test selections.
    Target,
    Other,
}

fn family(runner: &str) -> Family {
    match runner.split(' ').next().unwrap_or("") {
        "pytest" => Family::Pytest,
        "cargo" => Family::Cargo,
        "go" => Family::Go,
        "npm" | "pnpm" | "yarn" | "bun" | "deno" | "jest" | "vitest" | "mocha" | "node"
        | "playwright" | "cypress" => Family::Js,
        "make" | "just" | "mvn" | "mvnw" | "gradle" | "gradlew" | "tox" | "nox" | "ctest"
        | "bazel" | "bazelisk" => Family::Target,
        _ => Family::Other,
    }
}

/// What `flag` does, and whether the next word is its value. `None` for a
/// flag this table does not know, which is then never taken to be harmless.
fn flag_role(family: Family, runner: &str, flag: &str) -> Option<(Role, bool)> {
    use Role::*;
    let listed = |role, value, flags: &[&str]| flags.contains(&flag).then_some((role, value));
    let own = match family {
        Family::Pytest => {
            // `-x`, `-xvs`, `-rA`, `-n4`.
            let short = |set: &str| {
                flag.strip_prefix('-')
                    .is_some_and(|f| !f.is_empty() && f.chars().all(|c| set.contains(c)))
            };
            if short("qvxsl")
                || (flag.starts_with("-r") && flag.len() <= 5)
                || (flag.starts_with("-n") && flag.len() > 2)
                || flag.starts_with("--cov")
            {
                return Some((Neutral, flag == "--cov-report"));
            }
            listed(
                Neutral,
                false,
                &[
                    "--exitfirst",
                    "--no-header",
                    "--no-summary",
                    "--no-cov",
                    "--showlocals",
                    "--disable-warnings",
                    "--disable-pytest-warnings",
                    "--strict",
                    "--strict-markers",
                    "--strict-config",
                    "--ff",
                    "--failed-first",
                    "--nf",
                    "--new-first",
                    "--cache-clear",
                    "--full-trace",
                    "--forked",
                ],
            )
            .or_else(|| {
                listed(
                    Neutral,
                    true,
                    &[
                        "-n",
                        "-p",
                        "-r",
                        "-W",
                        "--numprocesses",
                        "--maxfail",
                        "--tb",
                        "--durations",
                        "--durations-min",
                        "--timeout",
                        "--junitxml",
                        "--junit-xml",
                        "--dist",
                        "--capture",
                        "--show-capture",
                        "--log-level",
                        "--log-cli-level",
                        "--basetemp",
                        "--verbosity",
                    ],
                )
            })
            .or_else(|| listed(Selects, true, &["-k"]))
            .or_else(|| {
                listed(
                    Narrows,
                    false,
                    &["--lf", "--last-failed", "--sw", "--stepwise"],
                )
            })
            .or_else(|| {
                listed(
                    Narrows,
                    true,
                    &["-m", "--deselect", "--ignore", "--ignore-glob"],
                )
            })
            .or_else(|| listed(Widens, false, &["--doctest-modules"]))
        }
        Family::Cargo => {
            if flag.starts_with("-j") {
                return Some((Neutral, flag == "-j"));
            }
            listed(
                Neutral,
                false,
                &[
                    "--release",
                    "-r",
                    "--locked",
                    "--offline",
                    "--frozen",
                    "--no-fail-fast",
                    "--nocapture",
                    "--no-capture",
                    "--show-output",
                    "--keep-going",
                ],
            )
            .or_else(|| {
                listed(
                    Neutral,
                    true,
                    &[
                        "--jobs",
                        "--test-threads",
                        "--target-dir",
                        "--message-format",
                        "--format",
                        "--profile",
                        "--cargo-profile",
                    ],
                )
            })
            .or_else(|| {
                listed(
                    Widens,
                    false,
                    &[
                        "--workspace",
                        "--all",
                        "--all-features",
                        "--include-ignored",
                    ],
                )
            })
            .or_else(|| listed(Widens, true, &["--features", "-F"]))
            .or_else(|| {
                listed(
                    Narrows,
                    false,
                    &[
                        "--lib",
                        "--bins",
                        "--examples",
                        "--tests",
                        "--benches",
                        "--doc",
                        // Every target, and so no doctests.
                        "--all-targets",
                        "--ignored",
                        "--exact",
                    ],
                )
            })
            .or_else(|| {
                listed(
                    Narrows,
                    true,
                    &[
                        "--bin",
                        "--test",
                        "--example",
                        "--bench",
                        "-p",
                        "--package",
                        "--exclude",
                        "--skip",
                        "-E",
                        "--filter-expr",
                    ],
                )
            })
        }
        Family::Go => listed(
            Neutral,
            false,
            &[
                "-race",
                "-cover",
                "-failfast",
                "-json",
                "-a",
                "-x",
                "-trimpath",
            ],
        )
        .or_else(|| {
            listed(
                Neutral,
                true,
                &[
                    "-count",
                    "-timeout",
                    "-parallel",
                    "-p",
                    "-cpu",
                    "-vet",
                    "-covermode",
                    "-coverprofile",
                    "-coverpkg",
                    "-shuffle",
                ],
            )
        })
        .or_else(|| listed(Selects, true, &["-run", "--run"]))
        .or_else(|| listed(Narrows, false, &["-short"]))
        .or_else(|| listed(Narrows, true, &["-skip"]))
        .or_else(|| listed(Widens, true, &["-tags"])),
        Family::Js => {
            let mocha = runner == "mocha";
            listed(
                Neutral,
                false,
                &[
                    "--ci",
                    "--coverage",
                    "--no-coverage",
                    "--runInBand",
                    "--bail",
                    "-b",
                    "--forceExit",
                    "--detectOpenHandles",
                    "--no-cache",
                    "--passWithNoTests",
                    "--watch",
                    "--watchAll",
                    "--no-watch",
                    "--if-present",
                    "--exit",
                    "--headless",
                    "--test",
                    "-s",
                ],
            )
            .or_else(|| (flag == "-i" && !mocha).then_some((Neutral, false)))
            .or_else(|| (flag == "--run" && runner != "bun test").then_some((Neutral, false)))
            .or_else(|| {
                listed(
                    Neutral,
                    true,
                    &[
                        "--maxWorkers",
                        "--testTimeout",
                        "--workers",
                        "--timeout",
                        "--retries",
                        "--test-reporter",
                        "--test-concurrency",
                    ],
                )
            })
            .or_else(|| {
                listed(
                    Selects,
                    true,
                    &[
                        "-t",
                        "--testNamePattern",
                        "--grep",
                        "-g",
                        "--test-name-pattern",
                    ],
                )
            })
            .or_else(|| {
                listed(
                    Narrows,
                    true,
                    &[
                        "--testPathPattern",
                        "--testPathPatterns",
                        "--testPathIgnorePatterns",
                        "--exclude",
                        "--shard",
                        "--project",
                        "--selectProjects",
                        "--changedSince",
                    ],
                )
            })
            .or_else(|| {
                listed(
                    Narrows,
                    false,
                    &[
                        "--onlyChanged",
                        "-o",
                        "--changed",
                        "--onlyFailures",
                        "--last-failed",
                        "--findRelatedTests",
                    ],
                )
            })
        }
        Family::Target => {
            if flag.starts_with("-j") || (flag.starts_with("-T") && runner.starts_with("mvn")) {
                return Some((Neutral, flag.len() == 2));
            }
            if flag.starts_with("-Dtest") {
                return Some((Selects, false));
            }
            listed(
                Neutral,
                false,
                &[
                    "--keep-going",
                    "--no-print-directory",
                    "-B",
                    "-ntp",
                    "--batch-mode",
                    "--info",
                    "--stacktrace",
                    "--no-daemon",
                    "--parallel",
                    "--continue",
                    "--rerun-tasks",
                    "--console",
                    "--output-on-failure",
                    "-s",
                ],
            )
            .or_else(|| (flag == "-k" && runner == "make").then_some((Neutral, false)))
            .or_else(|| listed(Selects, true, &["--tests", "-R"]))
            .or_else(|| listed(Narrows, true, &["-E", "-L", "-LE", "-pl", "-x", "-e"]))
        }
        Family::Other => listed(
            Neutral,
            false,
            &[
                "--no-build",
                "--no-restore",
                "--nologo",
                "--trace",
                "--failfast",
            ],
        )
        .or_else(|| listed(Selects, true, &["--filter", "-k", "-e"]))
        .or_else(|| listed(Narrows, true, &["--exclude-group", "--exclude", "--tag"])),
    };
    own.or_else(|| {
        (matches!(
            flag,
            "-q" | "--quiet" | "-v" | "-vv" | "-vvv" | "--verbose" | "--silent" | "--no-color"
        ) || flag.starts_with("--color")
            || flag.starts_with("--reporter"))
        .then_some((Neutral, false))
    })
}

/// How a test command line reads: which runner, and what it selected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestRun {
    /// Runner identity, stable across flags: `pytest`, `cargo test`, `npm test`.
    pub runner: String,
    /// Positional arguments after the runner (paths, name filters, packages).
    pub positionals: Vec<String>,
    /// `(flag, value)` for every flag that selects tests by name.
    pub selections: Vec<(String, Option<String>)>,
    /// Flags that leave tests out, with their values.
    narrows: Vec<String>,
    /// Flags that add tests, with their values.
    widens: Vec<String>,
    /// Flags and targets nothing here knows.
    unknown: Vec<String>,
}

/// Reads a test command line. `None` when it is not a test command.
pub fn test_run(command: &str) -> Option<TestRun> {
    let classified = classify(command);
    if classified.kind != CommandKind::Test {
        return None;
    }
    let mut words = without_redirections(command_words(&classified.subcommand));
    let mut w0 = exe_basename(words.first()?);
    // `cargo +nightly test`, `python3.12 -m pytest`: the same runners.
    if w0 == "cargo" && words.get(1).is_some_and(|w| w.starts_with('+')) {
        words.remove(1);
    }
    if w0.starts_with("python3.") {
        w0 = "python3".to_string();
    }
    let arg = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    let (runner, start) = match w0.as_str() {
        "python" | "python3" | "py" if arg(1) == "-m" => (arg(2).to_string(), 3),
        "python" | "python3" | "py" => ("manage.py test".to_string(), 3),
        "py.test" => ("pytest".to_string(), 1),
        "npm" | "pnpm" | "yarn" | "bun" => {
            let (at, script) = package_script(&words)?;
            let script = script.to_string();
            // `bun test` is Bun's own runner; `bun run test` is a script.
            let own = w0 == "bun" && !runs_script(&words[1..at]);
            let runner = match script.as_str() {
                "test" | "t" if w0 != "bun" || own => format!("{w0} test"),
                s => format!("{w0} run {s}"),
            };
            // `npm --prefix web test`: the flags before the script count.
            words.remove(at);
            words.retain(|w| w != "run" && w != "run-script");
            (runner, 1)
        }
        "deno" | "dotnet" | "swift" | "mix" | "rails" | "go" | "playwright" | "cypress"
        | "flutter" | "dart" | "bazel" | "bazelisk" => (format!("{w0} {}", arg(1)), 2),
        "cargo" if arg(1) == "nextest" => ("cargo nextest".to_string(), 3),
        "cargo" => (format!("cargo {}", arg(1)), 2),
        "vitest" if matches!(arg(1), "run" | "watch") => (w0.clone(), 2),
        _ => (w0.clone(), 1),
    };
    let family = family(&runner);
    let mut run = TestRun {
        runner,
        positionals: Vec::new(),
        selections: Vec::new(),
        narrows: Vec::new(),
        widens: Vec::new(),
        unknown: Vec::new(),
    };
    let mut i = start;
    while i < words.len() {
        let w = words[i].as_str();
        i += 1;
        if w == "--" || w == "&" {
            continue;
        }
        if !w.starts_with('-') {
            if family != Family::Target {
                run.positionals.push(w.to_string());
            } else if !matches!(w, "test" | "clean") {
                run.unknown.push(w.to_string());
            }
            continue;
        }
        let (flag, inline) = match w.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (w, None),
        };
        let Some((role, takes_value)) = flag_role(family, &run.runner, flag) else {
            run.unknown.push(w.to_string());
            continue;
        };
        let value = match inline {
            Some(v) => Some(v),
            None if takes_value && i < words.len() => {
                i += 1;
                Some(words[i - 1].clone())
            }
            None => None,
        };
        let written = || match &value {
            Some(v) => format!("{flag}={v}"),
            None => flag.to_string(),
        };
        match role {
            Role::Neutral => {}
            Role::Selects => run.selections.push((flag.to_string(), value)),
            Role::Narrows => run.narrows.push(written()),
            Role::Widens => run.widens.push(written()),
        }
    }
    run.unknown.sort();
    Some(run)
}

fn norm_selector(p: &str) -> String {
    let p = to_slash(p.trim_matches(['"', '\'']));
    let p = p.strip_prefix("./").unwrap_or(&p).to_string();
    p.trim_end_matches('/').to_string()
}

/// Whether a *passing* run ran what `failed` ran in the same directory: test
/// `id`, which `failed` reported, or, without one, everything.
///
/// The rule is literal and errs towards "not covered". The run must use the
/// same runner, and it may not leave out more than the failing one did: a flag
/// that narrows a run has to be on both, one that widens it may not be missing,
/// and one nothing here knows has to be on both. It must then select nothing
/// (the whole suite passed), or everything the failing run selected, or the
/// test itself: its name, its file, a directory above it, or a filter its name
/// holds. When coverage cannot be read off the command line the test keeps its
/// last observed state, which is shown with the time it was observed.
pub fn run_covers(pass: &TestRun, failed: &TestRun, id: Option<&str>) -> bool {
    let within = |a: &[String], b: &[String]| a.iter().all(|x| b.contains(x));
    if pass.runner != failed.runner
        || pass.unknown != failed.unknown
        || !within(&pass.narrows, &failed.narrows)
        || !within(&failed.widens, &pass.widens)
    {
        return false;
    }
    // A package named with `-p` may lie outside what a plain run covers.
    let one_package = |f: &String| f.starts_with("-p=") || f.starts_with("--package=");
    if failed.runner.starts_with("cargo")
        && failed
            .narrows
            .iter()
            .any(|f| one_package(f) && !pass.narrows.contains(f))
        && !pass
            .widens
            .iter()
            .any(|f| f == "--workspace" || f == "--all")
    {
        return false;
    }
    let mut named = false;
    for s in &pass.selections {
        if failed.selections.contains(s) {
            continue;
        }
        match (s.1.as_deref().map(|v| v.trim_matches(['"', '\''])), id) {
            (Some(v), Some(id)) if !v.is_empty() && id.contains(v) => named = true,
            _ => return false,
        }
    }
    let go = pass.runner.starts_with("go ");
    let selected = |run: &TestRun| -> Vec<String> {
        let mut p: Vec<String> = run.positionals.iter().map(|p| norm_selector(p)).collect();
        // `go test` alone is the package in this directory.
        if go && p.is_empty() {
            p.push(".".to_string());
        }
        p
    };
    let (ran, wanted) = (selected(pass), selected(failed));
    let everything = |p: &String| p == "..." || (!go && (p.is_empty() || p == "."));
    if ran.is_empty() || ran.iter().any(everything) || (!wanted.is_empty() && within(&wanted, &ran))
    {
        return true;
    }
    let Some(id) = id else { return false };
    // A Go test's name does not say which package it lives in: only a `-run`
    // that names it can be read as covering it in another.
    if go {
        return named;
    }
    let file = id.split("::").next().unwrap_or(id);
    let name_filters = pass.runner.starts_with("cargo");
    ran.iter().any(|p| {
        if name_filters {
            return id.contains(p.as_str());
        }
        id == p
            || file == p
            || id.starts_with(&format!("{p}::"))
            || file.starts_with(&format!("{p}/"))
    })
}

/// Whether a run *named* test `id` -- its node id, its file, or a filter that
/// matches it -- rather than merely covering it through a directory or the
/// whole suite. A session that keeps running one test by name is working on
/// it; the snapshot uses this to rank tests by focus.
pub fn run_names(run: &TestRun, runner: &str, id: &str) -> bool {
    if run.runner != runner {
        return false;
    }
    let file = id.split("::").next().unwrap_or(id);
    let by_selection = run.selections.iter().any(|(_, v)| {
        v.as_deref()
            .map(|v| v.trim_matches(['"', '\'']))
            .is_some_and(|v| !v.is_empty() && id.contains(v))
    });
    by_selection
        || run.positionals.iter().any(|p| {
            let p = norm_selector(p);
            !p.is_empty()
                && (p == id
                    || p == file
                    || id.starts_with(&format!("{p}::"))
                    || (runner.starts_with("cargo") && id.contains(&p)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(lines: &[&str]) -> Vec<String> {
        failing_tests(lines).into_iter().map(|t| t.id).collect()
    }

    #[test]
    fn parses_each_runner_summary_line() {
        assert_eq!(
            failing_tests(&[
                "FAILED tests/test_reconcile.py::test_march_window_totals - assert 0 == 100"
            ]),
            vec![FailingTest {
                id: "tests/test_reconcile.py::test_march_window_totals".into(),
                detail: Some("assert 0 == 100".into()),
            }]
        );
        assert_eq!(
            ids(&["tests/test_retry.py::test_backoff FAILED   [ 33%]"]),
            ["tests/test_retry.py::test_backoff"]
        );
        assert_eq!(ids(&["ERROR tests/test_io.py"]), ["tests/test_io.py"]);
        assert_eq!(
            ids(&["test parser::tests::rejects_empty ... FAILED"]),
            ["parser::tests::rejects_empty"]
        );
        assert_eq!(ids(&["--- FAIL: TestLogin (0.01s)"]), ["TestLogin"]);
        assert_eq!(
            ids(&["FAIL: test_expiry (auth.tests.TokenTests.test_expiry)"]),
            ["auth.tests.TokenTests.test_expiry"]
        );
        assert_eq!(
            ids(&["\u{2715} rejects an expired token (4 ms)"]),
            ["rejects an expired token"]
        );
        assert_eq!(
            ids(&["rspec ./spec/models/user_spec.rb:12 # User validates email"]),
            ["spec/models/user_spec.rb:12"]
        );
        assert_eq!(
            ids(&["Failed Billing.Tests.InvoiceTests.RoundsHalfEven [12 ms]"]),
            ["Billing.Tests.InvoiceTests.RoundsHalfEven"]
        );
    }

    #[test]
    fn ignores_lines_that_only_look_like_failures() {
        assert!(failing_tests(&[
            "E       assert 0 == 100",
            "tests\\test_reconcile.py:25: AssertionError",
            "FAILED (failures=2)",
            "=== 2 failed, 3 passed in 0.10s ===",
            "test result: FAILED. 2 passed; 1 failed",
            "Error: something broke",
        ])
        .is_empty());
    }

    #[test]
    fn dedupes_and_backfills_detail() {
        let got = failing_tests(&[
            "tests/a.py::test_x FAILED",
            "FAILED tests/a.py::test_x - assert 1 == 2",
        ]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].detail.as_deref(), Some("assert 1 == 2"));
    }

    #[test]
    fn windows_separators_are_normalised() {
        assert_eq!(
            ids(&["FAILED tests\\test_a.py::test_x - boom"]),
            ["tests/test_a.py::test_x"]
        );
    }

    /// Whether `pass` covers test `id`, which a whole run of `runner` reported.
    fn covers(pass: &str, runner: &str, id: &str) -> bool {
        clears(pass, runner, Some(id))
    }

    fn clears(pass: &str, failed: &str, id: Option<&str>) -> bool {
        let run = |c| test_run(c).expect("a test command");
        run_covers(&run(pass), &run(failed), id)
    }

    #[test]
    fn a_run_covers_its_own_file_directory_or_node() {
        let id = "tests/test_retry.py::test_retry_preserves_idempotency_key";
        assert!(covers(
            "python -m pytest tests/test_retry.py -v",
            "pytest",
            id
        ));
        assert!(covers("pytest tests/ -q", "pytest", id));
        assert!(covers("pytest ./tests", "pytest", id));
        assert!(covers(&format!("pytest {id}"), "pytest", id));
        assert!(covers("cd /repo && python -m pytest -q 2>&1", "pytest", id));
        assert!(!covers("pytest tests/test_ledger.py", "pytest", id));
        assert!(!covers(
            "pytest tests/test_retry.py::test_backoff",
            "pytest",
            id
        ));
    }

    #[test]
    fn narrowed_or_foreign_runs_do_not_cover() {
        let id = "tests/test_retry.py::test_retry_preserves_idempotency_key";
        assert!(!covers("pytest -k backoff", "pytest", id));
        assert!(covers("pytest -k idempotency", "pytest", id));
        assert!(!covers("pytest --lf", "pytest", id));
        assert!(!covers("cargo test", "pytest", id));
        assert!(test_run("git status").is_none());
    }

    #[test]
    fn name_filter_runners() {
        assert!(covers(
            "cargo test",
            "cargo test",
            "parser::tests::rejects_empty"
        ));
        assert!(covers(
            "cargo test rejects",
            "cargo test",
            "parser::tests::rejects_empty"
        ));
        assert!(!covers(
            "cargo test lexer",
            "cargo test",
            "parser::tests::rejects_empty"
        ));
        assert!(covers("go test ./...", "go test", "TestLogin"));
        assert!(covers(
            "go test -run TestLogin ./auth",
            "go test",
            "TestLogin"
        ));
        assert!(!covers(
            "go test -run TestLogout ./auth",
            "go test",
            "TestLogin"
        ));
        assert!(!covers("go test ./billing", "go test", "TestLogin"));
    }

    #[test]
    fn naming_is_narrower_than_covering() {
        let id = "tests/test_retry.py::test_key";
        let names = |c: &str| run_names(&test_run(c).expect("test"), "pytest", id);
        assert!(names("pytest tests/test_retry.py"));
        assert!(names(&format!("pytest {id}")));
        assert!(names("pytest -k test_key"));
        assert!(
            !names("pytest tests/"),
            "a directory covers but does not name"
        );
        assert!(
            !names("pytest -q"),
            "the whole suite covers but does not name"
        );
    }

    #[test]
    fn target_runners_ignore_their_targets() {
        assert!(covers("make test", "make test", "anything"));
        assert!(covers("mvn -q test", "mvn test", "anything"));
    }

    #[test]
    fn a_narrower_pass_clears_nothing_it_did_not_run() {
        let id = Some("tests/a.py::t");
        for (pass, failed) in [
            ("pytest --ignore=tests/a.py", "pytest"),
            ("pytest --ignore tests/a.py", "pytest"),
            ("pytest --deselect tests/a.py::t", "pytest"),
            ("pytest -m fast", "pytest"),
            ("pytest --runslow", "pytest"),
            ("pytest", "pytest --runslow"),
        ] {
            assert!(!clears(pass, failed, id), "{pass} / {failed}");
            assert!(!clears(pass, failed, None), "{pass} / {failed}");
        }
        for (pass, failed) in [
            ("cargo test --lib", "cargo test"),
            ("cargo test --test=api", "cargo test"),
            ("cargo test -p core", "cargo test"),
            ("cargo test --package=core", "cargo test"),
            ("cargo test -- --skip keeps", "cargo test"),
            ("cargo test", "cargo test --workspace"),
            ("cargo test", "cargo test --all-features"),
            ("cargo test", "cargo test -p core"),
            ("cargo test --test a", "cargo test --test b"),
        ] {
            assert!(
                !clears(pass, failed, Some("storage::keeps")),
                "{pass} / {failed}"
            );
        }
        for (pass, failed) in [
            ("npm test --workspace=api", "npm test --workspace=web"),
            ("npm test -w api", "npm test -w web"),
            ("npm --prefix api test", "npm --prefix web test"),
            ("npm test", "npm test --workspace=web"),
            ("pnpm --filter api test", "pnpm --filter web test"),
            ("make test SUITE=a", "make test"),
            ("make -C api test", "make -C web test"),
            ("go test", "go test ./..."),
            ("go test .", "go test ./billing"),
            ("npx jest --shard=1/2", "npx jest"),
        ] {
            assert!(!clears(pass, failed, None), "{pass} / {failed}");
        }
    }

    #[test]
    fn the_same_run_spelled_otherwise_clears() {
        for (pass, failed) in [
            ("pytest", "pytest -x --tb=short -q"),
            ("pytest -xvs --tb short -n 4 --no-header", "pytest"),
            ("pytest", "pytest tests/a.py -k retry"),
            ("pytest tests/a.py -v", "python -m pytest tests/a.py"),
            ("pytest tests/a.py tests/b.py", "pytest tests/b.py"),
            ("pytest -m slow -v", "pytest -m slow"),
            ("cargo test --workspace --no-fail-fast -j 4", "cargo test"),
            ("cargo test --workspace", "cargo test -p core keeps"),
            (
                "cargo test --test api -- --nocapture",
                "cargo test --test api",
            ),
            ("cargo test", "cargo test --lib"),
            ("go test ./... -count=1 -race", "go test ./billing"),
            ("npm run test", "npm test"),
            ("npm test 2>&1", "npm test -- tests/a.test.js"),
            ("npx vitest run", "npx vitest run src/a.test.ts"),
            ("npx jest --coverage", "npx jest --runInBand"),
            ("make -j8 test", "make test"),
        ] {
            assert!(clears(pass, failed, None), "{pass} / {failed}");
        }
        assert!(!clears("bun run test", "bun test", None));
    }
}
