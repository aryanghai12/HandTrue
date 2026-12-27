//! The test, build and lint runs of one epoch, each with the two facts its row
//! does not hold: where it ran, and how many tests it ran.
//!
//! `npm test` in `web/` and `npm test` in `api/` are two checks. Until this
//! module they were one, and a pass of the second was shown as the first one
//! fixed. Both facts are read from the event the row came from, which the log
//! never drops, so they hold for what was recorded before too (D179).

use crate::commands::{self, classify, ungrouped};
use crate::event::{limits, Payload};
use crate::model::{CommandKind, Outcome};
use crate::paths;
use crate::runner::{self, Counts};
use crate::shell::{command_words, exe_basename, split_subcommands};
use crate::testids::{self, TestRun};
use rusqlite::{params, Connection};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Run {
    pub id: i64,
    pub kind: CommandKind,
    pub signature: String,
    pub command: String,
    pub outcome: Outcome,
    pub exit_code: Option<i64>,
    pub excerpt: String,
    /// The files a failure named, as JSON (`commands.mentioned_paths`).
    pub mentions: Option<String>,
    pub ts_ms: i64,
    /// The directory it ran in, relative to the project (`""`), or absolute
    /// when outside. What the line says where it is not known (`$DIR`).
    pub dir: String,
    pub counts: Option<Counts>,
    /// How its command line reads, for a test run.
    pub test: Option<TestRun>,
}

/// The runs of one epoch, oldest first.
pub fn load(
    conn: &Connection,
    session_id: &str,
    epoch: i64,
    root: Option<&Path>,
) -> rusqlite::Result<Vec<Run>> {
    let root = root.map(|r| r.to_string_lossy().into_owned());
    conn.prepare_cached(
        "SELECT c.id, c.kind, c.signature, c.command_text, c.outcome, c.exit_code, \
                COALESCE(c.excerpt, ''), c.mentioned_paths, c.ts_ms, e.payload, e.hook_event, \
                (SELECT p.payload FROM events p WHERE p.session_id = e.session_id \
                 AND p.tool_use_id = e.tool_use_id AND p.hook_event = 'PreToolUse' \
                 ORDER BY p.id LIMIT 1) \
         FROM commands c LEFT JOIN events e ON e.id = c.event_id \
         WHERE c.session_id = ?1 AND c.epoch = ?2 AND c.kind IN ('test', 'build', 'lint') \
         ORDER BY c.ts_ms, c.id",
    )?
    .query_map(params![session_id, epoch], |r| {
        let kind = CommandKind::parse(&r.get::<_, String>(1)?).unwrap_or(CommandKind::Other);
        let stored: String = r.get(2)?;
        let command: String = r.get(3)?;
        let payload: Option<String> = r.get(9)?;
        let failure = r.get::<_, Option<String>>(10)?.as_deref()
            == Some(crate::model::hook_event::POST_TOOL_USE_FAILURE);
        let before: Option<String> = r.get(11)?;
        let payload = payload.map(|p| Payload::from_json(&p)).unwrap_or_default();
        let started = before.and_then(|p| Payload::from_json(&p).cwd);
        let dir = place(
            &command,
            kind,
            started.as_deref(),
            payload.cwd.as_deref(),
            root.as_deref(),
        );
        let test = testids::test_run(&command).filter(|_| kind == CommandKind::Test);
        let counts = (kind == CommandKind::Test)
            .then(|| {
                let output = commands::stored_output(&payload, failure).1;
                // Shortened somewhere on its way here: its beginning is gone.
                let cut = output.len() >= limits::ERROR.min(limits::OUTPUT_TAIL / 2);
                runner::counts_of(&output, &command, &runner::line(&command, kind), cut)
            })
            .flatten();
        Ok(Run {
            id: r.get(0)?,
            kind,
            // Again, for rows an older build wrote with redirections.
            signature: match stored.split_once(':') {
                Some((_, ran)) => commands::signature(kind, ran),
                None => stored,
            },
            command,
            outcome: Outcome::parse(&r.get::<_, String>(4)?).unwrap_or(Outcome::Unknown),
            exit_code: r.get(5)?,
            excerpt: r.get(6)?,
            mentions: r.get(7)?,
            ts_ms: r.get(8)?,
            dir,
            counts,
            test,
        })
    })?
    .collect()
}

impl Run {
    /// The same command in the same directory.
    pub fn repeats(&self, other: &Run) -> bool {
        self.signature == other.signature && self.dir == other.dir
    }

    fn after(&self, other: &Run) -> bool {
        (self.ts_ms, self.id) > (other.ts_ms, other.id)
    }

