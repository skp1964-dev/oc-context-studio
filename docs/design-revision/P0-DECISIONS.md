# P0 decision log — oc-context-studio design revision

> Started 2026-12-19. Companion to `REPORT-ocstudio-advisory.md` (the brief)
> and `COMPATIBILITY.md` (probed facts). This file is the single place where
> P0 decisions and their status are recorded. Statuses:
> **decided** (owner/handover confirmed), **proposed** (needs owner sign-off),
> **open** (needs investigation before a proposal is meaningful).
>
> Approval policy: design decisions here are confirmed by the owner through
> explicit questions; operational sandbox approvals are not requested.

## Decided (by owner handover or earlier owner answer)

### D1 — Tool surface: remove the mutating MCP server from normal profiles
- **Status: decided** (handover P0 focus; advisory §8 Q3 recommendation adopted).
- The 22-tool mutating MCP server is removed from normal profile/runtime
  defaults. Agent-facing tools become opt-in and read-only. Management actions
  move to plugin commands / Desktop GUI part / RPC. No always-registered
  mutating tool.
- The MCP server code stays available for compatibility use only, explicitly
  enabled by the user; it is never registered by default apply.
- Behavior change is coordinated with the invariants update in the same change
  (AGENTS.md invariant 3/13 wording, docs/AGENT_API.md, docs/PLUGINS.md).

