# Guarantees and limits

What the current source promises, and on what evidence. Test names are real:
`cargo test -p handtrue --test pickup`. Numbers like D151 are rows in
[DECISIONS.md](../DECISIONS.md).

## Guaranteed

Enforced by the code and checked by tests.

| Property | What holds | Checked by |
|---|---|---|
| **Local-first** | No network-capable crate is linked into the hook path. No model is called. No telemetry. | `ci/check-no-network-deps.sh`; `security::j3_no_network_capable_crate_is_linked` |
| **One file inside your repository, never in a commit** | State lives under `$HANDTRUE_HOME`. In a Git repository HandTrue also writes `.handtrue/STATE.md`, only after `.handtrue/` is in the clone's `.git/info/exclude`, and never over a file that is not its own or that Git tracks. Outside both it edits your user-level Claude Code settings and installs the `/pickup` skill. `disable` removes all of it. | `statefile::tests`; `pickup::setup_asks_first_and_disable_leaves_nothing_behind`, `a_hundred_agent_commits_carry_no_ai_line_and_the_repo_keeps_its_hooks`; `settings_edit.rs` |
| **Two things are ever stopped** | A commit or pull request command that carries an AI co-author line, and once per return the first message into a session of over 200,000 tokens after more than an hour. Both can be turned off. Nothing is stopped when HandTrue fails or runs out of time. | `pickup::ordinary_coding_is_never_blocked`, `a_large_cold_session_is_held_once_and_only_for_a_person`, `an_attribution_choice_of_the_users_is_kept` |
| **A handoff keeps what matters** | A `/pickup` handoff never exceeds 2,500 estimated tokens or 9,500 characters; the goal, the rules and the evidence are cut last. What was recorded before an agent was killed is in it. | `handoff::tests::whatever_the_size_it_fits_and_keeps_goal_rules_and_evidence`; `pickup::twenty_handoffs_carry_the_goal_the_rules_and_the_evidence`, `killed_at_any_of_twenty_points_the_record_holds_what_happened` |
| **"No changes since" is only said after looking** | Every file Git does not ignore was looked at, and deleted files count; otherwise it says "not checked". A file that holds what it held when the check ran is not listed, whatever its time says. | `changes::tests`; `pickup::a_file_written_again_with_the_same_content_has_not_changed` |
| **A failure stays until what failed has passed** | Only a pass of the same runner, in the same directory, that ran at least as much clears it. A flag HandTrue does not know keeps it open. | `testids::tests::a_narrower_pass_clears_nothing_it_did_not_run`; `pickup::only_a_run_of_what_failed_clears_it` |
| **Hooks fail open** | Every `handtrue hook …` and `handtrue reduce` exits 0, writes nothing to stderr, and writes at most one JSON object to stdout, including on panic, timeout, a locked, corrupt or read-only database, and malformed input. | `fail_open.rs`; `ipc_contract::b1_*`, `b2_fuzz_*` |
| **Redaction before persistence** | Strings matching HandTrue's secret detectors are replaced with `[REDACTED:<kind>]` before anything is written, the spool included. Of sensitive files only path and hash are stored; what a command like `cat .env` prints is not. | `security::j1_secrets_never_reach_the_database_or_the_handoff`, `a_planted_secret_reaches_no_persisted_or_printed_surface`, `j2_sensitive_paths_store_only_the_path_and_hash`, `a_git_command_and_a_sensitive_file_printed_leave_nothing_behind` |
| **Settings restored byte for byte** | `handtrue disable` returns the settings file to its pre-`enable` bytes when HandTrue's hooks were the only ones added. Comments, key order and a UTF-8 BOM are kept. | `settings_edit.rs`; `platform::a_settings_file_with_a_byte_order_mark_keeps_it_through_enable_and_disable` |
| **Taking over from Velra loses nothing** | `enable` copies the record of the earlier name and never changes or deletes it, apart from adding a note. If the copy fails, or the settings cannot be edited, Velra stays set up as it was. | `takeover.rs` |
| **No event loss under tested contention** | Concurrent hook processes, a held write lock, an interrupted reduce and a corrupt database lose no recorded event and store none twice. A damaged database is moved aside, never deleted, and a new one is started. | `storage::c1_*`–`c6_*`; `storage_faults.rs` |
| **A pass was seen** | `PASSED` needs the runner's own exit status or its own summary. On 442 recorded runs of seven runners there is no false pass and no false failure. | `handtrue-core` `outcome_corpus.rs` |
| **One workspace** | A session's work is handed only to a session of the same workspace, and only when asked. The hook and the CLI find the workspace with one function. | `workspace_identity.rs` |

