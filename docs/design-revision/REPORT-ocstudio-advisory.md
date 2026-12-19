# OC Context Studio — advisory report

**Date:** 2026-12-19  
**Project reviewed:** `/home/sysadmin/Projects/oc-context-studio` at commit `bbc0696` (`main`, one commit ahead of origin)  
**Goal:** refine OC Context Studio so it is more seamless and complementary to current and emerging OpenCode / opencode-dev, and avoid conflicting or redundant development.  
**Method:** read the project’s driving docs and implementation; inspected the current machine state; checked the current official OpenCode docs and the installed OpenCode 0.0.0-dev-1500/stable 2.6.4 surface. No project files were modified.

## Executive summary

Your core thesis is right and already close to OpenCode’s model: a profile is an allowlist that keeps unselected skills and MCP tools out of the fixed prompt, with a measured conversation-start cost. That is a real gap OpenCode does not fill on its own. The project should not be abandoned or restarted.

The main risk is that OC Context Studio is growing into a **parallel runtime and control plane** for things OpenCode now owns or is actively absorbing: named agents/profiles, per-agent permissions, skill and MCP scoping, `/mcps` management, config precedence, policy enforcement, plugin installation and Desktop UI. That direction creates more conflict and maintenance than the original context problem.

My central recommendation:

> **Make OC Context Studio the profile-authoring, context-accounting and preflight layer, delivered as a native OpenCode plugin package (commands + Desktop GUI + RPC) with the standalone GUI/CLI for deep authoring. Let OpenCode own agents, skills, MCP connections, policies, config, sessions and plugin lifecycle. Keep strict/private launches as an opt-in escape hatch, not the default runtime.**

Concrete symptoms of the current overlap:

- On this machine the **OpenCode plugin path is not installed** (`plugin status`: OpenCode plugin registered `false`, Desktop plugin registered `false`, global `plugins` array empty). The active ocstudio surface is the **22-tool `ocstudio` MCP server**, which accounts for 22 of the current 51 tools in the `opencode_console` + configured-MCP tool set.
- The project has **three profile-application semantics** (soft agent file, session permission overlay, strict runtime config, which also generates a runtime agent) and **four control surfaces** (CLI, standalone GUI, OpenCode MCP server, OpenCode/Desktop plugins), with different capability and lifecycle rules. Most of this is not necessary once native agents and the official plugin package are used.
- The current `work` profile contains **228 skills and 10 servers**, with an estimated **26,807 tokens (21%)** of fixed prompt; 20,432 of that is the skill list. The raw inventory is larger than that (331 `SKILL.md` files across the three global roots). The project’s budget and selection need to track native semantics more exactly.
- Native OpenCode now has **hard `policies`** (`mcp.use`, `skill.use`, `plugin.use`, Console-managed policies), **native agents described as “named assistant profiles”**, and an **official plugin package manager with server/GUI/RPC parts**. Each of these changes which parts of ocstudio should remain authoritative.

## 1. What OpenCode now owns

The current official docs make the boundary clearer than when the project’s first design was written.

| Capability | Native OpenCode position | What this means for ocstudio |
|---|---|---|
| Named profile abstraction | **Agents**: “a named assistant profile” combining prompt, model, permissions and display; selectable primary/subagent agents | ocstudio profiles should compile to native agents; do not create a second runtime notion of an agent |
| Skill visibility | Roots + explicit `skills` config + MCP skills + Console; per-agent `skill` permissions; `opencode/autoinvoke: false` hides from the model while leaving it loadable | Do not own a parallel skill source; scan the native effective inventory and respect autoinvoke/policies |
| MCP configuration | `mcp.servers`, `disabled`, per-project overrides, `/mcps` connect/disconnect/auth, `opencode mcp add/list/auth/logout`, Code Mode, pooling, current MCP protocol | ocstudio may select and cost servers; OpenCode should own definitions, auth, connection and protocol |
| Hard constraints | **Policies** are binary hard denies, authority-ordered, cannot be lifted by a session; Console can deliver them | ocstudio must treat policies as an upper bound and must not present a profile as able to re-enable a policy-denied skill/MCP |
| Permissions | Ordered last-match rules under `permissions`; agent rules append after global; MCP tools use `<server>_<tool>`, skills use `skill` | The permissions design is aligned; extend it to subagents, plugin/app MCP tools and policy-aware inventory |
| Plugins | One package can contain server, TUI, GUI (`./gui-experimental`), and typed RPC parts; `opencode plugin add/list/update`; Settings → Extensions → Plugins in Desktop; auto-updates for package plugins | The separate custom plugin registry and separate Desktop plugin are now legacy paths; one package with parts is the native integration |
| Config | Global, project, system and managed config with explicit precedence; `opencode mcp add` defaults to project config | Use native config scopes and commands; do not invent a per-project location under the global config directory |
| Session/launch | Native agents, session APIs, CLI and Desktop deep links | Use native agent/session selection as the primary apply path; treat the session permission PATCH as a compatibility shim |

