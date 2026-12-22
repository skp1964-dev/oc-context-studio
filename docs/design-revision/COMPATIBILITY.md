# OpenCode compatibility matrix (oc-context-studio)

> Dated snapshot: **2026-12-20**. Static counts and version facts below are
> evidence for design decisions, not specifications. Re-verify before acting
> (see `AGENTS.md` handover). Sources: local binary/CLI probes on this machine,
> `~/.config/opencode/opencode.jsonc`, and the official V2 plugin docs at
> `opencode.ai/docs/build/plugins/*` (anomalyco/opencode).

## 1. Target channels (owner-confirmed 2026-12-19)

Both, with contract tests for each:

| Channel | Version | Distribution | Installed here? |
| --- | --- | --- | --- |
| Stable V2 | **v2.6.4** (published 2026-12-18) | GitHub releases `anomalyco/opencode` (`v2.6.x` tags) | **Probed from a temp download** (2026-12-20); not installed system-wide |
| Dev | **0.0.0-dev-1500** | `opencode-dev` deb + dev CLI | Yes |

Note: npm `opencode-ai` `latest` is **1.19.6** — the V1 line. V2 stable is not
published as npm `latest`; do not assume `npm i opencode-ai` yields V2.

## 2. Installed surfaces on this machine (2026-12-19)

| Surface | Path | Reports |
| --- | --- | --- |
| Dev CLI | `/usr/share/opencode-dev/opencode-cli` (deb `opencode-dev 0.0.0~dev.1500`) | `opencode v0.0.0-dev-1500` |
| "Stable-channel" CLI | `~/.opencode/bin/opencode` (symlinked `~/.local/bin/opencode`) | `opencode v0.0.0-dev-1500` — updated 2026-12-19 20:28; the stable install location currently tracks dev |
| Desktop (Rust) | `/usr/bin/opencode-dev` | `opencode-rune 0.0.0-dev-1500 (dev)` |
| ocstudio | `~/.local/bin/ocs`, `/usr/bin/ocs` (legacy state file) | this repo |

Probing rule (safety incident history): run OpenCode binaries with
`env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD` and XDG redirects to temp dirs;
never from a DSH shell with `APPIMAGE` set.

## 3. Native management surfaces (dev-1500 CLI, probed)

- `opencode plugin` — `list` (`--builtin` includes built-in server plugins),
  `add <package>` ("npm registry or Git package specifier", writes global
  configuration), `check`, `update`, `remove`. `list` requires a reachable
  server (resolves server connection).
- `opencode mcp` — `list`, `add`, `auth`, `logout`. MCP definitions/auth are
  owned by native config + these commands; ocstudio must not grow a second
  MCP manager.
- Other relevant commands: `serve`, `run`, `session`, `api`, `models`,
  `stats`, `upgrade`/`update`, `uninstall`, `acp`, `debug`, `auth`, `reload`,
  `machine`, `pair`.

## 4. Plugin package format (official V2, docs + binary evidence)

One package, any combination of parts; every part's SDK comes from the single
`@opencode/plugin` dependency:

| Part | Export | Role |
| --- | --- | --- |
| Server | `.` or `./server` | tools, hooks, integrations, commands, agents; `Plugin.define({ id, setup(ctx) })`; `ctx` ≈ server client + transforms/registrations/options/storage; `ctx.app.version` for feature detection; `ctx.options` from config object form |
| TUI | `./tui` | terminal UI part (declares its own id) |
| GUI | `./gui-experimental` | `plugin.toml` manifest + `.js/.jsx/.ts/.tsx` source; **OpenCode Desktop** loads it |
| RPC | `./rpc` | typed contract shared by server part, GUI/TUI parts and clients |

Load paths:

- `.opencode/plugins/` loads automatically (local example directory).
- `plugins` array in global/project `opencode.json(c)`: npm specifier,
  `name@version`, local/absolute/`file://` path, or `{ package, options }`.
- Desktop additionally scans `~/.config/opencode/plugins`, `<data>/plugins`.
- **One entry loads every part.** Desktop loads GUI parts of plugins in the
  global or active local project config, asking for confirmation first.
- Local directory without `exports` falls back to file-name conventions:
  `server` (else `index`), `tui`, `rpc`, and root `plugin.toml` for GUI.

GUI-part facts (docs + `/usr/bin/opencode-dev` strings):

- Current GUI API target is **contract 1.22**; the API is marked experimental
  and may change between releases. The dev-1500 desktop binary contains
  contract strings for 1.0–1.22, so older manifests remain parseable.
