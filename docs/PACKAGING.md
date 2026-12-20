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

# Makefile shortcuts: build, or build and reinstall/upgrade the local package
make deb-pkg
make deb-install

# source package
dpkg-buildpackage -us -uc -S -d
```

Outputs land in the parent directory (`~/Projects/` for this checkout).

If `cargo` and `rustc` are installed as distribution packages, drop `-d`.
The `-d` is only needed when the toolchain comes from rustup, because
`dpkg-checkbuilddeps` would otherwise reject the (older) archive versions.

Install the result:

```sh
sudo apt install ./oc-context-studio_0.1.0_amd64.deb
```

The package is `Architecture: any`. CI publishes `amd64`; building the same
tree on arm64 produces an arm64 package.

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

Three files must agree with the tag (and with each other):

- `Cargo.toml` → `[workspace.package] version`
- `debian/changelog` → `oc-context-studio (<version>) unstable; urgency=medium`
- `plugins/ocstudio/package.json` → the npm plugin package version
- `plugins/ocstudio/gui/plugin.toml` → the Desktop GUI part version (tracks
  the package; CI does not check it)

Release procedure:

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
