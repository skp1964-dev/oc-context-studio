# P2 watch/upstream plan — oc-context-studio

> Started 2026-12-20. Companion to `REPORT-ocstudio-advisory.md` §5 (P2) and
> `COMPATIBILITY.md`. P0/P1 are implemented and verified (see
> `P1-DECISIONS.md`); P2 is deliberately a **watch plan, not a build plan**:
> every item below triggers on an OpenCode change or an owner decision, not
> on a schedule.
>
> Standing rule from the advisory: ocstudio is a reference implementation and
> plugin; do not maintain a fork of native behaviour. Contribute upstream
> where a native home exists.

## Baseline (2026-12-20, probed)

- Targets: stable v2.6.4 + dev 0.0.0-dev-1500; both covered by contract jobs.
- dev-1500 CLI surface: no `profile`/`budget`/`context` subcommands;
  `session` offers only `list/delete/export/import`; permissions remain
  config rules + the experimental session PATCH overlay. **W1 not
  triggered.**
- Plugin SDK surface (opencode.ai/docs/plugins + `@opencode/plugin@2.6.5`
  npm exports, fetched 2026-12-20): exports are `.`, `./effect`, `./host`,
  `./runtime`, `./tui`, `./gui-experimental/*` and a `./*` wildcard — no
  agent-registration API. Built-in policy plugins `opencode.config.policy`
  and `opencode.provider.opencode` (the Console connection delivering
  organization policy) are named in the docs and ignore removal. **W2 not
  triggered; W4 signal documented.**
- npm: the `ocstudio-plugin` name is available (registry 404);
  `@opencode/plugin`/`@opencode/ui` are published (`latest` = 2.6.5,
  matching stable v2.6.x; dev builds publish `0.0.0-dev-*` under the `dev`
  tag). Publish prep and owner decisions: `PUBLISH-PREP.md`.

## Watch items

### W1 — Native profile / session-permission / context-budget features

**Advisory:** "If OpenCode adds a first-class profile/session-permission or
context-budget feature, sunset the overlay/runtime duplication and migrate to
it."

- **Signal:** CLI subcommands or config keys named like profile/budget/
  context-preset; session permission presets in the API; agent-level context
  budgeting.
- **Probe (each release):** `opencode --help` + subcommand help diff against
  the previous version; grep the config schema and docs for new keys;
  re-run `agent-contract.sh` and `context-contract.sh`.
- **On trigger:** write a P2 decision entry here (sunset scope, migration
  path for existing profiles/overlays, and whether the strict runtime is kept
  only while isolation adds value). Owner confirms before any feature removal.
- **Status 2026-12-20:** not triggered (see baseline).
- **Status 2026-12-22:** not triggered on re-check. dev-1500 `opencode --help`
  still has no profile/budget/context subcommands, `session` still offers only
  list/delete/export/import, and the config schema has no profile/budget/context
  keys (only the existing `permission`/`permissions`/`policies`).

### W2 — Native plugin agent registration / dynamic profiles

**Advisory:** "Use native plugin agent registration/RPC (if it stabilizes)
for dynamic profiles; keep file-based native agents for persistent profiles."

- **Signal:** `@opencode/plugin` exports an agents API (registration, update,
  or per-session agent RPC); plugin docs gain an agents section.
