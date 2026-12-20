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

## Publish attempt log (2026-12-20)

1. **Local publish attempted, abandoned.** `npm publish --access public`
   from `plugins/ocstudio` (owner-delegated; the machine's npm session is
   logged in as `pilakkat`) failed with **EOTP**: the npm account requires
   two-factor authentication for publish, and the CLI's browser-auth flow
   exited after ~9 s without polling; the auth URL is masked in npm logs, so
   it could not be completed from a non-interactive shell. Local publish
   remains an interactive-terminal fallback only.
2. **Secret set.** `NODE_AUTH_TOKEN` (fine-grained, read+write, scoped to
   `ocstudio-plugin`) was added to the repository secrets by the owner.
3. **Tag caveat found.** The `v0.1.0` tag points at `23db1cf` (2026-12-12),
   which predates `plugins/ocstudio/package.json`; a release.yml dispatch
   with that tag would check out the tag tree and fail the version
   validation. **Do not dispatch the Release workflow for 0.1.0.**
4. **Route: manual CI publish.** New `.github/workflows/publish-npm.yml`
   (workflow_dispatch, branch-based, no tag): verifies the three versions
   agree, skips versions already on npm, publishes with
    `--access public --provenance`. Dispatched from `main` for 0.1.0
    (owner-delegated).
    **Result (run 50580649922, 2026-12-20): failed with EOTP.** From `main`
    (`8b5b39f`) the workflow passed the version check, packaged the tarball
    (6 files, 6.2 kB) and signed provenance to the transparency log
    (sigstore logIndex 4503123724), but the registry rejected the publish:
    the account's 2FA-for-publish rule is not satisfied by the
    fine-grained `NODE_AUTH_TOKEN`. The package was not created (registry
    404 afterwards; no partial state). The token must be replaced with a
    classic **Automation** token (npm's CI type, which bypasses
    2FA-for-publish), unless the account enables "disallow bypassing
    through automation tokens" — then no token works and that setting must
    come off first. Re-dispatch after the secret is updated; the workflow
     is idempotent.
