# End-to-end checklist

A scripted manual pass against a real Claude Code install. Required before
every release. Record the Claude Code version and paste the result table into
the release PR.

| Field | Value |
|---|---|
| Velra version | `velra --version` output |
| Claude Code version | `claude --version` output |
| Platform | macOS / Linux / Windows + arch |
| Date | |
| Performed by | |

Before starting, `python scripts/smoke.py` runs the same flow against a local
release build in a temporary directory. It catches anything broken end to end
without a real Claude Code session, so do that first and use this checklist
for what only a live session can show.

## Setup

1. Fresh install from the published artifact (not a local build):

   ```sh
   # macOS / Linux
   curl -LsSf https://raw.githubusercontent.com/aryanghai12/velra/main/install/install.sh | sh
   # Windows (PowerShell)
   irm https://raw.githubusercontent.com/aryanghai12/velra/main/install/install.ps1 | iex

   velra --version       # must be the version being released
   velra enable
   velra doctor          # every line ✓ or an explained !
   ```

   The installers fetch the latest *published* release. Before the release
   is published, run this checklist against a local release build instead
   (`cargo build --release -p velra`), and repeat steps 1 to 5 against
   the published artifact afterwards ([RELEASING.md](RELEASING.md)).

2. Create a sample repository with a failing test:

   ```sh
   mkdir -p /tmp/velra-e2e && cd /tmp/velra-e2e && git init
   printf 'def add(a, b):\n    return a - b\n' > calc.py
   printf 'from calc import add\n\ndef test_add():\n    assert add(2, 2) == 4\n' > test_calc.py
   git add -A && git commit -m "initial"
   ```

## Steps

| # | Step | Expected | Result |
|---|---|---|---|
| 1 | Start `claude` in the sample repo. | Session starts normally; no hook errors in the transcript. | |
| 2 | Prompt (≥ 20 chars): "fix the failing add test without changing the test file". | — | |
| 3 | Let Claude edit `calc.py` and run `pytest` (it fails at least once). | — | |
| 4 | Ask Claude to revert with `git restore calc.py`, then try a different edit and run the tests. | One `Velra:` line after the turn. `.velra/STATE.md` exists; `git status` does not show it. | |
| 5 | Start a new session and type `/pickup`. | The agent names the goal, the checks and what is open without re-reading the project, and does not re-propose the reverted change. With several sessions it shows a list first. | |
| 6 | Kill Claude Code in the middle of a turn, start a new session, type `/pickup`. | The work up to the kill is there; "no recorded end" is stated. | |
| 7 | Commit, switch to another branch and back, start a new session, `/pickup`. | The last check says "no changes since". | |
| 8 | Return to a session of over 200K tokens after more than an hour and send a message. | It is held once, with your text still at hand. Sent again, it goes through. | |
| 9 | Ask the agent to commit with a `Co-Authored-By: Claude` line. | The commit has no such line. | |
| 10 | Run `/compact`, then go on working. | Nothing from Velra; no hook errors. | |
| 11 | `velra disable`, then one more turn. | The settings file is byte-identical to the backup in `~/.velra/backups/`; no message from Velra. | |

Do steps 4 to 9 in the terminal, in VS Code and in the desktop app. No automated
test can show how these look.

## Verification commands

```sh
# The settings file is byte-identical to the backup taken before `enable`:
diff <(cat ~/.claude/settings.json) ~/.velra/backups/settings.json.*.bak && echo "byte-identical"

# No stderr and exit 0 from every hook, with a real payload:
cat tests/fixtures/claude-code/*/post_tool_use_edit.json | velra hook post-tool-use; echo "exit=$?"

# Nothing Velra wrote shows up in the repository (.velra/ is excluded locally):
git -C /tmp/velra-e2e status --porcelain
```

## Sign-off

- [ ] Every step above passed on the recorded Claude Code version.
- [ ] `velra doctor` is clean on a fresh install.
- [ ] From a fresh install, leaving a session and continuing in a new one took `velra setup`, a new `claude` and `/pickup`.