### D2 — Standalone GUI stays; in-session UX moves into the plugin
- **Status: decided** (handover: "Keep the standalone GUI's deep authoring and
  budget/doctor work"; advisory §8 Q2 recommendation adopted).
- `ocstudio` (egui) remains the deep authoring/analysis studio. Session-facing
  interaction is provided by the OpenCode plugin (commands + GUI part).
- Explicit non-goals per handover: no second agent editor, MCP/skill manager,
  policy engine, plugin registry, session browser, or always-on tool surface.

### D3 — Target channels: stable 2.6.x + dev, both
- **Status: decided** (owner answer 2026-12-19, advisory §8 Q6).
- Contract tests run against stable v2.6.4 and the dev channel (dev-1500 at
  time of writing). See `COMPATIBILITY.md` §1, §6.

### D4 — Plugin convergence direction
- **Status: decided in direction** (handover P0 focus); distribution format is
  the open sub-decision D5.
- One official OpenCode plugin package with server (`.`/`./server`), GUI
  (`./gui-experimental`) and RPC (`./rpc`) parts, loaded via the native
  `plugins` array / `opencode plugin` management.
- The installed dev-1500 Rust desktop **does** support the package GUI part
  (verified 2026-12-19: contract strings up to 1.22; `gui-experimental`
  validation strings in the binary; legacy Electron `.cjs` bundles rejected).
  Therefore the Psychoscript bridge (`plugins/desktop`) is **not** kept as a
  permanent fallback: it is rewritten as the `./gui-experimental` part.
- The legacy `plugin-state.json` / `ocstudio-cli plugin register` pipeline is
  retired as the user-facing path; the commands remain compatibility shims and
  `plugin status` derives registration from the native config.

## Decided (owner confirmations, 2026-12-19)

### D5 — Distribution format of the plugin package
- **Status: decided — local path now, npm later** (advisory §8 Q1, owner
  2026-12-19). Register via the native `plugins` array with a local path while
  the package stabilises; publish to npm once it is stable. Local-directory
  registration is already supported by the native loader, so no ocstudio
  publish machinery is needed now. Options considered:
  - **(a) npm package, published** (advisory recommendation): `opencode
    plugin add` and native updates work out of the box; requires an npm org /
    publish access decision.
  - **(b) local path only**: `plugins` array with a local/absolute path;
    zero publish infrastructure; updates are manual (git pull + `plugin
    check`).
  - **(c) staged**: build (b) now, publish (a) when the package stabilises.
- Interim note: local-directory registration is already supported by the
  native loader, so (b)/(c) need no new ocstudio machinery.

### D6 — Strict-mode credential handling
- **Status: decided — reference the native auth store, never copy secrets**
  (advisory §8 Q4 / P0.4, owner 2026-12-19). Strict runtime keeps using
  OpenCode's native auth/data dir; verify with probes that
  `OPENCODE_CONFIG_DIR` isolation does not orphan credentials. Options
  considered:
  - **(a) Reference, never copy** (proposed default): strict runtime keeps
    using the user's native auth store (OpenCode data dir); verify with probes
    that `OPENCODE_CONFIG_DIR` isolation does not orphan credentials. No
    secrets in generated files.
  - **(b) Opt-in copy**: copy credentials into the strict runtime dir (0600,
    documented secret strategy, cleanup on revert) only with explicit flag.
  - **(c) Defer**: strict mode refuses to run when profile selection would
    affect auth-bearing servers until (a) is verified.
- Independent of the choice: strict mode remains **opt-in**, preserves global
  permissions, explicit skills/instructions, policies and required plugins,
  and must not weaken security or hide ocstudio's own plugin (handover P0.4).
- Implemented 2026-12-20: runtime config preserves plugins/policies/global
  permissions/explicit sources and strips literal provider credentials
  (`settings.apiKey`, TLS passphrase, sensitive literal headers); references
  and the native auth store remain. `opencode debug paths` confirms config and
  data roots are separate, so `OPENCODE_CONFIG_DIR` isolation keeps the auth
  store.

### D7 — Managed library fate
- **Status: decided — catalog/projection** (advisory §8 Q5, owner 2026-12-19).
  Managed entries become explicit catalog projections into native
  skills/MCP roots; the library stops being a parallel source of truth.
  Touches invariant 9 and must land with the invariants/doc update. Options
  considered:
  - **(a) Catalog/projection** (advisory recommendation): managed skills/MCP
    become explicit catalog entries projected into native roots on demand;
    the library stops being a parallel source of truth. Touches invariant 9
    ("Onboarding is library-only") — behavior change lands with the
    invariants update.
  - **(b) Keep as explicit opt-in library** (status quo): library remains the
    only onboarding path; projection deferred to P1.
  - **(c) Retire** the library entirely once native skills/MCP catalogs cover
    the use cases.
- Decided but not yet implemented: `library.rs` behavior is unchanged for now
  and onboarding continues to write only `~/.config/ocstudio/library/`
  (invariant 9 holds until the catalog/projection lands).

## Open (investigation first)

### D8 — Native authority details
- **Status: implemented in part (2026-12-20); Console-managed policies and
  stable probes remain.**
- Implemented: `policies`/`experimental.policies` parsed project→global and
  recorded as `policy_denied` on skills/servers (budgets/full presets/doctor
  treat them as hard bounds); `Profile.subagents: Option<Vec<String>>` with
  deny-by-default for new profiles and `subagent` rules in the deny-first chain;
  strict runtime keeps the global `permissions` array and lets the generated
  agent append profile rules; the plugin RPC `tools` snapshot exposes the
  effective tool list, and `ocstudio-cli scan --native` merges unknown MCP
  namespaces (app/client servers that never appear in config) into the
  inventory.
- Native snapshot (2026-12-20): the plugin `snapshot` RPC returns effective
  tools and skills in one call; `scan --native` caches it at
  `~/.config/ocstudio/native-snapshot.json` (0600, 7-day TTL) and ordinary
  scans merge it, so `apply`/`launch` rule generation covers native-only tool
  namespace groups and skills. Core `opencode`/`opencode.*` namespaces are
  skipped; the remaining namespaces may be app/client MCP servers or plugin
  tool groups. Native skills cover MCP (`<server>:<skill>`), embedded
  (`skill://`), catalog and Console-delivered skills.
- Effective policy capture (2026-12-20): `scan --native` also reads
  `/api/config` documents, so managed/Console-derived policy statements
  exposed by the server are cached and recomputed into `policy_denied` flags.
  Native tool groups carry a rough description+schema token estimate;
  configured MCP servers still measure instructions only (native-measured
  comparison is P1).

### D9 — MCP protocol upgrade
- **Status: implemented (2026-12-20)** — `measure.rs` probes with
  `2026-07-28`; `mcp_server.rs` advertises `2026-07-28` as latest with
  2025-11-25 and older versions still negotiable. Tolerant parsing and the
  legacy-`mcp` fixtures remain.

## Sequencing note

The first implementation pass (2026-12-20) landed P0.1–P0.5 in a reversible
form and pushed the invariant/doc updates:

| Item | State | Notes / remaining |
| --- | --- | --- |
| P0.1 plugin convergence | done (local path) | `plugins/ocstudio` server+RPC+GUI, contract 1.22, native RPC and GUI features verified on dev-1500 **and stable v2.6.4**; npm publish later (D5) |
| P0.2 tool surface | done | no mutating agent tools; `agentTools: true` opts into read-only tools; `/ocstudio` command; MCP server read-only by default + `--allow-mutations`; presets skip the legacy `ocstudio` server |
| P0.3 native authority | done | policies from files and `/api/config`, subagent rules, global-permission merge, native tool/skill snapshot + cache (used by apply/launch); Console policies appear when the server exposes them; legacy self MCP is warned by doctor |
| P0.4 strict runtime | done | preserves plugins/policies/global permissions/explicit sources; strips literal provider credentials (references kept); auth store remains in the data dir (`debug paths` confirmed config and data are separate) |
| P0.5 V2 semantics | done (P0 scope) | explicit `skills` sources, native MCP/catalog/embedded skills, autoinvoke/description budget, protocol 2026-07-28, native tool-schema cost estimate, legacy-`mcp` migration plan; measured comparison for configured servers is P1 |
| P0.6 hygiene | done | package/plugin docs rewritten, invariants updated, 86 core + 3 GUI tests, stable contract job in CI, `.deb` plugin-file checks, legacy state/self-MCP doctor warnings |

Verification run: `cargo fmt`, `cargo clippy --workspace --all-targets --locked
-- -D warnings`, `cargo test` (86 core + 3 GUI tests), local-path plugin load
and RPC on dev-1500 and stable v2.6.4 (temp downloads), contract script
`scripts/plugin-contract.sh` on both (includes tools/skills/snapshot RPCs; CI
runs the stable contract job), checksum-verified stable download,
registration/status/doctor/unregister round-trip, live `scan --native`
integration probe with isolated server/cache (tools, skills and effective
policies), and a full profile built from the cached snapshot.
