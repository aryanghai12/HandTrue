# handtrue

**Move your work to a fresh Claude Code session, with evidence of what was
done, what was checked and what is still open.**

HandTrue keeps a local record of your Claude Code sessions. In a new session, type
`/pickup`: it gets your goal and rules, what was checked and what changed since,
what is open, and the lines to read first. The old conversation is not
reopened. No model is called and nothing leaves your machine.

Full documentation: <https://github.com/aryanghai12/HandTrue>

## Install

```bash
npm install -g handtrue
handtrue setup
```

or without installing anything permanently:

```bash
npx handtrue
```

HandTrue was called Velra until 0.2.0. `handtrue setup` takes over from it and
keeps what it recorded.

## Use

```bash
handtrue pickup         # what an earlier session left; /pickup in Claude Code
handtrue set            # turn single parts on or off
handtrue status         # enabled? tracking?
handtrue doctor         # diagnose the installation
```

## What this package is

HandTrue is a native binary, not a Node program. This package is a launcher. On
first run it downloads the prebuilt binary **for this package's version**
from [GitHub Releases](https://github.com/aryanghai12/handtrue/releases),
verifies its SHA-256 against the published checksum, caches it under
`~/.handtrue/cache/`, and execs it.

There are no npm dependencies, no postinstall script, and no C toolchain
required. `handtrue enable` registers the *binary's* absolute path with Claude
Code, so your hooks never start Node.

Prebuilt binaries: macOS (arm64, x64), Linux (x64, arm64, musl-static),
Windows (x64, arm64). Which of these the test suite runs on:
[Guarantees → Platform support](https://github.com/aryanghai12/HandTrue/blob/main/docs/GUARANTEES.md#platform-support).

## Verify

```bash
handtrue --version
handtrue doctor
```

## Uninstall

```bash
handtrue disable          # restores ~/.claude/settings.json byte for byte
                          # (or: handtrue disable --purge  — also deletes ~/.handtrue, keeping backups/)
npm uninstall -g handtrue
```

## Environment

| Variable | Effect |
|---|---|
| `HANDTRUE_BINARY` | Path to a handtrue binary to use as-is; skips all resolution. |
| `HANDTRUE_HOME` | State and cache root (default `~/.handtrue`). |
| `HANDTRUE_VERSION` | Release to fetch (default: this package's version). |
| `HANDTRUE_DOWNLOAD_BASE` | Alternate archive source: an `https://` base URL or a local directory. |
| `HANDTRUE_NO_DOWNLOAD=1` | Never reach the network; fail if the binary is not already cached. |

## License

MIT.