- **Legacy Electron `.cjs` bundles built with `@opencode/plugin/gui` are no
  longer loaded** by the Rust desktop (logged warning, ignored). The old
  `plugins/desktop` Psychoscript copy (contract 1.14) is gone; the GUI part is
  now a `./gui-experimental` folder inside the package.
- Package installers validate the GUI part: binary string
  `pkg-conflict-plugin.toml is missing in ./gui-experimental directory`.
- `plugin.toml` is generated from `crates/opencode-plugin-spec/contract.json`
  upstream; observed manifest fields include `id version entry app os
  capabilities authors license store settings_search`. Privileged capabilities
  are default-deny and must be declared (`capabilities = [...]`).
- Desktop loads the folder directly (type stripping, JSX lowering); nothing to
  compile.

Server-part shape used by `plugins/ocstudio/src/server.js` (default export
`{ id, setup(ctx) }`) matches the V2 single-file convention and the user's
other auto-loaded plugins in `~/.config/opencode/plugins/` (`graphify.js`,
`herdr-agent-state.js`, `tokeneconomizer.ts`).

### Verified against dev-1500 (2026-12-20)

- A package directory in the `plugins` array with `exports` `./server`, `./rpc`
  and `./gui-experimental` loads; `/api/plugin` reports
  `features: { server: true, rpc: true, gui: true }`.
- The server part imports `@opencode/plugin/rpc` and registers RPC methods;
  `POST /api/rpc/ocstudio/<method>` with `{"input":{}}` returns
  `{"output":{"text":"..."}}`.
- `ctx.tool.list()` at call time (not during `setup`) includes MCP tools with
  `options.namespace` set to the server name — verified with a local MCP
  server. Plugin tool groups also carry namespaces (`browser`, `browser.cpu`,
  `automation`, `machine`, `opencode.session`, ...); core `opencode` namespaces
  are skipped by the inventory. This is the native tool snapshot used by
  `scan --native`.
- `ctx.skill.list()` returns `{location, data}` with the effective skills
  (roots, explicit sources, catalogs, MCP skills such as `<server>:<skill>` and
  embedded skills whose path is `skill://...`). The plugin's `snapshot` RPC
  returns both effective tools and skills in one call.
- `ctx.model.list()` returns model metadata (provider/id/name and
  `limit.context`/`limit.output`). The versioned snapshot RPC now returns
  `{version: 1, tools, skills, models}`; the CLI caches models in the native
  snapshot (version 4) and uses them for budget/doctor hints, `--window auto`
  and `compare`.
- `POST /api/session/:id/agent` switches a session to a profile agent; the
  session marker records `applied_agent`/`previous_agent` and unapply restores
  the previous agent. `scripts/agent-contract.sh` verifies this.
- `GET /api/experimental/session/:id/context/usage` returns prompt
  source (`live`/`estimated`), system/tool-definition parts, bucket breakdown
  (including Code Mode/skills/MCP), window/limits, cache and step usage. Both
  dev-1500 and stable v2.6.4 respond; `ocstudio-cli compare` consumes it.
- `ctx.tool.list()` exposes each tool's description and input schema. The
  plugin reports `description_chars`/`input_chars`, and native namespace
  groups use `chars/4` (floor 120) as a rough description+schema token cost.
- `/api/config` returns the effective config entries (`{type:"document", path?,
  info}` and directories) in precedence order, including policy statements.
  `scan --native` reads `policies`/`experimental.policies` from these entries
  (managed/Console-derived documents when exposed) and caches them so policy
  blocks are visible without relying only on local config files.
- The GUI manifest `./gui-experimental` → `gui/plugin.toml` is validated by the
  server's plugin loader. Actual on-screen loading still needs the desktop app
  and its approval step.
- `@opencode/plugin` on npm: `latest = 2.6.4`, `dev = 0.0.0-dev-1503` at probe
  time. `@opencode/ui` is supplied by the host for local plugins.
  **Re-checked 2026-12-22:** `latest = 2.6.6`, `dev = 0.0.0-dev-1564`; 2.6.6
  adds the `ctx.agent` domain (`transform` with an upserting `AgentEditor`,
  plus `reload`). The installed dev-1500 host already carries the
  `promise/agent` runtime module (see P2-PLAN W2).
- `opencode debug paths` shows config and data roots are separate; strict
  runtime isolates only the config dir, leaving the data-dir auth store
  available.
