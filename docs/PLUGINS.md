# Plugin integration

> Last verified: **2026-12-20** against OpenCode dev `0.0.0-dev-1500`
> (`opencode-cli` and the Rust desktop `/usr/bin/opencode-dev`). Stable target is
> 2.6.x; the packaging facts are in `docs/design-revision/COMPATIBILITY.md`.
> Read `DESIGN.md` first for the core architecture.

Status: **P0 consolidated package implemented** — one package carries the server,
RPC and Desktop GUI parts. The user-facing management path is the native
`plugins` array / `opencode plugin` CLI. The standalone `ocstudio` GUI and
`ocstudio-cli` remain the deep authoring, budget and doctor tools.

## 1. One package (`plugins/ocstudio/`)

```text
plugins/ocstudio/
  package.json          name: ocstudio-plugin; exports below; dependency @opencode/plugin
  src/server.js         `.` / `./server`  — Plugin.define shape { id, setup(ctx) }
  src/rpc.js            `./rpc`           — typed Rpc.define contract
  gui/plugin.toml       `./gui-experimental` — Desktop manifest (contract 1.22)
  gui/init.js           window half: CommonJS require("@opencode/plugin"), "@opencode/ui"
  README.md
```

Package skeleton:

```json
{
  "name": "ocstudio-plugin",
  "version": "0.1.0",
  "type": "module",
  "exports": {
    ".": "./src/server.js",
    "./server": "./src/server.js",
    "./rpc": "./src/rpc.js",
    "./gui-experimental": "./gui/plugin.toml"
  },
  "files": ["src", "gui", "README.md"],
  "dependencies": { "@opencode/plugin": "latest" }
}
```

OpenCode has four plugin parts, all optional and loaded from one entry: server
(`.` or `./server`), TUI (`./tui`), GUI (`./gui-experimental` pointing at
`plugin.toml`) and RPC (`./rpc`). The GUI part must resolve to a file named
`plugin.toml`; a local directory without `exports` falls back to root
`plugin.toml` and `server`/`index` names. Every part's SDK comes from the single
`@opencode/plugin` dependency; the host also supplies `@opencode/plugin` and
`@opencode/ui` when loading a local directory (verified with dev-1500).

### Options

```jsonc
{
  "plugins": [
    {
      "package": "/absolute/path/to/plugins/ocstudio",
      "options": { "ocsBin": "/home/me/.local/bin/ocstudio-cli", "agentTools": true }
    }
  ]
}
```

- `ocsBin` — CLI path (fallback: `OCSTUDIO_CLI_BIN`, legacy `OCSTUDIO_BIN`, PATH).
- `agentTools: true` — opt into the read-only `ocstudio_*` agent tools (below).
  Off by default; no mutating agent tool exists in the package.

## 2. Loading and management

- **Local path now, npm later** (owner decision 2026-12-20): register the package
  directory in the native `plugins` array. Once published, native
  `opencode plugin add ocstudio-plugin` and `opencode plugin check/update/remove`
  manage it. The native manager handles npm/Git specs; it does not add local
  paths, which are configured directly.
- **One entry loads every part.** The desktop loads GUI parts from the global or
  active project `opencode.json(c)` after approval and lists them in
  Settings → Extensions → Plugins. Turning a plugin's switch off disables only
  its desktop UI; adding `"-ocstudio"` to `plugins` disables the whole plugin.
- `ocstudio-cli plugin register-opencode [--scope global|project] [--package SPEC]`
  is a compatibility shim that writes the same object-form local entry through
  `config_edit` (validated, backed up, atomic). `plugin unregister-opencode`
  removes only entries that belong to this package.
- `plugin register-desktop` / `unregister-desktop` (and the `*-rune` aliases) are
  deprecated shims: they register/remove the same unified entry. There is no
  separate desktop copy any more.
- `ocstudio-cli plugin status` derives registration from the real config, marks
  our entries, and reports the GUI part (`gui/plugin.toml`, contract) when the
  package directory is local. `plugin doctor` validates the package layout.
