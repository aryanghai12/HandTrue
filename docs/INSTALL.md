# Installing HandTrue

HandTrue is one native binary. It has no runtime dependencies, no daemon and no
network access at runtime. Installing it has two steps: put the binary on
your `PATH`, then register its hooks with Claude Code (`handtrue enable`).

- [Requirements](#requirements)
- [Which version you get](#which-version-you-get)
- [Install a prebuilt binary](#install-a-prebuilt-binary)
- [Build from source](#build-from-source)
- [Register the hooks](#register-the-hooks)
- [Verify](#verify)
- [Upgrade](#upgrade)
- [Uninstall](#uninstall)

---

## Requirements

| | |
|---|---|
| **Claude Code** | Any version with hooks. HandTrue detects the installed version and registers only the hooks it supports ([compatibility](CONFIGURATION.md#claude-code-version-compatibility)). The benchmark ran on **2.1.358**. |
| **Operating system** | Windows 10/11 (x64, ARM64), macOS (Apple silicon, Intel), Linux (x64, aarch64). CI runs the test suite on Windows x64, Linux x64 and macOS arm64; the other targets are built, not tested. The live benchmark ran on Linux x64 only. Current per-platform status: [Guarantees → Platform support](GUARANTEES.md#platform-support). |
| **Prebuilt install** | Nothing else: no compiler, no Rust, no Node (unless you use the npm launcher). |
| **Building from source** | Rust **1.98** or newer, plus a C compiler for the bundled SQLite ([below](#build-from-source)). |

Prebuilt artifacts, per release:

| OS | Architectures | Archive |
|---|---|---|
| Linux | x86_64, aarch64 | `handtrue-<arch>-unknown-linux-musl.tar.gz`, statically linked, any distro |
| macOS | arm64, x86_64 | `handtrue-<arch>-apple-darwin.tar.gz` |
| Windows | x64, ARM64 | `handtrue-<arch>-pc-windows-msvc.zip`, static CRT, also runs on Windows-GNU hosts |

Every archive has a published `.sha256`, and every install path below
verifies it. Release archives carry GitHub build-provenance attestations.

## Which version you get

The installers, the npm launcher and `cargo binstall` fetch a **published
GitHub release**, by default the latest one. The first under this name is
**0.3.0**. Until it is out, [build from source](#build-from-source). Releases up
to 0.2.0 are called `velra` ([From Velra](#from-velra)).

## Install a prebuilt binary

Each method installs to `~/.handtrue/bin` (`%USERPROFILE%\.handtrue\bin` on
Windows) unless noted. None needs administrator rights.

### Windows — PowerShell

```powershell
irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1 | iex
```

From **cmd.exe**, start PowerShell for it:

```bat
powershell -ExecutionPolicy Bypass -Command "irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1 | iex"
```

To install **and** register the hooks in one step:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.ps1))) -Enable
```

The script downloads `handtrue-<arch>-pc-windows-msvc.zip`, checks its SHA-256,
installs `handtrue.exe` to `%USERPROFILE%\.handtrue\bin` and adds that directory to
your **user** `PATH`. Open a new terminal afterwards. Options:

| Option | Effect |
|---|---|
| `-Enable` | run `handtrue enable` after installing |
| `-NoModifyPath` or `$env:HANDTRUE_NO_MODIFY_PATH = "1"` | leave `PATH` alone |
| `$env:HANDTRUE_VERSION = "0.3.0"` | install that release instead of the latest |
| `$env:HANDTRUE_HOME = "D:\tools\handtrue"` | install root (the binary goes in `<root>\bin`) |

### macOS and Linux — shell

```bash
curl -LsSf https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.sh | sh
```

With hook registration:

```bash
curl -LsSf https://raw.githubusercontent.com/aryanghai12/handtrue/main/install/install.sh | sh -s -- --enable
```

If `~/.handtrue/bin` is not already on `PATH`, the script appends
`export PATH="$HOME/.handtrue/bin:$PATH"` (tagged `# added by handtrue`) once to
your shell's rc file (`.zshrc`, `.bashrc`/`.bash_profile`, fish
`config.fish`, else `.profile`), when that file exists. Options: `--enable`,
`--no-modify-path` (or `HANDTRUE_NO_MODIFY_PATH=1`), `HANDTRUE_VERSION`,
`HANDTRUE_HOME`.

### npm (any platform)

```bash
npm install -g handtrue
handtrue enable
```

or without a global install:

```bash
npx handtrue             # shows every change first, and asks
```

The npm package is a launcher with zero dependencies and no postinstall
script. On first run it downloads the release binary **matching the
package's own version**, verifies it, caches it under
`~/.handtrue/cache/v<version>/`, and execs it. `handtrue enable` registers the
native binary's path, so hooks never start Node. Environment:
`HANDTRUE_BINARY` (use this binary), `HANDTRUE_VERSION`, `HANDTRUE_DOWNLOAD_BASE`,
`HANDTRUE_NO_DOWNLOAD=1` (offline; fail if not cached), `HANDTRUE_HOME`.

### cargo-binstall

```bash
cargo binstall handtrue
```

This downloads the same release archive (no compilation). Install
`cargo-binstall` itself from a prebuilt binary, not with `cargo install`,
which compiles hundreds of crates and needs the C toolchain this path avoids:

```powershell
# Windows
irm https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.ps1 | iex
```

```bash
# macOS / Linux
curl -L --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash
```

## Build from source

Needed for contributors, and for anyone who wants a version before its artifacts
are published. The build compiles SQLite from source (`rusqlite` with
`bundled`), so it needs a C compiler:

| Platform | C toolchain |
|---|---|
| Windows (MSVC Rust host, the default) | Visual Studio Build Tools with "Desktop development with C++" |
| Windows (GNU Rust host, `x86_64-pc-windows-gnu`) | MinGW-w64 GCC on `PATH` (for example WinLibs); `gcc.exe` and `dlltool.exe` must resolve |
| macOS | Xcode Command Line Tools (`xcode-select --install`) |
| Linux | `cc` (for example `build-essential` or `gcc`) |

```bash
git clone https://github.com/aryanghai12/HandTrue.git
cd HandTrue
cargo build --release -p handtrue
```

The binary is at `target/release/handtrue` (`target\release\handtrue.exe` on
Windows). To put it on your `PATH` through Cargo:

```bash
cargo install --path crates/handtrue --locked
```

That installs to `~/.cargo/bin`, which rustup already adds to `PATH`.

`handtrue enable` registers the path of **the binary you run it with**, so run
it from the location you intend to keep. Running it from `target/release`
ties your hooks to your build directory.

The repository pins no toolchain file. The minimum supported Rust version
(1.98) is declared in `Cargo.toml` and checked by its own CI job.

## Register the hooks

```bash
handtrue enable
```

```
✓ HandTrue enabled for Claude Code.
  Settings: ~/.claude/settings.json  (backup: ~/.handtrue/backups/settings.json.<timestamp>.bak)

Nothing else required. Keep coding normally.
```

This writes HandTrue's handlers into your **user-level** Claude Code settings
(`~/.claude/settings.json`, or `$CLAUDE_CONFIG_DIR/settings.json`). They then
apply to every project on the machine. A timestamped backup is taken first.
Comments, key order and formatting in the file are preserved. Project-level
`.claude/settings*.json` files are never touched.

Preview the exact change without writing anything:

```bash
handtrue enable --dry-run
```

Hooks registered, 11 handlers across 8 events on a current Claude Code:
`SessionStart`, `UserPromptSubmit`, `PreToolUse` (edits, Bash, PowerShell),
`PostToolUse`, `PostToolUseFailure`, `PostToolBatch`, `Stop` (hook and async
reducer), `SessionEnd`. On older Claude Code
versions, unsupported events are skipped and listed.

Running `handtrue enable` again is safe. It also repairs a moved binary path.

## Verify

```bash
handtrue --version
handtrue status
handtrue doctor
```

`handtrue status` (exit 0 when healthy; paths shortened):

```
✓ Enabled (11 hook handlers registered)
  Claude Code: 2.1.280
  Binary:      ~/Videos/HandTrue/target/release/handtrue.exe
  Database:    ~/.handtrue/handtrue.db (232 KiB)
  Tracking:    3 session(s), 78 event(s)
  Last event:  7d ago
  Features:    all on (`handtrue set` lists them)
```

`handtrue doctor` exits non-zero if any check fails:

```
✓ settings parse: ~/.claude/settings.json
✓ binary: ~/Videos/HandTrue/target/release/handtrue.exe
✓ 11 hook handlers registered across 8 events
✓ database: WAL, schema v4
✓ last hook event 7d ago
✓ no recent errors
```

The database appears after the first hook event, so start one Claude Code
session before expecting `Tracking` to be non-zero. If something is wrong,
see [Troubleshooting](TROUBLESHOOTING.md).

## Upgrade

Re-run the install method you used (with `HANDTRUE_VERSION` to pick a release),
then run `handtrue enable` once so the registered path and hook set match the
new binary. Upgrades keep your database: the schema migrates forward in
place, in one transaction that is rolled back whole if it cannot complete.

Migrations are forward-only. An older HandTrue refuses a database with a newer
schema: its hooks record nothing into it and log `newer than this binary` to
`logs/errors.log`.

### From Velra

HandTrue was called Velra until 0.2.0. Install `handtrue`, then:

```bash
handtrue setup
```

| | |
|---|---|
| **Your record** | copied from `~/.velra` to `~/.handtrue`, with what you turned off. `/pickup` finds your earlier sessions |
| **Hooks and `/pickup`** | Velra's are replaced, in the same places |
| **`.velra/STATE.md`** | removed from your repositories, with its exclude line. `.handtrue/STATE.md` takes its place |
| **`~/.velra`** | left as it is. HandTrue only adds a note that it was copied |

Then restart open Claude Code sessions: until they end, they may still record
into `~/.velra`, and that is not copied again. After that, remove Velra:

```bash
npm uninstall -g velra       # or: cargo uninstall velra
rm -rf ~/.velra              # when you no longer want the old copy
```

Do not run `velra disable` afterwards: it would take out the `attribution`
setting that HandTrue now relies on. Scripts need the new names: `handtrue` for
`velra`, `HANDTRUE_` for `VELRA_`. Two old variables are still read:
`VELRA_DISABLE=1` still stops every hook, and `VELRA_HOME` says where Velra's
record is when it is not in `~/.velra`.

From 0.1.2, `restore` and `inspect` are gone, and nothing is written back after
`/compact`. `/pickup` replaces them.

## Uninstall

```bash
handtrue disable
```

This removes HandTrue's handlers from your Claude Code settings. If HandTrue's hooks
were the only ones in the file, the file is restored byte for byte. Preview
with `handtrue disable --dry-run`.

Then remove the binary and, optionally, HandTrue's data:

| How you installed | Remove the binary |
|---|---|
| install script | delete `~/.handtrue/bin/handtrue` (`%USERPROFILE%\.handtrue\bin\handtrue.exe`) and the `# added by handtrue` PATH line, or the user `PATH` entry on Windows |
| npm | `npm uninstall -g handtrue` |
| cargo install / binstall | `cargo uninstall handtrue` |

```bash
handtrue disable --purge        # also delete ~/.handtrue, keeping backups/ (asks first; --yes to skip)
```

---

[← README](../README.md) · [CLI reference](CLI.md) · [Configuration](CONFIGURATION.md) · [Troubleshooting](TROUBLESHOOTING.md)
