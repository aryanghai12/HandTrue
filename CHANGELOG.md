# Changelog

All notable changes to HandTrue are documented here. Up to 0.2.0 it was called
Velra, and the entries keep the names of their time. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and HandTrue adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- A logo: an H whose two sides are the old and the new session, joined by a check.
  The README opens with it and with a short film of what `/pickup` does.

## [0.3.1] — 2026-12-28

What came out of reading every source file and holding the documentation
against the release binary.

### Fixed

- **A pass no longer clears a failure it did not run.** `npm test` passing in
  `api/` cleared a failure in `web/`, and `cargo test --lib` one of `cargo test`.
  A check now belongs to the directory it ran in, which is shown (``PASSED
  `npm test` in web``), and a narrower run clears nothing outside it. (D179, D180)
- **"No changes since" is no longer said when a file was deleted.** (D178)
- "N skipped" and "fewer tests ran than last time" are shown. They were
  documented and never appeared. (D179)
- **Two ways a secret could be stored.** The Git command recorded with an event
  was not redacted, and the output of a command like `cat .env` was kept when
  nothing in it looked like a secret. Records made before this version keep
  what they hold; `handtrue disable --purge` deletes them. (D181)
- Events could be lost when several threads met a corrupt database at once.
  (D176)
- A database damaged past its first page is moved aside and replaced, instead
  of failing on every read. (D177)
- Rules typed with a curly apostrophe ("Don’t touch …") are recognised. (D182)
- A mention of "Next.js" is no longer taken for the agent's next step.
- A co-author line in a message file is found when the file is attached to the
  flag (`git commit -Fmsg.txt`).
- `handtrue disable --purge` succeeds when there is nothing to delete.
- Hooks start a little faster: 0.4 ms less for each prompt. The latency check had
  measured events that were not written; a hook takes about 4 ms. (D183)
- `handtrue --version` names the right commit when installed from crates.io.

### Added

- More checks are recognised: Playwright, Cypress, Flutter, Dart, Bazel, Bats,
  `test:*`, `lint` and `typecheck` scripts, workspaces of npm, pnpm and yarn,
  Gradle subprojects, Pylint, and `python -m` linters. (D180)
- Secrets of GitLab, npm, Hugging Face, PyPI, SendGrid and DigitalOcean, more
  Slack tokens, and passwords in URLs without a user name are redacted.
- `.envrc`, `*.env`, ECDSA and DSA keys, Java key stores, `.pgpass`, `.gnupg/` and
  `.kube/` count as sensitive.

## [0.3.0] — 2026-12-27

