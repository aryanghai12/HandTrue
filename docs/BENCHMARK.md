# Benchmark: finishing a task after leaving a session

**Run on 2026-12-27.** Claude Code 2.1.358, Sonnet 5.6, Linux x64, HandTrue at
`ce296df`, when it was still called Velra. Two tasks, two replicates each, 20 sessions. All four replicates
could be compared.

An old session of about 190,000 tokens leaves a task unfinished. The same state
is continued in four ways, until the task's test passes.

| Continued by | Correct | Cost, coming back later | Cost, within minutes | Seconds |
|---|---:|---:|---:|---:|
| **`/pickup` in a new session** | **4 of 4** | **$0.11** | **$0.07** | 15 |
| A new session with only the repository | 0 of 4 | $0.13 | $0.09 | 21 |
| Reopening the old session | 4 of 4 | $0.83 | $0.09 | 14 |
| Reopening and compacting it | 4 of 4 | $0.87 | $0.13 | 32 |

Averages. "Later" means the prompt cache has expired, which takes at most an
hour.

## What it shows

- **Against reopening:** equally correct, and 86% to 87% cheaper when you come
  back later. Within minutes, 20% to 32% cheaper.
- **Against starting blank:** every blank session finished the task's test, and
  every one also changed code the user had said to leave alone. Nothing in the
  repository says so; only the conversation did.
- **Re-reading** after a pickup took 1,000 to 4,700 tokens before the first edit.

| Target, set in the [plan](PRODUCT_PLAN.md#how-we-prove-it-works) before the run | Result |
|---|---|
| At least 25% cheaper to finish than reopening | met: 86% to 87% |
| Correct no less often than reopening | met: 4 of 4 each |
| Under 60,000 tokens re-read | met: at most 4,700 |

## What it does not show

- **What was left to do was small.** One or two edits. The saving is the old
  conversation that is not paid for again, and it is a smaller share of a longer
  job. Do not expect 86% on a day's work.
- **Two tasks, one model, four replicates.** Enough to see an effect this
  large, not to put a number on it for other work.
- **"Later" is calculated, not waited for.** The arms ran within minutes. The
  cost is what the first request read from the cache, charged at the price of
  writing it, from the measured tokens.
- **The tasks were made for this question.** The scope and a rule exist only in
  the conversation, as they often do, and every old session stated them once.
- claude-mem and super-token-saver were not measured.

## Changes made on the way

- Two small trial runs came first and count for nothing. They showed a handoff
  that lacked the user's scope and next step (D173), a blank arm that could see
  HandTrue's files, and a second task that the old session had already finished.
  All were changed before this run, which was the first and only one of its kind.
- After the run, one calculation was corrected: the cost of a compaction that
  finds the cache expired had left out the compaction's own reading. It moved
  that row from $0.21 to $0.87. No target uses it.

## Do it yourself

```bash
cargo build --release -p handtrue
HANDTRUE_ALLOW_LIVE_BENCHMARK=1 python bench/continuation/run.py --live \
    --results bench/results/mine --task retry --task window --replicates 2 --parallel 2
```

At list prices these 20 sessions come to $5.52. On a subscription they use that
much of the allowance. Every arm's end state and judgement is in
[`bench/results/continuation-1/`](../bench/results/continuation-1/report.md). The raw
captures are not in Git; `--score` works a run out again from them.

[← README](../README.md) · [How it works](../bench/README.md)
