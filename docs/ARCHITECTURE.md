# Architecture

HandTrue records what a Claude Code session does, through hooks, into a local
SQLite ledger. When a new session asks with `/pickup`, it builds a handoff
from that ledger and the files on disk. No model is called and nothing uses
the network.

```
Claude Code hook
  → normalise, redact, cap          handtrue hook <event>
  → events table, or a spool file   when the database is busy
  → reducer                         events in logical order → goal, rules, checks, edits, reverts
  → handoff                         ledger + disk, when /pickup asks
```

## Two crates

`handtrue-core` holds the logic and never talks to Claude Code. `handtrue` is the
binary.

| In `handtrue-core` | Does |
|---|---|
| `db`, `eventlog`, `spool`, `event` | the ledger: schema v4, forward-only migrations, no-loss appends |
| `order`, `reducer` | logical event order; events into tables; rebuilding a session when an event arrives late |
| `prompt`, `material`, `intent`, `constraint` | what the user typed, as opposed to pasted or injected text; the goal; the rules |
| `commands`, `runner`, `runs`, `testids`, `shell` | what a command line ran, where, whether its output proves a result, and whether it covers an earlier one |
| `revert`, `git`, `hash` | which edits were undone, by content |
| `changes`, `evidence` | what changed on disk since a check, and how that is said |
| `snapshot`, `handoff`, `todo`, `sessions` | what one session was about; the handoff; the session list |
| `coauthor`, `redact`, `transcript`, `workspace` | attribution lines; secrets; title and size of a transcript; workspace identity |

| In `handtrue` | Does |
|---|---|
| `main`, `hook`, `normalize` | the hook path: straight from `argv`, one JSON object at most, a 250 ms watchdog |
| `pickup`, `held`, `statefile`, `gitcmd` | `/pickup`; the held message; `.handtrue/STATE.md`; the one `git log` |
| `cli`, `setup`, `settings`, `options`, `compat`, `home`, `log`, `atomic` | commands, installation, settings edits that keep comments, version gates |

## Capture

A hook arms its event before it does anything slow. When the watchdog ends it,
the armed event goes to the spool, so a deadline costs detail, not the event.
Strings are redacted before they are capped or stored.

Around a `git restore`, `checkout`, `reset`, `stash` or `commit`, the session's
files are hashed before and after. That is how a revert is recognised by
content and credited to the command that made it.

## Order and rebuilding

Direct events keep the order they were stored in. A spooled event is placed by
its own clock. When that puts it before events already folded, the session's
tables are rebuilt from the log. The tables depend only on the events, never on
how they arrived.

## When a check counts as passed

Agents pipe and chain nearly every check, so the exit status usually belongs to
`tail`. A run is `PASS` only when the runner's own status is what the shell
reported, or its own summary is in the output and says so. Anything else is
`UNKNOWN` (D151, D154).

## What changed since

`changes::since` walks the workspace and compares file times with the time of a
check. A time says that a file was written, not that it is different. So after
each batch of tools the reducer also remembers what every file holds, from the
moment it last changed (`disk_versions`; hashes only). A file that holds now what
it held when the check ran has not changed (D170), and one that was there and is
gone has (D178).

A walk that ran out of time says "not checked", never "no changes".

## The handoff

`handoff::load` follows the chain of sessions that picked each other up (at
most five) and merges them: the first goal and what the user said since, all
rules, the newest run of each check, what is open and who says so, what was tried
and reverted, and the lines to open first. `for_model` prints it within 2,500 estimated tokens, giving up
detail before the goal, the rules and the evidence. `for_state_file` prints the
same facts for the person.

It reaches the model through `UserPromptSubmit` when the user types `/pickup`.
Where the hook had no time, the skill has the agent run `handtrue pickup`.

## Workspaces and sessions

A workspace is `$CLAUDE_PROJECT_DIR`, else the nearest ancestor with `.git`,
else the directory, by its canonical path. One session's work is only ever
handed to another session of the same workspace. `/clear` and a `task:` prompt
start a new epoch within a session; a handoff covers the newest epoch that
holds anything.

## Fail-open hooks

Every hook exits 0, writes nothing to stderr, and at most one JSON object to
stdout, whatever happens. Two things are ever stopped, both on purpose: a
commit or pull request with an AI co-author line, and once per return the first
message into a very large, cold session (D162).

[← README](../README.md) · [Guarantees](GUARANTEES.md) · [Development](DEVELOPMENT.md)
