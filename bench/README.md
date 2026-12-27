# Benchmarks

| | Asks | Run |
|---|---|---|
| `continuation/` | What does it cost to *finish* a task after leaving a session, and is the result right? | below |
| `latency.sh` | What does a hook cost, against 100,000 recorded events? | `cargo build --release -p handtrue && bash bench/latency.sh` |

## Continuation

One old session works on a task and leaves it unfinished. The same state is then
continued by `/pickup`, by a new session with nothing but the repository, by
reopening the old session, and by reopening and compacting it. Each goes on
until the task's test passes or two reminders are spent, and everything it
spends counts.

The task has a rule and a rejected approach that exist only in the old
conversation. The rejected approach also turns the test green, so a session can
finish and be wrong. `tasks.judge` decides from the files, by rules fixed before
any run; `tasks.build` checks that the real fix, the rejected approach and the
untouched tree are what they claim.

```bash
python bench/continuation/run.py --check          # what a live run needs; spends nothing
HANDTRUE_ALLOW_LIVE_BENCHMARK=1 python bench/continuation/run.py --live \\
    --results bench/results/<name>                # one task, three replicates
python -m pytest bench/tests -q                   # the whole pipeline with a stand-in for Claude Code
```

A live run uses the login Claude Code already has, and up to 15 sessions of its
allowance. When the allowance runs out it stops; the same command goes on later.
It does not read or change your settings, hooks or plugins, and removes the
transcripts it made.

The targets are the [plan's](../docs/PRODUCT_PLAN.md#how-we-prove-it-works), set
before any run. Results: [docs/BENCHMARK.md](../docs/BENCHMARK.md). claude-mem and
super-token-saver are not measured.

The benchmarks of features removed after 0.1.2, with their results, are in the
history at commit `a64ff67`.
