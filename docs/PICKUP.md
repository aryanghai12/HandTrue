# Continue a session with evidence

Type `/pickup` in a new Claude Code session to continue earlier work in the
same project. The new session gets what the old one left: your goal and
rules, what was checked and what changed since, what is open, and which lines
to read first. The old conversation is never reopened.

- [`/pickup`](#pickup)
- [What the evidence says](#what-the-evidence-says)
- [The line after each turn](#the-line-after-each-turn)
- [The state file](#the-state-file)
- [The held message](#the-held-message)
- [No AI co-author](#no-ai-co-author)
- [Turning parts off](#turning-parts-off)
- [Limits](#limits)

---

## `/pickup`

With one earlier session, its handoff is added to your message. With several,
you get a list:

```text
 1. Payment retries      5h ago    8790abcd  last check passed, 1 file changed since
 2. Login page redesign  1d ago    51c2e0fa  last check failed
```

Answer in chat, or use `/pickup 2` or `/pickup 51c2e0fa` directly. You can add
words after it: `/pickup 2 start with the tests`.

You prepare nothing beforehand. It works after a crash, a closed laptop or a
used-up limit, because everything was recorded as it happened. The handoff is
at most 2,500 estimated tokens. When a picked-up session is picked up again,
the first goal, the rules and the checks are carried along.

`handtrue pickup` prints the same in a terminal. See
[CLI](CLI.md#handtrue-pickup).

The handoff holds:

- the goal, and what you said after it, in your words and in order;
- your rules, the prohibitions first;
- what was checked, when, with what result, and what changed since;
- what is open, and the agent's last finding, labelled as unchecked;
- what was tried and reverted, through its edit tools or the shell;
- the files and lines to open first.

**Where "Open" comes from.** The first of these that exists: the agent's task
list, its plan, your last request, its last message. The source is always
shown, because none of them is a check.

## What the evidence says

| You see | It means |
|---|---|
| ``PASSED `pytest tests/a.py` · 14:31 · no changes since`` | the runner reported a pass, and no file changed afterwards |
| ``PASSED `pytest` · 14:40 · changed since: src/ledger.py`` | it passed, then a file changed; it was not run again |
| ``FAILED `pytest tests/b.py` · 14:35 · …`` | the runner reported a failure and no later run cleared it |
| ``RAN `npm test` · 14:35 · result unclear`` | the output shows no result that can be relied on |
| `AGENT SAYS DONE · no check seen` | only the agent's word |

The command is shown as its scope, with its directory when that is not the
project's own: ``PASSED `npm test` in web``. HandTrue does not say which part of
the work a check covers. A pass is also marked when tests were skipped, or when
fewer ran than last time.

**What clears a failure:** a later pass of the same runner, in the same
directory, that ran at least what failed. `cargo test --lib` does not clear a
failure of `cargo test`. With a flag HandTrue does not know, the failure stays
open until the same command passes.

"Changed" is read from the files themselves, so edits made through the shell
or by you count too, and so do deleted files. A file written again with the same content, as switching
a branch and back does, has not changed. Files Git ignores do not count.

## The line after each turn

When a turn changed code or ran a check, one line follows it. It is shown to
you and not sent to the model:

```text
HandTrue: test_retry passed 14:31 · ledger.py changed since, not re-checked
```

## The state file

In a Git repository the same record is kept in `.handtrue/STATE.md`, for you to
read. Its folder is listed in this clone's `.git/info/exclude`, so it never
shows up in `git status` or a commit. Edits to it are overwritten. With two
sessions in one repository, it shows the one that worked last.

## The held message

When you return to a session of more than 200,000 tokens after more than an
hour, your first message is held once:

```text
This session holds about 308K tokens, and its cache has probably expired.
Continuing re-processes all of it. A fresh session with /pickup is usually
cheaper, unless the work needs most of the old conversation.

Send again to continue here.
Don't show this again: handtrue set held-message off
```

Commands and scripted runs (`claude -p`, the SDK) are never held.

## No AI co-author

`handtrue enable` turns off Claude Code's own attribution line, unless your
settings already say something about it. Two checks cover the rest: a commit or
pull request command that carries such a line is refused with a request to
leave it out, and a commit that got one anyway is reported to the agent, to
amend while it is unpushed.

People stay credited, including anyone called Claude. HandTrue changes no commit
itself and installs no Git hook.

For a project that requires the line, run `handtrue set coauthor off --here`, and
set `"includeCoAuthoredBy": true` in its `.claude/settings.json`.

## Turning parts off

```bash
handtrue set                          # list them
handtrue set held-message off         # everywhere
handtrue set state-file off --here    # in this project
handtrue disable                      # everything, and your settings are restored
```

The names are `coauthor`, `evidence-line`, `held-message`, `state-file` and
`plan-suggestion`. The last is one sentence at the start of a session that
asks the agent to keep a short task list for larger work. Nothing waits for
it.

Coming from Velra, run `handtrue setup` once
([what it does](INSTALL.md#from-velra)). Until then none of this runs.

## Limits

- **It isn't always cheaper.** A handoff saves the old conversation, not the
  reading the new session does. If the work needs most of the old
  conversation, resume it.
- Checks run outside Claude Code are not seen. Inside it, these count as checks:
  - **Tests:** pytest, unittest, tox, nox, Django; Jest, Vitest, Mocha, Node,
    Deno, Bun, Playwright, Cypress; `test` scripts of npm, pnpm, yarn and Bun;
    Cargo, Go, .NET, Maven, Gradle, Swift, Flutter, Dart, Mix, Bazel, CTest,
    RSpec, Rails, PHPUnit, Bats, `make test`, `just test`.
  - **Builds and linters:** the build commands of those tools, `tsc`, ESLint, Biome,
    Prettier `--check`, Ruff, Flake8, Pylint, mypy, Pyright, golangci-lint,
    RuboCop, and `lint` and `typecheck` scripts.
- A check inside `bash -c "…"`, `docker compose run …` or a script of your own is
  recorded as a command, not as a check.
- A commit made by a script, or with `git -C` into another repository, is not
  checked for a co-author line. Neither is one already pushed.
- In a very large repository the search for changed files can run out of time.
  It then says "not checked".
- How the line and the held message look in each Claude Code app has not been
  checked by a person yet. `/pickup` has been used in VS Code; in the terminal
  and the desktop app it is documented by Claude Code but not yet tried.

---

[← README](../README.md) · [CLI](CLI.md) · [Guarantees](GUARANTEES.md)
