# velra

**Move your work to a fresh Claude Code session, with evidence of what was
done, what was checked and what is still open.**

Velra keeps a local record of your Claude Code sessions. In a new session, type
`/pickup`: it gets your goal and rules, what was checked and what changed since,
what is open, and the lines to read first. The old conversation is not
reopened. No model is called and nothing leaves your machine.

Full documentation: <https://github.com/aryanghai12/Velra>

## Install

```bash
npm install -g velra
velra setup
```

or without installing anything permanently:

```bash
npx velra
```

## Use

```bash
velra pickup         # what an earlier session left; /pickup in Claude Code
velra set            # turn single parts on or off
velra status         # enabled? tracking?
velra doctor         # diagnose the installation
```

## What this package is

Velra is a native binary, not a Node program. This package is a launcher. On
first run it downloads the prebuilt binary **for this package's version**
from [GitHub Releases](https://github.com/aryanghai12/velra/releases),
verifies its SHA-256 against the published checksum, caches it under
`~/.velra/cache/`, and execs it.

There are no npm dependencies, no postinstall script, and no C toolchain
required. `velra enable` registers the *binary's* absolute path with Claude
Code, so your hooks never start Node.

Prebuilt binaries: macOS (arm64, x64), Linux (x64, arm64, musl-static),
Windows (x64, arm64). Which of these the test suite runs on:
[Guarantees → Platform support](https://github.com/aryanghai12/Velra/blob/main/docs/GUARANTEES.md#platform-support).

## Verify

```bash
velra --version
velra doctor
```

## Uninstall

```bash
velra disable          # restores ~/.claude/settings.json byte for byte
                       # (or: velra disable --purge  — also deletes ~/.velra, keeping backups/)
npm uninstall -g velra
```

## Environment

| Variable | Effect |
|---|---|
| `VELRA_BINARY` | Path to a velra binary to use as-is; skips all resolution. |
| `VELRA_HOME` | State and cache root (default `~/.velra`). |
| `VELRA_VERSION` | Release to fetch (default: this package's version). |
| `VELRA_DOWNLOAD_BASE` | Alternate archive source: an `https://` base URL or a local directory. |
| `VELRA_NO_DOWNLOAD=1` | Never reach the network; fail if the binary is not already cached. |

## License

MIT.