OpenCode does **not** appear to provide a first-class whole-inventory “profile” that swaps the global MCP server set, skill inventory and context window with one selection. The native profile abstraction is the agent; server-set switching is handled by config/project scope, `disabled`, and `/mcps`. **That gap is your product.** OC Context Studio should fill the authoring, cost and preflight gap, not reimplement agent selection itself.

## 2. What the project already gets right

- The permission model is correct for switchable profiles: **permissions, not policies**, deny-first/allow-last, per-server MCP globs, no broad `*_*` deny. OpenCode’s last-match-wins semantics are the right foundation.
- Writing native V2 agent Markdown files for soft profiles is the strongest integration point: it uses `ocstudio-<name>` agents, `/agent`, and normal OpenCode session selection without a restart.
- The session-overlay mechanism is a clever way to change an existing session while preserving the plan/build agent. It is correctly framed as an opt-in/compat mechanism with an internal API risk.
- Profiles are plain, inspectable JSON; there is no database/daemon; generated artifacts are named and removable; backups, idempotency, comment-preserving global export and doctor checks show real care.
- The fixed-prompt budget, MCP instruction measurement, model connection test, and inventory/doctor are the genuinely differentiating parts. They should be protected and deepened.
- The plugin direction is right. The project has already verified important host capabilities (commands, panels, process spawning, RPC). The issue is convergence, not absence of an integration strategy.

## 3. Overlap and conflict assessment

### 3.1 Agents, profiles and application modes

The soft-agent path effectively **is** the native agent path. That is good. But the project also has a separate “profile” data model and an overlay that writes session permissions directly, while native agents already carry model, permissions, mode and session selection. The distinction between “profile” and “agent” is becoming blurred; the UI/API can show different results for the same profile depending on soft vs strict vs overlay.

Recommendation: define **one compiled representation** (a native agent) as the runtime truth for what the model can see, with an explicit capability note for what the agent can and cannot change. Use native agent selection/session agent APIs as the primary switch. Keep the session permission overlay only if you need to preserve the plan/build agent on an existing session; mark it as experimental and add feature detection and tests. Do not grow a third profile semantics inside the plugin.

### 3.2 Skills

The scanner re-implements skill discovery and permission matching. That is fine as an **offline analysis fallback**, but it is now behind current native semantics:

- It reads roots and `permissions`, and parses `opencode/autoinvoke`, but it does **not** enumerate explicit `skills` config arrays, MCP-provided skills (`<server>:<skill>`), Console/managed skills, or **policies**. The project’s own DESIGN already notes explicit `skills` entries are “not enumerated”.
- The budget sums all selected skills; it does not exclude `autoinvoke: false` skills from the advertised list, although the doctor does. The result can overstate a profile’s fixed prompt and select skills the model will not advertise.
- The managed library is deliberately invisible to default sessions. That creates a second skill source and a common “why is my skill missing?” class of confusion, especially when OpenCode already supports explicit `skills` sources, project roots, catalogs and Console.

Recommendation: treat OpenCode’s effective skill resolution as the source of truth. For online operation, query the native effective list (for example the installed server’s skill API) and use the filesystem scan only when OpenCode is unavailable. At minimum, extend the scanner to explicit `skills` sources, MCP skills, autoinvoke, Console/managed visibility, and policies. Make the managed library a **catalog that projects into native roots or an explicit `skills` path**, or make it clearly opt-in, rather than an invisible parallel inventory.

### 3.3 MCP servers

