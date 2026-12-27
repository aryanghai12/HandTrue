//! The first message into a large session whose cache has expired is held
//! once, before it reaches the model (DECISIONS D161).
//!
//! It may only ever stop a message a person typed: a scripted run has nobody
//! to send it again. So it needs a client that is known to be interactive, a
//! conversation whose size and age were read, and a marker on disk that says
//! this return was already held; when any of those is missing the message
//! goes through.

use handtrue_core::transcript::{self, Context};
use std::path::{Path, PathBuf};

/// Below this a return costs too little to interrupt for.
pub const TOKENS_MIN: u64 = 200_000;
/// The longest a prompt cache lives.
pub const COLD_AFTER_MS: i64 = 60 * 60 * 1000;

/// `CLAUDE_CODE_ENTRYPOINT` values of clients with a person at them. Others
/// (`sdk-cli` for `claude -p`, `sdk-py`, ...) run on their own.
fn interactive(entrypoint: Option<&str>) -> bool {
    matches!(entrypoint, Some("cli" | "claude-vscode" | "claude-desktop"))
}

fn marker(home: &Path, session_id: &str) -> PathBuf {
    let name = handtrue_core::hash::hex_prefix(session_id.as_bytes(), 16);
    home.join("cache").join("held").join(name)
}

/// Whether this return to a session should be held.
fn is_costly(c: Context, now_ms: i64) -> bool {
    c.tokens > TOKENS_MIN && now_ms - c.last_ms > COLD_AFTER_MS
}

/// The text to hold `prompt` with, or `None` to let it through. Held at most
/// once per return: the marker names the answer the user came back to.
pub fn hold(
    home: &Path,
    session_id: &str,
    transcript_path: Option<&str>,
    prompt: &str,
    now_ms: i64,
) -> Option<String> {
    let entrypoint = std::env::var("CLAUDE_CODE_ENTRYPOINT").ok();
    let prompt = handtrue_core::prompt::authored(prompt).trim();
    // Commands do not go to the model as they are, and a message that holds
    // nothing the user typed was not sent by them.
    if !interactive(entrypoint.as_deref()) || prompt.is_empty() || prompt.starts_with(['/', '<']) {
        return None;
    }
    let context = transcript::context(Path::new(transcript_path?))?;
    if !is_costly(context, now_ms) {
        return None;
    }
    let marker = marker(home, session_id);
    let this_return = context.last_ms.to_string();
    if std::fs::read_to_string(&marker).is_ok_and(|t| t == this_return) {
        return None;
    }
    crate::home::ensure_dir(marker.parent()?).ok()?;
    std::fs::write(&marker, &this_return).ok()?;
    Some(format!(
        "This session holds about {}K tokens, and its cache has probably expired.\n\
         Continuing re-processes all of it. A fresh session with /pickup is usually\n\
         cheaper, unless the work needs most of the old conversation.\n\n\
         Send again to continue here.\n\
         Don't show this again: handtrue set held-message off",
        context.tokens / 1000
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_large_cold_session_is_costly() {
        let c = |tokens, last_ms| Context { tokens, last_ms };
        let now = 10 * COLD_AFTER_MS;
        assert!(is_costly(c(308_000, 0), now));
        assert!(!is_costly(c(200_000, 0), now));
        assert!(!is_costly(c(900_000, now - COLD_AFTER_MS), now));
        for e in [None, Some("sdk-cli"), Some("sdk-py"), Some("mcp"), Some("")] {
            assert!(!interactive(e));
        }
        assert!(interactive(Some("cli")) && interactive(Some("claude-vscode")));
    }
}