    /// Whether this failure was cleared by one of `runs`: a later pass of the
    /// same command in the same directory, or of one that ran the same tests
    /// there ([`testids::run_covers`]).
    pub fn cleared(&self, runs: &[Run]) -> bool {
        let ids = testids::failing_tests(&self.excerpt.lines().collect::<Vec<_>>());
        // The excerpt is short: more tests may have failed than it names.
        let all_named = !ids.is_empty()
            && self
                .counts
                .is_none_or(|c| u64::try_from(ids.len()).is_ok_and(|n| n >= c.failed));
        runs.iter()
            .filter(|p| p.outcome == Outcome::Pass && p.after(self) && p.dir == self.dir)
            .any(|p| {
                if p.signature == self.signature {
                    return true;
                }
                let (Some(pass), Some(failed)) = (&p.test, &self.test) else {
                    return false;
                };
                testids::run_covers(pass, failed, None)
                    || (all_named
                        && ids
                            .iter()
                            .all(|t| testids::run_covers(pass, failed, Some(&t.id))))
            })
    }
}

/// How often `sub` closes a bracket that an earlier part of the line opened.
fn closes(sub: &str) -> usize {
    let (mut depth, mut closed, mut quote, mut escaped) = (0u32, 0, None, false);
    for c in sub.trim_start_matches(['(', ' ']).chars() {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match (quote, c) {
            (None | Some('"'), '\\') => escaped = true,
            (Some(q), _) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => closed += 1,
            (None, ')') => depth -= 1,
            _ => {}
        }
    }
    closed
}

/// `a/b/../c` as `a/c`; `..` that lead out of it stay in front.
fn tidy(path: &str) -> String {
    let lead = if path.starts_with('/') { "/" } else { "" };
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if out.last().is_some_and(|p| *p != "..") => {
                out.pop();
            }
            ".." if !lead.is_empty() => {}
            p => out.push(p),
        }
    }
    format!("{lead}{}", out.join("/"))
}

fn leads_from_the_top(path: &str) -> bool {
    path.starts_with('~') || paths::is_absolute_str(path)
}

fn join(base: &str, p: &str) -> String {
    let p = paths::to_slash(p);
    if leads_from_the_top(&p) {
        tidy(&p)
    } else {
        tidy(&format!("{base}/{p}"))
            .trim_start_matches(if base.is_empty() { "/" } else { "" })
            .to_string()
    }
}

/// Where the line's run of `kind` starts, and where the line ends up, both as
/// the line spells them from where it started.
fn walk(command: &str, kind: CommandKind, root: Option<&str>) -> (String, String) {
    let (mut at, mut ran) = (String::new(), None);
    let mut groups: Vec<String> = Vec::new();
    let mut pushed: Vec<String> = Vec::new();
    let mut before = String::new();
    for sub in split_subcommands(command) {
        let trimmed = sub.trim_start();
        for c in trimmed.chars() {
            match c {
                '(' => groups.push(at.clone()),
                ' ' => {}
                _ => break,
            }
        }
        let mut words = command_words(&ungrouped(sub));
        while words
            .first()
            .is_some_and(|w| matches!(w.as_str(), "{" | "do" | "then" | "else" | "!"))
        {
            words.remove(0);
        }
        if ran.is_none() && classify(sub).kind == kind {
            ran = Some(at.clone());
        }
        let exe = words.first().map(|w| exe_basename(w)).unwrap_or_default();
        let target = || {
            words[1..]
                .iter()
                .find(|w| !(w.eq_ignore_ascii_case("/d") || (w.starts_with('-') && w.len() > 1)))
                .map(String::as_str)
        };
        let to = match exe.as_str() {
            "cd" | "chdir" | "set-location" | "sl" => Some(match target() {
                None => "~".to_string(),
                Some("-") => before.clone(),
                // The usual way to say "the project".
                Some("$(git rev-parse --show-toplevel)") if root.is_some() => {
                    root.unwrap_or_default().to_string()
                }
                Some(dir) => join(&at, dir),
            }),
            "pushd" | "push-location" => target().map(|dir| {
                pushed.push(at.clone());
                join(&at, dir)
            }),
            "popd" | "pop-location" => pushed.pop(),
            _ => None,
        };
        if let Some(to) = to {
            before = std::mem::replace(&mut at, to);
        }
        for _ in 0..closes(sub) {
            if let Some(outer) = groups.pop() {
                at = outer;
            }
        }
    }
    (ran.unwrap_or_default(), at)
}

