# Plugin surfaces

Status: **implemented (phase 1)** — the `ocstudio-cli plugin` maintenance CLI and both JS
packages (`plugins/opencode`, `plugins/desktop`) ship and register against the host.
Still planned: the RPC bridge, the `ocstudio-cli serve` daemon, and `gui-experimental`.
Read `DESIGN.md` first for the core architecture.

This document proposes structuring oc-context-studio around three
user-facing surfaces that share one backend, plus a maintenance CLI:

1. **Standalone GUI** — the existing `ocstudio` binary (egui).
2. **OpenCode plugin** — a JS package loaded by the OpenCode server
   (`anomalyco/opencode`), optionally with an Electron-Desktop GUI part.
3. **opencode-desktop plugin** — a Psychoscript JS plugin for the Rust-based
   OpenCode Desktop client (`anomalyco/opencode-desktop`).

All three reach the same Rust backend (`ocstudio-core`) through the `ocstudio-cli`
CLI. This doc records the host capabilities we verified, the bridge
options and their trade-offs, the recommended phasing, and the `ocstudio-cli plugin`
maintenance commands.

## 1. Goals and non-goals

Goals:

- One shared backend; no duplicated profile/inventory logic.
- Plugin surfaces stay thin: translate user intent into `ocstudio-cli` calls, render
  results.
- Registering/removing plugin components is an explicit, auditable CLI action.

Non-goals (for now):

