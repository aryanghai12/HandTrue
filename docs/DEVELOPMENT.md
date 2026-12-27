# Development

## Toolchain

| Need | Version | Why |
|---|---|---|
| Rust | 1.98 or newer (`rust-version` in `Cargo.toml`; CI checks it) | the workspace |
| C compiler | any that `cc` finds | `rusqlite` builds SQLite from source (`bundled`) |
| Python | 3.10 or newer, with `pytest` | the benchmark and its tests, the smoke test |

The repository pins no toolchain file. C toolchains per platform:

| Platform | C toolchain |
|---|---|
| Windows, MSVC Rust host (the default) | Visual Studio Build Tools, "Desktop development with C++" |
| Windows, GNU Rust host (`x86_64-pc-windows-gnu`) | MinGW-w64 GCC; `gcc.exe` and `dlltool.exe` must be on `PATH` **in the shell that runs cargo** |
| macOS | Xcode Command Line Tools |
| Linux | `cc` (for example `build-essential`) |

On a Windows GNU host, existing `target/` artifacts can hide a missing
compiler: a build that only relinks succeeds, and a clean one fails with
`gcc.exe: program not found`.

## Repository layout

| Path | What |
|---|---|
| `crates/handtrue-core/` | the logic, with no Claude Code I/O |
| `crates/handtrue/` | the binary; `tests/` drives it through real hook payloads; `examples/seed.rs` fills a database for measurements |
| `tests/fixtures/`, `tests/golden/` | recorded hook payloads and token counts; expected settings files |
| `bench/continuation/` | the benchmark ([README](../bench/README.md)); `bench/latency.sh` measures what a hook costs |
| `scripts/` | `smoke.py`, end to end against the release binary; `outcome_corpus.py`, which records test-runner outputs |
| `ci/` | checks: no network code, one version everywhere, documentation links, installers |
| `install/`, `npm/handtrue/` | installers; the npm launcher |
| `prompts doc/` | the first build specifications, which `§` numbers in `DECISIONS.md` refer to; historical |

## Building

```bash
cargo build -p handtrue                 # debug
cargo build --release -p handtrue       # release: target/release/handtrue(.exe)
cargo install --path crates/handtrue --locked
```

The release profile uses fat LTO and one codegen unit, so a release build
takes several minutes. It keeps `panic = "unwind"`: the hook runtime catches
panics to guarantee exit 0.

`handtrue enable` registers the absolute path of the binary you run it with.
If you run it from `target/release`, every Claude Code session on the
machine runs your build. Use a scratch `CLAUDE_CONFIG_DIR` and
`HANDTRUE_HOME` when experimenting:

```bash
export HANDTRUE_HOME=/tmp/handtrue-dev CLAUDE_CONFIG_DIR=/tmp/claude-dev
./target/release/handtrue enable
```

## Working on the hook path

- `crates/handtrue/src/main.rs` dispatches `hook` and `reduce` before clap or
  any initialisation. Keep work out of that path that the CLI could do
  instead.
- A hook must exit 0, write nothing to stderr, and write at most one JSON
  object to stdout. `crates/handtrue/tests/ipc_contract.rs` checks this for
  every recorded fixture and under fuzzed input.
- To drive a hook by hand:

  ```bash
  printf '{"session_id":"dev","hook_event_name":"SessionStart","source":"startup","cwd":"%s"}' "$PWD" \
    | ./target/release/handtrue hook session-start; echo " exit=$?"
  ```

- Fault seams (`HANDTRUE_TEST_*` stalls, panics, watchdog overrides) exist only
  with `--features fault-injection`.

## Tests

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --release -p handtrue && python scripts/smoke.py
python -m pytest bench/tests -q        # -n auto with pytest-xdist
python ci/test_install.py              # installers and npm launcher, with the release binary
node --test npm/handtrue/test/launcher.test.js
python ci/versions.py && python ci/check_docs.py
```

| Suite | Covers |
|---|---|
| `pickup` | the product, end to end: handoffs, kills, the line, the state file, the held message, commits, install and removal |
| `ipc_contract`, `fail_open` | what a hook may write, whatever its input; `--ignored` runs the long fuzz |
| `storage`, `storage_faults`, `ordering` | no event lost or stored twice; migrations; the same tables whatever the arrival order |
| `prompt_*`, `ledger` | what the user typed; which sentences are rules |
| `tracking`, `revert_provenance`, `snapshot_selection`, `retention` | reverts and who made them; which facts are selected |
| `takeover` | `enable` on a machine that Velra, the earlier name, set up |
| `security`, `settings_edit`, `platform`, `workspace_identity`, `cli_contract` | redaction; the settings file byte for byte; paths; `--json` |
| `adversarial` | races, killed processes and property tests over all of it |

CI runs all of this on every pull request and every commit on `main`, and once
a week, with an audit of the dependencies. The fuzz runs weekly. `CI ok` is the
one result that stands for all of them. A release tag runs it again before
anything is published.

`--all-features` turns on `fault-injection`: seams (`HANDTRUE_TEST_*`) that stall
or kill a hook at a chosen point. A release binary ignores them. Tests of the
250 ms deadline can fail on a machine under heavy load; run the one again
alone. If it fails again, or an event is missing, treat it as a bug: that is how
D174 was found.

Seen to fail in CI, and not reproduced since. Keep the full log if one appears:

| Test, in `adversarial` | What was seen |
|---|---|
| `hook_processes_meeting_a_corrupt_database_lose_nothing` | Windows: `BrokenPipe` writing a child's input |
| `a_hanging_shim_neither_holds_handtrues_output_nor_outlives_it` | Windows: a grandchild outlived the command |
| `concurrent_opens_of_a_corrupt_database_rotate_it_once_and_lose_nothing` | macOS, 2026-12-27: in 1 of 20 rounds, 1 of 6 events reported as stored was missing. Eight threads in one process; hooks are separate processes. Not explained yet. 1,200 rounds on Linux: none |

## Release build and version metadata

```bash
cargo build --release -p handtrue
./target/release/handtrue --version
# handtrue 0.3.0 (<9-character commit>, <target triple>)
```

`crates/handtrue/build.rs` embeds `git rev-parse --short=9 HEAD` and the
target triple, and re-runs whenever `HEAD` or the branch ref moves. It does
not mark a dirty tree: a binary built with uncommitted changes reports the
commit it was built on top of. Build release artifacts from a clean
checkout of the release commit.

Published archives are built by `.github/workflows/release.yml` for six
targets (Linux musl x64/arm64, macOS x64/arm64, Windows MSVC x64/arm64). The
maintainer runbook is [RELEASING.md](RELEASING.md).


[← README](../README.md) · [Architecture](ARCHITECTURE.md) · [Contributing](../CONTRIBUTING.md)
