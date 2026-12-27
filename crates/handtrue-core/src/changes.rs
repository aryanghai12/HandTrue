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

use crate::hash;
use ignore::{WalkBuilder, WalkState};
use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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

    /// Adds the files that are gone since `since_ms` (see [`look`]).
    pub fn add_gone(
        &mut self,
        conn: &Connection,
        project_id: &str,
        root: &Path,
        deadline: Option<Instant>,
    ) -> rusqlite::Result<()> {
        if !root.is_dir() {
            return Ok(());
        }
        match gone(conn, project_id, root, self.since_ms, deadline)? {
            Some(files) => self.files.extend(files.into_iter().map(|(f, _)| f)),
            None => self.complete = false,
        }
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        self.files.dedup_by(|a, b| a.path == b.path);
        Ok(())
    }

    /// The part of a wider look that is about what changed after `since_ms`.
    pub fn later_than(&self, since_ms: i64) -> Changes {
        let later = |f: &&Changed| f.ms > since_ms;
        let files: Vec<Changed> = self.files.iter().filter(later).cloned().collect();
        let fits = files.len() < FILES_MAX;
        Changes {
            since_ms: since_ms.max(self.since_ms),
            files: files.into_iter().take(FILES_MAX).collect(),
            complete: self.complete && fits,
        }
    }
}

/// Directories never looked into, whether or not they are ignored: installed
/// or generated content, and HandTrue's own.
const SKIPPED: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".jj",
    ".handtrue",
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
/// Most files whose content is remembered.
const ALL_MAX: usize = 20_000;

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

/// What changed under `root` after `since_ms`: the files that are there
/// ([`since`]), and those HandTrue has seen there and that are gone.
pub fn look(
    conn: &Connection,
    project_id: &str,
    root: &Path,
    since_ms: i64,
    deadline: Option<Instant>,
) -> rusqlite::Result<Changes> {
    let mut seen = since(root, since_ms, deadline);
    seen.add_gone(conn, project_id, root, deadline)?;
    Ok(seen)
}

/// The files of [`remember`] that are gone since `since_ms`, and whether that
/// is on record. A deleted file has no time of its own; its directory's last
/// change is the latest it can have been, and what is recorded the first time
/// it is missed. `None` when `deadline` passed first (DECISIONS D178).
fn gone(
    conn: &Connection,
    project_id: &str,
    root: &Path,
    since_ms: i64,
    deadline: Option<Instant>,
) -> rusqlite::Result<Option<Vec<(Changed, bool)>>> {
    let known: Vec<(String, i64, String)> = conn
        .prepare_cached(
            "SELECT path, MAX(changed_ms), content_hash FROM disk_versions \
             WHERE project_id = ?1 GROUP BY path",
        )?
        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // One look per directory: only in one that changed can a file be gone.
    let mut changed: HashMap<PathBuf, i64> = HashMap::new();
    let mut out = Vec::new();
    for (path, at, hash) in known {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Ok(None);
        }
        let recorded = hash == hash::ABSENT;
        let file = root.join(&path);
        let at = if recorded {
            at
        } else {
            let dir = file.parent().unwrap_or(root).to_path_buf();
            let dir_ms = *changed.entry(dir).or_insert_with_key(|dir| {
                // A directory that is gone too: the nearest one that is not.
                dir.ancestors()
                    .find_map(|d| std::fs::metadata(d).ok())
                    .map_or(0, |m| ms(m.modified()))
            });
            dir_ms.max(at + 1)
        };
        let missing = || {
            std::fs::symlink_metadata(&file)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        };
        if at > since_ms && missing() {
            out.push((Changed { path, ms: at }, recorded));
        }
    }
    Ok(Some(out))
}

/// The files under `root` that changed after `since_ms`. Files Git ignores are
/// left out: a test run writes its caches and reports, and those are not the
/// work. Stops at `deadline`.
pub fn since(root: &Path, since_ms: i64, deadline: Option<Instant>) -> Changes {
    walk(root, since_ms, FILES_MAX, deadline)
}

/// Every file under `root`, for [`remember`].
pub fn all(root: &Path, deadline: Option<Instant>) -> Changes {
    walk(root, i64::MIN, ALL_MAX, deadline)
}