- Remote OpenCode servers (profiles describe a *local* machine; see §6).
- The Electron-Desktop `gui-experimental` part (experimental upstream, and
  Desktop has no host for it — issue anomalyco/opencode-desktop#1633).
- Native FFI bindings (napi-rs): would only work for the OpenCode plugin,
  not the sandboxed Desktop JS runtime.

## 2. Current state

Workspace members: `crates/core` (`ocstudio-core`, GUI-free library),
`crates/cli` (`ocstudio-cli`, clap derive), `crates/gui` (`ocstudio`, egui 0.31).
The CLI already follows "human output by default, `--json` mirrors structs".
Relevant invariants: 3 (apply never writes the global `opencode.jsonc`),
6 (profile JSON is user data, `serde(default)`), 9 (library-only onboarding),
12 (global export goes through `config_edit`: validate, back up, atomic).
`DESIGN.md` notes that runtime configs strip `plugin`/`plugins` and that
`inherit_plugins` is roadmap item 1.

## 3. Target layout

```text
crates/
  core/            # unchanged shared backend: inventory, measure, models,
                   # library, config_edit, profile, apply, doctor
  cli/             # `ocstudio-cli` — control plane (+ new `plugin` commands)
  gui/             # `ocstudio` — standalone GUI, unchanged
plugins/
  opencode/        # NEW: JS package (server part; gui-experimental later)
  desktop/         # NEW: plugin.toml + Psychoscript JS (contract 1.x)
```

The plugin surfaces are JS, not Rust binaries; they are not workspace
members. The shared backend stays `ocstudio-core`, reached from JS via the
`ocstudio-cli` CLI (see §5).

## 4. Verified host capabilities (2026-12)

### OpenCode plugin (server part)

- Package parts: `.`/`./server` (server), `./tui` (terminal UI),
  `./gui-experimental` (Electron Desktop).
- `Plugin.define({ id, setup(ctx) })`; `setup` may return a cleanup function
  that runs on unload.
- `ctx` is essentially an OpenCode server client plus plugin-only methods:
  transforms (`ctx.provider.transform`, `ctx.model.transform`, …), runtime
  hooks, registrations, `ctx.storage`, `ctx.options`, `ctx.location`,
  `ctx.app.version`.
- Config form (v2.5.x docs) in `opencode.json(c)`:

```jsonc
{ "plugins": [ { "package": "./plugins/company", "options": { "strict": true } } ] }
```

- The server part runs inside the server process, so it has full JS
  capabilities (child_process, fetch).

### opencode-desktop plugin

- Format: folder with `plugin.toml` + CommonJS JS ("Psychoscript") targeting
  `opencode-plugin-spec` (`contract.json`). Contract is at 1.19; 1.x is
  additive. `entry` defaults to `init.js` (window half); optional `app.js`
  (app half, once per process).
- Load paths: embedded built-ins; from disk via `--plugin-dir <path>`,
  `<config>/plugins-override`, or `<data>/plugins`.
- Relevant services (contract 1.19):
  - `Process.Spawn` / `Process.RunAsync` — host-supervised child processes;
    a program that cannot start still returns a handle whose `Exited` fires
    with the error. `BeforeQuit` + `detached` exist for cleanup.
  - `Http.FetchAsync` — HTTP off the UI thread.
  - `Server.RequestAsync` / `Server.Resource` / `Server.OnEvent` — to the
    window's server; `options.server` targets any connected server; a `local:`
    prefix goes to the app's own server.
  - `Server.RpcAsync(rpcId, method, input)` — `POST /api/rpc/<rpcId>/<method>`;
    calls a *server plugin* RPC method (since contract 1.15).
  - `Server.IsLocal()` / `Server.CanWrite()` — locality and write permission.
  - `Workspace.ReadFileAsync` — confined to the active workspace, 32 MiB cap.
  - Contributions: commands, panels, pills, toasts, dialogs, menu, layout,
    tabs; `Contracts.Provide/Use` shares values between halves.

## 5. Bridge options and trade-offs

The backend is Rust (`ocstudio-core`); both plugin surfaces are JS. How JS
reaches it:

| Option | OpenCode plugin | Desktop plugin | Pros | Cons |
|---|---|---|---|---|
| A. Shell out to `ocstudio-cli --json` | `child_process` (server process) | `Process.RunAsync` | Simplest; reuses CLI JSON; stateless; failures visible (exit code + stderr) | Spawn cost per call; cold caches; PATH discovery trap (§7) |
| B. Sidecar daemon (`ocstudio-cli serve`) | `fetch` to localhost | `Http.FetchAsync`; app half can supervise daemon (`Process` + `BeforeQuit`) | Warm measure/model caches; fast repeated calls; streaming | Lifecycle (ports, orphans, stale versions); protocol versioning |
| C. RPC bridge | server plugin exposes `rpcId` + methods | `Server.RpcAsync` | No local binary needed on the Desktop side; one install serves both | Couples Desktop to the server plugin; remote-server caveat; needs feature detection |
| D. FFI (napi-rs) | N-API addon under Bun | not possible (sandboxed JS) | Direct core calls | Desktop incompatible; build complexity |

Decision factors:

1. **Locality.** Profiles describe the machine OpenCode's config lives on.
   The OpenCode server plugin runs where the server runs; Desktop's `Process`
   always runs on the client machine. Both are right for the local-server
   case; for remote servers neither can write the user's local config (§6).
2. **Latency.** `profile list/show`, `budget`, `doctor` are cheap (<100 ms);
   spawn overhead is acceptable. `measure` (network probes, up to 30 s) and
   full `scan` are not — keep them CLI/GUI-first, or move to the daemon in
   phase 2.
3. **Lifecycle.** Shell-out has none. A daemon needs supervision: the Desktop
   app half can spawn detached and clean up on `BeforeQuit`; the OpenCode
   plugin's `setup`/cleanup can do the same.
4. **Versioning.** Shell-out couples plugin JS to CLI JSON — version it with
   a handshake command (§8). The daemon couples an HTTP protocol; the RPC
   bridge couples method names across two plugins.
5. **Failure UX.** Shell-out maps cleanly to toasts ("ocstudio-cli not found at …;
   run `ocstudio-cli plugin register-desktop`"). The daemon adds connection-retry logic;
   the RPC bridge needs graceful degradation when the server plugin is
   absent.

**Recommendation.** Phase 1 = A (shell-out) on both surfaces. Phase 2 = B as
an optional accelerator (`ocstudio-cli serve`); plugins detect a live daemon (lockfile
in the state dir) and fall back to A. C stays an optional Desktop-side
optimization once the server plugin exists (feature-detect via `RpcAsync`
errors). D is rejected.

## 6. Scope: local servers only

`ocstudio-cli apply` writes runtime configs and agent files under the *local*
`~/.config`. A plugin attached to a remote OpenCode server cannot do that
remotely. Expected behavior:

- Desktop: gate profile-mutating commands on `Server.IsLocal()`; inventory and
  budget reads describe the client machine and may still run.
- OpenCode plugin: consult `ctx.location`; document that profile tools
  target the machine hosting the server.

## 7. Binary discovery

Desktop-launched apps get a restricted PATH; `ocstudio-cli` installed via
`make install` (`~/.local/bin`) may not resolve from a plugin. Mitigations,
in order:

1. `ocstudio-cli plugin register-*` records the absolute `ocstudio-cli` path in the state file
   (§8); plugins read it and pass it explicitly.
2. `OCSTUDIO_CLI_BIN` env override (`OCSTUDIO_BIN` remains a legacy fallback).
3. Packaging installs `ocstudio-cli` at a known path (`/usr/bin` via the .deb).
4. The OpenCode plugin caches the resolved path in `ctx.storage` after the
   first successful run.

## 8. State file and handshake

`~/.config/ocstudio/plugin-state.json` (new fields via `serde(default)`,
invariant 6). Its `rune` field is retained for compatibility with existing state files:

```json
{
  "version": 1,
  "ocs_bin": "/home/user/.local/bin/ocstudio-cli",
  "opencode": {
    "registered": true,
    "scope": "global",
    "package": "/usr/share/ocstudio/plugins/opencode",
    "options": { "ocsBin": "/home/user/.local/bin/ocstudio-cli" }
  },
  "rune": {
    "registered": true,
    "dir": "/home/user/.config/ocstudio/runtime/desktop-plugins/ocstudio",
    "contract_min": "1.14"
  }
}
```

The persisted `ocs_bin` and plugin-option `ocsBin` field names stay unchanged
for compatibility; they now contain the `ocstudio-cli` executable path.

`ocstudio-cli plugin-handshake --json` returns `{ "version", "commands" }` so plugins
fail loudly on schema drift instead of misparsing.

## 9. `ocstudio-cli plugin` maintenance commands

New `Plugin` variant in the `Cmd` enum (human output by default, `--json`):

- `ocstudio-cli plugin status` — registered entries in global `opencode.json(c)`
  (parsed via json5), Desktop plugin dirs, resolved `ocstudio-cli` path, contract pin.
- `ocstudio-cli plugin register-opencode [--scope global|project] [--package SPEC]` —
  writes the object-form entry into `opencode.json(c)` **through
  `config_edit`** (comment-preserving, json5-validated, backed up, atomic —
  invariants 3/12). Refuses to clobber a foreign entry with the same id.
- `ocstudio-cli plugin unregister-opencode` — removes only entries recorded in the
  state file.
- `ocstudio-cli plugin register-desktop [--dir PATH]` — copies/links the plugin folder
  into `~/.config/ocstudio/runtime/desktop-plugins/ocstudio` by default; prints the
  `--plugin-dir` invocation as an alternative.
- `ocstudio-cli plugin unregister-desktop` — removes the recorded folder.
- `ocstudio-cli plugin doctor` — validates `plugin.toml`, the contract pin, `ocstudio-cli`
  discoverability from the host's perspective, state-file consistency.

The former `register-rune` and `unregister-rune` commands remain accepted
as aliases. The serialized state field `rune` is retained for compatibility.

Invariant tension resolved: invariant 3 forbids *apply* from writing the
global config; an explicit `register-opencode` is the same category as global
export (invariant 12) — user-initiated, validated, backed up, and it must
never disturb existing entries.

## 10. Package sketches

### plugins/opencode

```text
plugins/opencode/
  package.json    # name: ocstudio-plugin; server part
  src/index.ts    # Plugin.define: tools + commands
```

Server-part tools (phase 1): `ocs_profile_list`, `ocs_profile_show`,
`ocs_budget`, `ocs_apply_profile`, `ocs_doctor` — each shells out to `ocstudio-cli`
with the resolved binary and `--json`.

### plugins/desktop

```text
plugins/desktop/
  plugin.toml     # id = "ocstudio", contract = "1.14"
  init.js         # window half: commands, panel, toasts
  app.js          # (phase 2) daemon lifecycle
```

Window half: an `/ocstudio` command group, a profile picker panel, budget
toasts; every action is `Process.RunAsync({ program: ocsBin, args: [...] })`.

## 11. Interaction with profile isolation

Runtime configs strip `plugin`/`plugins` (DESIGN.md), so a globally
registered ocstudio plugin is **not** active inside profile-isolated
launches until `inherit_plugins` (roadmap item 1) lands. Document this; do
not silently change the stripping behaviour.

## 12. Packaging and CI

- debian: install plugin folders under `/usr/share/ocstudio/plugins/...`;
  `ocstudio-cli plugin register-*` points at them.
- CI: `node --check` (or tsc) for the OpenCode plugin; optional manual Desktop
  smoke test with `--plugin-dir` pointing at `plugins/desktop`.

## 13. Testing checklist additions

```sh
OCSTUDIO_HOME=/tmp/ocstudio-test ./target/release/ocstudio-cli plugin status --json
OCSTUDIO_HOME=/tmp/ocstudio-test ./target/release/ocstudio-cli plugin register-opencode  # fake OPENCODE_CONFIG_DIR
# ... unregister, doctor; verify backup creation and idempotent unregister
```

## 14. Launching the plugin UI (UX contract)

Requirement: every surface has an obvious, discoverable way to open the
studio UI. Verified against the host APIs (Desktop contract 1.19, opencode
v2.5.x).

### Desktop plugin (`plugins/desktop`)

Window half (`init.js`):

- `ctx.AddCommand` — `id: "open"`, `title: "OC Context Studio"`,
  `group: "OC Studio"`, `keywords`, `bind` (e.g. `"mod+shift+o"`),
  `slash: { name: "ocstudio" }`. Published as `<plugin>.<id>`, runnable from
  the command palette (`Commands.Run`) and as a slash command.
- `ctx.AddPanel` — `id: "studio"`, `title: "Context Studio"`,
  `launcher: true` (offered in the + menu and the New tab view); renders the
  profile list / budget view.
- `ctx.AddDialog` — `id: "apply"`, opened with `Dialog.Open`: the
  apply-profile flow (picker → confirm → result toast).
- Optional `ctx.AddComposerPill` — a composer-row pill (the pattern the
  prompt-enhancer port used).

App half (`app.js`, phase 2): `ctx.AddMenubarItem` — app-menu entry
("OC Context Studio…") with an optional accelerator; later also the daemon
lifecycle.

Discoverability checklist: slash command, palette command (group + keywords),
keybind, launcher panel, menubar item. `ocstudio-cli plugin register-desktop` prints the
hint: "Restart Desktop, then run `/ocstudio`."

### OpenCode plugin (`plugins/opencode`)

Server part (`src/index.ts`) — works in the TUI and Desktop clients:

- `ctx.command.transform` — register command `ocstudio`
  (`CommandDefinition { name, description?, execute }`; the invocation gets
  `sessionID`, `prompt`, `delivery: "steer" | "queue"`). Phase-1 behaviour:
  run `ocstudio-cli` and deliver the answer (e.g. re-prompt with the report text, as
  the docs' security-review example does).
- `ctx.tool.transform` — namespace `ocstudio` + tools (`profile_list`,
  `profile_show`, `budget`, `apply_profile`, `doctor`) with JSON-schema
  inputs; executors honour `context.signal` and report via
  `context.progress`.
- RPC surface for GUIs: expose an `ocstudio` rpcId with `open` / `list` /
  `apply` methods. The Electron GUI part calls it via `ctx.client.rpc(...)`,
  Desktop calls the same methods via `Server.RpcAsync` (contract ≥ 1.15). One
  backend contract, two desktops. (Exact server-side RPC registration shape:
  verify against the `@opencode/plugin` SDK — §16 Q7.)

GUI part (`./gui-experimental`, later) — `@opencode/plugin/gui`, explicitly
experimental: `setup` (per window) adds a `Command`
(`{ id: "open", title, run: () => ctx.client.rpc(...).open({}) }`), panels,
and settings pages; `main` (Electron main process) adds native menu items.
i18n via `ctx.t`. One npm package ships server + gui (+ optional `./tui`).

Fallback with no GUI: `/ocstudio` still answers with text (profile list,
budget) in TUI/CLI clients.

### Standalone surfaces

- GUI: the existing `ocstudio` binary.
- Optional convenience: `ocstudio-cli ui` launching the GUI binary (sibling of `ocstudio-cli`,
  `OCSTUDIO_GUI` override, or PATH) — §16 Q8.
## 15. Design reflection and refactoring

Reflection on the current codebase (measured 2026-12) and what should change
to support the three surfaces.

### Codebase

1. **`crates/cli/src/main.rs` (787 lines) — extract operations.** `run()`
   carries ~380 lines of inline command logic. Move the operations into
   `ocstudio-core::ops` as typed functions returning serialisable structs;
   `main.rs` keeps clap parsing, completions, and printing. Then the CLI,
   the GUI, and the future `ocstudio-cli serve` (phase 2) share one implementation,
   and the logic becomes testable (the cli crate currently has 0 tests).
2. **Duplicate `--header K=V` parsing.** `cli::kv()` and `gui::parse_kv()`
   implement the same parse. Move one tested implementation into core.
3. **`config_edit.rs` is MCP-specific.** Plugin registration must edit the
   `plugins` array (string and object forms). Generalise the walker to named
   targets (`mcp.servers.<name>`, `plugins[]`) keeping the comment-preserving
   guarantees; extend the tests. Trap stands: fix the walker, never fall
   back to `serde_json`.
4. **Versioned JSON contract.** Put the canonical output structs
   (scan/budget/profile summaries) in core with `serde(default)`; add
   `ocstudio-cli plugin-handshake --json`. CLI, GUI, and plugins consume one
   definition instead of three informal ones.
5. **`crates/gui/src/main.rs` (1955 lines, single file).** Split into
   modules (app state, tabs, onboarding, measurement, views) — valuable but
   independent of the plugin work; do it as its own change (GUI traps:
   borrow checker, repaint discipline).
6. **`doctor.rs` has no tests.** It will grow plugin checks
   (`ocstudio-cli plugin doctor`); add coverage then.

### Proposal self-critique

- **Shell-out chattiness.** Desktop's `Process.RunAsync` spawns per call — fine
  for user-initiated actions; never poll. For session-driven refresh use
  `Server.OnEvent` / `Server.Resource` (cached) instead of repeated `ocstudio-cli`
  calls.
- **Contract pinning principle.** Pin the minimum contract of the features
  used: commands/panels/toasts/menubar exist early; pin `1.14` only if the
  Composer draft APIs (write-back, undo) are used. Decide per feature, not
  globally.
- **Electron GUI discovery.** The GUI docs show window commands calling the
  server plugin's RPC (`ctx.client.rpc(Acme).open({})`) — confirming the
  recommended shape: a thin UI over one server-side contract, which is also
  exactly Desktop's `Server.RpcAsync` bridge. Option C is therefore not just a
  Desktop optimisation; it is the natural Desktop architecture too.
- **`gui-experimental` is explicitly experimental** ("may change between
  releases") — ship the server part first; the GUI part later, same package.
- **Plugin config forms.** Both `"plugins": ["pkg"]` (string) and
  `{ "package": ..., "options": {...} }` (object) appear in the v2.5.x docs.
  `register-opencode` should write the object form when passing options
  (e.g. `ocsBin`), else the string form.
- **OCSTUDIO_HOME vs real config.** `register-opencode` targets the *real*
  global config (`dirs::config_dir()`) even under `OCSTUDIO_HOME` (precedent:
  invariant 10). Testing needs a `--config <path>` override or `--dry-run`;
  `plugin-state.json` stays under `OCSTUDIO_HOME` but records absolute
  target paths.
## 16. Open questions

1. Enforcement hooks: should the server plugin intercept tool calls to
   enforce a profile's permission order (invariant 1), or stay read-only?
2. Daemon protocol: plain HTTP/JSON vs JSON-RPC; port discovery via
   lockfile?
3. Distribution: npm publish (`ocstudio-plugin`) vs local-path package spec?
4. Minimum Desktop contract: 1.14 (Composer draft APIs) or lower?
5. TUI part (`./tui`) for the OpenCode plugin — worth it?
6. Electron `gui-experimental` part later, once stable upstream?
7. Server-side RPC registration shape for the GUI/Desktop contract (GUI docs
   show `ctx.client.rpc`; verify against the `@opencode/plugin` SDK).
8. `ocstudio-cli ui` convenience launcher — yes or no?