- **Probe (each release):** `npm view @opencode/plugin exports` (or the
  published tarball's `package.json` exports map) and a plugin-docs diff;
  grep the SDK for new hooks.
- **On trigger:** dynamic per-session profiles via native registration;
  persistent profiles stay file-based native agents (invariant 16).
- **Status 2026-12-20:** not triggered (see baseline).
- **Status 2026-12-22: TRIGGERED.** `@opencode/plugin` 2.6.6 (npm `latest`;
  dev tag `0.0.0-dev-1564`) exposes `ctx.agent` with
  `transform(callback: (editor: AgentEditor) => void)` and `reload()`.
  `AgentEditor` provides `list/get/default/update/remove`; the plugin docs
  state that `editor.update(id, fn)` registers a new agent when the id is
  absent (seeded from `Agent.Info.default(id)`) and edits it when present.
  The installed dev-1500 host contains the `promise/agent` runtime module
  (`switchAgent` symbols present), so the surface exists here. `AgentApi`
  itself stays read-only (`list`/`get`); registration happens only through
  the transform.
- **W2-D1 (proposed scope; owner sign-off needed before migrating profiles).**
  Keep file-based agents as the persistent default (invariant 16). Dynamic
  registration is limited to session-scoped use:
  (a) implemented now: the `applyProfile`/`revertProfile` RPC handlers call
  `ctx.agent.reload()`, so a freshly written or reverted profile agent is live
  without a server restart;
  (b) implemented 2026-12-22: `ocstudio-cli agent render <profile> [--json]`
  emits the same Agent.Info the agent file contains (one shared
  `apply::agent_info`, so `Profile::rules` is never duplicated in JS), and the
  plugin RPCs `registerProfileAgent` (dynamic `editor.update` upsert) and
  `switchSessionAgent` (`session.switchAgent`) consume it. The plugin
  contract verifies dynamic registration against dev-1500;
  (c) migration: persistent profiles/overlays keep their current behaviour,
  and the strict runtime stays while native session scoping is incomplete.

### W3 — Upstream contributions

**Advisory:** "Contribute the unique parts upstream where appropriate:
fixed-prompt accounting, MCP instruction measurement, profile preflight/doctor,
model-aware guard."

- **Candidates** (each needs a minimal spec + contract-test harness before
  any upstream PR; this repo's contract scripts are the harness pattern):
  1. Fixed-prompt accounting (chars/4 estimate + native usage comparison).
  2. MCP instruction measurement (initialize-probe token accounting).
  3. Profile preflight/doctor (would a profile break under current policies?).
  4. Model-aware context-window guard at launch.
- **Rule:** upstream only where OpenCode has a native home for the concept;
  otherwise keep as plugin/reference code. No forks of native behaviour.
- **Status:** not started; each contribution needs explicit owner go-ahead.

### W4 — Console/managed policy and skill delivery

**Advisory:** "Evaluate Console/managed policy and skill delivery for
organization use; keep ocstudio local-first and policy-aware."

- **Signal:** managed policy or Console-delivered skills become visible
  locally: new source types in the native snapshot, policy entries in
  `/api/config` beyond local files, or built-in plugin ids beyond the two
  named in the docs.
- **Probe (each release):** `scan --native` already caches effective policies
  and native sources; watch doctor findings and snapshot source fields.
- **On trigger:** evaluate org delivery; never bypass hard bounds — policy
  statements stay authoritative, profiles use permissions, not policy.
- **Status 2026-12-20:** the docs name `opencode.config.policy` and
  `opencode.provider.opencode` as built-ins that ignore removal; dev-1500
  exposes no built-in plugin ids via `plugin list --builtin` (probe §7.2), so
  no org Console is active on this machine.
- **Status 2026-12-22:** not triggered on re-check. `opencode --standalone
  plugin list --builtin` (dev-1500) lists only the local `herdr-opencode`
  plugin, and the effective `/api/config` document has no `policies` entries
  or Console-delivered sources.

## Per-release compatibility re-check

Run on every stable/dev bump (the CI contract jobs already run the scripts;
this is the manual/deeper pass):

1. Verify the binary/checksum for the new version (temp-download pattern from
   probe §7.1; never overwrite `~/.opencode/bin`).
2. Run all four contract scripts against it (`plugin`, `agent`, `library`,
   `context`), plus `opencode plugin check` against an isolated server (the
   docs: it checks for updates on server, GUI-only and TUI-only plugins).
3. Diff the COMPATIBILITY.md matrix rows: plugin parts and `plugin.toml`
   contract version, GUI-part loading, MCP protocol version, agent schema,
   config schema keys, `opencode plugin` subcommands.
4. Re-run this repo's quality gates and CLI smoke tests.
5. Update COMPATIBILITY.md dates/findings; file a decision entry in this file
   if a watch trigger fired.

## Explicitly out of scope (advisory carry-over)

- A second agent editor / agent picker.
- A parallel MCP manager, OAuth/auth store, or MCP proxy.
- A second skill registry/library as the default source of truth.
- A separate Desktop plugin/registration/update pipeline when the native
  plugin package covers it.