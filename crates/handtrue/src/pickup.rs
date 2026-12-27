//! `/pickup` and `handtrue pickup`: hand a new session what an earlier one left
//! (DECISIONS D156).
//!
//! The same text reaches the model two ways. When the user types `/pickup`,
//! the `UserPromptSubmit` hook adds it to the message. Where that does not
//! happen -- the hook ran out of time, or a client that does not pass the
//! typed command to it -- the skill tells the agent to run `handtrue pickup`.

use handtrue_core::event::{dedupe_key, NewEvent, Payload};
use handtrue_core::handoff::{self, source_label, Entry};
use handtrue_core::model::hook_event as he;
use handtrue_core::sessions::{self, SessionMatch};
use handtrue_core::{text, time, transcript};
use std::path::Path;
use std::time::Instant;

/// Sessions listed.
const LIST_MAX: usize = 8;

/// The arguments of a typed `/pickup`, or `None` when `prompt` is not one.
pub fn typed(prompt: &str) -> Option<String> {
    // VS Code puts the open file in front of what was typed.
    let parts = handtrue_core::prompt::split(prompt);
    if let Some(rest) = parts.authored.strip_prefix("/pickup") {
        return (rest.is_empty() || rest.starts_with(char::is_whitespace))
            .then(|| rest.trim().to_string());
    }
    // How the client writes an expanded command.
    let inner = |tag: &str| {
        let block = parts.injected.iter().find(|b| b.tag == tag)?;
        let (_, rest) = block.text.split_once('>')?;
        Some(rest.rsplit_once("</")?.0.trim())
    };
    (inner("command-name") == Some("/pickup"))
        .then(|| inner("command-args").unwrap_or_default().to_string())
}

/// What a pickup gives back.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// Several sessions to choose from.
    List(Vec<Entry>),
    /// The handoff of one session.
    Handoff { session_id: String, text: String },
    /// Nothing recorded here.
    Nothing,
    /// The argument names no session, or more than one.
    NoSuch(String),
}

pub struct Request<'a> {
    pub project_id: &'a str,
    /// The session asking.
    pub current: Option<&'a str>,
    /// `2`, a session id or the start of one; or anything else the user typed
    /// after the command, which is for the agent.
    pub arg: &'a str,
    pub now_ms: i64,
    pub deadline: Option<Instant>,
}

/// Session ids start like this; words the user adds do not.
fn looks_like_id(word: &str) -> bool {
    word.len() >= 8
        && word.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && word.bytes().any(|b| b.is_ascii_digit())
}

pub fn answer(conn: &rusqlite::Connection, req: &Request<'_>) -> Result<Answer, rusqlite::Error> {
    let word = req.arg.split_whitespace().next().unwrap_or("");
    let one = |id: String| -> Result<Answer, rusqlite::Error> {
        let tz = time::local_offset_secs(req.now_ms);
        Ok(
            match handoff::load(conn, &id, req.now_ms, tz, req.deadline)? {
                Some(h) => Answer::Handoff {
                    text: h.for_model(),
                    session_id: id,
                },
                None => Answer::NoSuch(format!(
                    "session {} has nothing recorded",
                    source_label(&id)
                )),
            },
        )
    };
    let index = word.parse::<usize>().ok().filter(|_| word.len() < 4);
    if index.is_none() && !word.is_empty() && (looks_like_id(word) || word == req.arg.trim()) {
        match sessions::resolve_session(conn, word)? {
            SessionMatch::One(id) => {
                let here = sessions::session_in_workspace(conn, req.project_id, &id)?;
                return match here {
                    Some(_) => one(id),
                    None => Ok(Answer::NoSuch(format!(
                        "session {word} belongs to another project"
                    ))),
                };
            }
            SessionMatch::Ambiguous(_) => {
                return Ok(Answer::NoSuch(format!(
                    "more than one session begins with {word}"
                )))
            }
            SessionMatch::None if looks_like_id(word) => {
                return Ok(Answer::NoSuch(format!("no session {word} is recorded")))
            }
            SessionMatch::None => {}
        }
    }
    let list = handoff::entries(conn, req.project_id, req.current, LIST_MAX, req.deadline)?;
    match index {
        Some(n) => match n.checked_sub(1).and_then(|i| list.get(i)) {
            Some(e) => one(e.session_id.clone()),
            None => Ok(Answer::NoSuch(format!(
                "there is no number {n} in the list of {}",
                list.len()
            ))),
        },
        None => match list.as_slice() {
            [] => Ok(Answer::Nothing),
            [only] => one(only.session_id.clone()),
            _ => Ok(Answer::List(list)),
        },
    }
}

