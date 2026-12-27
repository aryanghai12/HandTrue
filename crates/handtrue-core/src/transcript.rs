//! The two things HandTrue reads from a Claude Code transcript: the title of a
//! session, for the list, and how large and old the conversation is, for the
//! held message.
//!
//! # The contract with this file format
//!
//! There isn't one. The transcript is Claude Code's own on-disk journal, not a
//! published interface: record types appear and disappear between releases,
//! fields are added, and a session that is being written right now ends in a
//! half-line. Everything here is therefore written to the weakest possible
//! assumption — that a line *might* be JSON and *might* carry a field we
//! recognise — and to one hard rule: **nothing in this module may panic, and
//! nothing may read a whole transcript.**
//!
//! Concretely:
//!
//! * every line is parsed into [`serde_json::Value`], so unknown fields cost
//!   nothing and unknown record types are simply skipped;
//! * a line that does not parse is skipped, not fatal — a transcript that is
//!   half corrupt still yields whatever sits before the corruption;
//! * only the first [`PROBE_BYTES`] or the last [`TAIL_BYTES`] are ever read;
//! * the trailing partial line of a bounded read is always discarded, so a
//!   session Claude Code is writing to *right now* can never contribute a
//!   truncated title;
//! * every string that reaches the caller has been redacted, stripped of
//!   control characters and capped.
//!
//! What this module deliberately does **not** do is interpret the transcript.
//! What a handoff says comes from HandTrue's own ledger, never from here.

use crate::redact;
use std::io::Read;
use std::path::Path;

/// How much of a transcript's head is read to find a title.
///
/// Claude Code writes the session's first user record and its `ai-title`
/// records within the first few hundred lines; 256 KiB covers that with room
/// to spare on every transcript measured here, and bounds the work at roughly
/// one disk read per session however large the file is.
pub const PROBE_BYTES: usize = 256 * 1024;

/// Longest title shown in the picker, in characters.
pub const TITLE_MAX_CHARS: usize = 72;

/// What a bounded head read of a transcript yielded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub title: Option<String>,
    pub cwd: Option<String>,
}

/// Reads at most `PROBE_BYTES` from the head of `path`.
///
/// Returns an empty buffer rather than an error for anything unreadable: a
/// transcript locked by another process, deleted between the listing and the
/// read, or replaced by a directory is a session without a title, not a
/// failure of the command.
fn read_head(path: &Path, max: usize) -> Vec<u8> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    // `take` bounds the read even if the file grows while it is open.
    if file.take(max as u64).read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    buf
}

/// Drops the trailing partial line of a bounded read.
///
/// Without this, the probe of a session Claude Code is writing to right now
/// ends mid-record, and — far worse than losing a title — a cut inside a
/// string could hand back half of whatever that string held.
fn whole_lines(buf: &[u8]) -> &[u8] {
    match buf.iter().rposition(|b| *b == b'\n') {
        Some(i) => &buf[..=i],
        None => &[],
    }
}

/// Cleans a candidate title: redact, drop control characters, collapse
/// whitespace, cap length.
///
/// Every string that leaves this module goes through here. The transcript is
/// the one input HandTrue reads that its own ingest-time redaction never saw, so
/// this is the boundary where that is corrected.
pub fn clean_title(raw: &str) -> Option<String> {
    let redacted = redact::redact(raw);
    let no_control: String = redacted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = crate::text::collapse_whitespace(&no_control);
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(crate::text::truncate_chars(trimmed, TITLE_MAX_CHARS).into_owned())
}

