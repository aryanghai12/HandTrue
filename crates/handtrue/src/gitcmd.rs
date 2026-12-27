//! The one place a hook starts `git`: after a commit, to read the messages of
//! commits that are not pushed. Everything else is read from the `.git`
//! directory (`handtrue_core::git`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// `git` from an absolute `PATH` entry; a relative one would mean the
/// repository itself (compare `compat::find_claude`).
fn find() -> Option<PathBuf> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// A commit no remote branch holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    /// When it was committed, in epoch ms.
    pub ts_ms: i64,
    pub message: String,
    pub is_head: bool,
}

/// The newest commits reachable from `HEAD` that are on no remote branch, at
/// most 20. Empty when Git cannot say in time.
pub fn unpushed(dir: &Path, timeout: Duration) -> Vec<Commit> {
    let Some(git) = find() else {
        return Vec::new();
    };
    let mut cmd = Command::new(git);
    cmd.arg("-C")
        .arg(dir)
        // Never run a program the repository's configuration names.
        .args([
            "-c",
            "log.showSignature=false",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(["log", "-20", "--no-color", "--format=%H%x00%ct%x00%B%x1e"])
        .args(["HEAD", "--not", "--remotes"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat");
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_TRACE"] {
        cmd.env_remove(var);
    }
    let head = handtrue_core::git::find_repo_root(dir)
        .and_then(|r| handtrue_core::git::head_info(&r))
        .and_then(|h| h.head);
    crate::compat::run_with_timeout(cmd, timeout)
        .unwrap_or_default()
        .split('\u{1e}')
        .filter_map(|record| {
            let mut parts = record.trim_start().splitn(3, '\0');
            let sha = parts.next()?.to_string();
            let ts_ms = parts.next()?.parse::<i64>().ok()? * 1000;
            Some(Commit {
                is_head: head.as_deref() == Some(sha.as_str()),
                sha,
                ts_ms,
                message: parts.next()?.to_string(),
            })
        })
        .collect()
}
