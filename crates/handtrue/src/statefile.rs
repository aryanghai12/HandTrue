//! `.handtrue/STATE.md`: the current work, written into the repository for the
//! person and kept out of every commit (DECISIONS D159).
//!
//! The file is only ever written once Git has been told, on this machine
//! alone, to ignore its folder (`.git/info/exclude`). Where that is not
//! possible -- no repository, an exclude file that cannot be written, a folder
//! that is a link, a file HandTrue did not write or one Git already tracks --
//! nothing is written.

use handtrue_core::git;
use handtrue_core::handoff::STATE_MARK;
use std::io::Write;
use std::path::{Path, PathBuf};

const FILE: &str = "STATE.md";
const DIR: &str = OURS.dir;
const NOTE: &str = OURS.note;
const RULE: &str = OURS.rule;

/// What a state file and its exclude lines are recognised by.
struct Names {
    dir: &'static str,
    /// The first line of the file.
    mark: &'static str,
    note: &'static str,
    rule: &'static str,
}

const OURS: Names = Names {
    dir: ".handtrue",
    mark: STATE_MARK,
    note: "# HandTrue's local state; `handtrue disable` removes these two lines",
    rule: ".handtrue/",
};

/// Those Velra wrote, which are only ever removed (D175).
const VELRA: Names = Names {
    dir: ".velra",
    mark: "<!-- Written by Velra from this session's own events. Edits here are overwritten. Local only: this folder is excluded in .git/info/exclude. -->",
    note: "# Velra's local state; `velra disable` removes these two lines",
    rule: ".velra/",
};

pub fn path(root: &Path) -> PathBuf {
    root.join(DIR).join(FILE)
}

/// Where HandTrue remembers which repositories hold a state file.
fn registry(home: &Path) -> PathBuf {
    home.join("state-files")
}

fn exclude_path(root: &Path) -> Option<PathBuf> {
    let repo = git::find_repo_root(root)?;
    let dir = git::common_dir(&git::git_dir(&repo)?);
    Some(dir.join("info").join("exclude"))
}

/// Makes sure Git ignores the folder in this clone. `false` when it cannot be
/// made sure of.
fn exclude(root: &Path) -> bool {
    let Some(file) = exclude_path(root) else {
        return false;
    };
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return false,
    };
    if text.lines().any(|l| l.trim_end() == RULE) {
        return true;
    }
    if let Some(dir) = file.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
    }
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&file)
        .and_then(|mut f| f.write_all(format!("{gap}{NOTE}\n{RULE}\n").as_bytes()))
        .is_ok()
}

fn unexclude(root: &Path, names: &Names) {
    let Some(file) = exclude_path(root) else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let ours = format!("{}\n{}\n", names.note, names.rule);
    if text.contains(&ours) {
        let _ = crate::atomic::write(&file, text.replacen(&ours, "", 1).as_bytes());
    }
}

/// Whether Git's index lists the state file, in which case ignoring the
/// folder does not keep it out of commits.
fn tracked(root: &Path) -> bool {
    let index = git::find_repo_root(root)
        .and_then(|r| git::git_dir(&r))
        .map(|d| d.join("index"));
    let Some(bytes) = index.and_then(|i| std::fs::read(i).ok()) else {
        return false;
    };
    let needle = b".handtrue/STATE.md";
    bytes.windows(needle.len()).any(|w| w == needle)
}

fn is_from(file: &Path, names: &Names) -> bool {
    std::fs::read(file).is_ok_and(|b| b.starts_with(names.mark.as_bytes()))
}