/// True for a user record that represents something the person actually
/// typed, as opposed to the machinery around it.
///
/// Excluded: sidechain (subagent) turns, records with no `message` at all
/// (environment attachments carry `attachment`/`rendered` instead), tool
/// results, and slash-command invocations — `/clear` is not a session title.
fn user_text(record: &serde_json::Value) -> Option<String> {
    if record.get("isSidechain").and_then(|v| v.as_bool()) == Some(true) {
        return None;
    }
    if record.get("isMeta").and_then(|v| v.as_bool()) == Some(true) {
        return None;
    }
    let content = record.get("message")?.get("content")?;
    // Older transcripts store a bare string; current ones store a list of
    // typed blocks. Both shapes, and anything else, are handled without
    // assuming either is present.
    //
    // Context the client injected is not what the user typed: the VS Code
    // extension sends `<ide_opened_file>` as its own text block ahead of the
    // prompt, and a title that opens with it names the editor tab, not the task.
    let text = match content {
        serde_json::Value::String(s) => crate::prompt::authored(s).to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
            .map(crate::prompt::authored)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    let text = crate::prompt::typed_first(&text);
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with("<command-name>") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Extracts a title and a cwd from a bounded head read.
///
/// Title preference, in order: the `ai-title` record Claude Code already wrote
/// to the transcript, then the first thing the user typed. HandTrue invokes no
/// model of its own for this — both are strings already on disk.
pub fn probe(path: &Path) -> Probe {
    probe_bytes(&read_head(path, PROBE_BYTES))
}

/// [`probe`] against an in-memory buffer, so the parsing rules can be tested
/// without touching the filesystem.
pub fn probe_bytes(buf: &[u8]) -> Probe {
    let mut out = Probe::default();
    let mut first_prompt: Option<String> = None;
    for line in whole_lines(buf).split(|b| *b == b'\n') {
        if line.is_empty() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(line) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<serde_json::Value>(text) else {
            continue;
        };
        if !record.is_object() {
            continue;
        }
        if out.cwd.is_none() {
            if let Some(c) = record.get("cwd").and_then(|v| v.as_str()) {
                out.cwd = Some(c.to_string());
            }
        }
        match record.get("type").and_then(|v| v.as_str()) {
            Some("ai-title") => {
                if out.title.is_none() {
                    out.title = record
                        .get("aiTitle")
                        .and_then(|v| v.as_str())
                        .and_then(clean_title);
                }
            }
            Some("user") if first_prompt.is_none() => {
                first_prompt = user_text(&record).as_deref().and_then(clean_title);
            }
            _ => {}
        }
        if out.title.is_some() && out.cwd.is_some() {
            break;
        }
    }
    if out.title.is_none() {
        out.title = first_prompt;
    }
    out
}

/// How much of a transcript's end [`context`] reads.
pub const TAIL_BYTES: u64 = 1024 * 1024;

/// How large a conversation was, and when it last had an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    /// Tokens the last request held, its answer included.
    pub tokens: u64,
    pub last_ms: i64,
}

/// The size of the conversation in `path`, from the usage record of its last
/// answer. `None` when the end of the file holds none, or when the
/// conversation was compacted after it and its size is no longer that.
pub fn context(path: &Path) -> Option<Context> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut buf = Vec::new();
    file.take(TAIL_BYTES).read_to_end(&mut buf).ok()?;
    context_bytes(&buf)
}