- `~/.config/ocstudio/plugin-state.json` is legacy state. New code does not rely
  on it for registration; it is kept for old installations and is cleared on
  unregister.

## 3. Surfaces

| Surface | What it does |
| --- | --- |
| Composer command `/ocstudio` | Runs `profile list` and delivers the text to the current session. Read-only. |
| RPC `ocstudio.*` | `listProfiles`, `showProfile`, `budget`, `doctor`, `applyProfile`, `revertProfile`, `registerProfileAgent`, `switchSessionAgent`, `status`, `tools`, `skills`, `snapshot`. Every method returns `{ text }`; failures use the declared `failed` error. `snapshot` returns JSON `{ version: 1, tools, skills, models }` (model metadata includes provider/id/name/context/output limits) and is the single versioned native-snapshot contract. |
| Desktop GUI | Context Studio panel (profile list, Budget, Register, Apply, Refresh) and commands "Profiles and budget" + "Doctor". Calls the RPC through `Server.RpcAsync("ocstudio", ...)`. |
| Agent tools (opt-in) | `ocstudio_scan`, `ocstudio_doctor`, `ocstudio_profile_list`, `ocstudio_profile_show`, `ocstudio_budget`, `ocstudio_skill_list`, `ocstudio_mcp_list`, `ocstudio_models_list`. Read-only only; registered when `agentTools: true`. |

RPC registration uses `import { Rpc } from "@opencode/plugin/rpc"` and
`ctx.rpc.register(Ocstudio, handlers)`; the GUI needs `capabilities =
["server-rpc"]` and calls `Server.RpcAsync`. HTTP clients can call a method at
`/api/rpc/ocstudio/<method>` with `{"input":{...}}` when the plugin is loaded.
The `tools` method returns JSON of
`{ id, name, namespace, description_chars, input_chars }` from
`ctx.tool.list()` at call time, so it includes MCP/app/plugin tools that are
connected later than plugin setup. Native namespace groups use those sizes for
a rough description+schema token estimate. The `skills` method returns the effective
native skill list from `ctx.skill.list()` (roots, explicit sources, catalogs,
MCP skills `<server>:<skill>` and embedded `skill://` skills). `snapshot`
returns both in one `{ tools, skills }` object.
`ocstudio-cli scan --native` calls `snapshot` through `opencode api`, merges
unknown tool namespace groups (app/client MCP servers and plugin tools; core
`opencode`/`opencode.*` groups are skipped) into the inventory, and caches the
result at `~/.config/ocstudio/native-snapshot.json` (0600, 7-day TTL). It also
reads effective `/api/config` policy documents so managed/Console-derived
policy statements (when exposed) are cached with the snapshot.
Ordinary scans merge that cache, so `apply`/`launch` rule generation covers
native-only resources without an RPC call on every invocation.

The server part never registers an agent tool unless `agentTools: true`, and
never registers a mutating tool. It shells out asynchronously (`execFile`) with
the plugin's location as cwd.

## 4. Desktop GUI details

`gui/plugin.toml`:

```toml
#:schema ../node_modules/@opencode/plugin/gui-experimental/plugin.schema.json
id = "ocstudio"
name = "OC Context Studio"
version = "0.1.0"
contract = "1.22"
entry = "init.js"
description = "Inspect context profiles, budgets and doctor findings from OpenCode Desktop."
capabilities = ["server-rpc"]
```

- Current GUI API target is **contract 1.22**; it is experimental. The
  dev-1500 desktop binary accepts contracts 1.0–1.22.
- Window half for this package is CommonJS `.js`: `require("@opencode/plugin")`,
  `require("@opencode/ui")`, `plugin.defineWindow`, `ctx.AddCommand`,
  `ctx.AddPanel`, `ctx.CreateSignal`, `view.Memo`, `view.Handler`. TypeScript/TSX
  and ESM are also supported by the host but are not needed here.
