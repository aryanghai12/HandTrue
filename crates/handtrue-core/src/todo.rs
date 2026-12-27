//! The agent's plan and task list, as its own tools last left them.
//!
//! What an agent says it still has to do is the best available answer to
//! "what is open" -- and only that: it is the agent's word, and every place
//! that shows it says so (DECISIONS D157).

use crate::event::{Payload, TodoChange, TodoItem};
use crate::model::hook_event as he;
use crate::{redact, text};
use rusqlite::Connection;
use serde_json::Value;

/// Items kept per call, and characters per item.
const ITEMS_MAX: usize = 40;
const TEXT_CHARS: usize = 200;

fn clean(s: &str) -> String {
    let s = text::collapse_whitespace(&redact::redact(s));
    text::truncate_chars(s.trim(), TEXT_CHARS).into_owned()
}

fn string(v: &Value, key: &str) -> Option<String> {
    match v.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// What a plan or task tool call changed. `None` when it changed nothing
/// readable.
pub fn read(tool: &str, input: &Value, response: &Value) -> Option<TodoChange> {
    match tool {
        "TodoWrite" => {
            let items = input.get("todos")?.as_array()?;
            Some(TodoChange::List(
                items
                    .iter()
                    .take(ITEMS_MAX)
                    .filter_map(|t| {
                        Some(TodoItem {
                            id: string(t, "id"),
                            text: clean(&string(t, "content")?),
                            status: string(t, "status").unwrap_or_default(),
                        })
                    })
                    .collect(),
            ))
        }
        "TaskCreate" => Some(TodoChange::Add(TodoItem {
            id: response
                .get("task")
                .and_then(|t| string(t, "id"))
                .or_else(|| string(response, "taskId")),
            text: clean(&string(input, "subject")?),
            status: "pending".into(),
        })),
        "TaskUpdate" => Some(TodoChange::Update(TodoItem {
            id: Some(string(input, "taskId")?),
            text: string(input, "subject")
                .map(|s| clean(&s))
                .unwrap_or_default(),
            status: string(input, "status").unwrap_or_default(),
        })),
        "ExitPlanMode" => {
            let plan = string(input, "plan").or_else(|| string(response, "plan"))?;
            let steps = plan_steps(&plan);
            (!steps.is_empty()).then_some(TodoChange::Plan(steps))
        }
        _ => None,
    }
}

/// The steps of a plan written in Markdown: its outermost list items, or its
/// first lines when it has no list. Items ticked off (`- [x]`) are left out.
pub fn plan_steps(plan: &str) -> Vec<String> {
    let mut items: Vec<(usize, String)> = Vec::new();
    let mut fenced = false;
    for raw in plan.lines() {
        let l = raw.trim_start();
        if l.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let digits = l.bytes().take_while(u8::is_ascii_digit).count();
        let body = l
            .strip_prefix("- ")
            .or_else(|| l.strip_prefix("* "))
            .or_else(|| {
                (digits > 0)
                    .then(|| {
                        l[digits..]
                            .strip_prefix(". ")
                            .or(l[digits..].strip_prefix(") "))
                    })
                    .flatten()
            });
        let Some(body) = body else { continue };
        if body.starts_with("[x]") || body.starts_with("[X]") {
            continue;
        }
        let body = clean(&body.trim_start_matches("[ ]").replace("**", ""));
        if !body.is_empty() {
            items.push((raw.len() - l.len(), body));
        }
    }
    let outer = items.iter().map(|(i, _)| *i).min().unwrap_or(0);
    let mut out: Vec<String> = items
        .into_iter()
        .filter(|(i, _)| *i == outer)
        .map(|(_, t)| t)
        .collect();
    if out.is_empty() {
        out = plan
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("```"))
            .take(3)
            .map(clean)
            .collect();
    }
    out.truncate(ITEMS_MAX);
    out
}

/// The plan and task list of a session, folded from its tool calls.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Todo {
    pub items: Vec<TodoItem>,
    pub plan: Vec<String>,
}

