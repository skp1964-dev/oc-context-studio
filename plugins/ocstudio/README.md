# ocstudio-plugin

One OpenCode plugin package for OC Context Studio: server commands and RPC,
an optional read-only tool set, and the Desktop GUI panel.

## Load it

Local path (current, owner decision 2026-12-20):

```jsonc
{
  "plugins": [
    {
      "package": "/path/to/oc-context-studio/plugins/ocstudio",
      "options": { "ocsBin": "/home/you/.local/bin/ocstudio-cli" }
    }
  ]
}
```

When published, the same package is installed with native management:

```sh
opencode plugin add ocstudio-plugin
```

One `plugins` entry loads every part: the server part, the RPC contract and the
Desktop `./gui-experimental` part. Desktop asks for approval the first time and
lists the plugin under Settings → Extensions → Plugins.

Options:

- `ocsBin` — path to `ocstudio-cli` (default: `OCSTUDIO_CLI_BIN`,
  `OCSTUDIO_BIN`, then PATH).
- `agentTools: true` — register the read-only `ocstudio_*` tools for the model.
  Off by default. No mutating agent tool exists.

## Parts

| Export | Role |
| --- | --- |
| `.` / `./server` | `/ocstudio` composer command, typed RPC implementation, optional read-only tools |
| `./rpc` | RPC contract: `listProfiles`, `showProfile`, `budget`, `doctor`, `applyProfile`, `revertProfile`, `registerProfileAgent`, `switchSessionAgent`, `status`, `tools`, `skills`, `snapshot` |
| `./gui-experimental` | `gui/plugin.toml` + `gui/init.js` for OpenCode Desktop (contract 1.22, `server-rpc` capability) |

The GUI panel lists profiles, shows a profile's budget, and can apply a profile.
All data comes from the server part's RPC; the GUI never shell-outs itself.
CLI-backed RPC methods use async child processes; tools/skills/model snapshots
are read natively from the plugin context and are versioned as
`{ version: 1, tools, skills, models }`.

## Requirements

- OpenCode V2 server with native plugin packages (dev-1500 verified; stable
  2.6.x target — see `docs/design-revision/COMPATIBILITY.md`).
- `ocstudio-cli` on PATH or at `options.ocsBin`.
- OpenCode Desktop with GUI contract ≥ 1.22 for the GUI part.

The legacy Electron `.cjs` GUI bundle format is not supported by the Rust
desktop; this package uses the folder + `plugin.toml` format.

See `docs/PLUGINS.md` for design, security and compatibility details.