- **Legacy Electron `.cjs` bundles built with `@opencode/plugin/gui` are no
  longer loaded.** The old `plugins/desktop` Psychoscript copy path is gone.
- The server validates the `./gui-experimental` manifest and reports
  `features.gui: true` in `/api/plugin`; actual on-screen loading requires the
  desktop app and its approval step.

## 5. Legacy MCP management server

The 22-tool `ocstudio` MCP stdio server is **compatibility-only**:

- `ocstudio-cli mcp serve` now serves **read-only tools by default**.
  `--allow-mutations` restores the legacy 22-tool surface; `--read-only` is
  accepted for compatibility.
- Profile presets no longer select the `ocstudio` server
  (`inventory::LEGACY_SELF_MCP`), even when it is enabled globally. Selecting it
  explicitly still works for legacy setups; `doctor` warns that it is
  deprecated. Normal profiles should use the plugin.
- The server stays for clients that cannot load an OpenCode plugin. It is not
  the primary integration.

## 6. Host compatibility and probes

See `docs/design-revision/COMPATIBILITY.md` for the dated matrix. Facts verified
on dev-1500:

- A local directory in the `plugins` array loads with plain
  `export default { id, setup(ctx) }`.
- `@opencode/plugin/rpc` and `@opencode/ui` resolve for local plugins.
- `/api/plugin` lists `id`, `source`, `features` (`server`, `rpc`, `gui`) and
  `state`; activation is asynchronous (the first request can return an empty
  list — poll).
- `@opencode/plugin` on npm is at 2.6.4 (latest) / dev-1503 at the time of the
  probe.

Probing recipe (safe: temp XDG dirs, never the real desktop):

```sh
export XDG_CONFIG_HOME=/tmp/ocprobe-config XDG_DATA_HOME=/tmp/ocprobe-data \
       XDG_STATE_HOME=/tmp/ocprobe-state XDG_CACHE_HOME=/tmp/ocprobe-cache
# write $XDG_CONFIG_HOME/opencode/opencode.jsonc with the plugins entry
env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD /usr/share/opencode-dev/opencode-cli \
  serve --hostname 127.0.0.1 --port 4097 --print-logs
# read the printed password, then:
curl -s -u "opencode:$PASSWORD" http://127.0.0.1:4097/api/plugin
```

`opencode plugin` needs a reachable server; `--standalone` runs the request
against a private server. The same contract probe passes against a temp
download of stable v2.6.4 (`opencode v2.6.4`, desktop
`opencode-rune 2.6.4 (stable)` with contract 1.22 strings):

```sh
scripts/plugin-contract.sh /usr/share/opencode-dev/opencode-cli dev-1500
scripts/plugin-contract.sh /tmp/opencode-2.6.4/opencode 2.6.4
```

## 7. Security and authority

- For profile launches, the **strict runtime now preserves global plugins**,
  including this package; it is no longer hidden by `OPENCODE_CONFIG_DIR`.
- The plugin is a normal native plugin: it can add commands, RPC and read-only
  tools. It never registers mutating agent tools, and the MCP compatibility
  server defaults to read-only.
- Registration edits go through the validated, comment-preserving
  `config_edit` path (`plugins` array only). Normal apply and onboarding never
  write the global config.
- Literal provider credentials are stripped from strict runtime configs; the
  native auth store and `{env:...}` references are the credential source
  (owner decision, see `docs/design-revision/P0-DECISIONS.md`).

## 8. Intentional non-goals for now

- A sidecar `ocstudio-cli serve` daemon or FFI bridge.
- A TUI part; the composer command covers terminal clients.
- The old Electron `gui-experimental` host and Psychoscript registry.
- Publish infrastructure (npm) until the package stabilises; local-path loading
  is the supported development path.
- Any mutating agent tool or always-on tool surface.

See `docs/design-revision/P0-DECISIONS.md` for the decision log and the
remaining P0 work.