The project correctly understands that omitting a server does not remove a global one and that unselected servers must be disabled. Its strict runtime writes `mcp.servers` with `disabled`, which is now the documented V2 shape. But there are gaps:

- The scanner only sees configured MCP servers (plus the managed library). OpenCode’s effective tool snapshot can include **client/app-provided MCP servers** that never appear in `opencode.jsonc`. On this machine, `opencode_console` supplies **25 tools** and is not in the global config; the current `Build` session shows 5 connected servers / 51 tools including it. A soft profile that denies only its `known_servers` does not cover those 25 tools.
- The measurement subsystem measures `result.instructions` only. With Code Mode, server instructions and tool catalogs are not the whole context cost; the base-token constant and no measurement of tool schemas mean the budget can undercount, especially with large app/client servers.
- The MCP server and measurement probes speak protocol **2025-11-25**, while OpenCode’s current MCP layer probes **2026-07-28** and supports Code Mode/pooling. Old protocol is accepted via fallback but will increasingly be the slow path.

Recommendation: use the native effective MCP/tool list or server API for the profile rule set, including app/client-provided servers. Keep the server-selection and instruction-measurement feature, but add a **measured/observed total** against OpenCode’s context snapshot and tool list; make the estimate-vs-observed delta visible. Update the probe/server protocol and feature-detect Code Mode. Do not become the owner of MCP definitions or auth; let native config, `/mcps` and `opencode mcp` own them.

### 3.4 Permissions, policies, subagents and app/plugin tools

The profile rules currently cover skill IDs and known MCP server prefixes. They do not cover:

- **Policies** (hard denies from global, system, managed config or Console). A profile can look as if it re-enables a policy-denied skill or MCP server; the actual native result is blocked. The scanner’s `global_skill_rules` reads only `permissions`.
- **Subagents**. The generated agent does not set `subagent` rules and does not constrain which child agents it may launch. A profile designed to keep the context/access small can still launch a subagent with its own broad permissions. This is both a context and a security gap.
- **Plugin-added tools** and **client/app MCP tools** (see above). A profile that denies MCP tools does not necessarily hide plugin tools; the native plugin server part adds tools, and those tools are not governed by MCP server allowlists unless you explicitly gate them.
- **Global permission rules in strict mode**. The runtime config replaces top-level `permissions` with the profile rules; global edit/shell/read/security rules are not merged. The soft-agent path appends after global rules and behaves differently.

Recommendation: treat native policies as a hard upper bound in inventory, UI, budget and doctor; show “blocked by policy” rather than letting a profile claim it. Add a profile-level subagent policy (deny by default or an allowlist), and document that a subagent uses its own permissions. Include app/client MCP servers and plugin tools in the model-visible inventory or gate the plugin tools separately. Make the strict runtime **merge** profile rules with global permissions rather than replacing them; otherwise it silently weakens the user’s security configuration.

### 3.5 Plugins: the biggest immediate convergence opportunity

This has changed most since the project’s plugin design doc:

- OpenCode now documents **one plugin package with server, TUI, GUI (`./gui-experimental`) and RPC parts**; one entry in `plugins` loads all parts. OpenCode Desktop loads the GUI parts from the active global/project `opencode.json(c)` after approval; Settings → Extensions → Plugins lists plugins and controls reload.
- The native manager (`opencode plugin add/list/check/update/remove`) handles package installation and updates. This is a direct replacement for `ocstudio-cli plugin register-opencode`, the custom plugin-state file, and the separate Desktop plugin registration path.
- The project currently ships a **server-only** OpenCode plugin (`package.json` exports only `.` and `./server`) and a **separate** Psychoscript desktop plugin loaded through `--plugin-dir`/runtime copies. The official package model would make ocstudio's profile commands, GUI panel and RPC one installable package.
- The project’s plugin tools are added unconditionally: five tools, including `ocstudio_apply_profile`, which mutates agent/runtime files. They are not governed by the profile’s MCP permissions. The command `/ocstudio` is a better default than agent-visible tools.
- On this machine neither plugin is registered; the global MCP server is the only active interface. That means the project’s most modern intended surface is not actually being exercised, and the old MCP tool surface is what users see.

Recommendation (P0): **collapse the integration into one official plugin package** with:

