//! Which workspace files changed after a moment in time, read from the files
//! themselves.
//!
//! A check is only as good as the files it ran on, and an agent changes files
//! through the shell as often as through its edit tools (`sed -i`, a script, a
//! generator), which no recorded edit shows. So "changed since" is asked of
//! the disk: a file counts when its modification time -- or, on Unix, the time
//! its metadata last changed, which `cp -p` and `tar` cannot set back -- is
//! later than the check (DECISIONS D158).
//!
//! What this cannot see is stated rather than guessed: a walk that ran out of
//! time is [`Changes::complete`]` == false`, and nothing built on it may say
//! "no changes".

use ignore::{WalkBuilder, WalkState};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A file that changed, and when, in epoch ms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// Relative to the root, `/`-separated.
    pub path: String,
    pub ms: i64,
}

/// Files changed after `since_ms`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub since_ms: i64,
    /// Sorted by path.
    pub files: Vec<Changed>,
    /// Every file was looked at.
    pub complete: bool,
}

impl Changes {
    /// A result that says nothing either way.
    pub fn unknown() -> Changes {
        Changes {
            since_ms: i64::MAX,
            ..Default::default()
        }
    }

    /// The paths changed after `ts_ms`, or `None` when that was not fully
    /// checked and nothing was found.
    pub fn after(&self, ts_ms: i64) -> Option<Vec<&str>> {
        let known = self.complete && ts_ms >= self.since_ms;
        let found: Vec<&str> = self
            .files
            .iter()
            .filter(|f| f.ms > ts_ms)
            .map(|f| f.path.as_str())
            .collect();
        (known || !found.is_empty()).then_some(found)
    }
}

/// Directories never looked into, whether or not they are ignored: installed
/// or generated content, and Velra's own.
const SKIPPED: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".jj",
    ".velra",
    ".venv",
    "node_modules",
    "bower_components",
    "site-packages",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".gradle",
];

/// Most files reported. Past this the exact list serves nobody.
const FILES_MAX: usize = 2_000;

fn ms(t: std::io::Result<SystemTime>) -> i64 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// When a file last changed, in epoch ms.
pub fn changed_ms(meta: &std::fs::Metadata) -> i64 {
    let modified = ms(meta.modified());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        modified.max(meta.ctime() * 1000 + meta.ctime_nsec() / 1_000_000)
    }
    #[cfg(not(unix))]
    {
        // A copied file keeps its modification time and gets a new creation
        // time.
        modified.max(ms(meta.created()))
    }
}

/// The files under `root` that changed after `since_ms`. Files Git ignores are
/// left out: a test run writes its caches and reports, and those are not the
/// work. Stops at `deadline`.
pub fn since(root: &Path, since_ms: i64, deadline: Option<Instant>) -> Changes {
    let found: Mutex<Vec<Changed>> = Mutex::new(Vec::new());
    let complete = AtomicBool::new(root.is_dir());
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
    WalkBuilder::new(root)
        .hidden(false)
        .ignore(false)
        .require_git(false)
        .follow_links(false)
        .threads(threads)
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && SKIPPED.iter().any(|d| e.file_name() == *d))
        })
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if deadline.is_some_and(|d| Instant::now() >= d) {
                    complete.store(false, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                // An entry that cannot be read may be a changed one.
                let Ok(entry) = entry else {
                    complete.store(false, Ordering::Relaxed);
                    return WalkState::Continue;
                };
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                let Ok(meta) = entry.metadata() else {
                    return WalkState::Continue;
                };
                let at = changed_ms(&meta);
                if at <= since_ms {
                    return WalkState::Continue;
                }
                let Ok(rel) = entry.path().strip_prefix(root) else {
                    return WalkState::Continue;
                };
                let path = crate::paths::to_slash(&rel.to_string_lossy());
                let mut found = found.lock().unwrap_or_else(|e| e.into_inner());
                if found.len() >= FILES_MAX {
                    complete.store(false, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                found.push(Changed { path, ms: at });
                WalkState::Continue
            })
        });
    let mut files = found.into_inner().unwrap_or_else(|e| e.into_inner());
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Changes {
        since_ms,
        files,
        complete: complete.into_inner(),
    }
}

/// Whether a path is prose rather than something a check could cover.
pub fn is_doc(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    [".md", ".mdx", ".rst", ".adoc", ".markdown"]
        .iter()
        .any(|e| lower.ends_with(e))
        || matches!(
            lower.as_str(),
            "license" | "changelog" | "notice" | "authors"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn write(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, rel).unwrap();
    }

    fn tick() -> i64 {
        std::thread::sleep(Duration::from_millis(30));
        let now = crate::time::now_ms();
        std::thread::sleep(Duration::from_millis(30));
        now
    }

    #[test]
    fn finds_what_changed_however_it_changed() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for f in ["src/a.py", "src/b.py", "old.py", "node_modules/x/i.js"] {
            write(root, f);
        }
        std::fs::write(root.join(".gitignore"), "*.log\nbuild/\n").unwrap();
        let t = tick();
        assert_eq!(since(root, t, None).after(t), Some(vec![]));

        write(root, "src/a.py");
        write(root, "src/new.py");
        write(root, "run.log");
        write(root, "build/out.py");
        write(root, "node_modules/x/i.js");
        write(root, ".velra/STATE.md");
        // A copy that keeps the old modification time is still a change.
        let old = std::fs::metadata(root.join("old.py"))
            .unwrap()
            .modified()
            .unwrap();
        std::fs::remove_file(root.join("old.py")).unwrap();
        write(root, "old.py");
        std::fs::File::options()
            .write(true)
            .open(root.join("old.py"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        let c = since(root, t, None);
        assert!(c.complete);
        let mut want = vec!["src/a.py", "src/new.py"];
        if cfg!(unix) {
            want.insert(0, "old.py");
        }
        assert_eq!(c.after(t), Some(want));
        assert_eq!(c.after(tick()), Some(vec![]));
    }

    #[test]
    fn an_unfinished_walk_never_says_nothing_changed() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.py");
        let past = Instant::now() - Duration::from_millis(1);
        let c = since(d.path(), 0, Some(past));
        assert!(!c.complete);
        assert_eq!(c.after(0), None);
        assert_eq!(Changes::unknown().after(5), None);
        assert_eq!(since(&d.path().join("gone"), 0, None).after(0), None);
        // Asked about a time before the one it looked from.
        let c = since(d.path(), i64::MAX - 1, None);
        assert_eq!(c.after(0), None);
    }
}
