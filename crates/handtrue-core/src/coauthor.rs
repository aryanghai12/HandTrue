//! AI attribution in commits and pull requests: finding it, never guessing.
//!
//! A line counts only when it names a coding agent by an address or a form no
//! person has. Claude is also a given name: `Co-authored-by: Claude Dupont
//! <claude@dupont.fr>` is a person, and removing a person's credit is worse
//! than leaving an agent's (DECISIONS D160).

use crate::shell::{self, Dialect};
use regex::Regex;
use std::sync::OnceLock;

/// Addresses that belong to coding agents.
const AI_EMAILS: &[&str] = &[
    "noreply@anthropic.com",
    "claude@anthropic.com",
    "cursoragent@cursor.com",
    "noreply@openai.com",
    "codex@openai.com",
    "noreply@aider.chat",
    "aider@aider.chat",
    "gemini-code-assist@google.com",
    "copilot@github.com",
    "noreply@windsurf.com",
];

/// Account names in GitHub's `ID+name@users.noreply.github.com` addresses.
const AI_ACCOUNTS: &[&str] = &[
    "copilot",
    "claude",
    "claude[bot]",
    "copilot-swe-agent[bot]",
    "devin-ai-integration[bot]",
    "google-labs-jules[bot]",
    "gemini-code-assist[bot]",
    "chatgpt-codex-connector[bot]",
    "cursor[bot]",
];

/// Names that, with no address at all, can only be the agent.
const AI_NAMES: &[&str] = &[
    "claude",
    "claude code",
    "codex",
    "openai codex",
    "copilot",
    "github copilot",
    "cursor",
    "cursor agent",
    "aider",
    "devin",
    "gemini",
    "gemini cli",
];

/// Whether `Name <address>` is a coding agent.
pub fn is_ai_identity(identity: &str) -> bool {
    let identity = identity.trim().trim_matches(['"', '\'']);
    let (name, email) = match identity.split_once('<') {
        Some((n, e)) => (n.trim(), e.split('>').next().unwrap_or(e).trim()),
        None => (identity, ""),
    };
    let email = email.to_ascii_lowercase();
    if !email.is_empty() {
        return AI_EMAILS.contains(&email.as_str())
            || email
                .strip_suffix("@users.noreply.github.com")
                .is_some_and(|local| {
                    let account = local.rsplit('+').next().unwrap_or(local);
                    AI_ACCOUNTS.contains(&account)
                });
    }
    let name = name.to_ascii_lowercase();
    AI_NAMES.contains(&name.as_str())
        || name.strip_prefix("claude ").is_some_and(|model| {
            ["opus", "sonnet", "haiku", "fable"]
                .iter()
                .any(|m| model.starts_with(m))
        })
}

fn trailer() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[allow(clippy::unwrap_used)]
    RE.get_or_init(|| {
        Regex::new(r#"(?i)co-authored-by\s*[:=]\s*([^\r\n<"']{0,100}(?:<[^>\r\n]{0,200}>)?)"#)
            .unwrap()
    })
}

fn generated() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    #[allow(clippy::unwrap_used)]
    RE.get_or_init(|| {
        Regex::new(
            r#"(?im)(?:^|\\n|["'])[ \t]*(?:\x{1F916}[ \t]*)?(generated (?:with|by) \[(?:claude code|codex|cursor|aider|github copilot)\]\([^)\r\n]*\))"#,
        )
        .unwrap()
    })
}

/// The first AI attribution in a commit message or pull request body: a
/// co-author trailer naming an agent, or `Generated with [Claude Code](...)`
/// on a line of its own.
pub fn attribution(text: &str) -> Option<String> {
    let found = trailer()
        .captures_iter(text)
        // A literal `\n` in `-m $'...'` ends the line too.
        .map(|c| {
            (
                c.get(0),
                c[1].split("\\n").next().unwrap_or("").trim().to_string(),
            )
        })
        .find(|(_, who)| is_ai_identity(who))
        .map(|(_, who)| format!("Co-Authored-By: {who}"));
    found.or_else(|| generated().captures(text).map(|c| c[1].to_string()))
}