```
exports:
  "." / "./server"  → server part: commands + typed RPC, optional read-only inspection tool
  "./gui-experimental" → GUI part (plugin.toml + panel/commands)
  "./rpc" → typed server↔GUI contract
```

Use native `plugins` configuration and `opencode plugin add` for installation/update. Verify against the installed Desktop build whether its GUI part is supported by the current Rust desktop; if the separate Psychoscript path is still required, keep it as a temporary bridge but package the server and GUI parts together and prefer the official package path as soon as it works. Retire the separate Desktop plugin registration and custom OpenCode plugin registration as the primary path (a dev-only local helper is fine). Move mutating actions to **user-invoked commands or GUI actions**; make any agent-facing tool opt-in and read-only. This directly addresses both redundancy and the project’s own tool footprint: today the 22-tool `ocstudio` MCP server is a major contributor to the current 51 MCP tools (second only to the 25-tool app-provided `opencode_console` server), and the 5-tool plugin would add more if installed. The project should not solve tool proliferation by being another tool proliferation.

### 3.6 Strict runtime / config isolation

The strict runtime is the mode that actually saves MCP connections, memory and startup time; it is also the mode with the most duplication and risk. The source currently:

- copies the user’s global config to retain providers/credentials;
- removes `plugin`/`plugins` (so the project’s own plugin and other GUI/policy plugins are absent);
- replaces top-level `permissions` with profile rules (dropping other global permission rules);
- replaces `skills` with only the global config skills dir and the managed library (dropping explicit `skills` entries);
- rebuilds `instructions` and `mcp.servers`;
- writes the runtime `opencode.jsonc` mode `0600`, with the copied provider credentials inside;
- strips plugins as a documented “known limitation”.

This is a real shadow config with security and drift implications. The DESIGN says “everything else is inherited”, including plugins, while the source and PLUGINS.md say plugins are stripped; the project needs to resolve which behavior is intentional. Also, with plugins now the primary OpenCode UI surface, strict launches lose the very UI that would make profiles seamless.

Recommendation: keep strict isolation as an **opt-in escape hatch**, explicitly labelled. Before making it a first-class feature, make it preserve global permissions, explicit skill/instruction sources, policies/Console/managed configuration, and required plugins (including at least your own plugin), or clearly explain the sandbox trade-off. Prefer native project-scoped MCP config and native agents for normal usage; reserve the shadow runtime for cases where server processes must not connect. Remove the token/credential copy or use a documented credential reference mechanism. The user’s current working goal of one shared server also argues against making strict/private servers the default.

### 3.7 Session overlay, launcher and per-project scope

The overlay is a creative use of session permissions, but it depends on an internal/experimental API (`PATCH /api/session/{id}` writing `permissions` and `metadata`). Native agent selection and session agent switching already exist; the project should prefer them where possible. Keeping the overlay for the “apply to an already-open session without changing plan/build” case is reasonable, but it should not be the primary architecture.

The project’s roadmap item for a per-project overlay at `~/.config/opencode/project/<id>/` invents a path the current native docs do not recognize. Project-scoped MCP/skills/agents are now native (`<repo>/opencode.json(c)` or `.opencode/opencode.jsonc`). If “profile follows repository without dirtying it” remains a goal, implement it as a native project config projection or an OpenCode plugin action that selects an agent; do not implement a parallel project config location.

The standalone GUI’s project/session browser duplicates OpenCode Desktop’s own session browser. The valuable part is applying/costing a profile; the native plugin can add that to the session UI rather than recreate the whole session manager. Recommendation: make the Desktop plugin the primary in-session UX; keep the standalone GUI focused on profile authoring, comparison, measurement and doctor.

### 3.8 Model/context budget

The budget is uniquely valuable, but it is a model with assumptions (BASE_TOKENS 2500, `chars/4`, MCP instructions only, manual `model_context`). Current native feeds can improve it: model metadata for the window, actual context/usage or context snapshot for calibration, tool snapshots and Code Mode for real MCP cost, and autoinvoke/deny/policies for the effective skill list. The project’s README already notes some of these. Recommendation: keep the estimate as a fast preflight but label it an estimate, add a native-measured comparison, derive the window from model metadata where possible, and account for autoinvoke and Code Mode. This is a place to contribute upstream (a native fixed-prompt/context-budget view) rather than compete with OpenCode’s compaction.