fn same(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Whether a state file may be written under `root`.
fn allowed(home: &Path, root: &Path) -> bool {
    let dir = root.join(DIR);
    // `~/.handtrue` when the home directory is itself a repository.
    if same(&dir, home) || crate::home::user_home().is_some_and(|h| same(&h, root)) {
        return false;
    }
    match std::fs::symlink_metadata(&dir) {
        Ok(m) if !m.is_dir() => return false,
        _ => {}
    }
    let file = path(root);
    match std::fs::symlink_metadata(&file) {
        Ok(m) if !m.is_file() || !is_from(&file, &OURS) => return false,
        _ => {}
    }
    !tracked(root)
}

/// Writes the state file of `root`. `Ok(false)` when this is not a place for
/// one; see the module documentation.
pub fn write(home: &Path, root: &Path, project_id: &str, text: &str) -> std::io::Result<bool> {
    if !allowed(home, root) || !exclude(root) {
        return Ok(false);
    }
    let entry = registry(home).join(project_id);
    if !entry.exists() {
        crate::home::ensure_dir(&registry(home))?;
        std::fs::write(&entry, root.to_string_lossy().as_bytes())?;
    }
    let file = path(root);
    std::fs::create_dir_all(root.join(DIR))?;
    // Replaced in one step, without waiting for the disk: a state file lost to
    // a power cut is written again from the ledger.
    let tmp = root
        .join(DIR)
        .join(format!(".{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &file).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(true)
}

/// The repositories that hold a state file.
pub fn known(home: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(registry(home)) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .map(PathBuf::from)
        .collect();
    out.sort();
    out
}

/// Removes the state files HandTrue wrote -- all, or that of `only` -- with their
/// folder when nothing else is in it, and the exclude lines. Returns how many
/// repositories were cleaned.
pub fn remove(home: &Path, only: Option<&Path>) -> usize {
    remove_named(home, only, &OURS)
}

/// [`remove`] for what Velra wrote, by the list in its own home.
pub fn remove_velras(velra_home: &Path) -> usize {
    remove_named(velra_home, None, &VELRA)
}

fn remove_named(home: &Path, only: Option<&Path>, names: &Names) -> usize {
    let mut n = 0;
    let Ok(entries) = std::fs::read_dir(registry(home)) else {
        return 0;
    };
    for entry in entries.flatten() {
        let Ok(root) = std::fs::read_to_string(entry.path()).map(PathBuf::from) else {
            continue;
        };
        if only.is_some_and(|o| !same(o, &root)) {
            continue;
        }
        let dir = root.join(names.dir);
        let file = dir.join(FILE);
        if is_from(&file, names) && std::fs::remove_file(&file).is_ok() {
            n += 1;
        }
        // Fails when something else is in it, which then stays.
        let _ = std::fs::remove_dir(&dir);
        unexclude(&root, names);
        let _ = std::fs::remove_file(entry.path());
    }
    let _ = std::fs::remove_dir(registry(home));
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let (home, root) = (d.path().join("home"), d.path().join("repo"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        (d, home, root)
    }

    fn text() -> String {
        format!("{STATE_MARK}\n\n# x\n")
    }

    #[test]
    fn written_excluded_and_removed_without_a_trace() {
        let (_d, home, root) = repo();
        let exclude = root.join(".git/info/exclude");
        std::fs::create_dir_all(exclude.parent().unwrap()).unwrap();
        std::fs::write(&exclude, "*.swp").unwrap();
        for _ in 0..3 {
            assert!(write(&home, &root, "p", &text()).unwrap());
        }
        let ex = std::fs::read_to_string(&exclude).unwrap();
        assert_eq!(ex.matches(RULE).count(), 1);
        assert!(ex.starts_with("*.swp\n"));
        assert_eq!(remove(&home, Some(Path::new("/elsewhere"))), 0);
        assert_eq!(remove(&home, None), 1);
        assert!(!root.join(DIR).exists());
        assert_eq!(std::fs::read_to_string(&exclude).unwrap(), "*.swp\n");
        assert_eq!(remove(&home, None), 0);
    }

    #[test]
    fn nothing_is_written_where_it_could_do_harm() {
        let (d, home, root) = repo();
        // Not a repository.
        let plain = d.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        assert!(!write(&home, &plain, "p", &text()).unwrap());
        assert!(!plain.join(DIR).exists());
        // HandTrue's own home.
        assert!(!write(&root.join(DIR), &root, "p", &text()).unwrap());
        // Someone else's file.
        std::fs::create_dir_all(root.join(DIR)).unwrap();
        std::fs::write(path(&root), "mine").unwrap();
        assert!(!write(&home, &root, "p", &text()).unwrap());
        assert_eq!(std::fs::read_to_string(path(&root)).unwrap(), "mine");
        std::fs::remove_dir_all(root.join(DIR)).unwrap();
        // Tracked by Git.
        std::fs::write(root.join(".git/index"), b"DIRC\0\0.handtrue/STATE.md\0").unwrap();
        assert!(!write(&home, &root, "p", &text()).unwrap());
        std::fs::remove_file(root.join(".git/index")).unwrap();
        // A link that leads elsewhere.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&plain, root.join(DIR)).unwrap();
            assert!(!write(&home, &root, "p", &text()).unwrap());
            assert!(!plain.join(FILE).exists());
        }
    }
}
