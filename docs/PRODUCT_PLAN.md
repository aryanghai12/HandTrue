# Product plan: HandTrue

Status: version 2, 2026-12-26; results updated 2026-12-27. Phases 0 and 1 are built, and the Phase 2 benchmark has passed its targets; the [build plan](#build-plan) has the results.
What remains is checking the apps by hand, and the launch test. Phases 3 to 5 are not built.
It was called Velra until 0.2.0; see [Names](#names).

## The product in one line

**Move your work to a fresh agent session whenever you want, with evidence of what was done, what was checked and what is still open.**

It works quietly from the first minute. It doesn't change how you work, and it never claims more than it saw.

## Contents

1. [Four rules for every decision](#four-rules-for-every-decision)
2. [The problems, and whether they are real](#the-problems-and-whether-they-are-real)
3. [What it saves, honestly](#what-it-saves-honestly)
4. [What already exists](#what-already-exists)
5. [The moat](#the-moat)
6. [What the product does](#what-the-product-does)
7. [Install](#install)
8. [Fix first: problems in HandTrue today](#fix-first-problems-in-handtrue-today)
9. [Build plan](#build-plan)
10. [How we prove it works](#how-we-prove-it-works)
11. [The paid product](#the-paid-product)
12. [Risks and limits](#risks-and-limits)
13. [Names](#names)
14. [Decisions behind version 2](#decisions-behind-version-2)
15. [Method and sources](#method-and-sources)

## Four rules for every decision

1. **Watch first, interrupt later.** Default features only observe. Anything that blocks work is chosen by the user, apart from the two exceptions below.
2. **Say what was seen, not what it means.** "`test_retry` passed at 14:31" is a fact. "Done" is an opinion.
3. **"Unknown" is a valid answer.** A wrong pass costs more trust than ten unknowns.
4. **Never put a developer's setup at risk for a side feature.**

**The two default exceptions** are an agent commit carrying an AI co-author line, and the first message into a very large, cold session. Both are rare, and each can be turned off.

## The problems, and whether they are real

Checked in 51 real Claude Code sessions on the author's machine (184 typed prompts, 24 active days over 51 days), and in public evidence. Star and reaction counts are from 2026-12-26.

| # | Problem | In the author's sessions | Public evidence | Verdict |
|---|---|---|---|---|
| 1 | **Going back to an old session is expensive** | 8 returns after a break of over an hour re-processed 2.93M tokens, 367K each on average | Usage-limit issues: [729 reactions, 1,504 comments](https://github.com/anthropics/claude-code/issues/16157) and [546 reactions, 888 comments](https://github.com/anthropics/claude-code/issues/38335) | **Widespread** |
| 2 | **A new session doesn't know what was done or what is left** | 45 prompts (24%) in 20 sessions asked the agent to continue or recall earlier work | [claude-mem](https://github.com/thedotmack/claude-mem), built for this, has 124K stars | **Widespread** |
| 3 | **The agent says "done" without a check** | 8 of 23 "done" turns that changed code had no passing check after the last edit | One developer found [65–69% of about 500 claims](https://dev.to/raimondasl/69-of-my-coding-agents-done-claims-werent-here-is-the-gate-i-put-in-front-of-them-lho). Only [6.6% of developers](https://stackoverflow.co/company/press/archive/stack-overflow-annual-developer-survey-ai-trust-conditional/) would trust AI with important decisions | **Widespread** |
| 4 | **The agent breaks rules you already gave it** | 42 prompts (23%) in 15 sessions restated a limit | [Mandatory rules ignored](https://github.com/anthropics/claude-code/issues/2544). In HandTrue's own benchmark, plain Claude left the agreed scope in 4 of 4 runs | **Common** |
| 5 | **The agent destroys work** | Not measured | A Codex issue about a wrecked server has [3,492 reactions](https://github.com/openai/codex/issues/59060) | **Rare, but severe** |
| 6 | **The agent adds itself as co-author** | 24 prompts in 14 sessions asked it not to | Issues with [68](https://github.com/anthropics/claude-code/issues/36105), [35](https://github.com/anthropics/claude-code/issues/29999) and [28](https://github.com/anthropics/claude-code/issues/4287) reactions | **Strong for some people** |

### How often this happens

It is tempting to say these moments happen many times a day. The data doesn't show that.

- There were **18 clear pickup moments in 51 days**: 8 expensive returns, and 10 new sessions that opened by asking to continue. That is about 2.5 a week, on 8 of 24 active days.
- So **pickup is the reason to install**, but it can't be the reason to notice the product daily.
- **The daily value is the evidence line** shown after the agent finishes coding, plus rules that hold.

One person's sessions can't settle this. The [launch test](#how-we-prove-it-works) measures it in other people's work.

## What it saves, honestly

Saving on the first request means little if the fresh session then re-reads everything. So the comparison below covers **all the work after each of the 8 returns**, up to the next cold return, compaction or the end of the session. It includes output tokens and the extra calls spent re-reading.

| The fresh session re-reads | Total cost | Compared with what happened ($64.95) | Cheaper in |
|---|---:|---:|---:|
| 25K tokens | $35.64 | −45% | 7 of 8 |
| 60K tokens | $41.19 | −37% | 6 of 8 |
| 100K tokens | $48.52 | −25% | 5 of 8 |
| 150K tokens | $59.31 | −9% | 3 of 8 |
| 250K tokens | $80.77 | **+24%** | 2 of 8 |

**What this tells us:**

- The saving survives beyond the first request, **but only if re-reading stays low**. It disappears somewhere between 150K and 250K tokens.
- **Design target: under 60K tokens of re-reading.** The handoff must name the exact files and line ranges that matter.
- A fresh session is **not always cheaper**. The product must say so when it isn't.

This is a model, not a result. It assumes the fresh session does the same work equally well. **No savings figure goes on the website until complete tasks have been measured.**

## What already exists

| Tool | What it does | What it doesn't do |
|---|---|---|
| [Claude Code resume](https://code.claude.com/docs/en/sessions) | Warns about expensive conversations, offers a summary or a new conversation | The summary is written by the model, with no documented check against tests |
| [claude-mem](https://github.com/thedotmack/claude-mem) (124K stars) | Automatic memory across agents | Notes are written by a model. No checks, no rule blocking |
| [super-token-saver](https://github.com/ww-w-ai/super-token-saver) (36 stars) | Pick an old session and restore it, with no model call | Restores up to about 100K tokens of conversation, without tool results |
| [Entire](https://github.com/entireio/cli) (5.4K stars) | Saves agent sessions with commits. `entire session resume <branch>` restores them | No check of completion against tests. Session transcripts are pushed to the Git remote |
| [agent-trace](https://github.com/Siddhant-K-code/agent-trace) (312 stars) | **Closest on evidence.** Grades what a session did and didn't prove before a merge, with no model | Reports to a reviewer. No handoff into a new session is described |
| [beads](https://github.com/gastownhall/beads) (30K stars) | A task list for agents | The agent closes its own tasks |

**The gap is narrower than version 1 of this plan claimed.** Evidence grading exists, and so does session handoff. We found no tool that feeds *checked evidence* into the *next working session*. That is the opening, and it should be treated as temporary.

### What we will not build

- **A code graph.** [CodeGraph](https://github.com/colbymchenry/codegraph) has 81K stars and is free.
- **Output compression.** [Independent tests](https://cc.bruniaux.com/token-savings/) mostly found small savings or higher bills.
- **Session hosting or a code forge.** Entire already does this.

## The moat

> **Others hand the next session a story. We hand it evidence.**

| In the handoff | A model-written summary | HandTrue |
|---|---|---|
| Retry fix | "Fixed the retry bug" | `test_retry` failed 14:02, passed 14:31. No files changed since |
| Test suite | "All tests pass" | Full `pytest` run passed 14:40. `ledger.py` changed since |
| Timeout handling | "Handled timeouts" | The agent says this is done. No check seen |

**What makes it defensible:**

1. **Getting evidence right is hard.** Most checks in the author's sessions hid their exit code, and many edits bypassed the edit tools ([details](#2-evidence-facts-not-badges)). Handling that correctly takes real engineering and a lot of test cases.
2. **History builds up.** Each repo collects its own record of rules, failed approaches and checked work.
3. **It is neutral.** It can carry work between competing agents.
4. **Published results**, including losses.

**How strong it is today: weak.** A good team could copy the features in months. Points 2 and 4 don't exist until there are users and results. Speed and accuracy are the only advantages at the start.

## What the product does

Sections 1 to 3 and 5 are built, apart from strict mode and the weak-check notes
other than skipped and fewer tests. Sections 4 and 6 are not built.
[Pickup](PICKUP.md) describes what is there today.

### 1. Pickup: continue any session, when you want

Nothing moves between sessions unless you ask. In a new session, type `/pickup`:

```text
Recent work in this project
 1. Payment retries      5h ago     last check passed, 1 file changed since
 2. Login page redesign  yesterday  last check failed
```

The new session receives:

- the goal, in your words, and your rules;
- the evidence: what was checked, when, and what changed since;
- what is still open, and **where that came from**;
- approaches that were tried and reverted;
- the exact files and lines to open first.

**How it behaves:**

- The old session is never reopened, so none of its tokens are spent.
- You prepare nothing. It works after a crash, a closed laptop or a used-up limit.
- The handoff is at most 2,500 tokens. The full record stays on disk.

**When you return to a large, cold session**, your first message is held once, before it reaches the model:

```text
This session holds about 308K tokens, and its cache has probably expired.
Continuing re-processes all of it. A fresh session with /pickup is usually
cheaper, unless the work needs most of the old conversation.

Send again to continue here.
```

It appears at most once per return, only above 200K tokens, and "don't show again" turns it off.

### 2. Evidence: facts, not badges

The product never says "proven" or "done". It says what ran, what it covered, the result, and what changed afterwards.

| What you see | When |
|---|---|
| `PASSED test_retry · 14:31 · no changes since` | A clear pass, and the files are the same |
| `PASSED full pytest run · 14:31 · 2 files changed since` | It passed, then code changed. The files are listed |
| `FAILED test_ledger · 14:35` | A clear failure |
| `RAN npm test · result unclear` | The output doesn't show a reliable result |
| `AGENT SAYS DONE · no check seen` | Only the agent's word |

**It doesn't guess which test belongs to which task.** A check is linked to a command, a time and the state of the files. That avoids the most fragile part of version 1. If the agent links a check to a plan step, it is shown as "linked by the agent".

**Three problems it must handle**, all found in the author's own sessions:

| Problem | How common | Rule |
|---|---|---|
| The exit code belongs to another command, as in `pytest \| tail` | 301 of 320 checks were piped or chained | Read the test runner's own summary. No clear summary means **unclear** |
| Files are changed through the shell, not the edit tool | About 16 of 25 editing turns | Compare the actual files, not only recorded edits |
| A broad run doesn't say what it covers | 153 of 281 test runs named no specific test | Show the exact command as the scope |

**Weak checks are pointed out**, because a narrow or loosened test can pass while the code is broken:

- "This test file was also changed during this work."
- "Fewer tests ran than last time."
- "Tests were skipped", or "An assertion was removed."
- The strongest evidence is shown too: "Failed before the change, passed after."

**The daily touchpoint** is one line for you when the agent finishes coding. It isn't sent to the model, so it costs no tokens:

```text
HandTrue: test_retry passed 14:31 · ledger.py changed since, not re-checked
```

### 3. A state file that writes itself

The state is kept in `.handtrue/STATE.md`. It is excluded on your machine only, so it never appears in your commits.

```markdown
# Payment retries
Goal: retries must reuse the original idempotency key.   (you, 13:58)

Checked
- PASSED test_retry, 14:31, no changes since. Failed before the change.
- PASSED full pytest run, 14:40. Changed since: ledger.py

Open
- Handle timeouts            (agent's task list)
- "Next is retry_backoff()"  (agent's last message, not checked)

Your rules: don't touch reconcile.py
Tried and reverted: keeping keys in a module-level cache (14:20)
```

**No plan is required.** "Open" comes from the first of these that exists: the agent's plan, its task list, your last request, or its last message. The source is always shown. In the author's data, 7 of 12 coding sessions already had a plan or task list.

**Plan first is available as a choice:**

| Mode | What happens |
|---|---|
| **Suggest** (default) | The agent is asked at the start to write a short plan for larger work. Nothing is blocked |
| **Strict** (you turn it on) | Changes beyond two edits or one file wait until a plan exists |

Strict isn't the default because it would have interrupted **19 of 25** coding turns in the author's sessions. When a handoff has little under "Open", HandTrue explains why and mentions strict mode once.

### 4. Rules that hold

- When you type "never touch the billing folder", it asks once whether to keep that as a rule. Only confirmed rules are ever enforced.
- Rules a program can check are **blocked**. Others, like "write clean code", are passed on as **reminders** and labelled so.
- Confirmation matters: about 9 of 25 sampled "rules" from HandTrue's current detector were ordinary task instructions.

### 5. No AI co-author, without touching your Git setup

| Layer | Default | What it does |
|---|---|---|
| The agent's own setting | On | Turns off attribution at the source |
| Check before the agent commits or opens a PR | On | Stops that one command and asks the agent to remove the line |
| Check after the agent commits | On | If a line slipped through and isn't pushed, asks the agent to amend it |
| Git hook | **Off. You choose it** | Also covers tools that HandTrue can't watch |

The first three cover every repository where a supported agent runs, with nothing to configure and **no Git hooks**. Human co-authors are never removed, and commits are never rewritten behind your back.

**Why the Git hook is optional.** A simple machine-wide hook was tested in throwaway repositories (Git 2.51):

| Repository | Co-author line | The repo's own checks |
|---|---|---|
| With normal hooks | Removed | **Stopped running** |
| Set up like Husky | **Still there** | Ran |

It fails in both directions. The optional version will use [Git 2.54's configured hooks](https://github.blog/2026/04/23/highlights-from-git-2-54), which run alongside existing ones. It won't be offered on older versions of Git.

### 6. Later: undo points

Before a destructive local command, affected files are saved. Claude Code's rewind [doesn't cover files changed only by shell commands](https://code.claude.com/docs/en/checkpointing). It can't undo a deleted cloud database, and won't suggest that it can.

## Install

```bash
npx handtrue
```

One screen lists every change, and you confirm once. One command removes everything and restores your settings.

| Changed by default | Not changed unless you choose it |
|---|---|
| Agent hooks that record activity | Git hooks |
| The agent's attribution setting | Strict plan mode |
| The local state file | Blocking for any rule you haven't confirmed |

**Where "no setup" stops:** Codex makes you [approve new hooks yourself](https://developers.openai.com/codex/hooks). Cloud agents and commits made on github.com never touch your machine.

## Fix first: problems in HandTrue today

An evidence product can't ship on top of these. All four were found on the author's machine. **All four are fixed since 0.2.0.**

| Problem | Evidence | Fix |
|---|---|---|
| **Tests are marked as passed without proof** | 40 of 131 recorded test passes contain no recognised pass summary. All 131 were piped or chained, and none stored an exit code. At least 9 of 116 were real failures | Fixed: a pass now needs the runner's own exit status or summary. Otherwise the result is "unclear" |
| **Agent messages are recorded as yours** | 6 of 288 stored prompts were reports from subagents. One appeared in a live handoff as your latest message | Fixed: they are filtered out |
| **Events are lost** | 3 hook timeouts were logged since November | Fixed for tool results, prompts and turn ends: a basic record is saved before slow work |
| **Docs are out of date** | The README said 0.1.2 was unpublished, but it has been out since 2026-10-07 | Fixed |

**What HandTrue already does well** and will be reused: event recording, secret redaction, file hashes, revert detection, one-time delivery, and a large test suite.

**Promises that change**, each needing an entry in `DECISIONS.md`: a locally excluded state folder inside the repo, limited blocking, and a handoff limit of 2,500 tokens instead of 1,000.

**Promises that stay:** local only, no model calls, no telemetry, and a HandTrue failure never stops your work.

## Build plan

Each phase must pass its test before the next one starts.

### Phase 0: Make the evidence true
- Fix the four problems above.
- Build a test set of at least 200 real command outputs: pytest, unittest, Jest, Vitest, Cargo and Go, including piped, chained, skipped and cut-off runs.
- Check that `/pickup`, the evidence line and the held message work in the terminal, VS Code and the desktop app.

**Pass:** no false "passed" in the test set. Results that can't be read are "unclear", and fewer than 20% of real checks end up there.

**Results so far:**

| Check | Result |
|---|---|
| Test set | 442 recorded runs from pytest, unittest, Node, Mocha, Vitest, Cargo and Go. No false pass and no false failure |
| Real test commands on the author's machine | 39 of 207 unclear (19%), including 8 runs moved to the background |
| Runs Claude Code itself flagged as hiding a failure | 19: 18 now read as failed, 1 unclear, none passed |
| Jest | Handled from its documented format. **Not tested with real Jest output** |
| Hooks in the terminal, VS Code and desktop app | [Documented](https://code.claude.com/docs/en/hooks) for all three |
| `/pickup` as a skill | Documented for the terminal and desktop app. Not documented for VS Code, but **it worked there** on 2026-12-26 |
| How a held message or evidence line looks in each app | **Not tested yet.** Needs a person at each app |

### Phase 1: Pickup with evidence
- `/pickup`, the session list, the state file, the evidence line and the installer.
- Co-author protection, using the three default layers.

**Pass:**
- 20 of 20 test handoffs carry the right goal, rules and evidence.
- The state is correct after the agent is killed mid-task, 20 times out of 20.
- No AI co-author line in 100 agent commits, and no existing repo hook affected.
- A new user is never blocked during ordinary coding.

**Results so far:**

| Check | Result |
|---|---|
| Test handoffs | 20 of 20 carry the right goal, rules and evidence. Scripted sessions through the real hooks, not live agents |
| Killed mid-task | 20 of 20 correct, each cut off at a different step |
| Agent commits | 100 commits in a real Git repository: no AI line, every human co-author kept, the repository's own hooks ran each time |
| Ordinary coding | Nothing blocked in 60 scripted turns |
| Real `/pickup`s after that | Two more in VS Code. They showed two false statements, "66 files changed since" after a merge and stale failing files, now fixed: [D170](../DECISIONS.md) |
| Compaction and restore | Removed. Neither is in this plan, and in 80 days they were used three times and never: [D169](../DECISIONS.md) |
| First real `/pickup` (VS Code) | The handoff arrived, through the skill. It showed four faults no scripted test had, now fixed: [D165 and D166](../DECISIONS.md) |
| The rest, in the terminal, VS Code and desktop app | **Not tested yet.** Needs a person at each app ([steps 4–9](E2E_CHECKLIST.md#steps)) |

### Phase 2: Measure it, then launch
- Run the full-task benchmark and publish it, then run the launch test.

**Results so far** (2026-12-27, [benchmark](BENCHMARK.md)):

| Target | Result |
|---|---|
| Total cost to finish, at least 25% lower than reopening | **86% to 87% lower** when the cache has expired; 20% to 32% within minutes |
| Finished correctly, no worse than reopening | **4 of 4**, as with reopening. A new session without a handoff: 0 of 4 |
| Re-read after pickup, under 60K | **1K to 5K** |

The work left over was small, so the share saved is smaller on longer work. Still to do: the arms for claude-mem and super-token-saver, and the launch test.

**Pass:** the [targets below](#how-we-prove-it-works). If the cost target fails, savings are dropped from the message and the product is sold on evidence alone.

### Phase 3: Rules, strict mode and undo
- Confirmed rules, optional strict plans, weak-check warnings and undo points.

**Pass:** fewer than one wrong block per user per week.

### Phase 4: Other agents
- Codex, then Cursor, whose prompt hooks are [less reliable today](https://forum.cursor.com/t/prompt-blocked-by-a-beforesubmitprompt-hook-is-still-sent-to-the-model-with-the-next-message/173565).

**Pass:** a task started in Claude Code is finished in Codex from the handoff alone.

### Phase 5: Teams
- Only if the [paid product](#the-paid-product) test succeeds.

## How we prove it works

**The benchmark.** One unfinished task is continued five ways: reopening the old session, Claude Code's summary, claude-mem, super-token-saver, and HandTrue. Cost is counted **until the task is finished**, never for the first request alone. Losses are published.

| Measure | Target |
|---|---|
| Total cost to finish, compared with reopening | At least 25% lower |
| Tasks finished correctly | No worse than reopening |
| Tokens re-read after pickup | Under 60K |
| "Passed" shown when the check didn't pass | Zero in the test set, under 1 in 1,000 in real use |

**The launch test:** 20 outside developers for three weeks. They report the numbers themselves, because HandTrue sends none.

| Question | Continue if | Stop or rethink if |
|---|---|---|
| Does the problem happen often enough? | The typical developer has 2 or more pickup moments a week | Fewer than 1 a week |
| Do they use it when it does? | `/pickup` is used in at least half of those moments | People reopen the old session anyway |
| Is there daily value? | At least 12 say they would miss the evidence line | Only the co-author feature is kept |
| Does it get in the way? | 2 or fewer remove it because of interruptions | More than 2 do |

Usage is judged **against the moments that occurred**. A fixed "three days a week" target would fail even for someone who used it every time they needed it.

## The paid product

The local tool stays free. Shared rules and a co-author check are not worth paying for, because `CODEOWNERS`, `CLAUDE.md` and simple CI scripts cover most of that. The paid product should extend the moat.

**Main idea: hand a branch to a teammate.** They run `/pickup` on a half-finished branch and get the goal, evidence, open work and failed approaches.

**Second idea: an evidence note on the pull request**, showing what ran, what changed afterwards, and which checks CI didn't repeat.

**This isn't an empty market.** Entire restores sessions from a branch, and agent-trace comments on pull requests. The difference would be:

| | Entire | agent-trace | HandTrue for teams |
|---|---|---|---|
| What a teammate receives | The saved session | A review report | A short, checked state to continue from |
| Shares the full conversation | Yes, on the Git remote | Its recorded traces must be on the branch | Never |

**Two conditions:**

- **Nothing is shared without a preview.** A handoff contains your prompts, so you see and approve the exact text.
- **CI stays the authority.** Evidence from a developer's machine is self-reported and could be changed, so the note says so.

**Test before building:** interview 10 teams that use agents daily. Build only if 3 agree to a paid pilot.

## Risks and limits

| Risk | Response |
|---|---|
| Anthropic, Entire or agent-trace closes the gap | Ship Phase 1 quickly. Be the most accurate, and work across agents |
| A passing check hides a real bug | Always show the scope. Flag weakened tests. Never say "proven" |
| Evidence is often "unclear" | Improve the parsers. Never lower the bar for "passed" |
| Pickup moments are too rare | The launch test measures this first |
| Re-reading removes the saving | Point to exact lines, measure it, and tell the user when reopening is better |
| It feels intrusive | Watch by default. Any part can be turned off with one command |
| An agent update breaks recording | Test each version. If it breaks, stop recording, and never block work |
| A project requires AI disclosure | The co-author rule can be turned off per repository |

**What we should not claim:**

- "Proven", "guaranteed" or "never forgets".
- Any savings percentage, until complete tasks have been measured.
- Large savings on all token use. This helps when you *come back* to work.
- That every developer needs it. The launch test decides that.

## Names

**Decided on 2026-12-27: HandTrue.** Until 0.2.0 the product was called Velra.
The name says both halves: a *hand*off, and only what is *true*.

| Name | For | Against |
|---|---|---|
| **HandTrue** (chosen) | Free on npm, crates.io, PyPI, Homebrew, Docker Hub, GitHub and GitLab, and as `.com`, `.dev`, `.ai` and `.io`, on the day it was chosen | Needs its tagline the first time |
| **StateHeld** | As free | Says nothing about evidence. Close to a pending trademark, HOLD STATE |
| **MemHeld** | As free | Sounds like a memory tool, which this is not |
| **ProofCarry** | Describes the product | `.com` and `.ai` are taken. "Proof" is the word this plan rules out |
| **KnownDone** | Free everywhere checked | Promises "done", which this product refuses to claim |
| Anything with "Baton" | A handoff | Several session-handoff tools for coding agents already use it |

Still open: a proper trademark search, and the names on X, LinkedIn, Product Hunt
and the VS Code Marketplace.

## Decisions behind version 2

An outside review challenged version 1. Each point was tested where possible.

| Review point | Finding | Decision |
|---|---|---|
| Linking edits and tests to plan steps is fragile | Correct. Over half of test runs named no specific test | Stop linking. Record facts about commands and files |
| Blocking for a plan fights "no setup" | Correct. It would interrupt 19 of 25 coding turns, even with small fixes exempt | Suggest by default, strict by choice |
| Global Git hooks are risky | Correct, and worse than described: they also fail in Husky-style repos | Three layers without Git hooks. The hook is optional |
| First-request savings flatter the result | Partly. The modelled saving falls from 77% to 37–45% over the remaining work, then disappears with heavy re-reading | Use full-task cost only, and set a re-reading target |
| "Proven" creates false confidence | Correct. HandTrue's own records contain 40 unsupported passes | Remove the word. Show scope, time and changes |
| Paid team rules don't match the moat | Correct, but the suggested alternatives already have competitors | Team handoff, tested with paying teams first |
| ProofCarry fits better than KnownDone | Reasonable | Neither: [HandTrue](#names) |
| Cold returns happen several times a day | **Not supported.** About 2.5 pickup moments a week | Measure it first, and build daily value elsewhere |
| Hashes and test exit codes are enough | **Not supported.** 301 of 320 checks were piped or chained | Read real test summaries, and allow "unclear" |

## Method and sources

**Local data.** 51 Claude Code sessions on one machine, analysed offline. Only totals appear here. This is one person's work, so it can disprove a claim but can't show how common something is.

- Prompt, command and shell-edit counts use pattern matching, so they are approximate.
- "Piped or chained" means the reported exit code may not be the check's own.
- A "coding turn" is one request in which the agent edited code files with its edit tools.
- An "expensive return" is over an hour idle, after which more than half the context was written again.
- "Unsupported passes" were counted in HandTrue's own database by looking for a recognised pass summary in the stored output. Stored output is limited in size, so a few may have had one that was cut off.

**The cost model** uses [Anthropic's prices](https://platform.claude.com/docs/en/about-claude/pricing) for Opus 5.5 and 5.6: $8 per million tokens written to the one-hour cache, $0.20 read, $20 output. It assumes a 75K-token starting context with 22K cached, a 2,500-token handoff, and 8 to 60 extra calls for re-reading. One long return makes up a large part of the total. Without it, the saving is 53% at 25K tokens and 42% at 60K.

**The Git hook test** used temporary repositories with a separate Git configuration. It covered a simple machine-wide `core.hooksPath` hook, not every tool that uses one.

**Public data.** Counts were read on 2026-12-26. The "done" study is one developer's own sessions, measured with their own tool. Competitor features come from their public pages and may be incomplete. Claude Code behaviour comes from its docs on [hooks](https://code.claude.com/docs/en/hooks), [sessions](https://code.claude.com/docs/en/sessions) and [checkpointing](https://code.claude.com/docs/en/checkpointing), and Phase 0 confirms it in practice.
