# Plugin package publish prep (P1-D5 phase 2) — status and owner decisions

> Recorded 2026-12-20; the owner made all five decisions the same day.
> D5 decided: local-path registration now, npm publish once the package is
> stable. **Nothing here publishes anything by itself; publishing runs from
> CI and the owner controls when a release/tag happens.**

## Decided (owner, 2026-12-20)

1. **Publishing path: CI.** The release workflow publishes the plugin
   package with a `NODE_AUTH_TOKEN` repository secret; no npm login on this
   machine.
2. **Name: `ocstudio-plugin`, unscoped.** Registry returned 404 on
   2026-12-20; re-check right before the first publish (names can be taken).
3. **Dependency spec: `@opencode/plugin: ^2.6`.** Pinned stable line; the
   host provides the real module at runtime, the npm copy is install-time
   only. (The GUI part's `@opencode/ui` requirement stays host-provided by
   Desktop and is not a package dependency.)
4. **Version policy: track the app version.** Cargo.toml = debian/changelog
   = package.json = tag. CI now fails the release when the plugin package
   version diverges from the tag.
5. **Registration switch: keep the local path for now.** Switch
   `opencode.jsonc` to the npm name only after the published package passes
   the isolated OpenCode test (check 2 below), through the validated,
   backed-up `config_edit` path (invariant 13). The local path stays
   documented as the dev/offline option.

## Ready (verified 2026-12-20)

- Package `plugins/ocstudio/` (`ocstudio-plugin@0.1.0`) packs cleanly:
  `npm pack --dry-run` → 6 files, 6.2 kB tarball (README.md, package.json,
  `src/server.js`, `src/rpc.js`, `gui/init.js`, `gui/plugin.toml`).
- Version alignment: `Cargo.toml` 0.1.0 = `debian/changelog` 0.1.0 =
  `package.json` 0.1.0.
- Name availability: the npm registry returns 404 for `ocstudio-plugin` —
  the unscoped name is free (checked 2026-12-20). A scoped name under an
  owner-controlled org is the alternative.
- Host dependencies are published and resolvable: `@opencode/plugin` and
  `@opencode/ui` exist on npm (`latest` = 2.6.5, matching stable v2.6.x;
  dev builds publish `0.0.0-dev-*` under the `dev` tag). The registry is
  reachable from this machine (`npm install --dry-run` resolved 220 packages
  in 3 s). The published 2.6.5 tarball contains `dist/rpc.js`, and its
  `./*` export maps `@opencode/plugin/rpc` → `./dist/rpc.js`, so every
  import in `src/rpc.js` resolves from npm.
- Runtime contract: the locally installed package works with no
  `node_modules` — the OpenCode host provides `@opencode/plugin` (Desktop
  provides `@opencode/ui` for the GUI part). The npm dependency (decided:
  `^2.6`) is an install-time concern, not a runtime one.
- Pre-publish check 1 done: packed tarball (6 files, 6.2 kB), scratch
  `npm install` resolves `@opencode/plugin@2.6.5` under the `^2.6` pin,
  `@opencode/plugin/rpc` imports, `ocstudio-plugin/server` resolves.

## CI publish wiring (added 2026-12-20)

- `release.yml` version validation now also compares the tag against
  `plugins/ocstudio/package.json` (decision 4 enforced in CI).
- New "Publish plugin package to npm" step (after the GitHub release):
  fails loudly if `NODE_AUTH_TOKEN` is unset, skips versions already on npm
  (safe re-runs / manual dispatch of an existing tag), publishes with
  `--access public --provenance` (`id-token: write` added; the repo is
  public, so provenance works).

## Owner actions remaining

1. **npm account + token:** create/sign in at npmjs.com, then create a
   fine-grained automation token with read+write package permission,
   limited to publishing `ocstudio-plugin`.
2. **Repository secret:** add it as `NODE_AUTH_TOKEN` on
   `skp1964-dev/oc-context-studio`, e.g.
   `gh secret set NODE_AUTH_TOKEN -R skp1964-dev/oc-context-studio`
   (paste at the prompt — never in chat, logs or commits).
3. **First publish:** re-run the Release workflow via manual dispatch with
   tag `v0.1.0` (the step skips if the version is already published), or
   simply wait for the next `v*` tag.

## Pre-publish verification (remaining)

1. ~~Scratch install test~~ — done 2026-12-20 (see Ready above).
2. Point an isolated OpenCode (`--standalone`, temp XDG roots) at the
   installed copy via a temp `opencode.jsonc` `plugins` entry; verify server
   features and RPC `listProfiles` (the GUI part needs the interactive
   check, probe §7.3). Run this after the first CI publish, before the
   registration switch (decision 5).
3. `opencode plugin check` against the isolated server.

## Post-publish follow-ups

- Update `docs/PLUGINS.md`, README and USERGUIDE with the npm name.
- Keep the local-path registration documented as the dev/offline path.
- Consider adding the package name to the contract scripts' fixture set.
- Only after check 2 passes: switch the global `opencode.jsonc` entry per
  decision 5 (bare name = installed version; `name@latest` = auto-update).