### 3.9 Documentation and current state hygiene

The docs have accumulated contradictions that will confuse both users and future coding agents:

- `AGENTS.md` currently contains the document **twice** (approximately lines 1–127 and 130–330), with the first copy cut off at line 128.
- Invariant 3 (“never write global config”) conflicts with explicit global export and plugin registration (`config_edit`, `plugin register-opencode`, global export). The PLUGINS doc notes the tension, but the invariant itself needs scoping.
- `DESIGN.md` section 10 says plugins are inherited, while `apply.rs` removes `plugin`/`plugins` and PLUGINS.md documents the limitation.
- `DESIGN.md` still shows the superseded `*_*` MCP deny rule in the profile example, while the implementation and PLAN use per-server denies.
- `PLAN.md` still says Desktop plugin UI is a separate project, although the project now ships a Desktop plugin.
- README/design counts (299/250 skills, 28 disabled servers) are historical snapshots; the current machine is different. Date or remove static counts.
- `plugin status` reports the OpenCode and Desktop plugins unregistered; `plugin-state.json` still points `ocs_bin` at `/usr/bin/ocs`, while the current CLI resolves via `~/.local/bin/ocstudio-cli`. The global config has 38 MCP definitions with 34 disabled and still uses legacy direct `mcp` names, while V2 docs expect `mcp.servers`.

Recommendation: make a short **“OpenCode compatibility and ownership”** section at the top of the project docs, add a dated status table, deduplicate AGENTS.md, reconcile the invariant/design contradictions, and remove stale examples. This is low-effort and high-value for future contributors.

## 4. Target architecture

```
OpenCode native (authority and execution)
  agents · skills · MCP config/connections · permissions + policies
  config layers · sessions · plugin host (server/GUI/RPC) · Desktop UI
                    ▲                         ▲
        compiled native agents,     commands / RPC / GUI part
        native config projections   (one plugin package)
                    │                         │
OC Context Studio (authoring, preflight, analytics)
  profile JSON (source) → compile → native agent + optional config projection
  inventory/effective state → fixed-prompt budget/doctor → profile comparison
  MCP measurement · model connection test · model/window metadata
  standalone GUI/CLI for deep authoring + one native plugin package
  optional strict runner (escape hatch)
  optional read-only MCP server (compatibility for non-plugin clients)
```

### Suggested plugin package shape

- `ocstudio-plugin` (npm/GitHub release; versioned with the CLI/core):
  - **Server**: `/ocstudio` commands for list/show/budget/doctor/apply; typed RPC methods for the GUI; optionally one read-only `ocstudio_context` tool, disabled by default; no mutating tools by default; uses async process calls/RPC rather than blocking `execFileSync`.
  - **GUI**: `plugin.toml` + panel/profile picker/budget display; uses the server RPC and native session current context; no separate Psychoscript registry.
  - **RPC**: typed contract so the GUI and other clients use one backend; fallback to the CLI only when the server plugin is unavailable.
  - **Distribution**: native `plugins` array + `opencode plugin add`; native Settings → Extensions. Keep local-path registration only as a development convenience.
- Standalone `ocstudio` egui GUI and `ocstudio-cli` remain for **deep profile authoring, comparison, bulk inventory, measurement and doctor**; the embedded Desktop panel is for fast switching/budget. Do not duplicate the full session browser.

### Data/ownership rules

- **Profile JSON is the source of authoring intent.** Native agent files and optional config projections are derived artifacts.
- **OpenCode config is the source of truth for native resources** (MCP server definitions/auth, skill roots/catalogs, providers, models, policies). ocstudio reads it; it does not maintain a second invisible library as the default.
- **Policies and Console/managed config are hard constraints.** Permissions are the switchable layer. Never simulate a policy decision or claim to lift one.
- **One ownership boundary per feature:** agents/selection → OpenCode; profile authoring/cost → ocstudio; MCP/auth/connection → OpenCode; plugin packaging/UI → native plugin host; session browsing → native Desktop; context accounting → ocstudio (with native calibration).

## 5. Recommended priorities

### P0 — now

