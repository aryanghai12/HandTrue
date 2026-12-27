# CLI reference

Every user-facing command in the current source. `setup`, `pickup` and `set`
are not in the published 0.1.2. The help text below is the
release binary's own `--help` output (`velra.exe` on Windows prints its file
name in `Usage:`). `velra <command> --help` on your machine is
authoritative. Example outputs are real output of the release binary;
long local paths are shortened to `~/…`.

```
$ velra --help
Move your work to a fresh Claude Code session, with evidence of what was done, what was checked and what is still open.

Usage: velra <COMMAND>

Commands:
  setup    Show everything Velra would change, ask once, and set it up
  pickup   Continue earlier work: print what a session of this project left
  set      Turn one part of Velra on or off; without arguments, list them
  enable   Set Velra up without asking: hooks, skill and defaults
  disable  Remove everything Velra added, and restore your settings
  status   Show whether Velra is enabled and what it is tracking
  doctor   Diagnose the installation
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

| Command | Use it to |
|---|---|
| [`velra setup`](#velra-setup) | see every change and set Velra up, once per machine |
| [`velra pickup`](#velra-pickup) | print what an earlier session left, as `/pickup` does in Claude Code |
| [`velra set`](#velra-set) | turn one part of Velra on or off |
| [`velra enable`](#velra-enable) | set up without being asked |
| [`velra disable`](#velra-disable) | remove everything; optionally purge Velra's data |
| [`velra status`](#velra-status) | check that Velra is on and what it tracks |
| [`velra doctor`](#velra-doctor) | diagnose a broken installation |
| [`velra --version`](#velra---version) | print the version, commit and target |

**Conventions.** Human output goes to stdout, with `✓` for OK, `!` for a
warning and `✗` for a failure. Colour is off when stdout is not a terminal
or `NO_COLOR` is set. `--json` output is pretty-printed JSON on stdout in
ASCII (other characters as `\u` escapes, so a shell that decodes output
with its console code page reads the same values), and stdout carries
nothing else: a failure is `{"error": "<message>"}` with exit **1**, and a
warning that does not stop the command (`Could not catch up the reducer: …`)
goes to stderr. A usage error (an unknown flag) exits **2** with clap's
message on stderr. A reader that closes stdout early (`velra doctor | head -1`)
ends the output quietly; the command keeps its own exit status.

Commands that act on "this workspace" resolve it from the current
directory: `$CLAUDE_PROJECT_DIR` if set, otherwise the nearest ancestor
containing `.git`, otherwise the directory itself
([details](ARCHITECTURE.md#workspaces-and-sessions)). State lives in
`$VELRA_HOME` (default `~/.velra`).

---

## `velra setup`

```
Show everything Velra would change, ask once, and set it up.

This is what `npx velra` runs. `velra disable` takes it all out again.

Usage: velra setup [OPTIONS]

Options:
      --yes
          Do not ask

  -h, --help
          Print help (see a summary with '-h')
```

Lists what will change and what will not, asks `[y/N]`, and then does what
`velra enable` does. On a non-terminal stdin it changes nothing and exits 1
unless `--yes` is given. `npx velra` without arguments runs it.

## `velra pickup`

```
Continue earlier work: print what a session of this project left.

In Claude Code, type `/pickup`. Without an argument this lists the recent work when there is more than one session, and prints the handoff when there is one.

Usage: velra pickup [OPTIONS] [WHICH]...

Arguments:
  [WHICH]...
          A number from the list, a session id, or the start of one

Options:
      --list
          Only list the sessions

      --json


  -h, --help
          Print help (see a summary with '-h')
```

| Situation | Output | Exit |
|---|---|---|
| one earlier session, or `WHICH` names one | its handoff, a `<VELRA_PICKUP>` block of at most 2,500 estimated tokens | 0 |
| several, and no `WHICH` | the numbered list | 0 |
| nothing recorded here | `No earlier work is recorded for <root>.` | 0 |
| `WHICH` names no session, more than one, or one of another project | `✗ Nothing was picked up: <reason>.` | 1 |
| no database | `! No Velra database yet at …` | 1 |

`--json` gives `{"workspace_root", "sessions": [{"session_id", "title",
"last_event_ms", "evidence"}]}` for a list and `{"session_id", "tokens",
"handoff"}` for one session. Run by an agent (`CLAUDE_CODE_SESSION_ID` is
set), it leaves that session out of the list and records what it picked up.
What the handoff says: [Pickup](PICKUP.md).

## `velra set`

```
Turn one part of Velra on or off; without arguments, list them