/// The directory `command`'s run of `kind` ran in.
///
/// `started` is where the shell stood before the command, known only for some
/// (`PreToolUse`). `reported` is where it stood after: Claude Code's shell
/// keeps a `cd`, except one that leads out of the project, after which it goes
/// back.
fn place(
    command: &str,
    kind: CommandKind,
    started: Option<&str>,
    reported: Option<&str>,
    root: Option<&str>,
) -> String {
    let clean = |p: &str| tidy(&paths::normalize_abs(p));
    let root = root.map(clean);
    let (ran, end) = walk(command, kind, root.as_deref());
    let dir = if leads_from_the_top(&ran) {
        ran
    } else if let Some(start) = started {
        join(&clean(start), &ran)
    } else if let Some(now) = reported.map(clean) {
        from_the_end(&now, &ran, &end)
    } else {
        ran
    };
    match root {
        Some(root) if paths::is_absolute_str(&dir) => {
            match paths::relative_to_root_resolved(&dir, &root).as_str() {
                "." => String::new(),
                rel => rel.to_string(),
            }
        }
        _ => dir,
    }
}

/// The directory `ran`, when the line that led to it and on to `end` left the
/// shell in `now`.
fn from_the_end(now: &str, ran: &str, end: &str) -> String {
    let up = |p: &str| p.split('/').take_while(|c| *c == "..").count();
    let tail: Vec<&str> = end
        .split('/')
        .filter(|c| !matches!(*c, "" | ".."))
        .collect();
    let here: Vec<&str> = now.split('/').collect();
    let moved = !leads_from_the_top(end) && here.ends_with(&tail);
    if !moved || (tail.is_empty() && up(end) == 0) {
        // It went back, or never left: `(cd web && npm test)`.
        return join(now, ran);
    }
    if ran == end {
        return now.to_string();
    }
    // `now` without the names in `end` is the start, or as many levels above
    // it as `end` climbs.
    let base = here[..here.len() - tail.len()].join("/");
    let climbed = up(end);
    if up(ran) < climbed {
        return join(now, ran);
    }
    let rest: Vec<&str> = ran.split('/').skip(climbed).collect();
    join(&base, &rest.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(command: &str, reported: &str) -> String {
        place(command, CommandKind::Test, None, Some(reported), Some("/r"))
    }

    #[test]
    fn a_run_belongs_to_the_directory_it_ran_in() {
        for (command, reported, want) in [
            ("npm test", "/r", ""),
            ("npm test", "/r/web", "web"),
            ("cd web && npm test", "/r/web", "web"),
            ("cd ./web/ && npm test", "/r/web", "web"),
            ("cd ../api && npm test", "/r/api", "api"),
            ("cd .. && npm test", "/r", ""),
            ("cd /r/web && npm test", "/r/web", "web"),
            ("cd /r && npm test", "/r", ""),
            ("cd /elsewhere/x && npm test", "/r", "/elsewhere/x"),
            (
                "cd \"$(git rev-parse --show-toplevel)\" && npm test",
                "/r",
                "",
            ),
            // In a shell of its own, the `cd` does not last.
            ("(cd web && npm test)", "/r", "web"),
            ("(cd web && npm run build); npm test", "/r", ""),
            ("(cd web && npm test) > out.txt 2>&1", "/r", "web"),
            ("pushd web && npm test; popd", "/r", "web"),
            ("cd web && npm test; cd ..", "/r", "web"),
            ("cd web && npm test && cd ../api", "/r/api", "web"),
            ("cd web && npm test && cd -", "/r", "web"),
            ("cd web; npm test | tail -5", "/r/web", "web"),
            ("{ cd web; npm test; }", "/r/web", "web"),
            ("npm test && cd web", "/r/web", ""),
            // What it does not spell out is kept as written.
            ("cd $WEB && npm test", "/r", "$WEB"),
            ("cd ~/x && npm test", "/r", "~/x"),
        ] {
            assert_eq!(at(command, reported), want, "{command}");
        }
        // Where it started is known.
        assert_eq!(
            place(
                "cd web && npm test",
                CommandKind::Test,
                Some("/r/web"),
                Some("/r/web/web"),
                Some("/r")
            ),
            "web/web"
        );
        assert_eq!(place("npm test", CommandKind::Test, None, None, None), "");
    }

    #[test]
    fn windows_paths_are_the_same_directories() {
        let at = |command: &str, reported: &str| {
            place(
                command,
                CommandKind::Test,
                None,
                Some(reported),
                Some("C:\\r"),
            )
        };
        assert_eq!(at("cd web && npm test", "C:\\r\\web"), "web");
        assert_eq!(at("npm test", "c:\\r"), "");
    }
}
