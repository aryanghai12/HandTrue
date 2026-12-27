//! Taking over from Velra, as HandTrue was called until 0.2.0 (D175).
//!
//! `handtrue enable` copies what Velra recorded, and Velra's hooks, skill and
//! state files make way for HandTrue's. Velra's own directory is never moved
//! or emptied: its binary may live there, and a session that is still open
//! calls it until it ends.

use crate::home::{self, State};
use crate::statefile;
use handtrue_core::db::Db;
use handtrue_core::spool;
use std::path::{Path, PathBuf};

/// The name of Velra's binary.
pub const EXE: &str = "velra";
const DB: &str = "velra.db";
/// Left in Velra's directory once it was copied, so that it is copied once.
const MOVED: &str = "MOVED-TO-HANDTRUE.txt";

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Velra's directory, if there is one. A `$HANDTRUE_HOME` of one's own is a
/// separate installation, which takes over nothing it was not pointed at.
pub fn velra_home() -> Option<PathBuf> {
    let dir = match (env_dir("VELRA_HOME"), env_dir("HANDTRUE_HOME")) {
        (Some(dir), _) => dir,
        (None, Some(_)) => return None,
        (None, None) => home::user_home()?.join(".velra"),
    };
    [DB, "state.json"]
        .iter()
        .any(|f| dir.join(f).is_file())
        .then_some(dir)
}

/// Velra's directory when `home` has yet to take it over.
pub fn pending(home: &Path) -> Option<PathBuf> {
    velra_home()
        .filter(|old| old != home && !old.join(MOVED).exists() && !home::db_path(home).exists())
}

/// What `enable` is going to do about Velra, for the person.
pub fn plan(home: &Path) -> Option<String> {
    let old = pending(home)?;
    Some(format!(
        "HandTrue is the new name of Velra, which is set up here. Its record is copied from\n\
         {}, which stays as it is, and its hooks, skill and state files are replaced.",
        old.display()
    ))
}

/// Copies Velra's record into `home`. The database comes last: with it there,
/// this is not done again. Returns the directory it was copied from.
pub fn import(home: &Path) -> Result<Option<PathBuf>, String> {
    let Some(old) = pending(home) else {
        return Ok(None);
    };
    let failed = |what: &Path, e: &dyn std::fmt::Display| {
        format!(
            "Could not copy Velra's record ({}): {e}. Your settings were not changed. \
             To start without it, move {} away.",
            what.display(),
            old.display()
        )
    };
    // The spool before the database: an event that Velra ingests in between is
    // then in both, and is stored once (`dedupe_key`).
    let spool_dir = home::spool_dir(home);
    copy_files(&spool::pending(&home::spool_dir(&old)), &spool_dir)
        .map_err(|e| failed(&home::spool_dir(&old), &e))?;
    let backups = files_in(&home::backups_dir(&old));
    copy_files(&backups, &home::backups_dir(home))
        .map_err(|e| failed(&home::backups_dir(&old), &e))?;
    let single: Vec<PathBuf> = [crate::options::path(&old), home::disabled_path(&old)]
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    copy_files(&single, home).map_err(|e| failed(&old, &e))?;
    if home::state_path(&old).is_file() {
        State::load(&old)
            .save(home)
            .map_err(|e| failed(&home::state_path(&old), &e))?;
    }
    let db = old.join(DB);
    if db.is_file() {
        Db::copy(&db, &home::db_path(home)).map_err(|e| failed(&db, &e))?;
    }
    // Without it the database in `home` still says that this is done.
    let _ = std::fs::write(
        old.join(MOVED),
        format!(
            "Velra is now called HandTrue. This record was copied to {}.\n\
             Once no session that was open at the time is left, this folder can be deleted.\n",
            home.display()
        ),
    );
    Ok(Some(old))
}

/// Removes the state files Velra wrote. Repeated by every `enable`: a session
/// that was open during the takeover may have written one again.
pub fn clean_repositories() -> usize {
    velra_home().map_or(0, |old| statefile::remove_velras(&old))
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let paths = entries.flatten().map(|e| e.path());
    paths.filter(|p| p.is_file()).collect()
}

fn copy_files(files: &[PathBuf], into: &Path) -> std::io::Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    home::ensure_dir(into)?;
    for file in files {
        let Some(name) = file.file_name() else {
            continue;
        };
        match std::fs::copy(file, into.join(name)) {
            Ok(_) => {}
            // Velra ingested it meanwhile: it is in the database now.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