fn context_bytes(buf: &[u8]) -> Option<Context> {
    for line in whole_lines(buf).rsplit(|b| *b == b'\n') {
        let Ok(text) = std::str::from_utf8(line) else {
            continue;
        };
        if !text.contains("\"usage\"") && !text.contains("compact_boundary") {
            continue;
        }
        let Ok(record) = serde_json::from_str::<serde_json::Value>(text) else {
            continue;
        };
        if record["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        if record["subtype"].as_str() == Some("compact_boundary") {
            return None;
        }
        if record["type"].as_str() != Some("assistant") {
            continue;
        }
        let usage = &record["message"]["usage"];
        let tokens: u64 = [
            "input_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
            "output_tokens",
        ]
        .iter()
        .filter_map(|k| usage[*k].as_u64())
        .sum();
        // An error the client wrote itself has a usage of zeros.
        if tokens == 0 {
            continue;
        }
        let last_ms = chrono::DateTime::parse_from_rfc3339(record["timestamp"].as_str()?)
            .ok()?
            .timestamp_millis();
        return Some(Context { tokens, last_ms });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(v: serde_json::Value) -> String {
        format!("{v}\n")
    }

    #[test]
    fn context_is_the_last_answer_of_the_main_conversation() {
        let answer = |tokens: u64, side: bool, ts: &str| {
            line(serde_json::json!({
                "type": "assistant", "isSidechain": side, "timestamp": ts,
                "message": {"usage": {"input_tokens": 2, "cache_read_input_tokens": tokens,
                    "cache_creation_input_tokens": 3, "output_tokens": 5}}
            }))
        };
        let t = "2026-09-12T10:04:05.000Z";
        let mut buf = [
            "half a line".to_string(),
            "\n".into(),
            answer(300_000, false, t),
            answer(9, true, t),
            line(serde_json::json!({"type": "user", "message": {"content": "the \"usage\" word"}})),
        ]
        .concat();
        assert_eq!(
            context_bytes(buf.as_bytes()),
            Some(Context {
                tokens: 300_010,
                last_ms: 1_789_207_445_000
            })
        );
        buf.push_str(&line(
            serde_json::json!({"type": "system", "subtype": "compact_boundary"}),
        ));
        assert_eq!(context_bytes(buf.as_bytes()), None);
        assert_eq!(context_bytes(b""), None);
        assert_eq!(context(Path::new("/nonexistent/x.jsonl")), None);
    }

    #[test]
    fn prefers_the_ai_title_then_the_first_prompt() {
        let buf = [
            line(serde_json::json!({"type": "queue-operation", "operation": "enqueue"})),
            line(serde_json::json!({
                "type": "user",
                "cwd": "/home/u/proj",
                "message": {"role": "user", "content": [{"type": "text", "text": "fix the rounding bug"}]}
            })),
            line(serde_json::json!({"type": "ai-title", "aiTitle": "Invoice rounding"})),
        ]
        .concat();
        let p = probe_bytes(buf.as_bytes());
        assert_eq!(p.title.as_deref(), Some("Invoice rounding"));
        assert_eq!(p.cwd.as_deref(), Some("/home/u/proj"));

        // With no ai-title, the user's own first sentence is the label.
        let buf = [
            line(serde_json::json!({"type": "queue-operation"})),
            line(serde_json::json!({
                "type": "user",
                "message": {"role": "user", "content": [{"type": "text", "text": "fix the rounding bug"}]}
            })),
        ]
        .concat();
        assert_eq!(
            probe_bytes(buf.as_bytes()).title.as_deref(),
            Some("fix the rounding bug")
        );
    }

    /// The picker must survive whatever the file happens to contain: garbage
    /// lines, record types that did not exist when this was written, records
    /// missing every field we look at, and a final line cut mid-write.
    #[test]
    fn tolerates_garbage_unknown_types_and_a_cut_final_line() {
        let buf = [
            "not json at all\n".to_string(),
            "\n".to_string(),
            line(serde_json::json!(["a bare array, not an object"])),
            line(serde_json::json!({"type": "some-future-record", "shape": {"we": "cannot know"}})),
            line(serde_json::json!({"no_type_field": true})),
            line(serde_json::json!({"type": "user"})), // no message
            line(serde_json::json!({"type": "user", "message": {"content": 42}})),
            line(serde_json::json!({
                "type": "user",
                "message": {"content": [{"type": "text", "text": "the real prompt"}]}
            })),
            r#"{"type":"ai-title","aiTitle":"cut off mid"#.to_string(),
        ]
        .concat();
        let p = probe_bytes(buf.as_bytes());
        assert_eq!(p.title.as_deref(), Some("the real prompt"));
        // The truncated last line contributed nothing.
        assert!(!p.title.as_deref().unwrap_or_default().contains("cut off"));
    }

    /// VS Code sends the editor's open file as its own text block ahead of the
    /// prompt, and a background task's notification arrives as a user record.
    /// Neither is what the user typed, so neither is the picker's title.
    #[test]
    fn injected_context_is_not_a_title() {
        let buf = [
            line(serde_json::json!({
                "type": "user",
                "message": {"content": [{"type": "text", "text": "<task-notification><status>completed</status></task-notification>"}]}
            })),
            line(serde_json::json!({
                "type": "user",
                "message": {"content": [
                    {"type": "text", "text": "<ide_opened_file>The user opened the file c:\\repo\\readme.md in the IDE. This may or may not be related to the current task.</ide_opened_file>"},
                    {"type": "text", "text": "We have a failing payment retry test."}
                ]}
            })),
        ]
        .concat();
        assert_eq!(
            probe_bytes(buf.as_bytes()).title.as_deref(),
            Some("We have a failing payment retry test.")
        );
    }

    #[test]
    fn a_transcript_with_no_usable_title_yields_none() {
        let buf = [
            line(serde_json::json!({"type": "queue-operation"})),
            // A slash command is not a title, and neither is a subagent turn.
            line(serde_json::json!({
                "type": "user",
                "message": {"content": [{"type": "text", "text": "/clear"}]}
            })),
            line(serde_json::json!({
                "type": "user",
                "isSidechain": true,
                "message": {"content": [{"type": "text", "text": "subagent instructions"}]}
            })),
        ]
        .concat();
        assert_eq!(probe_bytes(buf.as_bytes()).title, None);
    }

    /// The transcript is the one thing HandTrue reads that its ingest-time
    /// redaction never touched, so the picker redacts on the way out.
    #[test]
    fn a_secret_in_a_title_is_redacted() {
        let buf = line(serde_json::json!({
            "type": "ai-title",
            "aiTitle": "deploy with sk-ant-api03-AAAABBBBCCCCDDDDEEEEFFFFGGGG"
        }));
        let title = probe_bytes(buf.as_bytes()).title.expect("title");
        assert!(!title.contains("sk-ant-api03"), "{title}");
        assert!(title.contains("deploy with"), "{title}");
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        let buf = line(serde_json::json!({
            "type": "ai-title",
            "aiTitle": "red \u{1b}[31malert\u{1b}[0m\u{7}\u{0d}"
        }));
        let title = probe_bytes(buf.as_bytes()).title.expect("title");
        assert!(!title.chars().any(char::is_control), "{title:?}");
        assert!(!title.contains('\u{1b}'), "{title:?}");
    }

    #[test]
    fn titles_are_capped() {
        let long = "x".repeat(500);
        let buf = line(serde_json::json!({"type": "ai-title", "aiTitle": long}));
        let title = probe_bytes(buf.as_bytes()).title.expect("title");
        assert!(title.chars().count() <= TITLE_MAX_CHARS, "{}", title.len());
    }

    #[test]
    fn an_empty_or_missing_transcript_is_not_an_error() {
        assert_eq!(probe_bytes(b""), Probe::default());
        assert_eq!(probe_bytes(b"\n\n\n"), Probe::default());
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe(&dir.path().join("nope.jsonl")), Probe::default());
    }
}