/// The AI attribution a command line would put into a commit or pull request.
///
/// Only the text belonging to `git commit` or `gh pr create`/`edit`/`merge` is
/// read, so searching the history for such a line is not writing one. A
/// message read from a file (`-F`) may be written by the same line, so the
/// whole line is read then; `read` returns the file's content if it exists.
pub fn in_command(
    command: &str,
    dialect: Dialect,
    read: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let lower = command.to_ascii_lowercase();
    if !lower.contains("commit") && !lower.contains("pr") {
        return None;
    }
    let ranges = shell::subcommand_ranges_in(command, dialect);
    for (i, &(from, to)) in ranges.iter().enumerate() {
        let words = shell::command_words_in(&command[from..to], dialect);
        if let Some((script, inner)) = shell::nested(&words) {
            if let Some(found) = in_command(&script, inner, read) {
                return Some(found);
            }
            continue;
        }
        if !writes_message(&words) {
            continue;
        }
        // Up to the next command: a here-document fed to this one sits there.
        let end = ranges.get(i + 1).map_or(command.len(), |r| r.0);
        let own = &command[from..end];
        // Word by word as well: an address split by quoting is whole there.
        let found = attribution(own).or_else(|| attribution(&words.join("\n")));
        if found.is_some() {
            return found;
        }
        if let Some(file) = message_file(&words) {
            let found = attribution(&command[..from]).or_else(|| attribution(&read(&file)?));
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

fn writes_message(words: &[String]) -> bool {
    if let Some(git) = shell::parse_git(words) {
        return git.sub == "commit";
    }
    let word = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    words
        .first()
        .is_some_and(|w| shell::exe_basename(w) == "gh")
        && word(1) == "pr"
        && matches!(word(2), "create" | "edit" | "merge")
}

/// The file in `-Fmsg.txt` and `-aF msg.txt`: short flags written together.
fn short_file(word: &str, next: Option<&String>) -> Option<String> {
    let flags = word.strip_prefix('-').filter(|f| !f.starts_with('-'))?;
    let at = flags.find('F')?;
    // Behind a flag that takes the rest as its value, `F` is text: `-mFix`.
    if flags[..at].contains(['m', 'C', 'c', 't', 'S', 'u', 'b', 'B', 'H', 'R']) {
        return None;
    }
    match &flags[at + 1..] {
        "" => next.cloned(),
        file => Some(file.to_string()),
    }
}

/// The file a message is read from, when it is one (`-` is standard input).
fn message_file(words: &[String]) -> Option<String> {
    let mut i = 0;
    while let Some(w) = words.get(i) {
        let value = match w.as_str() {
            "-F" | "--file" | "--body-file" => words.get(i + 1).cloned(),
            _ => w
                .strip_prefix("--file=")
                .or_else(|| w.strip_prefix("--body-file="))
                .map(str::to_string)
                .or_else(|| short_file(w, words.get(i + 1))),
        };
        if let Some(v) = value.filter(|v| v != "-") {
            return Some(v);
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const AI: &str = "Co-Authored-By: Claude Opus 4.8 <noreply@anthropic.com>";

    fn found(command: &str) -> Option<String> {
        in_command(command, Dialect::Posix, &|_| None)
    }

    #[test]
    fn agents_are_recognised_and_people_are_not() {
        for ai in [
            "Claude <noreply@anthropic.com>",
            "Claude Opus 4.8 (1M context) <noreply@anthropic.com>",
            "Claude",
            "Claude Sonnet 5",
            "Copilot <175728472+Copilot@users.noreply.github.com>",
            "copilot-swe-agent[bot] <198982749+copilot-swe-agent[bot]@users.noreply.github.com>",
            "Cursor <cursoragent@cursor.com>",
            "aider (gpt-5) <noreply@aider.chat>",
        ] {
            assert!(is_ai_identity(ai), "{ai}");
        }
        for person in [
            "Claude Dupont <claude@dupont.fr>",
            "Claude <claude.martin@example.com>",
            "Claude Dupont",
            "Jane Doe <jane@anthropic.com>",
            "Ana <1234+ana@users.noreply.github.com>",
            "Devin Booker <devin@example.com>",
            "Claude Monet <77+claudemonet@users.noreply.github.com>",
        ] {
            assert!(!is_ai_identity(person), "{person}");
        }
    }

    #[test]
    fn every_way_an_agent_writes_the_line_is_seen() {
        for c in [
            format!("git commit -m \"fix\n\n{AI}\""),
            format!("git add -A && git commit -m \"$(cat <<'EOF'\nfix: don't\n\n{AI}\nEOF\n)\" && git push"),
            format!("git commit -F - <<'EOF'\nfix\n\n{AI}\nEOF"),
            format!("cat > /tmp/m <<'EOF'\nfix\n\n{AI}\nEOF\ngit commit -F /tmp/m"),
            format!("git commit -m fix -m '{AI}'"),
            format!("git commit -m fix --trailer \"{AI}\""),
            "git commit -m fix --trailer 'Co-authored-by=Claude <noreply@anthropic.com>'".into(),
            format!("git commit -m $'fix\\n\\n{AI}\\n'"),
            format!("cd web && git -C .. commit -am 'x\n{AI}'"),
            format!("bash -c \"git commit -m 'x\n{AI}'\""),
            "gh pr create --title x --body \"y\n\n\u{1F916} Generated with [Claude Code](https://claude.com/claude-code)\"".into(),
            format!("gh pr edit 3 --body 'y\n{AI}'"),
        ] {
            assert!(found(&c).is_some(), "{c}");
        }
        let read = |p: &str| (p == "msg.txt").then(|| format!("x\n\n{AI}\n"));
        assert!(in_command("git commit --file=msg.txt", Dialect::Posix, &read).is_some());
        assert!(in_command("git commit -Fmsg.txt", Dialect::Posix, &read).is_some());
        assert!(in_command("git commit -aF msg.txt", Dialect::Posix, &read).is_some());
        assert!(in_command("git commit -m Fmsg.txt", Dialect::Posix, &read).is_none());
        assert!(in_command("git commit -mFmsg.txt", Dialect::Posix, &read).is_none());
        let ps = "git commit -m @'\nfix\n\nCo-Authored-By: Claude <noreply@anthropic.com>\n'@";
        assert!(in_command(ps, Dialect::PowerShell, &|_| None).is_some());
    }

    #[test]
    fn nothing_else_is_stopped() {
        for c in [
            "git commit -m 'fix: retries'".to_string(),
            "git commit -m 'x\n\nCo-Authored-By: Jane Doe <jane@example.com>'".into(),
            "git commit -m 'x\n\nCo-Authored-By: Claude Dupont <claude@dupont.fr>'".into(),
            format!("git log --grep '{AI}'"),
            format!("grep -r '{AI}' . ; git commit -m clean"),
            format!("echo '{AI}' > notes.txt"),
            "git commit -m 'docs: explain the Generated with Claude Code line'".into(),
            "gh pr view 3".into(),
            "npm run prettier".into(),
        ] {
            assert_eq!(found(&c), None, "{c}");
        }
    }

    #[test]
    fn the_line_is_quoted_back() {
        assert_eq!(attribution(&format!("fix\n\n{AI}\n")).as_deref(), Some(AI));
        assert_eq!(attribution("fix\n\nCo-authored-by: Jane <j@x.org>\n"), None);
        let both = format!("x\n\nCo-authored-by: Jane <j@x.org>\n{AI}");
        assert_eq!(attribution(&both).as_deref(), Some(AI));
    }
}