1. **Consolidate the integration surfaces.** Build one official plugin package with server commands/RPC + Desktop GUI part; use native `opencode plugin add` and Settings → Extensions. Retire custom OpenCode/Desktop plugin registration as the user-facing path. The current unregistered plugin state means the modern surface is not actually in use.
2. **Take the project’s own tools out of the default model context.** Remove the 22-tool ocstudio MCP server from normal profiles; make it read-only/opt-in or compatibility-only. Make plugin tools commands/read-only by default. Do not ship `ocstudio_apply_profile` as an always-registered mutating agent tool.
3. **Respect native authority and completeness.** Read policies and Console/managed constraints; include app/client MCP servers (e.g. `opencode_console`) and plugin tools in the inventory; add subagent rules; merge global permissions in strict mode rather than replacing them.
4. **Fix strict runtime preservation.** Preserve global permissions, explicit `skills`/`instructions`, required plugins and policies/Console configuration, or clearly scope strict mode as a sandbox. Do not copy provider credentials into a new config without a documented secret strategy. Keep strict mode opt-in.
5. **Align V2/current semantics.** Support `mcp.servers` + `disabled` (already in runtime), explicit `skills` config, MCP skills, autoinvoke in budget/full preset, policies, Code Mode/tool schemas, and the current MCP protocol. Plan the one-time migration of the legacy direct `mcp` block.
6. **Documentation hygiene.** Deduplicate `AGENTS.md`, reconcile invariants, update DESIGN/PLAN/PLUGINS/README with dated facts, and record the real plugin adoption/state.

### P1 — next

- Make the **native agent** the primary profile application; use the session overlay only for the “preserve plan/build on an existing session” case and mark it experimental. Add native feature detection and a compatibility test.
- Move the managed skill/MCP onboarding to native skill roots, explicit `skills` sources, and native MCP config; keep ocstudio as a catalog/curator rather than a hidden second source.
- Move per-project behavior to native project config (or a plugin action), not a new `~/.config/opencode/project/<id>/` convention.
- Add a native-measured fixed-prompt/context comparison: model metadata window, tool snapshot/Code Mode, autoinvoke, and usage; calibrate the estimate.
- Replace CLI shell-outs in the server plugin with RPC/async where possible; keep one versioned JSON contract.
- Add a stable/dev compatibility matrix and golden tests against the installed OpenCode CLI, agent schema, plugin parts, MCP protocol and policy behavior.

### P2 — watch / upstream

- If OpenCode adds a first-class profile/session-permission or context-budget feature, sunset the overlay/runtime duplication and migrate to it.
- Use native plugin agent registration/RPC (if it stabilizes) for dynamic profiles; keep file-based native agents for persistent profiles.
- Contribute the unique parts upstream where appropriate: fixed-prompt accounting, MCP instruction measurement, profile preflight/doctor, model-aware guard. The project can serve as a reference implementation and plugin; avoid maintaining a fork of native behavior.
- Evaluate Console/managed policy and skill delivery for organization use; keep ocstudio local-first and policy-aware.

### What not to build further

- A second agent editor / agent picker.
- A parallel MCP manager, OAuth/auth store, or MCP proxy.
- A second skill registry/library as the default source of truth.
- A separate Desktop plugin/registration/update pipeline when the native plugin package covers it.
- A second policy/authority engine.
- A full session browser/launcher inside the standalone GUI.
- Another agent-facing framework: do not replace the 22-tool MCP server with an always-on 5-tool plugin surface plus a 22-tool MCP server. Pick commands/RPC for the embedded UI and, if needed, one small read-only tool.
- A shadow config directory as the default runtime.

### What to keep investing in

- Fixed-prompt cost accounting and profile comparison.
- MCP instruction/tool measurement and calibration against native context.
- Profile authoring, templates, doctor, model/window checks, and model connection tests.
- Native agent compilation and safety (backups, idempotency, named generated artifacts).
- One seamless native plugin package with Desktop UI and RPC.
- The safety discipline already present in the project (no DB, atomic writes, explicit generated artifacts).

## 6. Current machine snapshot (for context)

At the time of this review:

