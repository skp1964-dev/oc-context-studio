# Packaging and releases

Releases are built entirely by GitHub Actions from a tag. Nothing is uploaded
from a developer machine.

## What a release contains

| Asset | Built by | Notes |
|---|---|---|
| `oc-context-studio_<version>_amd64.deb` | `dpkg-buildpackage -b` | Debian binary package |
| `oc-context-studio_<version>.dsc` + `.tar.xz` | `dpkg-buildpackage -S` | Debian **source** package (native `3.0`) |
| `oc-context-studio_<version>_amd64.{buildinfo,changes}` | dpkg | binary provenance |
| `oc-context-studio_<version>_source.{buildinfo,changes}` | dpkg | source provenance |
| `oc-context-studio-<version>-linux-x86_64.tar.gz` | `cargo build --release` | portable binaries + docs + desktop file |
| `oc-context-studio-<version>-source.tar.gz` | `git archive` | plain source archive |
| `SHA256SUMS.txt` | `sha256sum` | checksums for everything above |

## Debian package

The `debian/` directory is a native `3.0` package built with debhelper 13:

```
debian/control                 build and runtime dependencies
debian/rules                   cargo build/test, install binaries, desktop, icon
debian/changelog               version 0.1.1, distribution unstable
debian/copyright               DEP-5, MIT
debian/source/format           3.0 (native)
debian/*.manpages, *.1         man pages for ocstudio-cli and ocstudio
debian/lintian-overrides       embedded libyaml (static Rust binary)
```

The CLI binary is named `ocstudio-cli` in Cargo, portable releases and Debian
packages. This avoids the collision between the former Debian name `/usr/bin/ocs`
and the unrelated `cscope` package.

The package installs:

```
/usr/bin/ocstudio-cli
/usr/bin/ocstudio
/usr/share/applications/ocstudio.desktop
/usr/share/icons/hicolor/scalable/apps/ocstudio.svg
/usr/share/man/man1/{ocstudio-cli,ocstudio}.1.gz
/usr/share/bash-completion/completions/ocstudio-cli   # dynamic bootstrap
```

`debian/rules` validates the generated desktop entry with
`desktop-file-validate` when it is available, and the package recommends
`desktop-file-utils` and `hicolor-icon-theme` so dpkg triggers refresh the
application and icon caches on install. CI extracts the built `.deb` and checks
that the entry exists, points at `/usr/bin/ocstudio`, and validates.

The completion file is not a static 47 KB script: it contains
`source <(COMPLETE=bash /usr/bin/ocstudio-cli)` so bash-completion calls the
installed binary for live profile, skill, server and model names. Bump the CLI
and the completion follows automatically.

### Build locally

```sh
# binary package (needs a Rust toolchain; -d skips the apt rustc/cargo check)
dpkg-buildpackage -us -uc -b -d

# source package
dpkg-buildpackage -us -uc -S -d
```

Outputs land in the parent directory (`~/Projects/` for this checkout).

If `cargo` and `rustc` are installed as distribution packages, drop `-d`.
The `-d` is only needed when the toolchain comes from rustup, because
`dpkg-checkbuilddeps` would otherwise reject the (older) archive versions.

The package is `Architecture: any`. CI publishes `amd64`; building the same
tree on arm64 produces an arm64 package.

### Build, verify, install with mise or make

Both front ends call the same commands; mise adds task dependencies, the
Makefile adds the equivalent `deb-*` targets (and is the only path that needs
no mise).

| Goal | mise | make |
|---|---|---|
| Build the `.deb` | `mise run package` | `make deb-pkg` |
| Clean, then build from scratch | `mise run rebuild-deb` | `make deb-rebuild` |
| Inspect + smoke-test the `.deb` (no install, no sudo) | `mise run verify-deb` | — |
| Install (build, verify, `apt install`) | `mise run install-deb` | `make deb-install` |
| Clean rebuild, verify, `apt install --reinstall` | `mise run reinstall-deb` | `make deb-reinstall` |
| Install an already-built package only | — | `make deb-apt-install [REINSTALL=1]` |
| Remove the package (config/profiles kept) | `mise run uninstall-deb` | `make deb-uninstall` |
| Remove Debian build products for this version | `mise run clean-deb` | `make deb-clean` |
| Source install into `~/.local` | `mise run install-local` | `make install install-desktop` |
| Remove the source install | `mise run uninstall-local` | `make uninstall` |