Usage: velra set [OPTIONS] [FEATURE] [VALUE]

Arguments:
  [FEATURE]  coauthor, evidence-line, held-message, state-file or plan-suggestion
  [VALUE]    on or off

Options:
      --here  Only in the current project
  -h, --help  Print help
```

Without arguments it lists each part and whether it is on here. `--here` acts
on the current project only. Turning `state-file` off removes the file and its
exclude line; `coauthor` also adds or removes the `attribution` setting. What
each part does: [Pickup](PICKUP.md#turning-parts-off).

## `velra enable`

```
Set Velra up without asking: hooks, skill and defaults

Usage: velra enable [OPTIONS]

Options:
      --dry-run  Print the change as a diff without writing anything
  -h, --help     Print help
```

It also installs the `/pickup` skill (never over one that is not Velra's),
adds the empty `attribution` setting when yours says nothing about it, and
writes `options.json`, which turns the parts on `velra set` lists on.

Writes Velra's 13 hook handlers into the user-level Claude Code settings
file (`~/.claude/settings.json`, or `$CLAUDE_CONFIG_DIR/settings.json`; a
symlinked file is followed). It detects the Claude Code version first and
skips hooks that version does not support. It backs the file up to
`~/.velra/backups/settings.json.<timestamp>.bak` first (byte for byte; no
backup when there was no file), and preserves comments, key order,
formatting and a UTF-8 byte order mark. Velra handlers registered under
several binary paths are reduced to one. `--dry-run` writes nothing at all,
`$VELRA_HOME` included.

The file is replaced in one step (a temp file renamed over it), never
rewritten in place. Whether another program changed it since it was read is
checked immediately before the rename; if so, the edit is recomputed from
what is there, up to three times. When Windows refuses the replacement
because another program holds the file open, it is retried for up to a
second; if it still fails, or the file is read-only, the message names the
file and says it is unchanged.

```
$ velra enable
✓ Velra enabled for Claude Code.
  Settings: ~/.claude/settings.json  (backup: ~/.velra/backups/settings.json.<timestamp>.bak)

  … what else was set up, on the first run …

Nothing else required. Keep coding normally.
Tip: to continue earlier work, start a new Claude Code session and type /pickup in its message box.
```

| Situation | Output | Exit |
|---|---|---|
| already enabled | `✓ Velra already enabled.` | 0 |
| `--dry-run` | a unified diff, then `(dry run: nothing was written)` | 0 |
| settings file did not exist | creates it and says `Created …` | 0 |
| Claude Code settings directory missing | creates it; `! Claude Code not detected; hooks registered and will activate when it is installed.` | 0 |
| hooks unsupported by the detected version | `Skipped (needs a newer Claude Code, <version>): …` | 0 |
| `"disableAllHooks": true` in settings | `! "disableAllHooks": true is set, so no hooks run until you remove it.` | 0 |
| settings file unparseable, or not writable | `✗ <reason>`; nothing written | 1 |

Run it **with the binary you intend to keep**: the registered command is
that binary's absolute path, resolved to a stable `PATH` entry when the
binary lives in a versioned package-manager directory. Running it again
repairs a moved binary.

## `velra disable`

```
Remove everything Velra added, and restore your settings

Usage: velra disable [OPTIONS]

Options:
      --purge    Also delete ~/.velra (backups are kept)
      --yes      Skip the confirmation prompt for --purge
      --dry-run  Print the change as a diff without writing anything
  -h, --help     Print help