- Against **stable v2.6.4** (CLI from `opencode-linux-x64.tar.gz`, desktop from
  `opencode-desktop-linux-amd64.deb` extracted to `/tmp`, not installed): the
  CLI reports `opencode v2.6.4`, the desktop reports
  `opencode-rune 2.6.4 (stable)` and contains contract `1.22` strings, the
  `plugin` manager has the same subcommands, the package loads with
  `features: server,rpc,gui`, RPC `listProfiles` answers, and the versioned
  snapshot/agent/context probes pass. The same is true on dev-1500.
  `scripts/plugin-contract.sh`, `scripts/agent-contract.sh` and
  `scripts/context-contract.sh` automate these probes.

## 5. Local OpenCode state (post-P1 migration and npm switch, 2026-12-20)

- `~/.config/opencode/opencode.jsonc` top-level keys: `$schema`, `mcp`,
  `model`, `permissions`, `plugins`, `providers`, `tool_output`. `plugins`
  first contained the installed package
  `/home/sysadmin/.local/share/ocstudio/plugins/ocstudio`, and later the same
  day the published npm package `ocstudio-plugin` (native `opencode plugin`
  management, npm-cache install); both with
  `ocsBin: /home/sysadmin/.local/bin/ocstudio-cli`. `mcp.servers`: 37
  definitions, 34 disabled; the deprecated `ocstudio` MCP entry was removed.
  No `skills`/`policies`/`instructions` keys are present.
- The migration preserved everything else: comparing config backups showed
  plugin registration changed only `plugins`, and MCP removal changed only
  `mcp.servers.ocstudio`. Backups are under
  `~/.config/opencode/backups/mcp-remove-*` and `register-plugin-*`.
- Plugin state (`~/.config/ocstudio/plugin-state.json`) reports the plugin
  registered globally with the npm package/CLI; the stale `/usr/bin/ocs`
  value is gone. `plugin status` is clean (registered, contract 1.22);
  `plugin doctor` still probes the removed local package path and reports
  "package not found" there — cosmetic, the published-package GUI part is
  detected.
- Later the same day the registration was sanitized: the 0.1.0 `.deb` package
  (`dpkg -r oc-context-studio`) and the old local install directory
  (`~/.local/share/ocstudio/`) were removed, four stale pre-switch
  `unregister-plugin-*` backups were deleted, and the `work`/`lean` runtime
  configs were regenerated (`ocstudio-cli apply`). The npm entry is the only
  plugin registration left.
- The legacy studio library entry was cleared by `library project`; its backup
  is under `~/.config/ocstudio/library/backups/legacy-*`. No native snapshot
  cache was present. Pre-migration evidence: `opencode_console` supplied
  **25 app/client tools** and never appeared in `opencode.jsonc`; that fact was
  not re-probed after migration.
- Repo hygiene items are resolved for this install: stale plugin state cleared,
  legacy MCP removed, legacy library cleared. Interactive Desktop GUI-part
  display/approval is still open (see §7.3). The running service has been
  reloaded; `/api/plugin` reports `ocstudio` with `server/rpc/gui` features
  true, RPC `listProfiles` answers, and the runtime MCP list no longer contains
  `ocstudio`.

## 6. Compatibility matrix

| Aspect | Stable v2.6.4 | Dev-1500 (installed) | ocstudio implication |
| --- | --- | --- | --- |
| `opencode plugin` manager | **Confirmed** (same list/add/check/update/remove) | Confirmed: list/add/check/update/remove | Native `plugin add` becomes the user-facing install path; `ocstudio-cli plugin` maintenance commands shrink to a thin wrapper/deprecation |
| Plugin package parts (`.`/`./gui-experimental`/`./rpc`) | **Local package verified** with server/rpc/gui features; contract 1.22 target | **Local package verified** with server/rpc/gui features | One package serves both; npm publish later (owner decision) |
| GUI part loading | Desktop binary 2.6.4 contains contract 1.22; local manifest accepted, features.gui=true | Confirmed; **legacy Electron `.cjs`/`@opencode/plugin/gui` rejected**; manifest validated, features.gui=true | Implemented as `./gui-experimental`; separate Desktop bridge retired |
| `mcp.servers` + `disabled` | V2 documented shape | Confirmed shape in live config | Strict runtime already writes this shape; keep |
| Legacy direct `mcp` block | Deprecated path | Still parsed (fallback) | Keep fixtures/normalisation until user config migrates |
| MCP protocol | Advisory says native layer probes 2026-07-28 | **2026-07-28** (Code Mode/pooling supported) | ocstudio probes/serves 2026-07-28 (older versions negotiate); done 2026-12-20 |
| App/client MCP servers | Present with desktop | `opencode_console` = 25 tools, not in config | `scan --native` + plugin RPC `snapshot` merge namespace groups into a cached native snapshot; ordinary scans/apply/launch read the cache |
| Policies / Console hard bounds | Documented | Present (no local `policies` key today) | Local `policies` + `experimental.policies` parsed and marked `policy_denied`; Console delivery not visible locally |
| Explicit `skills` sources, MCP skills, autoinvoke | V2 documented | Supported natively | Explicit paths scanned, URLs warned; native snapshot covers MCP/catalog/embedded skills; advertised/autoinvoke budget applied |
| Session agent switch / markers | Confirmed by agent contract | Confirmed by agent contract | Native agent is the default profile application; overlay is explicit/experimental; unapply restores the previous agent |
| Native context usage / comparison | Confirmed (experimental endpoint) | Confirmed (experimental endpoint) | `compare` reports window, prompt system/tools, buckets, usage/cache and delta; failures are errors |
| Native model metadata | Confirmed via plugin snapshot | Confirmed via plugin snapshot | `scan --native` caches limits; `budget`/`doctor` hint; `profile set --window auto` adopts |
| Native-first skill/MCP onboarding | Channel-independent filesystem/config behavior | Channel-independent | Skills → native root; MCP → `config_edit`, disabled by default; legacy `library project` migrates with backups |
| Agent schema / policy behavior | Confirmed by agent contract | Confirmed by agent contract | Generated agent permissions include skill/autoinvoke/policy/subagent/server rules; policy-denied skills absent |

