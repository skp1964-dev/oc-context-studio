# OC Context Studio

[![CI](https://github.com/skp1964-dev/oc-context-studio/actions/workflows/ci.yml/badge.svg)](https://github.com/skp1964-dev/oc-context-studio/actions/workflows/ci.yml)
[![Release](https://github.com/skp1964-dev/oc-context-studio/actions/workflows/release.yml/badge.svg)](https://github.com/skp1964-dev/oc-context-studio/actions/workflows/release.yml)

Profile manager for OpenCode's **context budget**: choose which skills and MCP
servers a session may see, see what that costs in tokens, and switch without
rewriting your global config by hand.

Built after measuring a real setup where a large advertised skill catalog and many
MCP servers meant a 32k-context model could not start a turn at all. Run
`ocstudio-cli scan` for current numbers; static counts age quickly.

```
ocstudio-cli        CLI: scan, doctor, profile, budget, apply, launch, mcp serve
ocstudio   GUI: profile editor, inventory, budget meter, project/session launcher
ocstudio-plugin     one OpenCode plugin package: server + RPC + Desktop GUI
```

## What it does

- **Scans** every skill root OpenCode reads (including the `~/.claude` and
  `~/.agents` compatibility roots), every MCP server in the effective config,
  and all instruction files. Token counts are `chars / 4`.
- **Measure** MCP instruction cost with a real JSON-RPC `initialize` probe
  (stdio or HTTP), cache it, and use measured values in the budget.
- **Native snapshot** — `ocstudio-cli scan --native` merges the live effective
  tool/skill list (app/client MCP servers, plugin tool groups, MCP/catalog and
  embedded skills) and caches it, so `apply`/`launch` rules cover resources
  that never appear in config.
- **Pick models** from a searchable, editable list: the three most recently used
  models, then everything `opencode models` reports.
- **Test a model** with one click: a tiny prompt through a deny-all probe config
  proves the credential and model id work, and reports latency, tokens and cost.
- **Probe and declare custom providers** — the GUI **Providers** tab lists,
  scans localhost (Basalt, Ollama, LM Studio, vLLM), probes, tests, sanitizes,
  edits and removes providers. `provider probe` inspects an OpenAI- or
  Anthropic-compatible endpoint's model list, `provider add` writes a V2
  `providers.<id>` entry (package, base URL, explicit models), `provider test`
  sends one tiny completion/message request, `provider sanitize` re-probes a
  declared provider and prunes model ids it no longer serves (`--test` also
  drops ids that fail a tiny request, `--check` exits non-zero for timers), and
  `provider list/discover/remove` inspect, find or remove entries. Credentials are stored only as `{env:VAR}`
  references; one-time tokens for probing or testing are read on stdin and
  never persisted. Declared models also appear in the model picker, `models`
  and `profile set --window auto` context lookup.
- **Onboard or create skills** and register MCP servers natively: install a
  skill from a local path, an HTTPS URL, a GitHub repository or an OpenCode HTTP
  catalog, or scaffold a new `SKILL.md`, into the native OpenCode skills root;
  add MCP servers to the native config (disabled by default, `--enable` to opt
  in). A small studio catalog records provenance, and legacy `library/` entries
  migrate with `ocstudio-cli library project`.
- **Plugin package** (`plugins/ocstudio`): one native `plugins` entry provides
  composer commands, a typed RPC contract and a Desktop GUI panel (contract
  1.22). Agent tools are opt-in and read-only; no mutating tool is registered.
- **Compatibility MCP server**: `ocstudio-cli mcp serve` exposes read-only
  inspection tools by default; `--allow-mutations` restores the legacy
  management tool set. It is no longer needed for normal use.
- **Agentic console** — `ocstudio-cli ask` lets a model drive ocstudio's
  own read-only tools through a bounded in-process loop over the same tool
  contract the MCP server exposes (`agent_api`); `ocstudio-cli console` opens
  the same loop as an interactive TUI with streaming tool events. It reuses configured model
  providers, accepts any OpenAI-compatible endpoint (local SLMs and
  fine-tuned checkpoints included), and writes redacted JSONL traces for
  evaluation and fine-tuning. Mutating tools stay behind explicit approval.
- **Profiles** are plain JSON: a set of skill IDs, a set of MCP servers, a model
  and a context window. Everything not listed is denied.
- **Session-aware launcher** browses OpenCode projects and sessions through the
  shared service. Resume unchanged, switch a session to a profile agent, create
  or fork a session, or opt into strict terminal isolation. An experimental
  permission overlay can preserve the current agent (e.g. plan/build).
- **Two ways to apply**:
  - *Native agent (default)* — writes `~/.config/opencode/agents/ocstudio-<name>.md`
    with `permissions` rules. Switch with Tab / `/agent` in a running TUI. No
    restart, no config rewrite. Skills and MCP tool access change at the next
    model step because OpenCode rebuilds permissions from the selected agent.
  - *Strict runtime (opt-in)* — writes an isolated runtime directory
    (`~/.config/ocstudio/runtime/<name>/`) with all unselected servers
    `disabled: true` and launches `opencode --standalone` with
    `OPENCODE_CONFIG_DIR` pointing at it. Costs nothing in context and nothing
    in connections.
- **Budget meter** shows fixed prompt vs the selected model window and warns
  before launch.
- **Native comparison** — `ocstudio-cli compare PROFILE --session ID` shows the
  estimate beside native context usage (window, prompt system/tools, Code
  Mode/skill/MCP buckets, step usage and cache). `scan --native` also caches
  model limit metadata, so `budget`/`doctor` can surface the native window and
  `profile set --window auto` can adopt it.
- **Doctor** flags V1 `enabled` fields, large catalogs, compatibility imports,
  duplicate IDs, long descriptions and a fixed prompt that cannot fit 32k.

## Install

From the [latest release](https://github.com/skp1964-dev/oc-context-studio/releases):

```sh
# Debian / Ubuntu: ocstudio-cli, ocstudio, man pages and a menu entry + icon
sudo apt install ./oc-context-studio_<version>_amd64.deb
# The CLI is named ocstudio-cli in Debian, Cargo, and portable installs.
# after installing, launch "OC Context Studio" from the Development menu

# portable tarball
tar xzf oc-context-studio-<version>-linux-x86_64.tar.gz
install -m755 oc-context-studio-<version>-linux-x86_64/{ocstudio-cli,ocstudio} ~/.local/bin/
```

From source:

```sh
cargo build --release
make install          # ocstudio-cli + ocstudio into ~/.local/bin
make install-desktop  # menu entry + icon
make install-completions  # bash completion for ocstudio-cli (also done by make install)
```

Older source installs may leave `~/.local/bin/ocs`. Check that it is the old
OC Context Studio binary before removing it; `ocs` is also used by cscope.

Requires Rust, and for the GUI the usual X11/Wayland + OpenGL dev libraries
(`libx11`, `libxkbcommon`, `libgl`). The core and CLI have no GUI dependencies.
Debian packaging and the release process are documented in
[`docs/PACKAGING.md`](docs/PACKAGING.md).

## Development with mise

The repository has a `prj` mise + Cargo configuration adapted to its Cargo
workspace. To install the configured Rust toolchain and list tasks:

```sh
mise trust
mise install
mise tasks
mise run build
mise run test
mise run run -- --help       # ocstudio-cli CLI
mise run run-gui             # ocstudio GUI (requires a display)
```

`mise run lint` follows the CI Clippy checks, `mise run fmt` formats all
workspace crates, and `mise run package` builds the Debian binary package.
`mise run install` is only `cargo fetch`; to install the app use
`mise run install-local` (source install into `~/.local`, undo with
`uninstall-local`) or `mise run install-deb` (build, verify, `sudo apt install`).
`rebuild-deb` and `reinstall-deb` do clean rebuilds, `verify-deb` inspects and
smoke-tests the built `.deb` without installing it, and `mise run clean` removes
only Cargo build artifacts (`clean-deb` also removes Debian build products).
For dependencies, specify a workspace package, e.g.
`mise run add -- --package ocstudio-core <dependency>`.

### Versions, tags and releases

One version lives in `Cargo.toml`, `Cargo.lock`, `debian/changelog`,
`plugins/ocstudio/package.json` and `plugins/ocstudio/gui/plugin.toml`; the
`v*` tag must match. `scripts/release.sh` keeps them in sync and is exposed as
mise tasks and `make` targets (both accept `--dry-run` / `DRY=1`):

```sh
mise run version                         # show versions, latest tag, remote state
mise run bump-patch -- -m "Fix X"        # also bump-minor, bump-major, bump-revision
mise run release-check                   # fmt + clippy + tests + version consistency
mise run release -- minor -m "Add Y"    # gate, bump, commit, tag, push (starts CI release)
mise run release -- minor -m "Add Y" --no-push   # stop after the local commit and tag
mise run release-push                    # push branch + tag later
mise run release-watch                   # follow the Release workflow
mise run release-status                  # CI / Release runs and the GitHub release
mise run release-verify                  # tag, GitHub assets, npm visible (polls up to 10 min)
mise run release-dispatch -- v0.2.0      # re-run Release for an existing pushed tag
mise run tags                            # tags with local/pushed state
```

`make release BUMP=minor MSG="Add Y"`, `make bump-patch MSG=...`,
`make release-check`, `make tags` and the other `make` targets do the same
without mise. The full tutorial (a worked 0.2.0 release, guards, recovery from
a failed run) is in section 1 of
[`docs/USERGUIDE+TUTORIAL.md`](docs/USERGUIDE+TUTORIAL.md#releasing-maintainers);
the workflow map and task graph are in [`docs/PACKAGING.md`](docs/PACKAGING.md).

`prj doctor` requires a version of prj that supports virtual Cargo
workspaces. `prj init cargo <name>` creates a new directory; it does not
adopt an existing project.

## Quick start

```sh
ocstudio-cli scan                       # what is in the context, and what it costs
ocstudio-cli doctor                     # what is wrong
ocstudio-cli measure                    # real MCP instruction cost
ocstudio-cli profile new lean --preset lean
ocstudio-cli profile new work --preset full
ocstudio-cli budget work
ocstudio-cli apply work                 # agent + runtime dir
ocstudio-cli launch work                # native-agent session via the service
ocstudio                       # or use the GUI
```

Selective edits:

```sh
ocstudio-cli profile set work --add-skill kicad --add-mcp context7 --rm-mcp gi
ocstudio-cli profile set work --window 32000 --model deepseek/deepseek-flash
ocstudio-cli launch work --strict -- --continue   # legacy isolated runtime

# custom OpenAI- or Anthropic-compatible provider (e.g. local Basalt)
ocstudio-cli provider probe http://127.0.0.1:8080/v1 --test
ocstudio-cli provider add basalt --url http://127.0.0.1:8080/v1 \
  --api-key-env BASALT_API_KEY --test
ocstudio-cli provider list
ocstudio-cli provider test basalt
ocstudio-cli provider remove basalt
```

## Data layout

```
~/.config/ocstudio/
├── profiles/<name>.json        # profile definitions (yours, versionable)
├── measurements.json           # cached MCP instruction costs
├── native-snapshot.json        # cached native tools/skills/policies/models (0600)
├── library/catalog.json        # provenance of native installs (0600)
├── library/backups/            # legacy migration backups
└── runtime/<name>/
    ├── opencode.jsonc          # generated isolated config
    └── agents/<agent>.md       # generated agent for the private server

~/.config/opencode/agents/ocstudio-<name>.md   # generated native profile agent
~/.config/opencode/skills/<id>/                # skills installed by onboarding
~/.config/opencode/opencode.jsonc              # native MCP config (explicit onboarding edits)
```

Generated agents/runtime files are named `ocstudio-*`; `ocstudio-cli revert
<name>` removes them. Profiles themselves are never deleted unless you ask.
Legacy `library/skills/` and `library/mcp.json` are migration inputs only; run
`ocstudio-cli library project` to copy them into native roots/config.

## How the context savings work

OpenCode V2 computes two things from the **effective permission policy** at each
model step:

1. the `<available_skills>` list (`Skill.available(skills, policy)`), and
2. the tool snapshot, which decides whether an MCP server's instruction block is
   included at all (`mcp/instructions.ts`: instructions are kept only if at least
   one of that server's tools survives the snapshot).

So a profile is just an ordered permission ruleset:

```yaml
permissions:
  - { action: skill, resource: "*", effect: deny }
  - { action: skill, resource: kicad, effect: allow }
  - { action: "*_*", resource: "*", effect: deny }     # every MCP tool
  - { action: "context7_*", resource: "*", effect: allow }
```

Broad denies first, allows last (last match wins). The plan separates:

- **native profile** = agent permissions: instant, per-session, zero context,
  but servers stay connected;
- **strict profile** = generated `mcp.servers.*.disabled` + private server:
  also saves connections, memory and startup time.

## Safety

- Config edits write a timestamped backup under
  `~/.config/opencode/backups/<label>-<timestamp>/`.
- `runtime/` is generated; delete it freely.
- Normal apply/profile operations do not edit `opencode.jsonc`. Explicit
  onboarding, migration, export, plugin registration and provider add/remove
  use the validated `config_edit` path; skill onboarding writes the native
  skills root. Literal API tokens are never written to the config.
- `ocstudio-cli apply` is idempotent.

## Notes / limits

- MCP instruction cost is measured on demand (`ocstudio-cli measure` or the GUI button)
  and cached; unmeasured servers fall back to 120 tokens. Skills and instruction
  files are exact.
- A profile's `skills` list is an allowlist; the inventory still scans the full
  roots, so a profile can re-enable a globally denied skill by listing it.
- `OPENCODE_CONFIG_DIR` isolates global config; credentials and sessions stay in
  the data directory, so profiles share them. Custom providers store only
  `{env:VAR}` references, and runtime configs strip literal provider secrets.
- Built-in virtual skills (`report`, `opencode`) do not appear in the filesystem
  inventory; they can still be listed in a profile and will resolve at runtime.

## Docs

- [`docs/DESIGN.md`](docs/DESIGN.md) — architecture, OpenCode mechanics, failure modes.
- [`docs/USERGUIDE+TUTORIAL.md`](docs/USERGUIDE+TUTORIAL.md) — install, tutorials, CLI reference.
- [`docs/AGENT_API.md`](docs/AGENT_API.md) — MCP server tool catalog and HTTP/REST analysis.
- [`docs/PLUGINS.md`](docs/PLUGINS.md) — one plugin package (server/RPC/GUI), native plugin management and compatibility shims.
- [`docs/PACKAGING.md`](docs/PACKAGING.md) — Debian package, CI and releases.
- [`AGENTS.md`](AGENTS.md) — build/test notes and invariants for coding agents.

## Desktop

The Debian package installs the menu entry (`Development → OC Context Studio`)
and icon automatically. For a source or portable install:

```sh
make install-desktop     # menu entry + icon
make install-autostart   # start on login
make uninstall-autostart
```

## Roadmap

- Design revision (2026-12-19): the P0 plugin consolidation is implemented. See
  `docs/design-revision/P0-DECISIONS.md` for the remaining P0 items and
  `COMPATIBILITY.md` for the stable/dev probe plan.
- Managed library as a catalog/projection into native skill roots and MCP
  config (owner-confirmed direction).
- Model-aware guard: refuse to launch when the fixed prompt exceeds the model
  window, and suggest the lean preset.
- Native-measured context comparison (model metadata, tool snapshot, usage).
- Optional localhost Streamable HTTP MCP transport for agents that cannot use
  stdio; a REST facade remains a separate non-MCP integration.