"Estimated tokens" are HandTrue's own estimate. `token_estimate.rs` checks that it
stays above real tokenizer counts on ten recorded texts.

## Supported

These work and are tested against recorded Claude Code payloads, but depend
on Claude Code:

- **Hook delivery.** HandTrue only runs when Claude Code runs its hooks. A
  managed policy, `"disableAllHooks": true`, `HANDTRUE_DISABLE=1` or
  `~/.handtrue/disabled` stop it. `handtrue doctor` reports the first two.
- **Payload shapes.** Hook input and transcripts are not a stable public
  interface. HandTrue parses them tolerantly. Its fixtures come from Claude Code
  2.1.268 and 2.1.272 (`tests/fixtures/claude-code/`), and the live benchmark
  ran on 2.1.358.
- **Version gates.** Which hooks are registered depends on the detected
  Claude Code version ([Configuration](CONFIGURATION.md#hook-registration)).
  After a Claude Code upgrade, run `handtrue enable` again.

## Known limitations

- **Not the conversation.** A handoff holds the goal, rules, checks, edits and
  reverts. Of the agent's prose, only up to 1 KB of a turn's last message is
  kept. Its reasoning is never captured. A reverted edit says *what* changed,
  not *why*.
- **Only what HandTrue watched.** Sessions from before `handtrue enable`, and checks
  run outside Claude Code, are not there.
- **Rules are found by wording.** Some task instructions read like rules and
  are listed as such; an unusual wording can be missed.
- **Checks are recognised by their command.** One inside `bash -c`, a container or
  a script of your own is not ([list](PICKUP.md#limits)).
- **Redaction is pattern matching.** An unusual secret format can pass through
  ([Security](../SECURITY.md#redaction)).
- **What a file held** is known only if a session saw it. After a branch switch,
  a file no session had seen changing counts as changed.

**Duplicate events (D148).** A tool event is deduplicated by its
`tool_use_id`, so the same tool call delivered to two registered copies of
the hook is stored once. Three cases are not covered:

- events without a `tool_use_id` (prompts, session starts, stops) keep the
  clock in their key, so two copies of the same prompt observed at different
  milliseconds are stored twice;
- `prompt_id` duplicates are not eliminated globally: nothing establishes
  that Claude Code never repeats one, so it is not treated as unique;
- if an older HandTrue binary and this one are both registered, the older one
  still writes its old key, and a tool call can be stored twice.
  `handtrue enable` reduces HandTrue's registrations in your user-level settings
  file to one, whatever binary path they name. It never touches
  project-level `.claude/settings*.json`, so a copy registered there stays
  registered (D110).

**Settings edits race other writers.** `enable`/`disable` check for a
concurrent change immediately before the atomic rename and retry, but the
window from that check to the rename remains. Under a stress test saving the
file every 12 ms, 5 of 956 saves landed in it (D143). No file system offers
a compare-and-swap to close it.

**Watchdog edges (D145).** A synchronous hook gives up after 250 ms. Its
event is spooled if the deadline falls after the event was built. A deadline
while stdin is still being read or parsed loses that event and logs it to
`logs/errors.log`.

## Unverified

- ARM64 on Linux and Windows, and x64 on macOS: built, never tested.
- How the evidence line and the held message look in the terminal and the
  desktop app ([checklist](E2E_CHECKLIST.md)).
- Power loss, network file systems, and databases far above 100,000 events.

## Platform support

| Platform | Release target | Automated tests | Status |
|---|---|---|---|
| Windows x64 | `x86_64-pc-windows-msvc` | CI `windows-latest` | tested on every change |
| Linux x64 | `x86_64-unknown-linux-musl` | CI `ubuntu-latest` (glibc) | tested on every change |
| macOS arm64 | `aarch64-apple-darwin` | CI `macos-latest` | tested on every change |
| macOS x64 | `x86_64-apple-darwin` | none | built, untested |
| Linux arm64 | `aarch64-unknown-linux-musl` | none | built, untested |
| Windows arm64 | `aarch64-pc-windows-msvc` | none | built, untested |

[← README](../README.md) · [Architecture](ARCHITECTURE.md) · [Security](../SECURITY.md)