- Current global config: **38 MCP definitions, 34 disabled**; 4 enabled config servers; current home `Build` run had **5 connected servers / 51 MCP tools** including app-provided `opencode_console` (25 tools) and ocstudio’s own MCP server (22 tools).
- `work` profile: **228 skills, 10 servers**, estimated **26,807 tokens (21% of 128k)**; skills account for 20,432, MCP 2,294, instructions 1,581, base 2,500.
- `lean-demo`: 1 skill, 0 servers; `profile-3`: 0 skills, 0 servers; no `lean` profile currently exists (the soft agent `lean.md` does).
- Global skill roots: **331 `SKILL.md`** files (214 under `~/.config/opencode/skills`, 7 under `~/.claude/skills`, 110 under `~/.agents/skills`); the Build agent has a global `skill *` deny plus a small allowlist.
- ocstudio plugin status: **not registered** for OpenCode or Desktop; global `plugins` array empty; `plugin-state.json` still records `ocs_bin` as `/usr/bin/ocs`.
- Active ocstudio interface today: the **22-tool MCP server** (globally enabled), not the plugin surfaces.

These numbers are snapshots; the architectural point is the self-referential footprint: ocstudio’s own management surface is currently a significant part of the tool context it is trying to control.

## 7. Compatibility and test plan

1. Pin a small compatibility matrix: OpenCode CLI/dev version, Desktop app/contract, plugin SDK/parts, MCP protocol, session API, config schema.
2. Test generated agents and runtime configs against the **installed OpenCode** (agent discovery, effective skill list, effective tool snapshot, `context/raw`/usage), not only `json5`.
3. Test the official plugin package install/update/GUI load paths in both stable and dev; feature-detect `ctx.app.version` and the available plugin parts.
4. Test policies/Console/managed precedence explicitly; verify profiles cannot lift hard denies.
5. Test app/client MCPs and plugin tools in the inventory and permission rules; include subagent behavior.
6. Test strict mode against the same permission/safety cases; verify that it does not weaken global security or drop required plugins.
7. Keep fixtures for legacy direct `mcp` config until the user’s config is migrated; assert the normalization path.

## 8. Decisions for you

1. **Distribution:** publish the plugin as an npm package (native updates) or keep local-path installation for now?
2. **Standalone GUI:** keep it as the deep authoring/analysis studio and move in-session UX wholly into the Desktop plugin? (Recommended.)
3. **MCP server:** compatibility-only/read-only after the plugin is primary, or retire it entirely? (Recommended: compatibility-only.)
4. **Strict mode:** keep as an opt-in escape hatch with preserved global policies/permissions/plugins, or defer until native server-scoping improves? (Recommended: keep, but rebuild its config merge first.)
5. **Managed library:** rewrite as a native-skill/MCP catalog projection, or leave as an explicit opt-in library? (Recommended: catalog/projection.)
6. **Temporal target:** prioritize stable 2.6.x, the dev channel, or both? (At minimum, have a compatibility test for both; the project currently trails dev-1500’s plugin manager and V2 semantics.)

## Sources

Project: [AGENTS.md](/home/sysadmin/Projects/oc-context-studio/AGENTS.md), [README.md](/home/sysadmin/Projects/oc-context-studio/README.md), [docs/DESIGN.md](/home/sysadmin/Projects/oc-context-studio/docs/DESIGN.md), [docs/PLAN.md](/home/sysadmin/Projects/oc-context-studio/docs/PLAN.md), [docs/PLUGINS.md](/home/sysadmin/Projects/oc-context-studio/docs/PLUGINS.md), [docs/AGENT_API.md](/home/sysadmin/Projects/oc-context-studio/docs/AGENT_API.md), and source modules under [crates/core/src](/home/sysadmin/Projects/oc-context-studio/crates/core/src).

OpenCode docs: [Agents](https://opencode.ai/docs/agents/), [Skills](https://opencode.ai/docs/skills/), [MCP servers](https://opencode.ai/docs/mcp-servers/), [Permissions](https://opencode.ai/docs/permissions/), [Policies](https://opencode.ai/docs/policies/), [Plugins](https://opencode.ai/docs/plugins/), [Building plugins](https://opencode.ai/docs/build/plugins/), [Config](https://opencode.ai/docs/config/).

Local state: `work` profile budget via `ocstudio-cli budget work`; global MCP definitions and plugin state read from `~/.config/opencode/opencode.jsonc` and `~/.config/ocstudio/plugin-state.json`; current server/tool counts from the OpenCode server log; `ocstudio-cli plugin status`.
