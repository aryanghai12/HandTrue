# Security and privacy

HandTrue is local-first. It has no accounts, no telemetry and no API keys, and
makes **no network requests at runtime**. The only network access in the
project is an installer or the npm launcher downloading a release archive
from GitHub and checking its SHA-256.

This page lists what HandTrue stores, what it protects against, and what it
does not. It makes no general claim that HandTrue is "secure".

- [Reporting a vulnerability](#reporting-a-vulnerability)
- [Persistence surfaces](#persistence-surfaces)
- [What is captured from a session](#what-is-captured-from-a-session)
- [Transcripts](#transcripts)
- [Redaction](#redaction)
- [What crosses from one session to another](#what-crosses-from-one-session-to-another)
- [Paths, processes and settings](#paths-processes-and-settings)
- [Diagnostics](#diagnostics)
- [Fail-open design](#fail-open-design)
- [Residual risks](#residual-risks)
- [Turning it off and purging](#turning-it-off-and-purging)
- [Supported versions](#supported-versions)

---

## Reporting a vulnerability

Open a **private security advisory** on the GitHub repository rather than a
public issue. Include the HandTrue version (`handtrue --version`), your platform
and a reproduction. We aim to acknowledge within 72 hours.

## Persistence surfaces

Everything HandTrue writes is under `$HANDTRUE_HOME` (default `~/.handtrue`,
`%USERPROFILE%\.handtrue` on Windows), plus the `/pickup` skill and one edit to
your Claude Code settings file, and `.handtrue/STATE.md` in Git repositories. On POSIX the directory is created `0700` and files `0600`
(`security::state_files_are_private_on_posix`). On Windows the files take
the default permissions of your user profile; HandTrue sets no ACLs of its own.

| Path | Contents |
|---|---|
| `handtrue.db` (+ `-wal`, `-shm`) | the redacted event log and derived task state (SQLite) |
| `spool/` | redacted events written while the database was busy |
| `logs/errors.log`, `logs/debug.log` | internal errors and refusals; per-hook timing only with `HANDTRUE_LOG=debug` |
| `backups/` | copies of your Claude Code settings file, taken before each edit |
| `state.json`, `options.json`, `disabled` | what `enable` did; which parts are off; the kill switch |
| `state-files/` | which repositories hold a state file |
| `handtrue.db.corrupt-*` | a database moved aside because it was damaged |

Inside a repository HandTrue writes only `.handtrue/STATE.md`, a redacted summary of
the current work, and only once `.handtrue/` is in that clone's
`.git/info/exclude`, so that Git leaves it out of every commit. It takes the
default permissions of the repository. `handtrue set state-file off` turns it off
and removes it. HandTrue never touches project-level `.claude/settings*.json`. In
your user-level settings file it edits only its own handlers, and adds an empty
`attribution` setting when there is none.

## What is captured from a session

Per hook event, redacted and then size-capped (a whole event is at most
16 KiB):

- **user prompts**, up to 4 KiB. Constraints and rejected approaches are
  extracted from the full prompt before it is capped. Context a client
  injects around a prompt (for example `<ide_opened_file>`) is recognised
  and not treated as the user's words;
- **file activity**: paths, content hashes, line counts, and a short
  before/after excerpt of an edit;
- **commands**, up to 2 KiB, and the last 8 KiB of their output,
  ANSI-stripped;
- **test, build and lint outcomes**, with a short failure excerpt;
- **the agent's plan and task list** (item texts, up to 200 characters each);
- **the end of each turn**: up to 1 KiB of the agent's last message, for what
  it says is done and comes next;
- **lifecycle facts**: session start and end.

HandTrue does not store whole files (only hashes), does not record the
assistant's other replies or its reasoning, and does not call any model.

## Transcripts

HandTrue reads Claude Code's transcripts in two places and stores nothing from
them: up to 256 KiB from the start of a listed session's transcript, for its
title, and the last 1 MiB of the current one, to see whether a returning
session is large and cold.

## Redaction

Every string is redacted before it is written anywhere, the spool
included.
Matches become `[REDACTED:<kind>]`. The detectors (`crates/handtrue-core/src/redact.rs`):

| Kind | Matches |
|---|---|
| `private_key` | PEM and PGP private key blocks |
| `aws_access_key`, `aws_secret_key` | AWS access key ids; secret-key assignments |
| `github_token` | `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_` tokens |
| `gitlab_token`, `npm_token`, `pypi_token`, `huggingface_token`, `sendgrid_key`, `digitalocean_token` | those providers' key formats |
| `api_key` | `sk-` and `sk-ant-` style keys |
| `slack_token`, `google_api_key`, `stripe_key` | those providers' key formats |
| `jwt` | JSON Web Tokens |
| `url_credentials` | `scheme://user:password@host`, with or without the user |
| `bearer_token`, `basic_auth` | `Authorization: Bearer …` and `Basic …` headers, including `Proxy-Authorization` |
| `cli_credential` | a credential passed as a flag's argument: `--password …`, `--token=…`, `--api-key …` |
| `generic_secret` | `key`/`secret`/`token`/`password`/`auth` `=` or `:` assignments |

**Sensitive paths** are recorded as path and hash only; no excerpt of their
contents is stored or rendered: `.env`, `.env.*`, `*.env`, `.envrc`, `*.pem`,
`*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `*.kdbx`, `id_rsa*`, `id_ed25519*`,
`id_ecdsa*`, `id_dsa*`, `.npmrc`, `.pypirc`, `.netrc`, `.pgpass`, names containing
`credentials` or `secret`, and anything under `.ssh/`, `.aws/`, `.gnupg/` or `.kube/`.

When a command names such a file (`cat .env`), its output is not stored either.
Tests, builds and linters are the exception: their output is the evidence, and
is redacted by the patterns above. A command that reaches the file without
naming it (`cat .e*`, a script) is not recognised.

Tests plant secrets in prompts, commands, output and file edits, and check
that none reaches the database, the spool, a handoff or any printed output
(`security::a_planted_secret_reaches_no_persisted_or_printed_surface`,
`j1_secrets_never_reach_the_database_or_the_handoff`,
`a_git_command_and_a_sensitive_file_printed_leave_nothing_behind`).

## What crosses from one session to another

Only a `/pickup` (or `handtrue pickup`) you ask for hands one session's work to
another, and only within the same workspace. The handoff quotes your prompts
and rules and names files and tests, so anything you typed in the earlier
session can reach the new one. It is redacted again before it is printed.

## Paths, processes and settings

- **Workspace identity** is derived from the canonical path, so symlinks,
  case and separator differences cannot make one directory two workspaces,
  or hand one workspace's work to another.
- **Claude Code detection** runs `claude --version` only from absolute
  directories on `PATH`, never from the current directory, so a `claude`
  checked into a repository is not executed. It is stopped after 3
  seconds; on Windows, together with every process it started (`taskkill /T`).
- **Git** is started in one place: after the agent commits, `git log` reads the
  unpushed messages, from an absolute directory on `PATH` and with signature
  display and file-system monitors off, for at most 120 ms.
- **Settings edits** preserve comments, key order and a byte order mark,
  take a backup first, and replace the file atomically. `handtrue disable`
  restores it byte for byte when HandTrue's hooks were the only ones added.
- **Atomic writes** (settings, backups, the state file, spool files) use a
  temp file in the same directory, fsync and rename.

## Diagnostics

`logs/errors.log` is always on and records errors and refusals, with file
paths and session ids. `logs/debug.log` exists only with `HANDTRUE_LOG=debug`
and records per-hook timing. Every log line is
redacted before it is written (D124). Log lines are meant for identifiers,
paths, errors and timings, not prompt text, but an error or panic message
can quote a value it was handling. `handtrue pickup` prints your prompts.
Review any of these before you paste them into a bug report.

## Fail-open design

Hooks always exit 0, never write to stderr, and write at most one JSON
object. A 250 ms watchdog bounds how long a synchronous hook can hold Claude
Code up. A locked, corrupt, read-only or missing database never surfaces as
a Claude Code error. The trade-off: a problem shows up as HandTrue *not doing
something*, recorded in `errors.log`, never as a visible failure.

## Residual risks

- **Redaction is pattern matching.** A secret in an unusual format can pass
  through into the database or a handoff. If you work
  with such secrets, run that session with `HANDTRUE_DISABLE=1`.
- **Prompts travel.** Whatever you type into a prompt can be carried into
  a later session in that workspace by a pickup.
- **Local access.** The database is a plain file. Anyone
  who can read your user account's files can read them. HandTrue does not
  encrypt at rest.
- **Windows permissions** follow your profile's defaults, not an explicit
  private ACL.
- **Settings races.** A concurrent writer to Claude Code's settings file
  can, in a narrow window, have a save overwritten by `enable`/`disable`
  (D143). The backup taken first is the recovery.
- **Claude Code interfaces.** Hook payloads and transcripts are not a
  stable public interface; HandTrue parses them tolerantly and fails open.

## Turning it off and purging

```sh
HANDTRUE_DISABLE=1 claude       # one session, no database access at all
touch ~/.handtrue/disabled      # every session, until you delete the file
handtrue disable                # remove the hooks from Claude Code settings
handtrue disable --purge        # also delete ~/.handtrue, keeping backups/
rm -rf ~/.handtrue              # delete everything, backups included
rm -rf ~/.velra                 # and the copy from before the rename, if there is one
```

## Supported versions

Security fixes land on the latest release. Releases up to 0.2.0 are named Velra
and get none: move to HandTrue.