Dependency chain (a task runs everything to its left first):

```
install (cargo fetch) ─ package ─┬─ install-deb      = package → verify-deb → apt install
                                 └─ rebuild-deb      = clean-deb → package
                                       └─ reinstall-deb = rebuild-deb → verify-deb → apt install --reinstall
build-release ─ install-local          build-release ─ plugin-contract
```

Notes:

- `package` no longer builds a debug tree first; `dpkg-buildpackage` builds
  release itself.
- `clean-deb` runs `debian/rules clean`, which also does `cargo clean`
  (several GiB for this workspace), so `rebuild-deb`/`reinstall-deb` are cold
  builds. Use `package`/`install-deb` for incremental ones.
- `verify-deb` extracts the package to a temporary directory, prints the
  metadata and file list, validates the desktop entry, runs `lintian` when
  installed and smoke-tests the packaged CLI with `OCSTUDIO_HOME` and
  `OPENCODE_CONFIG_DIR` pointing at a temporary directory. It never touches
  real profiles or the OpenCode config.
- The `apt` steps need `sudo`; nothing runs it implicitly except the
  `install-deb`, `reinstall-deb` and `uninstall-deb` tasks (and their make
  equivalents).
- `PREFIX`, `PLUGIN_DIR`, `DESKTOP_DIR`, `ICON_DIR` and `BASH_COMPLETION_DIR`
  redirect `install-local`/`uninstall-local` (useful for a test install into
  a temporary directory). Do not override `HOME`: the mise `cargo` shim then
  cannot find its trusted config.
- `plugin-pack` (`npm pack --dry-run`) lists what the npm package publishes,
  and `plugin-contract` runs `scripts/plugin-contract.sh` against
  `OPENCODE_BIN` (default `/usr/share/opencode-dev/opencode-cli`, tag
  `OPENCODE_TAG`, default `dev-1500`).

## CI (`.github/workflows/ci.yml`)

Runs on pushes to `main`, on pull requests, and manually:

1. install GUI build dependencies;
2. `cargo fmt --all -- --check`;
3. `cargo clippy --workspace --all-targets --locked -- -D warnings`;
4. `cargo test --workspace --locked`;
5. `cargo build --workspace --release --locked`;
6. smoke-test `ocstudio-cli --help` and `ocstudio --help`;
7. build the `.deb` and upload it as the `debian-package` artifact (kept 14
   days).

## Release (`.github/workflows/release.yml`)

Triggered by a tag matching `v*`, or by manual dispatch with an existing tag.

1. checks out the tag;
2. verifies `tag == Cargo.toml version == debian/changelog version`;
3. builds the workspace;
4. stages the portable tarball;
5. builds the binary and source Debian packages;
   6. assembles source archives and `SHA256SUMS.txt`;
   7. creates the GitHub release with generated notes and uploads every asset.
   8. publishes the plugin package to npm (see below).

The workflow needs `contents: write` and `id-token: write` (npm provenance),
declared inline, plus the `NODE_AUTH_TOKEN` repository secret for the npm
publish step; everything else uses `github.token`.

## npm package (`ocstudio-plugin`)

The plugin package `plugins/ocstudio/` publishes to npm as **`ocstudio-plugin`**
(unscoped; owner decision 2026-12-20). Its version tracks the app version
(decision 4): `Cargo.toml` = `debian/changelog` = `package.json` = tag.

Two publish paths:

1. **Tagged release** — the Release workflow's "Publish plugin package to npm"
   step runs after the GitHub release. It fails loudly when `NODE_AUTH_TOKEN`
   is unset, skips versions already on npm (safe re-runs), and publishes with
   `--access public --provenance`. The checked-out tag's tree must contain the
   package with a matching version: the historical `v0.1.0` tag predates the
   package, so the first tag-driven npm publish is `v0.1.1`.
2. **Manual dispatch, no tag** — `.github/workflows/publish-npm.yml` publishes
   the package from the selected branch (pre-releases, retries, testing the CI
   path). Same three-version agreement check and idempotent skip:

   ```sh
   gh workflow run publish-npm.yml -R skp1964-dev/oc-context-studio
   gh run watch
   ```