impl Todo {
    fn apply(&mut self, change: TodoChange) {
        match change {
            TodoChange::List(items) => self.items = items,
            TodoChange::Add(item) => self.items.push(item),
            TodoChange::Update(u) => {
                let Some(item) = self.items.iter_mut().find(|i| i.id == u.id) else {
                    return;
                };
                if !u.text.is_empty() {
                    item.text = u.text;
                }
                if !u.status.is_empty() {
                    item.status = u.status;
                }
            }
            // A new plan is new work: the list of the old one no longer
            // says what is open.
            TodoChange::Plan(steps) => {
                self.plan = steps;
                self.items.clear();
            }
        }
    }

    /// Items not finished, in order.
    pub fn open(&self) -> impl Iterator<Item = &TodoItem> {
        self.items
            .iter()
            .filter(|i| !matches!(i.status.as_str(), "completed" | "deleted"))
    }
}

/// Reads a session's [`Todo`] from its events since its last `/clear`.
/// Subagents keep lists of their own, which are not the session's.
pub fn load(conn: &Connection, session_id: &str) -> rusqlite::Result<Todo> {
    let mut todo = Todo::default();
    let rows: Vec<String> = conn
        .prepare_cached(
            "SELECT payload FROM events WHERE session_id = ?1 AND hook_event = ?2 \
             AND tool_name IN ('TodoWrite', 'TaskCreate', 'TaskUpdate', 'ExitPlanMode') \
             AND agent_id IS NULL AND id > COALESCE((SELECT MAX(id) FROM events \
               WHERE session_id = ?1 AND hook_event = 'SessionStart' \
               AND json_valid(payload) AND json_extract(payload, '$.source') = 'clear'), 0) \
             ORDER BY ts_ms, id",
        )?
        .query_map([session_id, he::POST_TOOL_USE], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for payload in rows {
        if let Some(change) = Payload::from_json(&payload).todo {
            todo.apply(change);
        }
    }
    Ok(todo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_list_and_its_updates_leave_what_is_open() {
        let mut t = Todo::default();
        let none = json!({});
        for (tool, input, response) in [
            (
                "TaskCreate",
                json!({"subject": "Reuse  the key"}),
                json!({"task": {"id": "1"}}),
            ),
            (
                "TaskCreate",
                json!({"subject": "Handle timeouts"}),
                json!({"task": {"id": 2}}),
            ),
            (
                "TaskUpdate",
                json!({"taskId": "1", "status": "completed"}),
                none.clone(),
            ),
            (
                "TaskUpdate",
                json!({"taskId": "2", "subject": "Handle the timeouts"}),
                none.clone(),
            ),
            (
                "TaskUpdate",
                json!({"taskId": "9", "status": "completed"}),
                none.clone(),
            ),
        ] {
            t.apply(read(tool, &input, &response).unwrap());
        }
        let open: Vec<&str> = t.open().map(|i| i.text.as_str()).collect();
        assert_eq!(open, ["Handle the timeouts"]);

        let list = json!({"todos": [
            {"content": "a", "status": "completed", "activeForm": "A"},
            {"content": "b", "status": "in_progress", "activeForm": "B"}]});
        t.apply(read("TodoWrite", &list, &none).unwrap());
        assert_eq!(t.open().count(), 1);
        t.apply(TodoChange::Plan(vec!["c".into()]));
        assert_eq!((t.open().count(), t.plan.len()), (0, 1));

        assert_eq!(read("TodoWrite", &json!({"todos": "x"}), &none), None);
        assert_eq!(read("Read", &none, &none), None);
    }

    #[test]
    fn plan_steps_are_the_outer_list() {
        let plan = "# Retry\n\nContext.\n\n1. **Reuse** the key\n   - in client.py\n2. Handle timeouts\n- [x] done\n```\n- not a step\n```\n";
        assert_eq!(plan_steps(plan), ["Reuse the key", "Handle timeouts"]);
        assert_eq!(plan_steps("# T\nJust do it."), ["Just do it."]);
        assert!(plan_steps("").is_empty());
    }
}
