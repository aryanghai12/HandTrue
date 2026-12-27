# Releasing Velra

The maintainer's runbook. It covers what publishes what, and the order that
keeps the installers, the npm launcher and `cargo binstall` consistent.

## State

**0.1.2** is published on GitHub Releases, npm and crates.io (2026-10-07). What
is on `main` since removes commands and moves the database to schema v4, so it
needs a new minor version.

Open before publishing it: CI green on macOS and Windows, and
[`E2E_CHECKLIST.md`](E2E_CHECKLIST.md) on a real Claude Code.

## What depends on what

- **GitHub release artifacts** come from `.github/workflows/release.yml`. It
  builds six targets (Linux musl x64/arm64, macOS x64/arm64, Windows MSVC
  x64/arm64), packages them with `.sha256` files and a `sha256.sum`, attests
  build provenance, and creates the release. The *publish* job runs **only on
  a pushed `v*` tag**. `workflow_dispatch` with a tag input builds and uploads
  workflow artifacts but publishes no release (a dry run).
- **Installers** (`install/install.ps1`, `install/install.sh`) download
  `releases/latest/download/…`, or `releases/download/v$VELRA_VERSION/…` when
  pinned. They verify the `.sha256`.
- **npm launcher** (`npm/velra/bin/velra.js`) downloads
  `releases/download/v<package version>/…`. A published npm <version> therefore
  needs a GitHub release **v<version>** to exist, or `npx velra` fails on first
  run.
- **`cargo binstall`** uses `package.metadata.binstall` in
  `crates/velra/Cargo.toml` → `releases/download/v{version}/velra-{target}.{tar.gz|zip}`.
  It has the same dependency on the GitHub release.
- **crates.io**: `velra` depends on `velra-core = "<version>"`, so `velra-core`
  must be published first.
- **Homebrew**: `install/homebrew/velra.rb` is a *template* for the
  separate `aryanghai12/homebrew-tap` repository, with placeholder checksums.
  It is not installable from this repository. Fill in the checksums from
  `sha256.sum` and publish the tap after the release assets exist. Tap
  publishing is not automated.

## Order

The agreed sequence: benchmark evidence → docs/release preparation →
**package/artifact publication** → final validation → merge to `main` → final
tag.

Because the GitHub release is created by a tag push, the artifact step and
the tag step are coupled. Pick one of these deliberately:

- **A. Tag-driven (what the workflow supports).** Merge, tag `v<version>` on the
  merged commit, and let `release.yml` publish the six archives. Then publish
  npm and crates.io, update Homebrew, and validate. The tag comes before
  npm/crates.io, not after.
- **B. Artifacts before the tag.** Run `release.yml` by `workflow_dispatch`
  (dry run) to build the archives, then create the GitHub release and upload
  the archives, `.sha256` files and `sha256.sum` by hand. Doing that creates
  the tag unless you use a draft release. A draft is invisible to
  `releases/latest` and to `releases/download/v0.1.2/…` for anonymous
  clients, so the installers and npm cannot be validated against it until
  it is published.

Either way, never move or recreate an existing tag.

## Checklist

Before publishing:

- [ ] `cargo fmt --all -- --check`, `cargo clippy … -D warnings`, `cargo test --workspace --all-features` green on the release commit (CI on all three OSes)
- [ ] `python -m pytest bench/tests -q`, `python scripts/smoke.py` green
- [ ] `velra --version` from a release build reports `<version>` and the release commit
- [ ] `cargo publish --dry-run -p velra-core` succeeds
- [ ] `npm pack --dry-run` in `npm/velra` lists only `bin/velra.js`, `README.md`, `package.json`
- [ ] [`docs/E2E_CHECKLIST.md`](E2E_CHECKLIST.md) completed on a real Claude Code install

Publish (maintainer):

- [ ] GitHub release `v<version>` with all six archives, their `.sha256` files and `sha256.sum`
- [ ] `cargo publish -p velra-core`, then `cargo publish -p velra`
- [ ] `npm publish` from `npm/velra`
- [ ] (optional) Homebrew tap formula filled from `sha256.sum` and published

Validate after publishing:

- [ ] Windows: `irm …/install/install.ps1 | iex` in a clean profile → `velra --version` shows <version>; `velra pickup --help` works
- [ ] macOS/Linux: `install.sh` the same
- [ ] `npx velra@<version> --version` downloads, verifies and runs <version>
- [ ] `cargo binstall velra@<version>` fetches the archive (no compile)
- [ ] Update the "Release status" notes in `README.md` and `docs/INSTALL.md`, and date the `[Unreleased]` heading in `CHANGELOG.md`