fn walk(root: &Path, since_ms: i64, max: usize, deadline: Option<Instant>) -> Changes {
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
                let meta = match entry.metadata() {
                    Ok(meta) => meta,
                    // One that went away meanwhile is not a changed file; one
                    // that cannot be read may be.
                    Err(e) => {
                        let gone = e
                            .io_error()
                            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                        if !gone {
                            complete.store(false, Ordering::Relaxed);
                        }
                        return WalkState::Continue;
                    }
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
                if found.len() >= max {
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

/// Versions kept of one file.
const VERSIONS_MAX: i64 = 20;

/// Remembers what each file of `seen` holds, from the moment it last changed;
/// the latest changes first; and which files are gone. Returns how many were
/// new.
///
/// A file's time says that it was written, not that it is different: switching
/// a branch and back, or `git restore`, gives a file a new time and the
/// content it had. With what a file held when a check ran on record,
/// `evidence::changed_after` can tell the two apart (DECISIONS D170). What is
/// remembered already costs nothing, so a look that ran out of time goes on
/// at the next one. Stops at `deadline`.
pub fn remember(
    conn: &Connection,
    project_id: &str,
    root: &Path,
    seen: &Changes,
    deadline: Option<Instant>,
) -> rusqlite::Result<usize> {
    let known: HashSet<(String, i64)> = conn
        .prepare_cached("SELECT path, changed_ms FROM disk_versions WHERE project_id = ?1")?
        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut unknown: Vec<&Changed> = seen
        .files
        .iter()
        .filter(|f| !known.contains(&(f.path.clone(), f.ms)))
        .collect();
    unknown.sort_by_key(|f| std::cmp::Reverse(f.ms));
    let mut new: Vec<(&Changed, String)> = Vec::new();
    for f in unknown {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        let file = root.join(&f.path);
        let hash = hash::hash_file(&file).0;
        // Read whole, and not written again meanwhile.
        let still = std::fs::metadata(&file).is_ok_and(|m| changed_ms(&m) == f.ms);
        if still && hash::is_content(&hash) {
            new.push((f, hash));
        }
    }
    let missed = gone(conn, project_id, root, i64::MIN, deadline)?.unwrap_or_default();
    new.extend(
        missed
            .iter()
            .filter(|(_, recorded)| !recorded)
            .map(|(f, _)| (f, hash::ABSENT.to_string())),
    );
    if new.is_empty() {
        return Ok(0);
    }
    let tx = conn.unchecked_transaction()?;
    for (f, hash) in &new {
        tx.prepare_cached("INSERT OR IGNORE INTO disk_versions VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![project_id, f.path, f.ms, hash])?;
        tx.prepare_cached(
            "DELETE FROM disk_versions WHERE project_id = ?1 AND path = ?2 AND changed_ms <= \
             (SELECT changed_ms FROM disk_versions WHERE project_id = ?1 AND path = ?2 \
              ORDER BY changed_ms DESC LIMIT 1 OFFSET ?3)",
        )?
        .execute(params![project_id, f.path, VERSIONS_MAX])?;
    }
    tx.commit()?;
    Ok(new.len())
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
        write(root, ".handtrue/STATE.md");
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

    /// What a file held is known from the moment it was written, however often
    /// it is looked at, and only its latest versions are kept.
    #[test]
    fn what_a_file_held_is_remembered_from_when_it_was_written() {
        let d = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&home.path().join("v.db"), crate::db::Role::Cli).unwrap();
        let root = d.path();
        write(root, "a.py");
        let look = || {
            let seen = since(root, 0, None);
            remember(&db.conn, "p", root, &seen, None).unwrap()
        };
        assert_eq!(look(), 1);
        assert_eq!(look(), 0, "already known");
        for i in 0..VERSIONS_MAX + 5 {
            std::thread::sleep(Duration::from_millis(3));
            std::fs::write(root.join("a.py"), format!("{i}")).unwrap();
            assert_eq!(look(), 1);
        }
        let kept: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM disk_versions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, VERSIONS_MAX);
        let past = Instant::now() - Duration::from_millis(1);
        write(root, "b.py");
        let seen = since(root, 0, None);
        assert_eq!(remember(&db.conn, "p", root, &seen, Some(past)).unwrap(), 0);
    }

    /// A deleted file leaves nothing for a walk to find. It is missed by what
    /// was remembered, in a directory that is gone as well, and from then on
    /// keeps the time it was first missed (D178).
    #[test]
    fn a_deleted_file_is_a_change() {
        let d = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&home.path().join("v.db"), crate::db::Role::Cli).unwrap();
        let root = d.path();
        for f in ["a.py", "pkg/b.py", "pkg/c.py"] {
            write(root, f);
        }
        let remember = || remember(&db.conn, "p", root, &all(root, None), None).unwrap();
        assert_eq!(remember(), 3);
        let t = tick();
        let after = |t: i64| {
            let seen = look(&db.conn, "p", root, t, None).unwrap();
            let paths = seen.after(t).map(|f| f.join(" "));
            paths
        };
        assert_eq!(after(t).as_deref(), Some(""));
        std::fs::remove_dir_all(root.join("pkg")).unwrap();
        assert_eq!(after(t).as_deref(), Some("pkg/b.py pkg/c.py"));
        assert_eq!(remember(), 2);
        assert_eq!(remember(), 0, "already known");
        let later = tick();
        // Something else in the same directory does not delete it again.
        write(root, "new.py");
        assert_eq!(after(t).as_deref(), Some("new.py pkg/b.py pkg/c.py"));
        assert_eq!(after(later).as_deref(), Some("new.py"));
        write(root, "pkg/b.py");
        assert_eq!(after(later).as_deref(), Some("new.py pkg/b.py"));
        // Not known in time is not "nothing".
        let past = Some(Instant::now() - Duration::from_millis(1));
        assert_eq!(
            look(&db.conn, "p", root, later, past).unwrap().after(later),
            None
        );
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
