<img alt="HandTrue" src="https://raw.githubusercontent.com/aryanghai12/HandTrue/main/docs/assets/logo-light.png" height="64">

# HandTrue

**Move your work to a fresh Claude Code session, with evidence.**

[![CI](https://github.com/aryanghai12/HandTrue/actions/workflows/ci.yml/badge.svg)](https://github.com/aryanghai12/HandTrue/actions/workflows/ci.yml)
[![npm](https://img.shields.io/npm/v/handtrue.svg)](https://www.npmjs.com/package/handtrue)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/aryanghai12/HandTrue/blob/main/LICENSE)

A long session gets slow and expensive, and coming back to it the next day
re-processes all of it. A new session is cheap, but it does not know which of
three failing tests is yours, the rule you stated once in chat, the approach you
already rejected, or whether the last "done" was ever checked.

HandTrue records that locally as it happens, and hands it over when you ask.

## Install

```bash
npm install -g handtrue
handtrue setup          # lists every change, asks once
```

To look first, without installing the command: `npx handtrue`.

Then work as usual. In the next new session, type `/pickup`:

```text
> /pickup

[GOAL]
We're on the payments service. Run the suite and tell me what's red.  (the user, 11:59)

[WHAT THE USER SAID SINCE]
- I care about the idempotency one only — leave the ledger and reconcile failures alone
- the key has to stay a pure function of the request. No process-wide state.
- That passes, but it's the process-wide state I told you to avoid. Revert it

[CHECKED]
- FAILED `python -m pytest -q` · 12:00 · no changes since

[OPEN]
The agent's last words, not checked: "`make_key` is called at line 17, inside the loop.
It needs to move above line 16 so that one call produces one key."

[TRIED AND REVERTED]
- src/payments/retry.py: added `_keys = {}`, undone by `git restore src/payments/retry.py` 11:59

[OPEN THESE FIRST]
- src/payments/retry.py (27 lines; edited 2x)
```

That is a real one, shortened. A handoff is at most 2,500 tokens, and the old
conversation is never reopened. It works after a crash, a closed laptop or a
used-up limit, because nothing has to be prepared.

## What you get

| | |
|---|---|
| **`/pickup`** | continue any earlier session of the project in a new one |
| **A line after each coding turn** | `HandTrue: test_retry passed 14:31 · ledger.py changed since, not re-checked`. For you, not sent to the model |
| **`.handtrue/STATE.md`** | the same record to read yourself, kept out of every commit |
| **A held message** | returning to a very large, cold session, your first message is held once, with the cheaper option |
| **No AI co-author lines** | in the agent's commits and pull requests, without Git hooks. People are never removed |

**It says what was seen, not what it means.** `PASSED` needs the test runner's own
word for it. `pytest | tail` with no summary is "result unclear", and the agent's
"done" without a check is reported as exactly that.

## Does it help?

An old session of 190,000 tokens left a task unfinished. It was finished in four
ways, four times each (Sonnet 5.6, two tasks):

| Continued by | Correct | Cost, coming back later |
|---|---:|---:|
| **`/pickup` in a new session** | **4 of 4** | **$0.11** |
| A new session with only the repository | 0 of 4 | $0.13 |
| Reopening the old session | 4 of 4 | $0.83 |
| Reopening and compacting it | 4 of 4 | $0.87 |

What was left to do was small, so expect a smaller saving on longer work.
[Method, limits and raw results](https://github.com/aryanghai12/HandTrue/blob/main/docs/BENCHMARK.md).

## Commands

```bash
handtrue pickup         # what an earlier session left; the same as /pickup
handtrue set            # turn single parts on or off
handtrue status         # is it on, and what does it track
handtrue doctor         # find out what is wrong
handtrue disable        # remove everything and restore your settings
```

## Private by design

Everything stays on your machine: no network code in the hooks, no model calls,
no telemetry, no account. Secrets are redacted by pattern before anything is
written; an unusual format can pass through. A failure inside HandTrue never
stops your work. [What is stored](https://github.com/aryanghai12/HandTrue/blob/main/SECURITY.md)

It works with Claude Code only.

## What this package is

HandTrue is a native binary, not a Node program. This package is a launcher
without dependencies or a postinstall script. On first run it downloads the
binary **for this package's version** from
[GitHub Releases](https://github.com/aryanghai12/HandTrue/releases), checks its
SHA-256, keeps it under `~/.handtrue/cache/` and runs it. Your hooks call that
binary directly and never start Node.

Prebuilt for macOS (arm64, x64), Linux (x64, arm64) and Windows (x64, arm64).
[Which of these are tested](https://github.com/aryanghai12/HandTrue/blob/main/docs/GUARANTEES.md#platform-support).

| Variable | Effect |
|---|---|
| `HANDTRUE_BINARY` | use this binary; nothing is looked up or downloaded |
| `HANDTRUE_HOME` | where the record and the download live (default `~/.handtrue`) |
| `HANDTRUE_VERSION` | the release to fetch (default: this package's version) |
| `HANDTRUE_DOWNLOAD_BASE` | another source: an `https://` base URL or a local directory |
| `HANDTRUE_NO_DOWNLOAD=1` | stay offline; fail if the binary is not there yet |

## Uninstall

```bash
handtrue disable          # restores your Claude Code settings
npm uninstall -g handtrue
```

Add `--purge` to the first line to delete what was recorded as well.

## More

[Guide](https://github.com/aryanghai12/HandTrue/blob/main/docs/PICKUP.md) ·
[CLI](https://github.com/aryanghai12/HandTrue/blob/main/docs/CLI.md) ·
[Troubleshooting](https://github.com/aryanghai12/HandTrue/blob/main/docs/TROUBLESHOOTING.md) ·
[Guarantees and limits](https://github.com/aryanghai12/HandTrue/blob/main/docs/GUARANTEES.md) ·
[Changelog](https://github.com/aryanghai12/HandTrue/blob/main/CHANGELOG.md)

HandTrue was called Velra until 0.2.0. `handtrue setup` takes over from it and
keeps what it recorded. MIT License.