Auth: the npm account enforces 2FA for publish, and npm no longer offers
the classic **Automation** token type (removed 2026; granular tokens are
the replacement and can only be created on npmjs.com, not via CLI). The
`NODE_AUTH_TOKEN` repository secret must hold a **granular** token with:

- **"Bypass two-factor authentication" checked** — without it the CI
  publish fails with EOTP;
- Permissions **Read and write**;
- Packages and scopes: **All packages** — npm does not allow scoping a
  granular token to a package name that does not exist on npm yet.

This exact combination is verified working for the 0.1.1 publish
(2026-12-20). If the account enables "disallow bypassing through
automation tokens", no bypass token works — that setting must be off.
The token lives only in the repository secret, never in chat, logs or
commits.

Provenance: CI publishes with `--provenance`, and npm then validates the
tarball against the signed provenance statement — including that
`package.json`'s `repository.url` matches the GitHub repository the
workflow ran from. A missing or stale `repository` field fails the
publish with **E422** ("expected to match ... from provenance"). Keep
`plugins/ocstudio/package.json`'s `repository` field in sync with the
GitHub repo (monorepo subpackage via the `directory` key).

Propagation delay: a successful `npm publish` only means the registry accepted
the package (log line `+ ocstudio-plugin@X.Y.Z`, then "may take a few minutes to
become available"). Observed 2026-12-21: 0.2.0 accepted 09:01:04Z, visible in
`npm view` at 09:03:10Z. Run `mise run release-verify` (it polls up to 10 minutes) instead of guessing; do
not re-publish or bump because of a lagging `npm view`.

Registry hiccups: the first publish of a brand-new package name can fail
with **E404** even with a perfectly valid token (observed 2026-12-20:
the same secret authenticated fine on a rerun 27 minutes later). Wait a
few minutes and re-run the failed job before touching the token.

First-publish staging artifact: while npm creates a brand-new package
name it also registers a `0.0.0-stage` placeholder version
("Temporary package placeholder for staged publishing", no code,
`"stub": true`, attributed to the publishing account). This is npm's
own staging behavior — not an intruder, not a mispublish. The real
version appears minutes later and takes the `latest` tag (observed
2026-12-20: placeholder 06:45:49Z, `0.1.1` latest 06:47:06Z). The
placeholder is inert (`latest` never points at it, installs resolve
the real version) and cannot be removed on its own; leave it. Do not
unpublish the whole package to get rid of it — within 72 hours that
would also remove the real version and its provenance/trust setup.

A local `npm publish --access public` from `plugins/ocstudio` works only
as an interactive-terminal fallback — the npm CLI's browser-auth flow
does not complete from a non-interactive shell (EOTP), and local
publishes carry no provenance (that needs CI/OIDC).

## Versioning

One version, **five locations**, plus the `v*` tag. The Release workflow checks
the first three against the tag; `scripts/release.sh` keeps all five in sync:

| Location | Field | Checked by CI |
|---|---|---|
| `Cargo.toml` | `[workspace.package] version` | yes |
| `debian/changelog` | top entry `oc-context-studio (<version>) unstable; urgency=medium` | yes |
| `plugins/ocstudio/package.json` | npm plugin package version | yes |
| `plugins/ocstudio/gui/plugin.toml` | Desktop GUI part version (tracks the package) | no |
| `Cargo.lock` | `ocstudio-cli`, `ocstudio-core`, `ocstudio-gui` entries | no (`--locked` builds fail if stale) |

### Scripted lifecycle (`scripts/release.sh`)

`scripts/release.sh` is the single implementation behind the `mise` tasks and
`make` targets below. It keeps **all five** version locations in sync
(`Cargo.toml`, `Cargo.lock`, `debian/changelog`, `package.json`,
`gui/plugin.toml`), refuses to act on a dirty tree, the wrong branch, or a branch
behind the remote, and supports `--dry-run`. It never creates tags in CI and
never pushes unless the command says so.

| Goal | mise | make |
|---|---|---|
| Show versions/tags | `mise run version` | `make version` |
| Check consistency | `mise run version-check` | `make version-check [TAG=vX.Y.Z]` |
| Bump | `mise run bump-patch -- -m "msg"` (also `bump-minor`, `bump-major`, `bump-revision`, `bump -- X.Y.Z`) | `make bump-patch MSG="msg"` / `make bump BUMP=minor MSG=...` |
| Local CI gate | `mise run release-check` | `make release-check` |
| Build + verify `.deb` | `mise run release-prepare` | `make deb-pkg` |
| Tag current version | `mise run tag` | `make tag` |
| Other tags | `mise run tags`, `tag-name -- NAME`, `untag -- NAME --remote`, `retag` | `make tags`, `tag-name NAME=`, `untag NAME= REMOTE=1`, `retag` |
| Push branch + tag (starts Release) | `mise run release-push` | `make release-push` |
| Bump + commit + tag + push | `mise run release -- patch -m "msg"` | `make release BUMP=patch MSG="msg"` |
| Re-run Release for an existing tag | `mise run release-dispatch -- v0.2.0` | `make release-dispatch TAG=v0.2.0` |
| Follow / inspect runs | `mise run release-watch`, `ci-watch`, `release-status` | `make release-watch`, `ci-watch`, `release-status` |
| Verify a finished release (tag, GitHub assets, npm visible) | `mise run release-verify [-- vX.Y.Z --timeout 900]` | `make release-verify [TAG=vX.Y.Z] [TIMEOUT=900]` |
| Run CI / npm publish workflows | `mise run ci-run`, `publish-npm` | `make ci-run`, `publish-npm` |

`revision` is an alias of `patch`: the native Debian package carries no `-N`
revision, so the version is always `X.Y.Z` (pre-release suffixes are rejected
because `0.2.0-rc1` and `0.2.0~rc1` would disagree between tag and changelog).
Preview any step with `--dry-run` (`DRY=1` for make); skip prompts with
`--yes` (`YES=1`). `mise run release -- --no-push ...` stops after the local
commit and tag so you can inspect it before `release-push`.

#### What the script checks

| Command | Refuses when |
|---|---|
| `bump` | the version files already disagree, the new version is not greater, `vX.Y.Z` already exists locally, or the argument is not `X.Y.Z`/a kind |
| `tag` | the tree is dirty, versions disagree, or the tag exists (use `retag --force`) |
| `tag-name` | the name looks like a version tag (`v<digit>...`) |
| `push` | the tree is dirty, not on `main`, `main` is behind `origin/main`, the tag is missing or the versions disagree with the tag |
| `release` | the tree is dirty, not on `main`, versions disagree, or no `-m` message was given |
| `dispatch` | the tag is not on `origin` (the workflow never creates tags) |
| `verify` | (read-only) exits 1 when the tag is missing on `origin`, the GitHub release is missing/draft or lacks an expected asset, or the npm version is not visible within `--timeout` (default 600 s); `latest` tag and provenance are warnings |
| `retag` | `--force` is missing; it only moves the tag locally and prints the `git push --force-with-lease` command |

`bump` writes a `debian/changelog` entry (one `*` bullet per `-m`; the
maintainer line is copied from the previous entry), rewrites the three
workspace entries in `Cargo.lock` without network access, and finishes by
running `cargo metadata --locked --offline` and `check`. The branch and remote
default to `main`/`origin` (`RELEASE_BRANCH`, `RELEASE_REMOTE`). Options may
come before or after the command.

`release` is mise's `release-check` (fmt, clippy `-D warnings`, tests) **plus**
the script's own preflight: `mise run release` and `make release` run the gate
first, calling `scripts/release.sh release` directly skips it.

#### Workflow map

| Workflow | Trigger | What it does | Start it by hand |
|---|---|---|---|
| CI `ci.yml` | push to `main`, pull request, manual | fmt, clippy, tests, release build, CLI/GUI smoke, builds the `.deb` artifact | `mise run ci-run` / `make ci-run`; follow with `ci-watch` |
| Release `release.yml` | push of a `v*` tag, manual with an existing tag | verifies tag = Cargo = changelog = `package.json`, builds binaries, tarball, `.deb`, source package, checksums, creates/updates the GitHub release, publishes the npm package | `mise run release-push` (pushes the tag) or `mise run release-dispatch -- vX.Y.Z` |
| Publish npm `publish-npm.yml` | manual only | publishes `ocstudio-plugin` from a branch (pre-releases, retries); already-published versions are skipped | `mise run publish-npm` |

`release-watch` follows the latest Release run (success = npm *accepted* the
publish), `release-status` lists recent CI and Release runs and shows whether
`vX.Y.Z` is published as a GitHub release (with its asset count), and
`release-verify` is the post-release check: tag on `origin`, GitHub release not a
draft with all six expected assets (`.deb`, `.dsc`, source `.tar.xz`, portable and
source tarballs, `SHA256SUMS.txt`), then it polls npm until the version is
visible and checks the `latest` dist-tag and the provenance attestation. All of these need `gh` authenticated (`gh auth login`).

#### Recovering from a failed release

| Situation | Action |
|---|---|
| The run failed for an environment reason (secret, registry hiccup, runner) and the tag is correct | fix the cause, then `mise run release-dispatch -- vX.Y.Z`. The GitHub-release step is idempotent and the npm step skips versions already published. |
| The tree at the tag needs a fix and the version was **never published to npm** | commit the fix, `mise run retag` (moves the tag locally), then `git push origin :refs/tags/vX.Y.Z && git push origin vX.Y.Z` so the push re-triggers the workflow (see *Manual release*). |
| The version is already on npm | never move the tag. Bump (`bump-patch`) and release the next version; npm versions are immutable. |
| A tag was pushed by mistake | `mise run untag -- vX.Y.Z --remote` removes the tag locally and from `origin`; delete the GitHub release separately with `gh release delete vX.Y.Z`. |
| `version-check` reports a mismatch | run `mise run version` to see each file, then `bump` (all files) or edit the odd file back; `Cargo.lock` is rewritten by `bump`, or by `cargo build` after editing `Cargo.toml`. |
| `release`/`push` says the branch is behind `origin` | `git pull --ff-only`, re-run the gate, retry. |

Manual equivalent of the scripted release:

Release procedure (by hand):

```sh
# 1. bump
sed -i 's/^version = "0.1.1"/version = "0.2.0"/' Cargo.toml
dch -v 0.2.0 "Describe the change"        # or edit debian/changelog by hand
sed -i 's/"version": "0.1.1"/"version": "0.2.0"/' plugins/ocstudio/package.json
cargo build --release --locked            # refresh Cargo.lock

# 2. verify locally
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
dpkg-buildpackage -us -uc -b -d

# 3. publish
git add -A
git commit -m "release: v0.2.0"
git tag v0.2.0
git push origin main --tags
```

For a native package the changelog version has **no Debian revision** (`0.2.0`,
not `0.2.0-1`). If you move to a non-native format later, switch
`debian/source/format` and add an orig tarball step to the release workflow.

## Manual release

If a tag was pushed without the workflow, or the run failed:

```sh
gh workflow run release.yml -f tag=v0.1.1
gh run watch
```

`--verify-tag` in the publish step means the tag must already exist; the
workflow never creates tags.

If the tag-driven build itself needs a fix (e.g. packaging metadata that
must land inside the release tarball) and the version was **never
published to npm**, move the tag to the fixed commit and re-push — the
run checks out the tag, so everything rebuilds from the new commit (the
GitHub-release step is idempotent; the npm step retries):

```sh
git tag -f -a v0.1.1 -m "v0.1.1 (re-pointed)" <fixed-commit>
git push origin :refs/tags/v0.1.1   # delete + push reliably re-triggers
git push origin v0.1.1
```

Never do this once the version exists on npm — npm versions are
immutable; bump the version instead.

For an npm-only publish without a tag (pre-release, retry), use
`publish-npm.yml` instead — see the npm package section above.

## Notes

- `debian/rules` runs `cargo clean` between builds; the release workflow stages
  binaries outside the source tree first, so cleaning cannot lose assets.
- The Debian source tarball is clean: `target/`, `dist/` and `.git/` are absent.
- `debian/lintian-overrides` documents the one intentional deviation
  (statically linked libyaml through `serde_yaml`). This is a self-contained
  binary release, not a Debian archive upload; replacing the YAML parser is the
  only way to remove the embedded copy.
- The GUI requires an OpenGL capable session; the CLI is headless.
