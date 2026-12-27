# Configuration

HandTrue needs no configuration. Everything on this page is optional.

- [Files and directories](#files-and-directories)
- [Environment variables](#environment-variables)
- [Hook registration](#hook-registration)
- [Claude Code version compatibility](#claude-code-version-compatibility)
- [Failure behaviour](#failure-behaviour)
- [Inspecting the active configuration](#inspecting-the-active-configuration)

---

## Files and directories

HandTrue's state lives in **`$HANDTRUE_HOME`**: by default `~/.handtrue`, or
`%USERPROFILE%\.handtrue` on Windows. On POSIX the directory is created `0700`
and files `0600`.

| Path | Contents | Safe to delete? |
|---|---|---|
| `handtrue.db` (+ `-wal`, `-shm`) | SQLite event log and derived task state, schema v4, WAL mode | only through `handtrue disable --purge`; all history is lost |
| `spool/` | events written while the database was busy, ingested by the next reducer pass | no: it is recorded state waiting to land |
| `spool/bad/` | spool files that were not an event (not UTF-8, not JSON, not an object); never ingested | yes, after reading them if you are reporting a bug |
| `logs/errors.log` | one line per internal error or refusal; rotated at 1 MiB, 3 files kept | yes |
| `logs/debug.log` | per-invocation timing, only with `HANDTRUE_LOG=debug` | yes |
| `backups/settings.json.<timestamp>.bak` | your Claude Code settings as they were before each `enable`/`disable` | kept even by `--purge` |
| `state.json` | what `handtrue enable` did: binary path, settings path, versions | rewritten by `enable` |
| `options.json` | which parts are off, everywhere or by project (`handtrue set`) | the parts it controls stay off until `handtrue enable` |
| `state-files/` | which repositories hold a state file, for `disable` | no |
| `disabled` | if this file exists, every hook exits immediately | yours: the kill switch |
| `bin/`, `cache/` | installer binary; npm launcher download cache; `cache/held/`, which returns to a session were held | by uninstalling |
| `handtrue.db.corrupt-*` | a damaged database, moved aside before starting a new one | after you have looked |
| `handtrue.db.rotate-lock` | an empty file, locked by whoever has the database open, so that a damaged one is moved aside only when nobody is writing to it | yes, while no hook is running |

Outside `$HANDTRUE_HOME` HandTrue edits your user-level Claude Code settings file
([Hook registration](#hook-registration)), installs `skills/pickup/SKILL.md`
beside it, and writes `.handtrue/STATE.md` in Git repositories
([Pickup](PICKUP.md#the-state-file)). `handtrue disable` takes all three out.

## Environment variables

Read by the binary at runtime:

| Variable | Effect | Default |
|---|---|---|
| `HANDTRUE_HOME` | state directory | `~/.handtrue` |
| `HANDTRUE_DISABLE=1` | kill switch: every hook exits immediately without touching the database | unset |
| `VELRA_DISABLE=1` | the same, under the earlier name | unset |
| `VELRA_HOME` | where `enable` finds the record of Velra, the earlier name ([From Velra](INSTALL.md#from-velra)) | `~/.velra`; not looked for when `HANDTRUE_HOME` is set |
| `HANDTRUE_LOG=debug` | per-invocation timing in `logs/debug.log` | unset |
| `HANDTRUE_CLAUDE_VERSION` | assume this Claude Code version instead of detecting it, for example `2.1.280` | detected |
| `CLAUDE_CONFIG_DIR` | where Claude Code's `settings.json` lives, honoured as Claude Code honours it | `~/.claude` |
| `CLAUDE_PROJECT_DIR` | the workspace root, overriding the git-root search (Claude Code sets it for hooks) | unset |
| `NO_COLOR` | plain CLI output | unset |

Hooks read the environment of the **Claude Code process**. Set hook
variables such as `HANDTRUE_LOG` and `HANDTRUE_DISABLE` where you start `claude`,
not in the terminal where you run `handtrue`.

Read only by the installers and the npm launcher: `HANDTRUE_VERSION`,
`HANDTRUE_NO_MODIFY_PATH`, `HANDTRUE_DOWNLOAD_BASE`, `HANDTRUE_BINARY`,
`HANDTRUE_NO_DOWNLOAD` ([Install](INSTALL.md)).

Variables named `HANDTRUE_TEST_*` exist only in test builds compiled with the
`fault-injection` feature. A release binary ignores them.

## Hook registration

`handtrue enable` edits `~/.claude/settings.json` (or
`$CLAUDE_CONFIG_DIR/settings.json`) and adds these 11 handlers across 8
events, each running `<absolute path to handtrue> <args>`:

| Event | Matcher | Command | Mode | Timeout | Registered when |
|---|---|---|---|---|---|
| `SessionStart` | — | `hook session-start` | sync | 10 s | Claude Code ≥ 1.0.62 |
| `UserPromptSubmit` | — | `hook user-prompt-submit` | sync | 10 s | always |
| `PreToolUse` | `Write\|Edit\|MultiEdit\|NotebookEdit` | `hook pre-tool-use` | sync | 10 s | always |
| `PreToolUse` | `Bash` | `hook pre-tool-use` | sync | 10 s | always |
| `PreToolUse` | `PowerShell` | `hook pre-tool-use` | sync | 10 s | ≥ 2.1.84 |
| `PostToolUse` | `*` | `hook post-tool-use` | sync | 10 s | always |
| `PostToolUseFailure` | `*` | `hook post-tool-use-failure` | sync | 10 s | ≥ 2.1.119 |
| `PostToolBatch` | — | `reduce` | async | 30 s | ≥ 2.1.268 |
| `Stop` | — | `hook stop` | sync | 10 s | always |
| `Stop` | — | `reduce` | async | 30 s | ≥ 2.1.23 |
| `SessionEnd` | — | `hook session-end` | sync | 1 s | ≥ 1.0.85 |

The timeouts are Claude Code's limits. HandTrue's own watchdog ends a
synchronous hook after 250 ms ([Failure behaviour](#failure-behaviour)).

`enable` also adds `"attribution": {"commit": "", "pr": ""}`, which turns off
Claude Code's co-author line, unless the file already has `attribution` or
`includeCoAuthoredBy`. `disable` removes it if it is unchanged.

Only HandTrue's own handlers, and those of Velra, its earlier name, are ever
added or removed, and `enable` reduces
HandTrue handlers registered under several binary paths to one. Your other
hooks, settings, comments, key order and a UTF-8 byte order mark are left
alone. Project-level `.claude/settings*.json` is never touched. If
`"disableAllHooks": true` is set, no hooks run, and `enable` and `doctor`
warn about it.

## Claude Code version compatibility

`handtrue enable`, `status` and `doctor` detect the Claude Code version in this
order:

1. `HANDTRUE_CLAUDE_VERSION`, if set;
2. `claude --version`, run from the first absolute directory on `PATH` that
   holds `claude` (on Windows `claude.exe`, `claude.cmd` or `claude.bat`),
   never from the current directory, with a 3-second timeout after which it
   and every process it started are stopped;
3. the installed VS Code extension's version;
4. otherwise, the newest version this build knows (2.1.269), and it says so.

The version decides which hooks are registered (table above). Other gates:
the exec form of hook commands (≥ 2.1.139), the `if` field (≥ 2.1.85), and
`prompt_id` in hook input (≥ 2.1.196; without it a prompt is told apart by its
time, and `doctor` warns). After upgrading Claude
Code across one of those versions, run `handtrue enable` again.

The hook payloads HandTrue depends on are replayed in the test suite from
fixtures of Claude Code 2.1.268 and 2.1.272 (`tests/fixtures/claude-code/`). The live benchmark ran on 2.1.358.

## Failure behaviour

Every hook invocation:

- exits **0**, always, including on panic, timeout, a locked or corrupt
  database, or a read-only `$HANDTRUE_HOME`;
- writes **nothing** to stderr;
- writes to stdout either nothing or exactly one JSON object;
- gives up rather than hold Claude Code up: a 250 ms watchdog on
  synchronous hooks and 1 s on the async reducer. An event already built
  when the watchdog fires is spooled; a deadline while input is still being
  read loses that event and logs it.

Errors go to `logs/errors.log` and are surfaced by `handtrue doctor`. If HandTrue
is ever the reason a Claude Code session misbehaves, that is a bug; see
[Contributing](../CONTRIBUTING.md#reporting-bugs-and-security-issues).

To switch HandTrue off:

| Scope | How |
|---|---|
| one Claude Code session | `HANDTRUE_DISABLE=1 claude` |
| every session, until undone | create `~/.handtrue/disabled` |
| remove the hooks | `handtrue disable` |

## Inspecting the active configuration

```bash
handtrue status --json      # binary, detected Claude Code version, database, handler counts
handtrue doctor             # settings file, registrations, database, logs
handtrue enable --dry-run   # the diff between your settings and what HandTrue would register
cat ~/.handtrue/state.json  # what `handtrue enable` recorded
```

---

[← README](../README.md) · [Install](INSTALL.md) · [CLI reference](CLI.md) · [Troubleshooting](TROUBLESHOOTING.md)