**Velra is now HandTrue.** Install `handtrue` and run `handtrue setup` once. It
takes over from Velra and keeps your record.
([docs/INSTALL.md](docs/INSTALL.md#from-velra))

### Changed

- The command, the npm package, the crates (`handtrue`, `handtrue-core`), the
  release archives, `~/.handtrue`, `.handtrue/STATE.md` and the `HANDTRUE_`
  variables have the new name. There is no `velra` command any more. (D175)
- `handtrue status --json` has a new field, `velra_handlers`.

### Added

- `handtrue setup` and `handtrue enable` take over from Velra: its record and
  your choices are copied, its hooks and skill are replaced where they are, and
  its state files are removed from your repositories. `~/.velra` is left as it
  is. If anything stands in the way, Velra stays set up. (D175)
- `status` and `doctor` say when Velra's hooks are still registered.
- `VELRA_DISABLE=1` still stops every hook.

## [0.2.0] — 2026-12-27

Run `velra enable` once after upgrading. Until then the parts below stay off.

### Measured

- Finishing a task by `/pickup` was as often correct as reopening the old session
  (4 of 4) and cost 86% to 87% less once the cache had expired. A new session
  without a handoff was correct 0 of 4 times.
  ([docs/BENCHMARK.md](docs/BENCHMARK.md))

### Removed

- **`velra restore`, `velra inspect`, and the capsule Velra wrote back after a
  compaction.** `/pickup` replaces them. The `PreCompact` and `PostCompact`
  hooks and `config.toml` go with them, and the database moves to schema v4,
  which 0.1.2 cannot open. (D169)

### Added

- **`/pickup`: continue earlier work with evidence.** A new session receives
  the goal, your rules, what was checked and what changed since, what is open
  and where that came from, what was tried and reverted, and the lines to open
  first, in at most 2,500 estimated tokens. `velra pickup` prints the same.
  (D156, D157, D158)
- A handoff quotes what you said after your first request, in order, and the
  agent's last finding, labelled as its unchecked word. (D173)
- An attempt the agent made through the shell and then undid is listed under
  "Tried and reverted", like one made with its edit tools. (D173)
- **A line after each coding turn** that says what was checked and what
  changed since. It is shown to you and not sent to the model.
- **`.velra/STATE.md`**, the same record for you to read, excluded from Git on
  your machine only. (D159)
- **No AI co-author lines in the agent's commits and pull requests**, without
  Git hooks. People are never removed. (D160)
- **A held message**: the first message into a session of more than 200,000
  tokens after more than an hour is held once, with the option of a fresh
  session. (D161)
- `velra setup`, which `npx velra` now runs: lists every change and asks once.
- `velra set <name> on|off [--here]` turns each part on or off, everywhere or
  in one project. (D163)

### Changed

- Velra now writes inside a repository: the state file, and one line in
  `.git/info/exclude`. (D159)
- Velra can stop two things: a commit or pull request that carries an AI
  co-author line, and the held message. Both can be turned off. (D162)
- `velra enable` also installs the `/pickup` skill and adds an empty
  `attribution` setting when yours says nothing about it. `velra disable`
  removes both.

### Fixed

- Dependencies with published advisories are updated: SQLite
  (RUSTSEC-2026-0459), serde_json (RUSTSEC-2026-0649, -0650, -0659) and rustix
  (RUSTSEC-2026-0486).
- **An event could be lost when the database was busy and a hook ran out of
  time.** The hook let go of the event before its fallback file was written.
  (D174)
- **A file written again with the same content no longer counts as changed.**
  After a branch switch or a merge, every check used to read "changed since".
  (D170)
- Files are no longer listed as named by a failing check once it passes, and a
  later session's full run clears an earlier session's failure. (D170)
- The list of files to open first leaves out files that were only read once in
  passing. Prohibitions come first among the rules. (D171)
- **A test run is recorded as passed only when that was seen.** `pytest |
  tail`, `cargo test; echo done` and the like report the last command's
  status, and Velra stored such runs as passes, some of them real failures. A
  pass now needs the runner's own exit status or its own summary; a run whose
  result cannot be read is `UNKNOWN`. Runs moved to the background,
  `--version`, `--collect-only`, and filters that matched no test are no longer
  passes either. (D151)
- `(cd web && npm test)` and `timeout 60 pytest` are recognised as test runs.
- Reports from subagents and messages from other sessions are no longer
  recorded as the user's own words. (D152)
- A hook that reaches its deadline while the workspace is being resolved, or
  while it reads files, still records the tool call, prompt or turn end. (D153)
- A line that fails before its tests start is no longer recorded as a failing
  test: a lint error in `npm run lint && npm test`, a directory that does not
  exist, a runner that is not installed, a filter that matches nothing. (D154)
- `passed 722, failed 0` in the output of a build or lint run is no longer read
  as a failure. (D164)
- `/pickup` is answered by the hook in VS Code too, where the open file is sent
  in front of what you typed. (D165)
- A handoff quotes what you typed before what you pasted. A question under a
  long paste used to be cut off, and lines of a pasted terminal session could
  be listed as your rules. (D165)
- The same check with and without `2>&1` or `> out.txt` is one check, so a
  later pass clears an earlier failure. `(cd web; npm test) > out.txt` is
  recognised as a test run. (D166)
- `velra doctor` no longer reports errors older than 14 days as recent. (D167)
- Text inside a here-document is no longer read as commands, so writing a
  script that contains `pytest` or `git reset --hard` is neither a test run nor
  a restore. An apostrophe in a shell comment no longer hides what follows.
  (D155)
- `python3.12 -m pytest`, `cargo +nightly test`, `npm run test:unit`,
  `manage.py test`, `xvfb-run` and `just test` are recognised as test runs.
- `install.sh` falls back to `.bash_profile` when there is no `.bashrc`, and
  says so when it could not add Velra to `PATH`. It used to say nothing.
- `bench/tests` no longer fails on a clean clone, where the raw captures of the
  benchmark are not present.
- `scripts/smoke.py` and three development scripts find the binary on Linux and
  macOS; they looked for `velra.exe`.
- The npm launcher refuses a download redirected from https to http.
- `velra doctor` no longer warns about a network filesystem because the path
  merely begins like a network mount (`/mnt/nfs2` beside `/mnt/nfs`).

Results recorded before this change are not re-read.

## [0.1.2] — 2026-10-07

### Release notes

**Clear the context. Keep the state. Continue working.**

0.1.2 turns Velra from a `/compact` companion into a cross-session
continuation layer. You can leave a long Claude Code session, run
`velra restore`, and start a brand-new session that begins with a bounded,
deterministic record of where the work stands: the objective, the
constraints you stated, per-test status, what was tried and reverted, and
the next step. Nothing is replayed from the old conversation and no model
is involved. The in-session `/compact` continuation from 0.1.x remains, as
one use of the same machinery.

Most of the work in this release went into making that path trustworthy:
twelve hardening phases (DECISIONS D70–D148) on prompt handling, event
order, revert provenance, snapshot selection, rendering, staging and
delivery, storage and concurrency, security, Windows process handling, and
adversarial and lifecycle testing.

What is and is not guaranteed is written down in one place:
[docs/GUARANTEES.md](docs/GUARANTEES.md).

**Upgrading.** Run `velra enable` once after installing 0.1.2. The database
migrates from schema v2 to v3 on first use (it adds the `constraints`
table). Migrations are forward-only: 0.1.1 cannot use the database
afterwards.

### Added

- **`velra restore`: explicit cross-session restore.** Pick a previous
  session of this workspace (or name it with `--session <id>`); Velra
  renders its operational state into a capsule of 740 estimated tokens by
  default, never more than 1,000, and stages it under
  `~/.velra/staged/<workspace_id>/`. `--list`, `--dry-run`, `--clear` and
  `--json` make it scriptable. [https://github.com/aryanghai12/Velra/blob/v0.1.2/docs/RESTORE.md](https://github.com/aryanghai12/Velra/blob/v0.1.2/docs/RESTORE.md).
- **`SessionStart` delivery of a staged capsule.** The next new session in
  that workspace (source `startup`) claims it at most once and receives it
  as `additionalContext`, with a `systemMessage` naming the source session.
  `clear`, `resume`, `compact`, `fork` and unknown sources leave it staged.
  It expires after 7 days. Delivery fails open.
- **Workspace and session model.** The workspace (`CLAUDE_PROJECT_DIR`,
  else the git root, else the directory) owns sessions and at most one
  staged capsule, resolved by one function shared by the hooks and the CLI.
  Source sessions stay first-class; the destination keeps its own identity.
- **Constraint and rejection ledger.** Constraints and rejected approaches
  the user states are extracted deterministically from the whole prompt,
  quoted verbatim, and printed under `[STATED_CONSTRAINTS]` and
  `[REJECTED_APPROACHES]` (D77–D79, D94, D98–D100).
- **Exact-identifier retention.** Per-test status by exact test id
  (`[TEST_STATUS]`), the most recent earlier message that names code
  (`[EARLIER_MESSAGE]`), and a named truncation ladder that sheds
  regenerable prose before identifiers (D64–D66, D71–D73).
- **`velra inspect --trace <MARKER>`** reports, layer by layer from the
  transcript to the staged capsule, where a fact was lost and why (D67,
  D74, D88). `inspect --session` accepts a unique prefix of 8 or more
  characters (D147).
- **`velra status`** shows a staged capsule for this workspace, its source
  and its claim state, and the latest continuation with what its state
  establishes (D113).
- **Recorded `SessionStart` fixtures** for Claude Code 2.1.272.
- **Benchmark evidence.** A preregistered live requalification
  (`velra-tokenburn` v1.1.0), an offline replay of its source ledgers
  through the release binary, and hook latency on the release binary
  ([docs/BENCHMARK.md](https://github.com/aryanghai12/Velra/blob/v0.1.2/docs/BENCHMARK.md)); tools `bench/tokenburn/replay.py`,
  `bench/legacy/spawn_floor.py`, `scripts/doc_assets.py`.
- **Documentation**: new [GUARANTEES](docs/GUARANTEES.md),
  [DEVELOPMENT](docs/DEVELOPMENT.md) and [TESTING](https://github.com/aryanghai12/Velra/blob/v0.1.2/docs/TESTING.md) pages;
  every other active page rebuilt against the implementation.

### Changed

- **Positioning.** The CLI, package metadata and documentation describe
  Velra as continuation across sessions, not as a `/compact` helper (D149).
- **Restored capsules name their source.** A capsule rendered by
  `velra restore` says it is another session's record and points at
  `velra inspect --session <source prefix>` (D147). Earlier builds told the
  new session they were its own prompts.
- **Prompt handling.** Context a client injects around a prompt (for
  example `<ide_opened_file>`) is not treated as the user's words (D70,
  D75). Slash commands, pasted material and multi-paragraph prompts are
  classified by explicit rules (D76, D80). The prompt hook stays inside its
  watchdog on very large prompts (D81).
- **Event order.** Projections fold events in logical order; a late
  spooled event triggers a bounded rebuild, and projection times are
  logical time (D82–D87, D119).
- **Revert provenance.** Reverts are credited only to commands that can
  reach the file, detected only by content digest, and a reapplied dead end
  is closed by the file's content, not its cause (D89–D92, D121).
- **Rendering.** Dead ends show the edit that was actually rejected; long
  messages keep their closing request; rule lists say how many they omit;
  `[FAILURE_LOCATION]` is used only for a location taken from failing output
  (D93–D104).
- **Staging.** One immutable record per stage, claimed by exclusive file
  creation that nothing takes over; delivery is at most once, and a
  killed delivery is reported, not repeated (D105–D109).
- **In-session continuation.** A delivery key already recorded writes
  nothing; continuations older than 7 days are not written; the watchdog
  cannot end a hook between writing a capsule and committing it; the path
  is described as once per delivery point, not exactly once (D110–D115).
- **Event dedupe.** A tool event's dedupe key uses its `tool_use_id` and not
  the clock, so one tool call seen by two registered copies of the hook is
  stored once (D148).
- **CLI contract.** `--json` output is always one ASCII JSON document on
  stdout; a closed stdout ends output quietly; `inspect --session` for an
  unknown session fails (D125–D127, D136).

### Fixed

- Storage: malformed spool files and payloads no longer stop the reducer;
  `velra status` reports a database hooks cannot use; migrations roll back
  whole (D116–D118).
- A corrupt database is rotated by one process at a time, and on POSIX an
  open verifies it still holds the file it named (D137).
- Hooks no longer lose an event silently when the watchdog fires while the
  database is opening (D145).
- The lock budget is enforced against the clock by Velra's own busy handler
  (D133, D146).
- Settings edits survive a concurrent writer except in a narrow, measured
  window; backups are written atomically; stale temp files are cleaned up
  (D128, D134, D143, D144).
- Windows: `claude --version` is never run from the current directory and
  is killed with its child processes at the deadline; `cmd` and PowerShell
  line continuations, a byte order mark in settings or hook input, and
  non-ASCII paths are handled (D129–D132, D135, D138).

- The Token-Burn readiness gate's own restore/delivery smoke
  (`bench/tokenburn/smoke.py`) still read the staged file name used before
  D105, so the gate blocked and its "gone once claimed" check passed without
  testing anything. It now reads the record `velra restore` reports and the
  workspace's `capsule.<gen>.json` records.

### Security

- Redaction covers armored PGP private keys, orphaned private-key tails,
  `Authorization: Basic` headers and credentials passed as flag arguments,
  and matches prefixed tokens after escapes (D122, D140).
- Output tails and edit excerpts are redacted before they are cut, so a cut
  cannot split a secret past its detector (D123, D139, D141).
- Every log line is redacted before it is written (D124).

### Known limitations

- The capsule is a bounded rendering of recorded operational state, not the
  conversation. Assistant reasoning is never captured; the ladder drops
  detail, the user's wording before exact identifiers.
- Restore delivery is at most once: a session start killed mid-delivery
  delivers nothing, and the capsule must be restaged.
- Events without a `tool_use_id` (prompts, session starts, stops) can still
  be stored twice under duplicate hook registration, and an older binary
  registered alongside writes its old dedupe key (D148).
- Hooks exceeded their latency budgets on the measured Windows machine;
  `PreCompact` remains the furthest over (open since v0.1).
- The live benchmark is four qualification pairs on one machine, model and
  scenario family, run on build `51b96cb` before this release's hardening;
  its baseline is a fresh session, not `--resume`.
- macOS is not verified on the release tree: the last macOS CI run
  (`108c70d`) failed, and the fix (D146) has not run there.
- Full list: [docs/GUARANTEES.md](docs/GUARANTEES.md).

## [0.1.1] — 2026-09-15

### Changed

- **The npm package installs itself.** `npm install -g velra` and `npx velra`
  no longer depend on the unpublished `@velra/cli-*` platform packages. The
  launcher resolves the host target, downloads the matching release archive
  from GitHub Releases, verifies its published SHA-256, extracts it (gzip/tar
  and zip are decoded in-process — no external `tar`, no npm dependencies) and
  caches it at a stable path under `$VELRA_HOME/cache/v<version>/<target>/`.
  Resolution order: `$VELRA_BINARY`, a vendored binary beside the launcher, the
  cache, then the network. `VELRA_NO_DOWNLOAD=1` keeps it offline.
- **Removed `rust-toolchain.toml`.** Pinning a bare channel there resolved
  against each machine's *default host* triple, which silently forced
  windows-gnu builds — and `dlltool.exe` failures — on Windows contributors who
  had MSVC available. Builds now use whatever host toolchain is installed. CI
  runs `stable` on Linux, macOS and Windows, and a separate job compiles
  against the declared MSRV of 1.98.

### Added

- **`cargo binstall velra`.** `package.metadata.binstall` maps every released
  target to its archive, so Rust users get a prebuilt binary without a C
  compiler, Visual Studio Build Tools or a linker. Windows-GNU hosts are mapped
  to the statically linked MSVC binary.
- **`.gitattributes`.** Pins LF on the shell scripts and the npm launcher. The
  committed blobs were already LF, but a Windows checkout could materialise
  them with CRLF, and running such a copy under WSL or Linux fails with
  `set: Illegal option -`.

### Fixed

- `.gitignore` excluded `/npm/**/bin/`, so the npm launcher - the package's
  only entry point - was never tracked. The rule now ignores binaries dropped
  into that directory without swallowing its source.
- Unrendered `{{VELRA_DOMAIN}}` placeholders in the npm launcher's error paths.
- Installer self-documented URLs pointed at `github.com/.../install.sh`, which
  404s; they now point at the raw content URL that actually serves the script.
- `install.sh` ran `velra enable` a second time while building its own failure
  message — backticks inside a double-quoted string are command substitution.
- `build.rs` no longer declares a `rerun-if-changed` on `../../.git/HEAD` when
  that path does not exist, which forced a rebuild on every run of an installed
  crate.

## [0.1.0] — 2026-09-14

First release. One job: your task survives `/compact` in Claude Code.

### Added

- **Continuation Capsule.** At `PreCompact`, Velra freezes an immutable
  checkpoint and delivers a deterministic, zero-LLM `<VELRA_CONTINUATION>`
  block (bounded at 800 estimated tokens, hard ceiling 1,000) into the
  post-compaction context, carrying the root objective, the active failure,
  dead ends already tried, recent edit attempts and the working file set.
- **Two-command setup.** `velra enable` merges hook registrations into your
  user-level Claude Code settings, preserving comments, trailing commas and
  indentation, with a timestamped backup and an atomic write. `velra disable`
  restores the file byte for byte.
- **Delivery state machine.** PENDING → ATTACHED → CONFIRMED with three
  channels (`SessionStart(compact)`, the next `PostToolUse`, the next
  `UserPromptSubmit`), idempotent injections, and at most one live continuation
  per session. Auto-compaction needs no user action.
- **Evidence tracking.** Intent hierarchy (root/subtask/latest request), file
  version history by content hash, revert and `git restore`-family discard
  detection, dead-end grouping, and test/build/lint outcome tracking with a
  deterministic failure excerpt.
- **Local-first storage.** Append-only SQLite (WAL) event log with a no-loss
  spool fallback and an incremental, cursor-based reducer driven by async hooks.
- **CLI.** `enable`, `disable`, `status`, `inspect`, `doctor`, `--version`.
- **Redaction.** Secrets are replaced before anything is written, including the
  spool; sensitive paths are recorded as path and hash only.
- **Distribution.** Single static binary for macOS (arm64, x86_64), Linux
  (x86_64, aarch64, static musl) and Windows (x86_64, aarch64), with shell and
  PowerShell installers, SHA-256 verification and build provenance attestations.

### Fixed

Five defects found by the empirical benchmark in
[BENCHMARK_REPORT.md](https://github.com/aryanghai12/Velra/blob/v0.1.2/BENCHMARK_REPORT.md), all of them in what reaches the
capsule rather than in how it is delivered. The benchmark's §15 has the detail.

- **The capsule now fits its budget.** `estimate_tokens` assumed 3.2 characters
  per token; the capsule's real density is 2.07–2.16, so it under-read by about
  a third and the truncation ladder never ran. Two blocks that Claude Code
  actually received measured 951 and 1,147 tokens against a declared ceiling of
  800. The estimator now walks the text by run, and both measured capsules are
  kept as regression fixtures.
- **A dead end could silently disappear from the capsule.** A `git_pre`
  snapshot, which by construction holds the content that was discarded, could
  arrive after the turn scan that recorded the revert — spooled events keep
  their original timestamp but get a fresh row id — and be read as proof the
  change had come back. `[DEAD_ENDS]` was then filtered out of a delivered
  capsule entirely. Re-application now requires a settled observation that is
  not older than the dead end, and version history is read in the order things
  happened rather than the order they were stored.
- **A revert chained with a failing command was lost.** `git restore x &&
  pytest` is reported as one failed tool call whenever the suite still fails,
  which is the ordinary shape of discarding an attempt; git effects were read
  only from calls that succeeded.
- **`git` was only matched as the first word of a command.** The `PreToolUse`
  registration used an `if` rule of `Bash(git *)`, a prefix match that never saw
  `cd "…" && git restore …`. The filter moved into the binary, which parses the
  whole command line.
- **An unrelated read sweep could evict the files the task is about.** Working
  files were ranked with recency as the tie-break, so an audit across dozens of
  modules read once each pushed out the files named in the failing traceback.

Also fixed while tracing those: a failed `git commit` marked its edits
COMMITTED; `absent` and `unreadable` were accepted as matching content hashes;
the redaction prefilter indexed a hand-sized array; and quoted commands spent
their character allowance on a leading `cd` into an absolute path.

### Changed

- The Windows performance budget is stated as marginal cost over an empty run
  rather than as total wall time. On a machine where starting a process costs a
  p99 of 7–25 ms, a 15 ms wall-time allowance is not a statement about Velra.
  Velra's own marginal cost is +3.4 to +11.0 ms at p50 and barely moves between
  a 0.5 MiB and a 38 MiB database.
- Database schema v2 adds `file_stats.first_touch_ms`. Existing databases
  migrate in place on first open.

### Guarantees

- Hooks always exit 0, never write to stderr, and print either nothing or one
  JSON object.
- An internal watchdog abandons work at 250 ms (synchronous hooks) so Claude
  Code is never delayed.
- No network access at runtime, no telemetry, no LLM calls, and nothing is ever
  written inside your repository.

[Unreleased]: https://github.com/aryanghai12/velra/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/aryanghai12/velra/releases/tag/v0.1.0
