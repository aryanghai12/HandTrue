//! The sessions the ledger holds, by workspace: the ownership boundary of a
//! pickup.

use rusqlite::{Connection, OptionalExtension};

/// A session HandTrue holds ledger state for, within one workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerSession {
    pub session_id: String,
    pub project_id: String,
    pub started_ms: i64,
    pub last_event_ms: i64,
    pub transcript_path: Option<String>,
}

/// Every session the ledger has recorded for one workspace, newest first.
///
/// Scoped by `project_id` — the workspace — and never by anything else, which
/// is what makes the workspace the ownership boundary. Sessions stay separate
/// rows: this is a list of sessions, not a merged state stream.
pub fn sessions_for_workspace(
    conn: &Connection,
    project_id: &str,
) -> rusqlite::Result<Vec<LedgerSession>> {
    conn.prepare(
        "SELECT s.session_id, s.project_id, s.started_ms, s.last_event_ms, s.transcript_path \
         FROM sessions s WHERE s.project_id = ?1 \
         ORDER BY s.last_event_ms DESC, s.session_id",
    )?
    .query_map([project_id], |r| {
        Ok(LedgerSession {
            session_id: r.get(0)?,
            project_id: r.get(1)?,
            started_ms: r.get(2)?,
            last_event_ms: r.get(3)?,
            transcript_path: r.get(4)?,
        })
    })?
    .collect()
}

/// Whether the ledger holds a session recorded under `project_id`: the test
/// `handtrue_core::workspace::resolve_recorded` asks of each candidate directory.
pub fn is_recorded_workspace(conn: &Connection, project_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE project_id = ?1)",
        [project_id],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

/// One session of a workspace, or `None` when that session is not part of
/// this workspace.
///
/// The `project_id` predicate is not decoration. Without it, a session id
/// typed by hand — or carried over from another checkout — would resolve
/// against whatever the ledger happens to hold, and a pickup would hand one
/// workspace's work to another.
pub fn session_in_workspace(
    conn: &Connection,
    project_id: &str,
    session_id: &str,
) -> rusqlite::Result<Option<LedgerSession>> {
    conn.prepare(
        "SELECT s.session_id, s.project_id, s.started_ms, s.last_event_ms, s.transcript_path \
         FROM sessions s WHERE s.project_id = ?1 AND s.session_id = ?2",
    )?
    .query_row(rusqlite::params![project_id, session_id], |r| {
        Ok(LedgerSession {
            session_id: r.get(0)?,
            project_id: r.get(1)?,
            started_ms: r.get(2)?,
            last_event_ms: r.get(3)?,
            transcript_path: r.get(4)?,
        })
    })
    .optional()
}

/// Shortest prefix [`resolve_session`] accepts for a session id: what HandTrue
/// prints for one (`crate::handoff::source_label`). Anything shorter must
/// be the whole id, so that a mistyped id is still refused rather than
/// resolved to whichever session it happens to begin.
pub const SESSION_PREFIX_MIN: usize = 8;

/// A session id given on the command line, resolved against the ledger.
#[derive(Debug, PartialEq, Eq)]
pub enum SessionMatch {
    One(String),
    None,
    /// A prefix that begins more than one recorded session (at most 3 shown).
    Ambiguous(Vec<String>),
}

/// `given` as a whole recorded session id, or else as the unique prefix of
/// one: a handoff and the session list name sessions by prefix.
pub fn resolve_session(conn: &Connection, given: &str) -> rusqlite::Result<SessionMatch> {
    let whole: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sessions WHERE session_id = ?1) \
         OR EXISTS(SELECT 1 FROM events WHERE session_id = ?1)",
        [given],
        |r| r.get(0),
    )?;
    if whole {
        return Ok(SessionMatch::One(given.to_string()));
    }
    if given.chars().count() < SESSION_PREFIX_MIN {
        return Ok(SessionMatch::None);
    }
    // `substr`, not LIKE: a session id may contain `_` or `%`.
    let found: Vec<String> = conn
        .prepare(
            "SELECT session_id FROM sessions WHERE substr(session_id, 1, length(?1)) = ?1 \
             UNION SELECT DISTINCT session_id FROM events \
             WHERE substr(session_id, 1, length(?1)) = ?1 \
             ORDER BY 1 LIMIT 3",
        )?
        .query_map([given], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(match found.len() {
        0 => SessionMatch::None,
        1 => SessionMatch::One(found.into_iter().next().unwrap_or_default()),
        _ => SessionMatch::Ambiguous(found),
    })
}
