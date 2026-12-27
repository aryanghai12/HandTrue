# Contributing to HandTrue

Thanks for helping. HandTrue runs inside other people's Claude Code sessions,
so the bar is less about features than about never getting in the way and
never overstating what it does.

## Ground rules

1. **Never block or disturb Claude Code.** Hook code always exits 0, never
   writes to stderr, and writes to stdout either nothing or exactly one
   JSON object. A change that can violate this is a top-severity bug,
   however useful it is.
2. **Never lose recorded data.** An event reaches the database or the
   spool, never neither.
3. **Nothing leaves the machine.** No network-capable crate in the hook
   path (`ci/check-no-network-deps.sh` enforces it), no telemetry, no model
   calls.
4. **Record decisions.** Every resolved ambiguity or behavioural change gets
   a numbered row in [`DECISIONS.md`](DECISIONS.md) (currently D1–D183),
   with what was reproduced or measured to justify it.
5. **Claims follow evidence.** Documentation says what the code does and
   what was measured, and nothing more. [docs/GUARANTEES.md](docs/GUARANTEES.md)
   sorts every claim by strength; keep it true.

## Getting set up

Toolchain, repository layout and build details are in
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md). In short:

```bash
git clone https://github.com/aryanghai12/HandTrue.git
cd HandTrue
cargo build --release -p handtrue
```

Rust 1.98 or newer, a C compiler for the bundled SQLite, and Python 3.10+
with `pytest`.

## Before you open a pull request

Run what is listed under [Tests](docs/DEVELOPMENT.md#tests). All of it is
offline and spends nothing.

CI runs all of it, and the oldest supported Rust, the no-network check, an audit
of the dependencies and the hook latency budgets (reported, not gating).

## Making a change

- **Hook path.** `main.rs` dispatches hooks before clap or any
  initialisation; keep work there minimal. Test through the real binary
  (`crates/handtrue/tests/common`), not only through the library.
- **Evidence.** Never lower the bar for `PASSED`. A change to how results are
  read must keep the recorded corpus without a false result
  (`crates/handtrue-core/tests/outcome_corpus.rs`).
- **Settings.** `handtrue disable` must restore the settings file byte for
  byte; `crates/handtrue/tests/settings_edit.rs` guards it.
- **Workspace identity** lives in one function,
  `handtrue_core::workspace::resolve`. Do not re-derive it.
- **Documentation.** Update the page in `docs/` that describes the
  behaviour, and add a `CHANGELOG.md` entry under the unreleased version.
  If a claim in [GUARANTEES.md](docs/GUARANTEES.md) changes strength, move
  it.

## Benchmark changes

The benchmark is only worth something if nobody can quietly tune it. Its
targets are in the plan and in the script, and the script's hash goes into every
run. Do not change either to make a run pass, and publish the losses. A live run
needs `--live` and `HANDTRUE_ALLOW_LIVE_BENCHMARK=1`, and uses up a plan's
allowance or costs money. See [`bench/README.md`](bench/README.md).

## Reporting bugs and security issues

Open an issue with `handtrue --version`, `handtrue doctor --json`, your OS and
Claude Code version. Handoffs and logs
quote your prompts and file paths: review what you paste.

Security vulnerabilities: use a private advisory, as described in
[SECURITY.md](SECURITY.md#reporting-a-vulnerability).

## License

By contributing you agree that your contributions are licensed under the
[MIT License](LICENSE).