```

Removes Velra's handlers, its `/pickup` skill, the `attribution` setting it
added, and every state file with its exclude line. If the settings file had no `hooks` key
before `velra enable`, the key is removed too, so the file is byte-identical
to its pre-enable state. `--purge` deletes everything in `$VELRA_HOME`
except `backups/`, after a `[y/N]` prompt; on a non-terminal stdin the
prompt answers no unless `--yes` is given.

```
$ velra disable
✓ Velra disabled. Claude Code is otherwise untouched.
  Settings: ~/.claude/settings.json  (backup: ~/.velra/backups/settings.json.<timestamp>.bak)
```

Exit 0 on success, including "was not enabled; nothing to remove"; 1 if the
settings file cannot be read or written, or a purge partly fails.

## `velra status`

```
Show whether Velra is enabled and what it is tracking

Usage: velra status [OPTIONS]

Options:
      --json
  -h, --help  Print help
```

```
$ velra status
✓ Enabled (11 hook handlers registered)
  Claude Code: 2.1.358 (from VS Code extension)
  Binary:      ~/.cargo/bin/velra
  Database:    ~/.velra/velra.db (13780 KiB)
  Tracking:    91 session(s), 3508 event(s)
  Last event:  0s ago
  Features:    all on (`velra set` lists them)
```

- `Claude Code:` shows the detected version and how it was found
  ([detection order](CONFIGURATION.md#claude-code-version-compatibility)).

`--json` fields: `enabled`, `handlers`, `expected_handlers`, `binary`,
`binary_exists`, `claude_code`, `db_path`, `db_bytes`, `sessions`, `events`,
`last_event_age`, `features`, `database_error` (`null`, or why the database
will not open), `workspace_root`, `healthy`.

**Exit:** 0 when healthy (hooks registered, the recorded binary exists, the
database opens at this schema), 1 otherwise.

## `velra doctor`

```
Diagnose the installation

Usage: velra doctor [OPTIONS]

Options:
      --json
  -h, --help  Print help
```

Runs every check and prints one line each:

| Check | Fails (✗) when | Warns (!) when |
|---|---|---|
| settings parse | the file exists but does not parse, or its path cannot be determined | the file does not exist yet |
| binary | the recorded binary is missing | no binary recorded (`velra enable` never ran) |
| hook registrations | no Velra hooks registered | some expected registrations missing |
| `disableAllHooks` | — | it is `true` |
| Claude Code features | — | the version does not send `prompt_id` (a prompt is then told apart by its time) |
| database | it will not open | journal mode is not WAL; more than 5,000 unreduced events; no hook event ever recorded |
| spool | — | more than 1,000 spooled events waiting |
| corrupt databases | — | rotated `*.corrupt-*` files exist in `$VELRA_HOME` |
| filesystem | — | `$VELRA_HOME` looks like a network file system |
| errors log | — | recent lines in `logs/errors.log` (the last three are shown) |

```
$ velra doctor
✓ settings parse: ~/.claude/settings.json
✓ binary: ~/Videos/Velra/target/release/velra.exe
✓ 11 hook handlers registered across 8 events
✓ database: WAL, schema v4
✓ last hook event 7d ago
✓ no recent errors
```

`--json` prints `{"checks": [{"level": "ok|warn|fail", "message": …}], "healthy": bool}`.
**Exit:** 1 if any check failed, else 0. Warnings do not fail.

## `velra --version`

```
$ velra --version          # a build of 77328b0 on a Windows GNU host
velra 0.1.2 (77328b098, x86_64-pc-windows-gnu)
```

The version, the commit the binary was built from (9 characters of
`HEAD`), and the target triple. A build from a tree with uncommitted changes
still reports `HEAD`. Quote this line in bug reports.

## Internal entry points

Two more commands exist for Claude Code to invoke, never for you:
`velra hook <event>` (one per registered hook, reading the hook JSON on
stdin) and `velra reduce` (the async reducer). They bypass the CLI parser,
**always exit 0**, never write to stderr, and write at most one JSON object
to stdout. They appear in your settings file after `velra enable`. See
[Architecture → Fail-open hooks](ARCHITECTURE.md#fail-open-hooks).

---

[← README](../README.md) · [Pickup](PICKUP.md) · [Configuration](CONFIGURATION.md) · [Troubleshooting](TROUBLESHOOTING.md)
