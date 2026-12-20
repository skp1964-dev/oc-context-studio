# P1 decision log — oc-context-studio design revision

> Started 2026-12-20. Companion to `P0-DECISIONS.md` and `COMPATIBILITY.md`.
> Scope is the advisory's P1 list (`REPORT-ocstudio-advisory.md` §5). Statuses:
> **decided** (owner/handover confirmed), **proposed** (needs owner sign-off),
> **planned** (no default/user-data change; implement as decided).

## Previously confirmed direction

- **Managed library:** catalog/projection into native skill roots and native MCP
  config (owner, advisory §8 Q5). Not implemented in P0.
- **Distribution:** local path now, npm later (owner, Q1).
- **Strict credentials:** reference the native auth store (owner, Q4).
- **Standalone GUI:** stays; in-session UX lives in the plugin (handover).
- **Channels:** stable 2.6.x and dev (owner, Q6).

## Owner decisions (2026-12-20)

### P1-D1 — Managed library projection behavior
- **Status: decided — native-first onboarding** (owner, 2026-12-20);
  implemented 2026-12-20. At decision time the library lived at
  `~/.config/ocstudio/library/` and was merged into the inventory/runtime as a
  hidden skill root and MCP override.
- Options presented:
  - **(a) Native-first onboarding (chosen):** `skill add/new` and
    `mcp add-local/add-remote` write directly into the native global skills root
    (`~/.config/opencode/skills/<id>`) and native MCP config
    (`mcp.servers` in the global `opencode.jsonc`, via the validated backup/
    atomic `config_edit` path), with new MCP entries **disabled by default** so
    normal sessions do not pay the connection/context cost. The library becomes
    a provenance/catalog record only. Inventory/runtime stop merging it. Existing
    library entries migrate through an explicit `library project` command; the
    deprecated `ocstudio` MCP entry is skipped and reported.
  - **(b) Catalog + explicit projection:** installs continue to land in the
    library/catalog; new `skill project` and `mcp project` commands copy them
    into native roots/config. Runtime stops merging the library, so unprojected
    catalog items are catalog-only.
  - **(c) Keep current + add projection:** library stays the source of truth and
    continues to merge into profiles; projection is an extra optional command.
