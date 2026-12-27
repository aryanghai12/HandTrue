//! `$HANDTRUE_HOME` layout (§10.1), configuration and persisted state.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// User home directory without pulling in a dependency.
pub fn user_home() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(p));
        }
        let drive = std::env::var_os("HOMEDRIVE")?;
        let path = std::env::var_os("HOMEPATH")?;
        let mut s = drive;
        s.push(path);
        Some(PathBuf::from(s))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }
}

/// `$HANDTRUE_HOME`, default `~/.handtrue`.
pub fn handtrue_home() -> Option<PathBuf> {
    match std::env::var_os("HANDTRUE_HOME").filter(|v| !v.is_empty()) {
        Some(v) => Some(PathBuf::from(v)),
        None => Some(user_home()?.join(".handtrue")),
    }
}

pub fn db_path(home: &Path) -> PathBuf {
    home.join("handtrue.db")
}
pub fn spool_dir(home: &Path) -> PathBuf {
    home.join("spool")
}
pub fn logs_dir(home: &Path) -> PathBuf {
    home.join("logs")
}
pub fn backups_dir(home: &Path) -> PathBuf {
    home.join("backups")
}
pub fn state_path(home: &Path) -> PathBuf {
    home.join("state.json")
}
pub fn disabled_path(home: &Path) -> PathBuf {
    home.join("disabled")
}

/// Kill switch (§8.1 rule 5).
pub fn is_disabled(home: Option<&Path>) -> bool {
    // The old name still counts: a kill switch must not stop working because
    // the program it stops was renamed.
    let set = |name| std::env::var_os(name).is_some_and(|v| v == "1");
    if set("HANDTRUE_DISABLE") || set("VELRA_DISABLE") {
        return true;
    }
    home.is_some_and(|h| disabled_path(h).exists())
}

fn create_dir_private(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        match std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
        {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Drops the group and world bits from a directory that already exists.
///
/// `create_dir_private` only decides the mode of a directory it creates itself.
/// A `$HANDTRUE_HOME` that arrived some other way — an installer, an unpacked
/// backup, a plain `mkdir ~/.handtrue` — carries the ambient umask instead, which
/// is 0755 on a stock POSIX box. This only ever clears bits, so a home
/// deliberately left read-only at 0500 keeps that mode (§8.1 G1).
#[cfg(unix)]
fn tighten_dir(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(dir) else {
        return;
    };
    let mode = meta.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        // Best effort: a home owned by someone else is still usable, and
        // failing here would turn a permission bit into a blocked hook.
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode & 0o700));
    }
}

#[cfg(not(unix))]
fn tighten_dir(_dir: &Path) {}

/// Creates `$HANDTRUE_HOME` (0700 on POSIX) if missing, and narrows it to 0700 if
/// it already exists with group or world access.
pub fn ensure_home(home: &Path) -> std::io::Result<()> {
    if home.is_dir() {
        tighten_dir(home);
        return Ok(());
    }
    create_dir_private(home)
}

pub fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    create_dir_private(dir)
}

/// `~/.handtrue/state.json`: what `enable` did, for `disable` and `doctor`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Stable binary path registered in settings (§5.3).
    pub bin_path: Option<String>,
    pub settings_path: Option<String>,
    /// Whether a `hooks` key existed before `enable` (§6.4).
    pub hooks_existed_before: Option<bool>,
    pub enabled_ms: Option<i64>,
    pub claude_version: Option<String>,
    /// The version that ran `enable` last.
    #[serde(alias = "velra_version")]
    pub handtrue_version: Option<String>,
    pub last_backup: Option<String>,
    /// Whether `enable` added the attribution setting, which `disable` then
    /// takes out.
    pub attribution_added: bool,
}

impl State {
    pub fn load(home: &Path) -> State {
        std::fs::read_to_string(state_path(home))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> std::io::Result<()> {
        ensure_home(home)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        crate::atomic::write(&state_path(home), text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = State {
            bin_path: Some("/x/handtrue".into()),
            hooks_existed_before: Some(true),
            ..Default::default()
        };
        s.save(dir.path()).unwrap();
        let loaded = State::load(dir.path());
        assert_eq!(loaded.bin_path.as_deref(), Some("/x/handtrue"));
        assert_eq!(loaded.hooks_existed_before, Some(true));
    }
}
