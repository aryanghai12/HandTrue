# Releasing HandTrue

The maintainer's runbook. It covers what publishes what, and the order that
keeps the installers, the npm launcher and `cargo binstall` consistent.

## State

**0.2.0** is published on GitHub Releases, npm and crates.io (2026-12-27), as
`velra`. **0.3.0** is the first release as `handtrue`; see
[The rename](#the-rename).

Open before publishing it: [`E2E_CHECKLIST.md`](E2E_CHECKLIST.md) on a real
Claude Code.

## The rename

Once, in this order. Nothing in the repository does it.

1. Rename the GitHub repository to `HandTrue`, **before** this reaches `main`:
   the installers, the launcher and every link use the new address. GitHub
   redirects the old one, and `npx velra@0.2.0` keeps working, as long as no new
   repository takes the name `velra`.
2. `git remote set-url origin git@github.com:aryanghai12/HandTrue.git`
3. Release 0.3.0 in the [order below](#order). `handtrue-core`, `handtrue` and the
   npm package `handtrue` are new names: publishing claims them.
4. Point the old packages to the new one. Do not unpublish or yank them:

   ```bash
   npm deprecate velra "Velra is now HandTrue: npx handtrue"
   ```

   crates.io has no such notice.

## What depends on what

- **GitHub release artifacts** come from `.github/workflows/release.yml`. It
  builds six targets (Linux musl x64/arm64, macOS x64/arm64, Windows MSVC
  x64/arm64), packages them with `.sha256` files and a `sha256.sum`, attests
  build provenance, and creates the release. The *publish* job runs **only on
  a pushed `v*` tag**. `workflow_dispatch` with a tag input builds and uploads
  workflow artifacts but publishes no release (a dry run).
- **Installers** (`install/install.ps1`, `install/install.sh`) download
  `releases/latest/download/…`, or `releases/download/v$HANDTRUE_VERSION/…` when
  pinned. They verify the `.sha256`.
- **npm launcher** (`npm/handtrue/bin/handtrue.js`) downloads
  `releases/download/v<package version>/…`. A published npm <version> therefore
  needs a GitHub release **v<version>** to exist, or `npx handtrue` fails on first
  run.
- **`cargo binstall`** uses `package.metadata.binstall` in
  `crates/handtrue/Cargo.toml` → `releases/download/v{version}/handtrue-{target}.{tar.gz|zip}`.
  It has the same dependency on the GitHub release.
- **crates.io**: `handtrue` depends on `handtrue-core = "<version>"`, so `handtrue-core`
  must be published first.
- **Homebrew**: `install/homebrew/handtrue.rb` is a *template* for the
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
   git tag -a v<version> -m "HandTrue <version>" && git push origin v<version>
   gh run watch
   ```

   `release.yml` stops unless the tag, every file and the changelog name the
   same version, and publishes only when CI passed on that commit and all six
   builds are done.
3. crates.io, `handtrue-core` first because `handtrue` needs it there:

   ```bash
   cargo login
   cargo publish -p handtrue-core && cargo publish -p handtrue
   ```

4. npm, only after the GitHub release exists: the launcher downloads from it.

   ```bash
   npm login
   cd npm/handtrue && npm publish
   ```

5. Homebrew has no tap yet. When it has one, fill the checksums of
   `install/homebrew/handtrue.rb` in from the release's `sha256.sum`.

Never move or recreate a tag. A mistake is a new version.

## After publishing

- [ ] `npx handtrue@<version> --version` downloads, verifies and runs it
- [ ] `install.sh` and `install.ps1` in a clean home; `handtrue pickup --help` works
- [ ] `cargo binstall handtrue@<version>` fetches the archive and compiles nothing
- [ ] the published version named in `README.md`, `docs/INSTALL.md` and above
- [ ] [`E2E_CHECKLIST.md`](E2E_CHECKLIST.md) on a real Claude Code, before the tag