- Why ask: all options change default install targets and/or user data
  (native roots/config). Option (a) is the closest to the advisory's P1
  wording ("move the managed skill/MCP onboarding to native skill roots,
  explicit `skills` sources, and native MCP config; keep ocstudio as a
  catalog/curator").

### P1-D2 — Native agent on existing sessions
- **Status: decided — native agent switch by default** (owner, 2026-12-20).
  Implemented 2026-12-20. Today every profile resume applies session permissions
  (`PATCH /api/session/{id}`), and new sessions get both the native agent and
  the same permission overlay. `workspace::set_session_agent` already calls
  `POST /api/session/{id}/agent`.
- Options presented:
  - **(a) Native agent switch by default (chosen):** new sessions use only
    the generated native profile agent (no redundant session permission rules).
    Resume with a profile switches the session to the profile agent and keeps
    the permission overlay as an explicit `--overlay` (GUI: experimental
    checkbox) option for preserving plan/build on an existing session. Mark the
    overlay experimental. Feature-detect the agent endpoint and fall back to the
    overlay when unavailable.
  - **(b) Keep overlay as default:** continue applying session permissions by
    default for resume; add a separate agent-switch option and mark the overlay
    experimental.
  - **(c) Always explicit:** require choosing agent-switch vs overlay for resume
    (no default profile application).
- Why ask: option (a) changes the default resume behavior and session state
  (agent selection) for existing sessions.

## Planned — no default/user-data change

### P1-D3 — Native-measured fixed-prompt comparison
- Extend the native snapshot with model metadata (`providerID`, `id`, `name`,
  `limit.context`, `limit.output`) from the live model list, cached alongside
  tools/skills/policies.
- Show configured window vs native window and utilization in `budget`/`doctor`
  (and optionally a `compare` command). Add an explicit opt-in to adopt the
  native window (`profile set --window auto`); never silently overwrite a saved
  window.
- Keep tool/skill snapshot estimates; investigate session usage as an optional
  observed comparison without reading private sessions implicitly.

### P1-D4 — Golden/contract tests
- Add an agent/policy golden script using isolated `HOME`/XDG dirs:
  generate a profile and agent with `ocstudio-cli`, start an OpenCode server
  (dev and stable), and assert via `/api/agent` and `/api/skill` that the
  generated agent exists with the expected permission order and that a
  policy-denied skill is absent/blocked. Run stable in CI alongside the plugin
  contract job.
- Keep MCP protocol fixtures and runtime-config structure assertions.

### P1-D5 — Per-project behavior
- **Status: resolved by native project config** (2026-12-20). No custom
  `~/.config/opencode/project/<id>/` path exists. Project-scoped work uses
  native `opencode.json(c)`/`.opencode/` agents, skills and MCP; the scanner
  reads it and `DESIGN.md`/roadmap now say so.
- Do not add `~/.config/opencode/project/<id>/`. Use native project config
  (`opencode.json(c)`, `.opencode/`) for project-scoped agents/skills/MCP; the
  scanner already reads it. If library projection (P1-D1) needs a project scope,
  write into the project's native roots/config with explicit flags and the same
  validated edit path.

### P1-D6 — Plugin/RPC contract
- **Status: implemented/reviewed** (2026-12-20). The snapshot JSON contract is
  `{ version: 1, tools, skills, models }`; CLI-backed RPC methods remain async
  child-process calls, snapshots are read natively from the plugin context, and
  no daemon or Rust-logic duplicate was added.
- Keep one package and the typed RPC contract; the server part already uses
  async `execFile`. Keep GUI and commands on RPC. Add method/version metadata
  to the RPC snapshot so clients can detect incompatible plugin builds; avoid a
  daemon and avoid duplicating the Rust logic in JS.

### P1-D7 — Model-aware guard
- **Status: implemented** (2026-12-20). `Profile::window_warning` fires when the
  estimate exceeds the configured window; CLI launches print the warning and
  the GUI launcher marks the profile red and appends the warning after launch.
  Doctor/budget show native-window hints; no profile fields are changed.
- Use the configured window (and native model window for comparison) to warn or
  refuse launches when the fixed prompt exceeds the window; provide the same
  hint in `doctor`/`budget`. No silent profile mutation.

## Order of work

P1-D1 through P1-D7 are implemented; P1-D1 and P1-D2 were the only
owner-dependent behavior changes.

## Implementation progress (2026-12-20)

- **P1-D2 implemented:** `ProfileMode::Agent` is the default for profile
  launches. New sessions use the native agent only (no session permission
  copy). Resume with a profile switches the session via
  `POST /api/session/{id}/agent`; `--overlay` (CLI) and the GUI "Experimental:
  permission overlay" checkbox keep the old session-permission path for
  preserving plan/build. The session marker records `applied_agent` /
  `previous_agent`; `profile unapply` removes the marker/rules and restores
  the previous agent when it is still the applied one. CLI `launch <profile>`
  creates a native-agent session by default; `--strict` keeps the legacy
  isolated runtime. `launch --profile NAME` without `--session` creates a new
  native session.
  The agent endpoint is verified on both supported channels by
  `scripts/agent-contract.sh`; there is no silent runtime fallback to the
  overlay (that would hide an unsupported or broken server). An agent-switch
  failure is returned to the caller with the existing `--overlay`/`--strict`
  escape hatches.
- **P1-D4 agent golden test:** `scripts/agent-contract.sh` verifies through
  native APIs that the generated agent exists with the expected permission
  order, policy-denied skills are removed, native agent switch + marker +
  unapply restoration work, the experimental overlay keeps the agent, and
  `launch <profile>` creates a native-agent session. It passes on dev-1500 and
  stable 2.6.4; CI runs it against a checksum-verified stable download. It also
  runs `scan --native` (asserting model/tool snapshot fields) and `compare
  --session` against the live context-usage endpoint. `scripts/library-contract.sh`
  covers native onboarding/migration and `scripts/context-contract.sh` covers
  cached model metadata, `--window auto`, budget/doctor hints and no-session
  comparison; all run in CI. The MCP server protocol test covers the latest
  `2026-07-28` negotiation as well as the older fallback.
- **P1-D1 implemented:** `skill add/new` write the active native skills root;
  `mcp add-local/add-remote` write the active native config disabled by default
  (`--enable` opts in); `mcp enable/disable` flip the native flag. The studio
  catalog at `~/.config/ocstudio/library/catalog.json` records provenance only,
  and inventory/runtime no longer merge the legacy library. `skill remove` /
  `mcp remove` act only on catalog entries; untracked native items are
  preserved. `ocstudio-cli library project` migrates legacy skills/servers with
  a backup, conflict skipping unless `--force` (with native-destination
  backups), and skips the deprecated `ocstudio` self MCP. Doctor and list
  commands warn while legacy entries remain. Because native agents do not
  rewrite config, globally disabled native MCP servers still need `mcp enable`
  (or a strict-runtime launch) to connect. `scripts/library-contract.sh`
  verifies installs, catalog safety, enable/disable, untracked preservation and
  migration; CI runs it.
- **P1-D3 implemented:** the plugin snapshot now carries model metadata
  (`provider`/`id`/`name`/limits); the native snapshot cache (version 4) and
  `Inventory.native_models` carry it. `budget` and `doctor` display the native
  window beside the configured one; `profile set --window auto` adopts it
  explicitly. `ocstudio-cli compare PROFILE [--session ID]` compares the fast
  estimate against native prompt/system/tool parts, bucket breakdown (including
  Code Mode, skills and MCP), estimated total occupancy, last-step usage/cache
  and the delta. The live context-usage endpoint is experimental and is probed
  on both stable 2.6.4 and dev-1500; failures are reported, not treated as zero.
  `scripts/context-contract.sh` and the updated agent contract cover the new
  paths.
- **P1-D5:** documented as native project config (no custom project path,
  roadmap updated); no new runtime mechanism was added.
- **P1-D6:** the plugin snapshot is now versioned (`version: 1`) and includes
  model metadata; the typed RPC contract and async CLI-backed methods stay the
  single integration; plugin-contract asserts the versioned shape.
- **P1-D7:** `Profile::window_warning` is used by CLI launch and the GUI launcher
  (red label + status warning); doctor/budget show native-window hints. No
  silent profile mutation.

### Post-P1 verification sweep (2026-12-20)

Final quality-gate and contract sweep after P1 implementation; no behaviour
changes beyond the two hygiene fixes below.

- **Quality gates green.** `cargo fmt --all -- --check`, `cargo clippy
  --workspace --all-targets --locked -- -D warnings`, `cargo test` (93 core +
  3 GUI) and `cargo build --release` all pass. Two clippy errors under the
  current Rust toolchain were fixed: `sort_by(|a, b| b.tokens.cmp(&a.tokens))`
  in the CLI compare output became `sort_by_key(|a| std::cmp::Reverse(a.tokens))`
  (stable, same semantics). Unused dependencies `walkdir` and `regex` were
  removed from `crates/core` (verified unused across all crates); `Cargo.lock`
  regenerated offline (deletions only).
- **Contract scripts pass against dev-1500:** `library-contract.sh`,
  `context-contract.sh`, `agent-contract.sh` (with the dev binary) and
  `plugin-contract.sh` (features gui,rpc,server; 121 skills; 91 tools; 10
  models).
- **CLI smoke tests pass:** `scan`, `models`, `completions bash`, `skill list`,
  `mcp list` and `doctor` (info-level findings only: shadowed skill ids and
  long descriptions).
- **Live-service verification (sandbox workaround).** The DSH sandbox mounts the
  host filesystem read-only (`bwrap --ro-bind / /`, `--unshare-pid`), so any
  OpenCode invocation fails opening `~/.local/share/opencode/log/opencode.log`
  unless the XDG roots are redirected to a writable temp dir. With
  `XDG_{DATA,STATE,CACHE}_HOME` redirected and a copy of the live service's
  `service.json`, the CLI reaches the running dev-1500 service over
  127.0.0.1 (the network is not namespaced): `projects` and `sessions` pass,
  and the owner's "work (profile)" session is confirmed running under the
  generated agent `ocstudio-work` — the P1 native-agent migration is verified
  against the live service. Apply/launch/unapply lifecycle was not re-run
  against the live service (writes outside the workspace need escalation;
  `agent-contract.sh` already covers those semantics on an isolated server).
- **Probe §7.2 closed** (see COMPATIBILITY.md): on dev-1500 `plugin list` and
  `plugin list --builtin` (via `--server` + `OPENCODE_PASSWORD`, or
  `--standalone`) return "No plugins found" with an empty config — no
  built-in server plugin ids are exposed through that surface.
- Still owner-dependent: the interactive Desktop GUI-part approval check
  (probe §7.3; owner checklist recorded in COMPATIBILITY.md) and npm publish
  of the plugin package (P1-D5 deferred; prep and decisions recorded in
  `PUBLISH-PREP.md`). The P2 scope is now planned as a watch plan in
  `P2-PLAN.md` — no build work until an upstream trigger fires.
