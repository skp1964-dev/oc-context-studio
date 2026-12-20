# Plugin package publish prep (P1-D5 phase 2) — status and owner decisions

> Recorded 2026-12-20. D5 decided: local-path registration now, npm publish
> once the package is stable. This file records what is ready, what was
> verified, and the decisions needed before any publish. **Nothing here
> publishes anything; publishing requires explicit owner approval.**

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
  provides `@opencode/ui` for the GUI part). The declared
  `"@opencode/plugin": "latest"` dependency is therefore an npm-install
  concern, not a runtime one (see decisions below).

## Not ready / owner decisions needed

1. **npm account:** this machine is not logged in (`npm whoami` →
   `ENEEDAUTH`). The owner must `npm login` (or arrange CI publishing)
   before any publish.
2. **Name and scope:** publish as `ocstudio-plugin` (unscoped, available) or
   under a scope/org? This decides the `plugins` array entry and the docs.
3. **Dependency spec:** `"@opencode/plugin": "latest"` works but is loose.
   Options: keep `latest` (the host provides the real module at runtime; the
   npm copy is only an install-time fallback), pin `^2.6` (stable line), or
   move to `peerDependencies` if the host always provides it. Decide after
   the npm-install test below.
4. **Version policy:** track the app version (0.1.0, aligned with
   Cargo/debian/tag) or version the plugin package independently?
5. **Registration switch:** after publishing, does the global
   `opencode.jsonc` switch from the local path to the package name? Docs
   semantics: a bare name stays at the installed version; `name@latest` or a
   range auto-updates at startup and every 24 h. The switch is a config edit
   through the validated, backed-up `config_edit` path (invariant 13); the
   owner decides, and the local path stays documented as the dev/offline
   option.

## Pre-publish verification (run after the decisions above, before publish)

1. `npm pack` the tarball; install it into a scratch project
   (`npm install ./ocstudio-plugin-0.1.0.tgz`) and confirm dependency
   resolution matches decision 3.
2. Point an isolated OpenCode (`--standalone`, temp XDG roots) at the
   installed copy via a temp `opencode.jsonc` `plugins` entry; verify server
   features and RPC `listProfiles` (the GUI part needs the interactive
   check, probe §7.3).
3. `opencode plugin check` against the isolated server.
4. Only then, with explicit owner approval: `npm publish`, tag the release,
   update the docs.

## Post-publish follow-ups

- Update `docs/PLUGINS.md`, README and USERGUIDE with the npm name.
- Keep the local-path registration documented as the dev/offline path.
- Consider adding the package name to the contract scripts' fixture set.