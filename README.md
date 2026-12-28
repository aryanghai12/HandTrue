<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/logo-dark.svg">
    <img alt="HandTrue" src="docs/assets/logo-light.svg" height="64">
  </picture>
</h1>

<p align="center"><strong>Move your work to a fresh Claude Code session, with evidence.</strong></p>

<p align="center">
  What was done, what was checked and what is still open.<br>
  Recorded locally as it happens. Handed over when you type <code>/pickup</code>.
</p>

<p align="center">
  <a href="https://github.com/aryanghai12/HandTrue/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/aryanghai12/HandTrue/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue.svg"></a>
</p>

<p align="center">
  <a href="docs/INSTALL.md"><strong>Install</strong></a> ·
  <a href="docs/PICKUP.md"><strong>Guide</strong></a> ·
  <a href="docs/CLI.md"><strong>CLI</strong></a> ·
  <a href="docs/BENCHMARK.md"><strong>Benchmark</strong></a> ·
  <a href="docs/GUARANTEES.md"><strong>Guarantees</strong></a>
</p>

<p align="center">
  <img alt="A new session forgets everything. Type /pickup and HandTrue hands it your goal, your rules, what was tested and what you rejected." src="docs/assets/handtrue-launch.gif" width="800">
</p>

---

A long session gets slow and expensive, and coming back to it the next day
re-processes all of it. A new session is cheap, but it does not know which of
three failing tests is yours, the rule you stated once in chat, the approach you
already rejected, or whether the last "done" was ever checked.

HandTrue closes that gap. In a new session:

```text
> /pickup

[GOAL]
We're on the payments service. Run the suite and tell me what's red.  (the user, 11:59)

[WHAT THE USER SAID SINCE]
- I care about the idempotency one only — leave the ledger and reconcile failures alone
- the key has to stay a pure function of the request. No process-wide state.
- Try memoising the key in a module-level dict in retry.py and re-run the retry tests.
- That passes, but it's the process-wide state I told you to avoid. Revert it
- The next thing to look at is retry_backoff and where the key is built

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

That is a real one, shortened. A handoff is at most 2,500 tokens. The old conversation is never reopened. It
works after a crash, a closed laptop or a used-up limit, because nothing has to
be prepared.

## What you get

| | |
|---|---|
| **`/pickup`** | continue any earlier session of the project in a new one |
| **A line after each coding turn** | `HandTrue: test_retry passed 14:31 · ledger.py changed since, not re-checked`. For you, not sent to the model |
| **`.handtrue/STATE.md`** | the same record to read yourself, kept out of every commit |
| **A held message** | returning to a very large, cold session, your first message is held once, with the cheaper option |
| **No AI co-author lines** | in the agent's commits and pull requests, without Git hooks. People are never removed |

Each part can be turned off: `handtrue set <name> off`.

**It says what was seen, not what it means.** `PASSED` needs the test runner's
own word for it. `pytest | tail` with no summary is "result unclear", and the
agent's "done" without a check is reported as exactly that.

## Install

```bash
npm install -g handtrue
handtrue setup          # lists every change, asks once
```

Without Node: `cargo binstall handtrue`, or a script for
[macOS, Linux and Windows](docs/INSTALL.md#install-a-prebuilt-binary). Each
fetches the same prebuilt binary and checks its SHA-256.

Then work as usual, and type `/pickup` in the next new session.

Up to 0.2.0 HandTrue was called **Velra**; `handtrue setup` takes over from it
and [keeps your record](docs/INSTALL.md#from-velra).
`handtrue disable` removes everything and restores your settings.
[All install methods](docs/INSTALL.md).

## Does it help?

An old session of 190,000 tokens left a task unfinished. It was finished in four
ways, four times each (Sonnet 5.6, two tasks):

| Continued by | Correct | Cost, coming back later |
|---|---:|---:|
| **`/pickup` in a new session** | **4 of 4** | **$0.11** |
| A new session with only the repository | 0 of 4 | $0.13 |
| Reopening the old session | 4 of 4 | $0.83 |
| Reopening and compacting it | 4 of 4 | $0.87 |

Every blank session made the test pass, and every one also changed code the user
had said to leave alone. What was left to do was small, so expect a smaller
saving on longer work. [Method, limits and raw results](docs/BENCHMARK.md).

## What it does not do

- It is not always cheaper. If the work needs most of the old conversation,
  resume that session.
- It does not capture the agent's reasoning, or anything from before it was
  installed.
- It finds secrets by pattern. An unusual format can pass through
  ([Security](SECURITY.md)).
- It works with Claude Code only.

Everything stays on your machine: no network code in the hooks, no model calls,
no telemetry. A failure inside HandTrue never stops your work.

## More

[Guide](docs/PICKUP.md) · [Architecture](docs/ARCHITECTURE.md) ·
[Troubleshooting](docs/TROUBLESHOOTING.md) ·
[Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [License: MIT](LICENSE)