/// Gives each entry the title Claude Code gave the session, where there is
/// one.
pub fn with_titles(mut list: Vec<Entry>) -> Vec<Entry> {
    for e in &mut list {
        let probe = e
            .transcript_path
            .as_deref()
            .map(|p| transcript::probe(Path::new(p)));
        if let Some(title) = probe.and_then(|p| p.title) {
            e.title = title;
        }
    }
    list
}

/// `5h ago`.
pub fn age(ms: i64, now_ms: i64) -> String {
    format!("{} ago", time::human_age(now_ms - ms))
}

/// The list as text columns, numbered.
pub fn rows(list: &[Entry], now_ms: i64) -> String {
    let titles: Vec<String> = list
        .iter()
        .map(|e| text::truncate_chars(&e.title, 48).into_owned())
        .collect();
    let width = titles.iter().map(|t| t.chars().count()).max().unwrap_or(0);
    list.iter()
        .zip(&titles)
        .enumerate()
        .map(|(i, (e, title))| {
            format!(
                "{:>2}. {title}{}  {:<8}  {}  {}\n",
                i + 1,
                " ".repeat(width - title.chars().count()),
                age(e.last_event_ms, now_ms),
                source_label(&e.session_id),
                e.brief
            )
        })
        .collect()
}

/// An answer as the agent receives it.
pub fn for_agent(a: Answer, bin: &str, now_ms: i64) -> String {
    match a {
        Answer::Handoff { text, .. } => text,
        Answer::List(list) => format!(
            "<HANDTRUE_SESSIONS>\nRecent work in this project. Show the user this list as it is and ask \
             which one to continue. Then run `{bin} pickup <id>` with the id from the list and use \
             what it prints.\n\n{}</HANDTRUE_SESSIONS>",
            rows(&with_titles(list), now_ms).replace("HANDTRUE_SESSIONS", "HANDTRUE-SESSIONS")
        ),
        Answer::Nothing => "<HANDTRUE_SESSIONS>\nHandTrue has no earlier work recorded for this project. \
             Tell the user, and carry on with what they asked.\n</HANDTRUE_SESSIONS>"
            .to_string(),
        Answer::NoSuch(why) => format!(
            "<HANDTRUE_SESSIONS>\nNothing was picked up: {why}. Tell the user; `/pickup` alone lists \
             the sessions.\n</HANDTRUE_SESSIONS>"
        ),
    }
}

/// The event that records that `session_id` took over `source`, so that a
/// later pickup of `session_id` still knows the original goal.
pub fn event(session_id: &str, project_id: &str, source: &str, ts_ms: i64) -> NewEvent {
    NewEvent {
        dedupe_key: dedupe_key(he::PICKUP, session_id, None, Some(source), ts_ms, None),
        session_id: session_id.to_string(),
        project_id: project_id.to_string(),
        agent_id: None,
        hook_event: he::PICKUP.to_string(),
        tool_name: None,
        tool_use_id: None,
        ts_ms,
        payload: Payload {
            source: Some(source.to_string()),
            ..Default::default()
        }
        .to_json(),
        project: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_command_is_recognised() {
        assert_eq!(typed("/pickup").as_deref(), Some(""));
        assert_eq!(typed(" /pickup 2 ").as_deref(), Some("2"));
        assert_eq!(
            typed("<command-message>pickup</command-message>\n<command-name>/pickup</command-name>\n<command-args>8790abcd go on</command-args>").as_deref(),
            Some("8790abcd go on")
        );
        assert_eq!(
            typed("<command-name>/pickup</command-name><command-args>2</command-args>").as_deref(),
            Some("2")
        );
        let ide = "<ide_opened_file>The user opened the file /r/a.md in the IDE.</ide_opened_file>";
        assert_eq!(typed(&format!("{ide}\n/pickup")).as_deref(), Some(""));
        assert_eq!(typed(&format!("{ide}\n/pickup 2")).as_deref(), Some("2"));
        assert_eq!(
            typed(&format!(
                "{ide}<command-name>/pickup</command-name><command-args>2</command-args>"
            ))
            .as_deref(),
            Some("2")
        );
        for p in [
            "/pickups",
            "run /pickup",
            "pickup",
            "",
            "<ide_selection>/pickup</ide_selection> what is this?",
            "<command-name>/review</command-name><command-args>/pickup</command-args>",
        ] {
            assert_eq!(typed(p), None, "{p}");
        }
        assert!(looks_like_id("8790abcd") && looks_like_id("0199b0f2-4c31"));
        assert!(!looks_like_id("continue") && !looks_like_id("deadbeef"));
    }
}