5. **v0.1.1 tag run; 2FA disabled mid-flight; new error ENEEDAUTH.**
   Bump `f34e5f4` ("release: v0.1.1": Cargo.toml/lock, changelog, plugin
   package.json, plugin.toml, workflow error strings, docs) tagged
   `v0.1.1` and pushed ~12:49 SGT. Run 50582710649 (tag-driven
   release.yml) was green through "Publish GitHub release" —
   [v0.1.1](https://github.com/skp1964-dev/oc-context-studio/releases/tag/v0.1.1)
   is live with all ten assets. The owner disabled npm 2FA ~12:54 SGT,
   before the npm step ran (12:56:30 SGT), hoping the existing secret
   would now pass. It did not: **ENEEDAUTH** ("need auth … requires you
   to be logged in") — the registry rejected the fine-grained token
   outright. The secret is unchanged since 04:11:43Z, and the same token
   *authenticated* before the disable (attempt 4: EOTP, provenance signed
   to sigstore). The only account-side change in between was the 2FA
   disable, so the first suspicion was that the disable invalidated the
   token. **That diagnosis was wrong** (see item 6): the token was never
   the problem. No partial package state; registry still 404.
6. **Rerun with a fresh token failed identically → root cause found.**
   The owner created a new fine-grained token (npm no longer offers the
   classic Automation type) and updated the secret 13:14 SGT. The rerun
   (run 50582710649 attempt 2, 13:24 SGT) failed with the *same*
   ENEEDAUTH — two different tokens rejected the same way meant the
   wiring, not the token. Comparison of the two workflows:
   `publish-npm.yml` uses `actions/setup-node` with `registry-url`, which
   writes `//registry.npmjs.org/:_authToken=${NODE_AUTH_TOKEN}` into
   `.npmrc`; **npm does not read `NODE_AUTH_TOKEN` itself**, and
   `release.yml`'s npm step only exported the variable. The tag-driven
   run therefore never sent any credential — ENEEDAUTH regardless of
   which token was in the secret. (This also retroactively explains why
   only the `publish-npm.yml` dispatch ever authenticated: its EOTP was
   the genuine 2FA-for-publish rule, satisfied by the owner's 2FA
   disable.)
7. **Fix + re-cut.** `0b9d695` ("ci: wire NODE_AUTH_TOKEN into .npmrc for
    the tag-driven npm publish") writes a temporary `.npmrc` in the step
    and passes it via `--userconfig`; stale "Automation token" error
    strings refreshed in both workflows. The `v0.1.1` tag was re-pointed
    at `0b9d695` (force-push; it previously pointed at the bump `f34e5f4`,
    which is still on `main`), triggering run **50586052344** (05:28Z).
    Expected: green release (assets clobbered, idempotent) and the first
    real npm publish attempt with correct auth wiring.
8. **E403 bypass-2FA — npm policy, not our wiring.** Run 50586052344
   (05:35Z): the `.npmrc` wiring worked — the token reached the registry,
   the tarball packed correctly (6 files, 6.2 kB), provenance was signed
   (sigstore logIndex 4504228508) — then `403 Two-factor authentication
   or granular access token with bypass 2fa enabled is required to
   publish packages`. npm's current policy (docs last edited Aug 2026):
   *all* packages require 2FA **or** a granular access token with
   "Bypass two-factor authentication" checked at creation; the checkbox
   defaults to unchecked, and the classic Automation type the old flow
   relied on no longer exists. The owner's fine-grained token was
   created without bypass. Account-level 2FA state is irrelevant here:
   with bypass enabled the token publishes "regardless of account-level
   or package-level 2FA settings" (npm docs, creating-and-viewing-
   access-tokens / requiring-2fa-for-package-publishing). Fix: owner
   regenerates the token with the bypass checkbox, updates the secret,
   re-run the failed job. No partial package state; registry still 404.
   Post-publish follow-up: consider npm **trusted publishing (OIDC)** —
   npm's recommended CI path, token-free.
9. **Bypass token accepted, E404 on PUT — token package scope.** Rerun
   of 50586052344 (06:01Z) with the new bypass-2FA secret (updated
   13:55 SGT): provenance signed again (sigstore logIndex 4504708953)
    and the E403 2FA wall is gone — the bypass checkbox worked — but the
    registry answered `404 Not Found - PUT /ocstudio-plugin`. The name
    is free (registry GET 404). A granular token acts only on packages
    it can see, so E404 on a *new* package points at the token's
    "Packages and scopes" setup: either "Select Packages" is not
    **All Packages** (a name-scoped selection cannot include a package
    that does not exist on npm yet, and the registry hides it as 404),
    or the Permissions dropdown is not **Read and write (publish and
    stage)** — npm docs: that option "lets the token publish new
    package versions directly to the registry"; stage-only cannot.
    Fix:
    regenerate with Permissions "Read and write (publish and stage)",
    Select Packages "All packages", bypass 2FA checked; update the
    secret; re-run the failed job.

## Owner actions remaining

1. **Regenerate the npm token: bypass 2FA + All packages** (items 8-9).
   The 13:55 token passed the 2FA check but the registry still rejected
   the publish (E404) — the token's Packages-and-scopes settings do not
   cover a brand-new package name. On npmjs.com:
   profile picture → Access Tokens → Generate New Token; name e.g.
   `oc-context-studio-ci`; **check "Bypass two-factor authentication"**;
   Permissions "Read and write (publish and stage)"; Select Packages:
   All Packages (the package does not exist on npm yet); choose an
   expiration; Generate. Update the GitHub secret `NODE_AUTH_TOKEN`
   (repo → Settings → Secrets and variables → Actions) — never paste the
   token into chat/commits. The old non-bypass token can be revoked
   afterwards. Note: npm no longer offers the classic **Automation** type
   (owner observation, 2026-12-20); granular tokens are the replacement,
   and granular tokens cannot be created via the CLI (website only).
2. **Re-run the failed npm job** after the secret is updated:
   `gh run rerun 50586052344 -R skp1964-dev/oc-context-studio --failed`
   (the agent can trigger this). Verify afterwards with
   `npm view ocstudio-plugin` (expect 0.1.1) and the provenance on the
   package access page. The plugin package ships in 0.1.1, so the
   `v0.1.0` dispatch caveat (item 3) no longer applies to it.
3. **Future versions.** Bump the three versions together, tag, push — the
    Release workflow publishes npm with the tag-driven run (same secret).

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