## 7. Open probes (before/while implementing P0)

1. Install or fetch **stable v2.6.4** in an isolated location (no overwrite of
   `~/.opencode/bin`) and probe: `plugin` manager, GUI contract version,
   config schema keys, MCP protocol version. Needed for the stable column
   above and for contract tests (advisory §7). **Done from temp downloads
   (2026-12-20).**
2. `opencode plugin list --builtin` against a running isolated server, to
   record built-in server plugin ids. **Done (2026-12-20, dev-1500).** The
   `plugin list` CLI needs a reachable server: point it with `--server
   http://127.0.0.1:<port>` + `OPENCODE_PASSWORD` (the password the server
   prints at startup), or run it with `--standalone` (private server, no
   background service). With an empty isolated config both `plugin list` and
   `plugin list --builtin` return **"No plugins found"** — dev-1500 exposes no
   built-in server plugin ids through this surface, so there is nothing to
   enumerate or guard against here. (Note: the DSH sandbox runs OpenCode under
   `bwrap --unshare-pid`, so a CLI that falls back to the managed background
   service collides with the host service on its fixed port; the isolated
   `--server`/`--standalone` forms avoid that and are the contract-test path.)
3. Verify Desktop GUI-part load + confirmation flow with a minimal local
   plugin directory (`plugins` array or `~/.config/opencode/plugins`), using
   a temp config. **Server-side manifest validation verified**; interactive
   desktop load/approval still open. Owner checklist (per
   opencode.ai/docs/plugins, fetched 2026-12-20):
   - The real installation is registered in the global `opencode.jsonc`
     `plugins` array, which Desktop loads for GUI parts without per-project
     approval (project-level entries are loaded only after trust approval).
   - In OpenCode Desktop: **Settings > Extensions > Plugins** (with the
     app's own server selected) — `ocstudio` should be listed. The plugin
     switch toggles only the Desktop UI; use **Reload** after a load failure.
   - Confirm the ocstudio panel/commands appear and RPC works from the GUI;
     record the outcome here.
4. Locate OpenCode auth/credential storage (data dir vs config dir) to decide
   the strict-mode credential strategy (P0.4) without copying secrets.
   **Resolved:** config/data are separate roots; strict runtime strips literal
   credentials and keeps references/the data-dir auth store.

## 8. Legacy direct `mcp` block migration plan

- The scanner keeps reading both `mcp.servers` (current) and direct
  `mcp.<name>` entries (legacy), marking the latter `legacy` and warning in
  `doctor`. Both shapes normalise into the same inventory `Server` rows.
- ocstudio never rewrites the user's global MCP configuration implicitly.
  Explicit onboarding, `mcp enable/disable/remove`, `library project` and
  compatibility `mcp export` write `mcp.servers` through the validated,
  backed-up `config_edit` path. Migration is still a user/native action for
  legacy direct entries: move `mcp.<name>` entries under
  `mcp.servers.<name>` (V2 shape) with `disabled` where appropriate.
- Native onboarding writes the `mcp.servers` shape through the
  comment-preserving `config_edit` path.
- Keep the legacy fixtures/tests until the user's config has no direct `mcp*`
  entries; the doctor warning is the signal to migrate.
