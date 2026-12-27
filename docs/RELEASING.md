# Releasing Velra

The maintainer's runbook. It covers what publishes what, and the order that
keeps the installers, the npm launcher and `cargo binstall` consistent.

## State

**0.1.2** is published on GitHub Releases, npm and crates.io (2026-10-07). What
is on `main` since removes commands and moves the database to schema v4, so it
needs a new minor version.

Open before publishing it: [`E2E_CHECKLIST.md`](E2E_CHECKLIST.md) on a real
Claude Code.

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

A version can be published once per channel and never replaced, so everything
is checked before the first one.

```bash
git switch -c release/<version>
python ci/versions.py --set <version>     # crates, npm, Homebrew and changelog
cargo check                               # nothing else should change
```

1. Merge that through a pull request, with `CI ok` green.
2. Tag the merge commit. This publishes the GitHub release:

   ```bash
   git switch main && git pull
   git tag -a v<version> -m "Velra <version>" && git push origin v<version>
   gh run watch
   ```

   `release.yml` stops unless the tag, every file and the changelog name the
   same version, and publishes only when CI passed on that commit and all six
   builds are done.
3. crates.io, `velra-core` first because `velra` needs it there:

   ```bash
   cargo login
   cargo publish -p velra-core && cargo publish -p velra
   ```

4. npm, only after the GitHub release exists: the launcher downloads from it.

   ```bash
   npm login
   cd npm/velra && npm publish
   ```

5. Homebrew has no tap yet. When it has one, fill the checksums of
   `install/homebrew/velra.rb` in from the release's `sha256.sum`.

Never move or recreate a tag. A mistake is a new version.

## After publishing

- [ ] `npx velra@<version> --version` downloads, verifies and runs it
- [ ] `install.sh` and `install.ps1` in a clean home; `velra pickup --help` works
- [ ] `cargo binstall velra@<version>` fetches the archive and compiles nothing
- [ ] the published version named in `README.md`, `docs/INSTALL.md` and above
- [ ] [`E2E_CHECKLIST.md`](E2E_CHECKLIST.md) on a real Claude Code, before the tag
