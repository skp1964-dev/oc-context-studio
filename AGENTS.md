# AGENTS.md — oc-context-studio

Context-profile manager for OpenCode V2. The app scans what OpenCode advertises
(skills, MCP servers, instruction files), estimates the fixed prompt in tokens,
and writes **profiles** that hide everything the user did not select.

> **Phase: design revision (2026-12-19).** Start with the handover below and
> `docs/design-revision/REPORT-ocstudio-advisory.md`. The invariants and traps
> below describe the current implementation, not the final target.

## Design revision handover — 2026-12-19

This repository has entered a design/implementation revision after an owner-requested
review of how OC Context Studio should sit alongside current and emerging OpenCode V2.

### Read first

1. `docs/design-revision/REPORT-ocstudio-advisory.md` — the primary design review:
   overlap analysis against native agents, skills, MCP, permissions/policies, plugins
   and config; target architecture; P0/P1/P2 recommendations.
2. `docs/design-revision/REPORT-chat-input.md` and
   `docs/design-revision/REPORT.md` — background host/context reports from the
   OpenCode 0.0.0-dev-1500 upgrade and the chat-composer fix. They are historical
   records, not ocstudio specifications. They contain local host details and the
   DSH AppImage safety incident; read its safety note before launching OpenCode from
   a DSH-launched shell. Any `/home/sysadmin/tmp/opencode-reinstall/` paths in them
   are historical scratch paths.
3. `docs/DESIGN.md`, `docs/PLAN.md`, `docs/PLUGINS.md`, `docs/AGENT_API.md`, and
   `docs/USERGUIDE+TUTORIAL.md` — current architecture and surface. Some of these
   are known to be stale or contradictory; see the advisory.

### Revision mandate

The advisory's central recommendation is to stop growing OC Context Studio into a
parallel OpenCode runtime/control plane and make it the profile-authoring,
fixed-prompt accounting/measurement and plugin-UI layer. OpenCode should own agents,
skills, MCP config/connections, permissions/policies, config precedence, sessions and
plugin lifecycle. Consolidate the integration into one official OpenCode plugin
package (server commands/RPC + Desktop GUI part) and native plugin management; keep
the standalone GUI/CLI for deep authoring. The advisory is the starting brief, not
an approved final specification: confirm changes that remove features, alter defaults
or affect user data with the owner before implementing.

### P0 focus

- **Plugin convergence.** One official plugin package with server, GUI
  (`./gui-experimental`) and RPC parts; use native `opencode plugin` management.
  Verify the installed Rust desktop supports the package GUI part; if not, keep the
  separate Psychoscript plugin as a temporary bridge while consolidating.
- **Tool surface.** Move management actions to commands/GUI/RPC; remove the 22-tool
  mutating MCP server from normal profiles; make any agent tool opt-in/read-only;
  no always-registered mutating tool.
- **Native authority.** Respect policies/Console hard bounds; include app/client MCP
  servers (for example the 25-tool `opencode_console`) and plugin tools; add
  `subagent` rules; merge global permissions in strict runtime.
- **Strict mode.** Keep it opt-in; preserve global permissions, explicit
  skills/instructions, policies and required plugins; decide credential handling; do
  not let it weaken security or hide the project's own plugin.
- **Current V2 semantics.** Support explicit `skills` sources, MCP skills/catalogs,
  autoinvoke in budget, the current MCP protocol, `mcp.servers`/`disabled`, and
  official plugin package/RPC; support stable and dev.
- **Hygiene.** Fix documentation/state drift (the duplicated AGENTS content has been
  removed), add compatibility/contract tests, and update invariants with behavior
  changes.

### Working agreement

- The invariants and traps below describe the current implementation (updated
  for P0 behaviour changes; original baseline commit `bbc0696`). Some are expected to be superseded by this revision (plugin packaging,
  default model tool surface, strict-runtime behavior, overlay primacy). Do not
  silently break them, and do not treat the advisory as automatically overriding the
  owner; update them in the same PR as the approved behavior change.
- Write design decisions and assumptions in `docs/design-revision/` (or update
  `PLAN.md`) before large changes. Keep decisions small, testable and reversible.
- Preserve safety: back up user/profile data; no implicit global config writes; no
  secrets in logs or commits; use `OCSTUDIO_HOME`, `OPENCODE_CONFIG_DIR` and temporary
  sessions for tests; never test against the user's real sessions without consent.
- Use the existing quality gates (`cargo fmt`, clippy `-D warnings`, `cargo test`,
  release build, CLI smoke tests) plus plugin/agent/config/context contract checks
  against stable and dev OpenCode.
- Update DESIGN, PLAN, PLUGINS, README and this file with behavior changes. Date
  snapshot data; static counts in docs are not specifications.
- Keep the standalone GUI's deep authoring and budget/doctor work. Do not add another
  agent editor, MCP/skill manager, policy engine, plugin registry, session browser or
  always-on tool surface.

### Handover snapshot (2026-12-19, pre-P1 historical)

Current global config: 38 MCP definitions, 34 disabled. `work` profile: 228 skills,
10 servers. Global skill roots: 331 `SKILL.md` files. The current home Build session:
5 MCP servers / 51 MCP tools, including 25 from `opencode_console` and 22 from
`ocstudio`. Plugin status reports neither plugin registered;
`~/.config/ocstudio/plugin-state.json` still records the legacy `ocs_bin`
`/usr/bin/ocs`. These are evidence for the advisory, not permanent invariants.

### Post-P1 installation migration (2026-12-20)

The real installation has since been migrated twice. First pass: the locally
installed package at `~/.local/share/ocstudio/plugins/ocstudio` was registered
in the global `opencode.jsonc` with `ocsBin: ~/.local/bin/ocstudio-cli`; the
legacy global `ocstudio` MCP entry was removed (37 MCP definitions remain, 34
disabled); the legacy studio library was migrated/cleared by `library project`
(backup under `library/backups/`); and the stale `/usr/bin/ocs` plugin state is
gone. The service was reloaded then: the plugin was active with
server/RPC/GUI features, RPC `listProfiles` answered, and the legacy MCP entry
was absent at runtime.

Second pass (same day): registration switched to the published npm package.
The global `opencode.jsonc` now registers `ocstudio-plugin` through native
`opencode plugin` management (npm-cache install) with the same
`ocsBin: ~/.local/bin/ocstudio-cli`. The 0.1.0 `.deb` package and the old
local install directory were removed, and the `work`/`lean` runtime configs
were regenerated — invariant 10 keeps the global `plugins` entry, so profiles
inherit the npm registration. `plugin status` reports the npm entry
registered; `plugin doctor` still probes the removed local path and reports
"package not found" there — cosmetic, the published-package GUI part is
detected. An already-running OpenCode service keeps whatever plugin it loaded
at start; a restart is needed for the npm plugin to take effect there.
Desktop panel display/approval is still an interactive check. The 2026-12-19
snapshot above is historical.

## Current implementation guidance

For current implementation work, read `docs/DESIGN.md` before changing behaviour
and `docs/USERGUIDE+TUTORIAL.md` before changing the CLI or UI surface. The design
revision handover above takes precedence for the new phase.

## Build, test, install

```sh
cargo build --release          # binaries: target/release/{ocstudio-cli,ocstudio}
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test                     # core unit tests
./target/release/ocstudio-cli scan      # smoke test against the real machine
./target/release/ocstudio-cli models    # detected provider/model list
./target/release/ocstudio-cli completions bash | head
./target/release/ocstudio-cli skill list
./target/release/ocstudio-cli mcp list
scripts/plugin-contract.sh /usr/share/opencode-dev/opencode-cli dev-1500  # plugin package contract
make install                   # ~/.local/bin
make install-desktop           # menu entry + icon
make uninstall                 # remove exactly those files (user data kept)
```

mise tasks (`mise trust` once; `mise tasks` lists all): `install-local`/`uninstall-local`
(source install), `package`/`rebuild-deb`/`verify-deb`/`install-deb`/`reinstall-deb`/
`uninstall-deb`/`clean-deb` (Debian; `rebuild-deb` and `clean-deb` also run
`cargo clean`; the `*-deb` tasks that call `apt` need sudo), `release-check`
(local CI gate). `mise run install` is only `cargo fetch`. Never override `HOME`
when running mise/make (the cargo shim breaks); use `PREFIX`, `PLUGIN_DIR`,
`DESKTOP_DIR`, `ICON_DIR`, `BASH_COMPLETION_DIR` to test an install in a temp dir.

Version / tag / release lifecycle — all through `scripts/release.sh` (mise tasks
`version`, `version-check`, `bump-{major,minor,patch,revision}`, `tag`, `tags`,
`tag-name`, `untag`, `retag`, `release`, `release-push`, `release-dispatch`,
`release-watch`, `release-status`, `release-verify` (read-only post-release check), `ci-run`, `ci-watch`, `publish-npm`; matching
`make` targets; `--dry-run`/`DRY=1` previews). Do not bump versions or tag by
hand: five files must agree (`Cargo.toml`, `Cargo.lock`, `debian/changelog`,
`plugins/ocstudio/package.json`, `plugins/ocstudio/gui/plugin.toml`) and the
script keeps them in sync. **Never push a tag, dispatch a workflow, or run
`release`/`release-push`/`publish-npm`/`untag --remote`/`retag` without explicit
owner approval** — a tag push publishes a GitHub release and an npm version, and
npm versions are immutable. Test lifecycle changes in a throwaway clone with a
local bare repo as `origin`. See `docs/PACKAGING.md` and the *Releasing* section
of `docs/USERGUIDE+TUTORIAL.md`.

Debian package and release assets:

```sh
dpkg-buildpackage -us -uc -b -d   # .deb in the parent directory
dpkg-buildpackage -us -uc -S -d   # Debian source package
```

CI and the tag-driven release live in `.github/workflows/`. The version in
`Cargo.toml` and `debian/changelog` must match the release tag (`vX.Y.Z`);
`docs/PACKAGING.md` documents the full procedure.

Isolate state while experimenting:

```sh
OCSTUDIO_HOME=/tmp/ocstudio-test ./target/release/ocstudio-cli profile new x --preset lean
OCSTUDIO_HOME=/tmp/ocstudio-test ./target/release/ocstudio
```

`OPENCODE_CONFIG_DIR` is honoured by the scanner, so a fake config dir can be
used for inventory tests. `OPENCODE_BIN` overrides the launched binary.

## Layout

```
crates/core/src/inventory.rs   skill roots, frontmatter, config parsing, deny matching
crates/core/src/measure.rs     MCP initialize probes (stdio + HTTP), cache
crates/core/src/models.rs      opencode models discovery, cache, recent models
crates/core/src/providers.rs   OpenAI-/Anthropic-compatible provider probing, tests, V2 provider config
crates/core/src/library.rs     native-first skill/MCP onboarding, catalog, legacy migration
crates/core/src/compare.rs     estimate vs native context/usage comparison
crates/core/src/agent_api.rs   agent-facing tool catalog and dispatch
crates/core/src/mcp_server.rs  MCP stdio JSON-RPC server over the tool catalog
crates/core/src/config_edit.rs comment-preserving JSONC edits to the active config
crates/core/src/profile.rs     Profile schema, presets, ordered rules, budget
crates/core/src/apply.rs       agent Markdown, runtime config, launch, Desktop deep links
crates/core/src/workspace.rs   OpenCode project/session API client, overlay rules
crates/core/src/doctor.rs      findings
crates/core/src/plugin.rs      plugin registration and maintenance
crates/cli/src/main.rs         clap surface, project/session/launch commands
crates/gui/src/main.rs         egui app, measurement thread, launcher dialog
crates/gui/src/launcher.rs     launch target, project/session picker, profile overlay
plugins/ocstudio/              one plugin package: server, RPC, Desktop GUI part
packaging/                     .desktop templates, icon
docs/                          DESIGN.md, PLAN.md, PLUGINS.md, AGENT_API.md,
                               USERGUIDE+TUTORIAL.md, design-revision/
```

## Invariants (current implementation — change only with an approved design revision)

1. **Permission order** is deny-first, allow-last: `skill *` deny → per-skill
   allows, then `subagent *` deny → allowlisted subagents, then per-server
   `<server>_*` deny → per-server allows. No broad `*_*` deny in profiles (it
   also hides built-in underscore-named tools). OpenCode uses last-match-wins.
   `Profile.subagents` is `Option<Vec<String>>`: `None` (legacy files) emits no
   subagent rules, `Some([])` denies all, `Some(ids)` allowlists; presets and
   new profiles start with `Some([])`.
2. **MCP tool permission names** are `<server>_<tool>` (normalised by OpenCode).
   Never assume the raw tool name. Per-server denies use `<server>_*` globs.
3. **Generated files are prefixed `ocstudio-`** and live in
   `~/.config/opencode/agents/` or `~/.config/ocstudio/runtime/`. Normal apply
   and profile operations must not write the active OpenCode config; explicit
   onboarding (`skill add/new`, `mcp add-*`, enable/disable/remove), legacy
   `library project`, `mcp export` compatibility, and plugin-registration
   commands may write through the validated, backed-up, atomic path in
   invariants 9/13.
4. **Runtime configs list every known server**, with `disabled: true` for the
   unselected ones. Servers merge by name across config documents; omission
   cannot remove a global server.
5. **Measurements** are `chars/4 + 25` tokens from `result.instructions` of a
   JSON-RPC `initialize` (id 1, protocol 2026-07-28; older versions negotiate
   down). Failures are stored with
   `error` and must not override the estimate.
6. **Profile JSON is user data.** Add fields with `#[serde(default)]`; never
   require migrations.
7. **`scripts`/paths in the runtime config are absolute.** `~` is expanded by
   the helper, not by the shell.
8. **The model list is advisory.** `models.rs` caches `opencode models` output;
   free-typed provider/model strings must be accepted unchanged. Recents are
   capped at 8 and the picker shows the first 3.
9. **Native-first onboarding; the library is a catalog.** `skill add/new`
   installs into the active native skills root
   (`OPENCODE_CONFIG_DIR/skills`, normally `~/.config/opencode/skills`) and
   `mcp add-*` writes the active native config through `config_edit`. New MCP
   servers are disabled by default; explicit `--enable` opts in.
   `~/.config/ocstudio/library/catalog.json` records provenance (0600) and the
   inventory/runtime no longer merge `library/skills` or `library/mcp.json`.
   Legacy entries migrate only through explicit `ocstudio-cli library project`
   (backup first, skip conflicts without `--force`, back up overwritten native
   destinations, skip the deprecated `ocstudio` self MCP). Never remove
   untracked native skills/servers by default; `skill remove`/`mcp remove` act
   only on catalog (or legacy) entries. Explicit `mcp remove --force` can
   remove an untracked native server through the backed-up editor. Cap skill
   trees (5 MB/500 files), skip symlinks, and reject
   unsafe relative paths; downloaded catalog entries keep the same caps.
10. **The runtime config is a merge, not a replacement.** Start from the
    user's real global config (`dirs::config_dir()/opencode`, not the
    `OPENCODE_CONFIG_DIR` override) so custom providers such as `basalt` stay
    usable; override only model/agent/mcp and inline the profile agent. Keep
    global `plugins`, `policies` and top-level `permissions`; append the profile
    rules through the generated agent (agent rules run after global rules).
    Merge explicit `skills`/`instructions` sources with the discovered global
    skills dir and instruction files. Strip literal provider
    credentials (`settings.apiKey`, TLS passphrase, sensitive literal headers)
    from the copy; keep `{env:...}`/`{identity:...}` references — the native
    auth store and inherited environment are the credential source. Write the
    runtime file `0600`.
11. **Session markers and (experimental) overlays.** The native profile agent
    is the primary application. Session permission overlays
    (`PATCH /api/session/{id}`) are experimental and kept for preserving the
    current agent (e.g. plan/build) on an existing session; they layer on top
    of the agent's permissions (last-match-wins). `session.metadata.ocstudio`
    records `{profile, applied_at, rules}`; a native agent application records
    `rules: []` plus `applied_agent` and `previous_agent` (so `profile unapply`
    restores the previous agent only if the applied agent is still current).
    Merge must preserve foreign metadata/rules and never overwrite them.
12. **Launch preparation.** Native agent first:
    - New profile session (CLI `launch <profile>`, `launch --profile NAME`
      without `--session`, or GUI New): write/select the generated native agent
      as the session agent; do not copy profile permission rules into the
      session.
    - Resume: open unchanged, or with `--profile` switch the session to the
      profile agent via `POST /api/session/{id}/agent`. `--overlay` (experimental,
      also a GUI checkbox) applies session permissions instead, preserving the
      current agent.
    - Strict: `--strict` / the GUI strict checkbox uses the runtime config +
      `--standalone` for full isolation; it is an opt-in escape hatch.
    Clear inherited `OPENCODE_MODEL`/`OPENCODE_CONFIG*`/`OPENCODE_SESSION_ID`.
    Respect explicit `--session`/`--profile`/`--overlay`/`--strict`; session-
    selection args are rejected for native new sessions. Launch warns when the
    profile's estimated fixed prompt exceeds its configured window; no profile
    fields are mutated automatically.
13. **Native config edits go through `config_edit`.** Onboarding, enable/disable/
    remove, provider add/remove, legacy migration, and global export must
    validate the edited document with `json5`, verify the server, back the
    original up, and write atomically. New MCP entries default to
    `disabled: true` to avoid context and connection cost.
14. **Connection tests must stay isolated and cheap.** The probe config denies
    every permission (`action: "*"`), has no MCP servers, runs with
    `OPENCODE_CONFIG_DIR` + `--standalone`, uses `--archived`, and is deleted
    afterwards. Never test against the global config or the selected profile's
    runtime: that would pay the full catalog and could run tools.
15. **Desktop deep links.** Scheme detection via `xdg-mime query default x-scheme-handler/opencode-desktop`
    chooses `opencode-desktop://` (dev) or `opencode://` (stable). Session IDs
    are validated as `^ses[A-Za-z0-9._-]+$` before building URLs. Desktop stdio
    must be detached (`Stdio::null()`) to avoid blocking the launcher.
16. **One plugin package.** `plugins/ocstudio/` (`ocstudio-plugin`) exports
    `.`/`./server` (commands, RPC, opt-in read-only tools), `./rpc` (typed
    contract) and `./gui-experimental` (`gui/plugin.toml`, Desktop contract
    1.22, `server-rpc`). Native `plugins` array / `opencode plugin add` is the
    management path; `ocstudio-cli plugin register-*` are compatibility shims.
    No mutating agent tool is ever registered; `agentTools: true` opts into the
    read-only `ocstudio_*` tools. The legacy MCP management server is
    compatibility-only, defaults to read-only (`mcp serve --allow-mutations`
    opts into mutations), and is excluded from profile presets.
17. **Inventory respects native authority.** Policies (`policies` and
    `experimental.policies`) are read project→global from config files offline;
    `scan --native` additionally reads the effective `/api/config` documents
    (managed/Console-derived entries included) and caches them with the
    snapshot. Matching statements mark skills/servers `policy_denied`; budgets
    and full presets exclude them. The budget/full
    preset only count advertised skills (`autoinvoke` and a description);
    explicit `skills` sources are scanned (relative paths resolve from the
    working directory; URLs are warned about, and their skills are covered by
    the native snapshot when available). `scan --native` makes one `snapshot`
    RPC call for the effective tools, skills and models and caches them at
    `~/.config/ocstudio/native-snapshot.json` (0600, 7-day TTL); ordinary scans
    merge a fresh cache. Native tools add namespace groups (app/client MCP
    servers and plugin tool groups; core `opencode`/`opencode.*` namespaces are
    skipped) as `source: native` servers so profile rules cover them. Native
    tool groups estimate budget tokens from their live description and input
    schema sizes (floor `DEFAULT_MCP_TOKENS`). Native
    skills cover MCP skills (`<server>:<skill>`), embedded `skill://` skills,
    catalogs and Console-delivered skills; sources are `mcp`, `embedded` and
    `native` (plus their original filesystem source when already scanned). The
    full preset includes embedded/native skills and MCP skills only for
    selected servers.
    The native snapshot (version 4) also caches model metadata
    (`provider`, `id`, `name`, `context`, `input`, `output`) and `budget`/
    `doctor` display the native window when it differs from the profile's
    `model_context`; `profile set --window auto` adopts it explicitly.
    Configured custom providers are collected into `Inventory.providers`, their
    declared model refs merge into `ops::detect_models_cached` and the GUI
    picker, and their declared `limit.context` is the fallback for
    `profile set --window auto`.
    `compare PROFILE [--session ID]` compares the fast estimate with native
    prompt/parts/buckets/usage from
    `/api/experimental/session/:id/context/usage` (experimental; failures are
    errors, not zeros).
18. **Strict mode references credentials.** Never copy literal provider
    secrets into the runtime config (see invariant 10). Credentials come from
    the native auth store, environment variables or `{env:...}` references.
19. **Custom providers probe and store only references.** `providers.rs` supports
    OpenAI- and Anthropic-compatible endpoints (`--kind openai|anthropic`),
    writes V2 `providers.<id>` with a `package`, `settings.baseURL`, optional
    `settings.apiKey: {env:VAR}` and explicit `models`; read-only inventory also
    recognizes legacy `provider` entries. Probe/test tokens are read via
    `--api-key-stdin` (never a token argv flag), passed to `curl` through stdin
    `--config`, and never persisted; `write_provider` refuses a literal token
    without an env reference. Anthropic probes/tests send `x-api-key` and
    `anthropic-version: 2023-06-01`; OpenAI sends bearer auth. `provider test`
    sends a tiny completion (`/chat/completions` or `/messages`, `max_tokens:
    16`) and exits non-zero on failure or HTTP error. `provider sanitize`
    re-probes a declared provider: declared models absent from the live list
    are `missing`, and with `--test` each listed model gets the same tiny
    request so listed-but-unserved ids become `failing`; `--apply` rewrites
    only that provider's `models` map through `config_edit` (backed up,
    verified), and `--check` exits non-zero when anything would be pruned so a
    cron job or systemd timer can run it unattended. `providers::LOCAL_PRESETS`
    (Basalt :8080, Ollama :11434, LM Studio :1234, vLLM :8000) drives
    `provider discover` and the GUI's read-only **Scan localhost**; discovery
    never writes config. The GUI **Providers** tab is global (no profile
    required) and supports list, scan, probe, test, sanitize (dry run, then a
    `Prune N` confirmation that rewrites the model list), add, edit and remove.

20. **The agent loop reuses the tool contract.** `agent_loop.rs` dispatches
    only through `agent_api` (`tool_spec`/`call_tool`), never through ad-hoc
    actions. `ocstudio-cli ask` and `ocstudio-cli console` (TUI, worker thread + mpsc)
    are read-only by default; mutating tools require the approval callback and still go through the validated edit paths. Model
    access goes through the `llm::ChatModel` trait (OpenAI-compatible first)
    and provider configuration through `providers::resolve_model_endpoint`.
    Traces are JSONL, 0600, and redact key/token/secret/password argument
    fields by construction; never log resolved tokens or file contents.

## Adding a feature

- New inventory data → `inventory.rs`, add to `Inventory`, keep `Serialize`.
- New profile setting → `profile.rs` with a serde default, then surface it in
  `Profile::rules`, `apply.rs`, CLI and GUI in the same change.
- New CLI command → `cli/src/main.rs`; print human output by default and support
  `--json` for machine use.
- New GUI state → `App`, reset it in `select()` if it is profile-scoped.
- Background work in the GUI must use `std::thread` + `mpsc` and request a
  repaint while running (see `start_measure` / `drain_measurements`).

## Testing checklist

Before claiming a change works:

```sh
cargo test
cargo build --release
./target/release/ocstudio-cli scan
./target/release/ocstudio-cli doctor
./target/release/ocstudio-cli projects
./target/release/ocstudio-cli sessions
./target/release/ocstudio-cli profile new demo --preset lean
./target/release/ocstudio-cli budget demo
./target/release/ocstudio-cli compare demo --session <id>
./target/release/ocstudio-cli apply demo
./target/release/ocstudio-cli launch --session <id> --profile demo    # native agent switch
./target/release/ocstudio-cli launch --session <id> --profile demo --overlay  # experimental overlay
./target/release/ocstudio-cli launch --session <id>                  # resume unchanged
./target/release/ocstudio-cli profile unapply --session <id>
./target/release/ocstudio-cli launch demo --strict -- --help   # proves strict env + exec path
./target/release/ocstudio-cli revert demo
scripts/agent-contract.sh target/release/ocstudio-cli /usr/share/opencode-dev/opencode-cli dev-1500
scripts/library-contract.sh target/release/ocstudio-cli
scripts/context-contract.sh target/release/ocstudio-cli
```

For a policy change, verify the isolated config actually reports the reduced
skill list:

```sh
OPENCODE_CONFIG_DIR=$HOME/.config/ocstudio/runtime/demo \
  opencode --standalone api get "/api/skill?location%5Bdirectory%5D=$PWD"
```

Expect only the profile's skills. If it returns the full inventory, the agent
was not selected (check `default_agent`) or the permission order is wrong.

For the GUI, `cargo build` is not enough: launch it with a display, confirm the
window appears (`xwininfo -root -tree | grep "OC Context Studio"`), and capture a
screenshot if layout changed.

## Style

- Rust 2021, `anyhow` at boundaries, no `unwrap` in user-facing paths.
- Keep new dependencies rare; the core must build without GUI libraries.
- Human output is plain text; `--json` mirrors the serialised structs.
- Token numbers use `approx_tokens` (ceil chars/4); do not invent another formula.
- GUI text stays short; row descriptions are truncated, full text in tooltips.

## Packaging and releases

- `debian/` is a **native 3.0** package built with debhelper 13; `debian/rules`
  calls cargo directly and installs both binaries, the desktop file, icon and
  man pages. It validates the generated entry with `desktop-file-validate` when
  available; the package recommends `desktop-file-utils` and
  `hicolor-icon-theme` so dpkg triggers register the menu entry, and CI checks
  the built `.deb` contains a valid `/usr/share/applications/ocstudio.desktop`.
- One version, six places: `Cargo.toml`, `Cargo.lock`, `debian/changelog`,
  `plugins/ocstudio/package.json`, `plugins/ocstudio/gui/plugin.toml`, and the `v*` tag
  (CI checks Cargo, changelog, `package.json` and the tag; `scripts/release.sh` syncs all).
  The release workflow fails if they disagree.
- CI (`.github/workflows/ci.yml`) gates on fmt, clippy `-D warnings`, tests, a
  release build and a CLI/GUI smoke test, then builds the `.deb` artifact.
- Releases (`.github/workflows/release.yml`) run on `v*` tags (or manual
  dispatch with a tag) and publish: portable tarball, plain source tarball,
  `.deb`, Debian `.dsc`/`.tar.xz`, provenance files and `SHA256SUMS.txt`.
- Use `dpkg-buildpackage -us -uc -b -d` locally when cargo comes from rustup;
  `-d` skips the apt Build-Depends check. Drop it when using distro packages.
- `dpkg-buildpackage -S` archives the whole tree. Stage binaries outside it and
  `cargo clean` first, or the source package grows by hundreds of MB.

## Traps

- **JSONC is read with `json5`.** It tolerates comments and trailing commas but
  is stricter than OpenCode in some edge cases; a parse failure should warn, not
  panic, and must not disable scanning of other files.
- **Skill IDs are path-derived and case-sensitive.** Nested `SKILL.md` uses the
  containing directory name, not the relative path.
- **Symlinks are followed** in skill roots, matching OpenCode. Canonicalise
  roots before deduping or `~/.claude` gets scanned twice.
- **`OPENCODE_CONFIG_DIR` hides the global plugins and skills.** Strict runtime
  configs now preserve `plugins`, `policies`, global `permissions` and explicit
  `skills`/`instructions` sources (invariant 10); literal provider credentials
  are stripped.
- **Policies vs permissions.** Global `policies` are authority-ordered and
  cannot be lifted by a session. Profiles use permissions so they can toggle.
- **egui/eframe is pinned to 0.31.** API names such as `from_id_salt` and
  `DragValue::range` depend on it; bump deliberately and rebuild the GUI.
- **The GUI borrow checker.** Do not mutate `self` while iterating
  `self.profiles` — collect the index, then call `select`.
- **Model popup focus.** The combo must use
  `PopupCloseBehavior::CloseOnClickOutside`, otherwise clicking the text field
  closes it. Close it programmatically with `ui.memory_mut(|m| m.close_popup())`.
- **Dynamic completions must stay fast.** Value completers run `ocstudio-cli` per
  completion request and scan the inventory (~10 ms); never add network calls or
  MCP probes there. Ordinary scans may read the small native-snapshot cache but
  never perform an RPC call; `--native` is explicit. `CompleteEnv` must run
  before any stdout in `main`.
- **Never block the render loop.** Model detection, connection tests and MCP
  measurement run on threads with `mpsc`; drain them in `update` and request
  repaints.
- **Onboarding paths.** Derive the default skill id from the original source,
  never from the staging directory (`~/.config/ocstudio/tmp/skill`). Resolve
  `~` before reading local paths and never interpolate user input into a shell:
  `git` and `curl` are invoked with argument vectors. Installed skills land in
  the active native skills root and MCP servers in the active native config;
  only `library/catalog.json` entries are removable/tracked (unless an explicit
  `mcp remove --force` targets an untracked native server).
- **JSONC edits.** Do not rewrite the whole config or drop comments. The editor
  walks strings/comments and only touches `mcp.servers.<name>`, `plugins` and
  provider entries (`providers.<id>`, or legacy `provider.<id>` with
  `--force`); if a test fails, fix the walker rather than falling back to
  `serde_json` serialization. Every onboarding/migration/export/provider write
  goes through this editor with backups.
- **Provider tokens must never leak.** Do not add a CLI flag that accepts a
  literal token in argv; use `--api-key-stdin` for transient probe/test tokens
  and `--api-key-env VAR` for the stored `{env:VAR}` reference. If a literal
  token is supplied without an env reference, `provider add` must refuse to
  write. Do not print resolved tokens or env values in errors or JSON.
- **Parser drift in test output.** The probe consumes `opencode run --format
  json` JSONL (`text`, `step_finish`, `error`). Keep the parser tolerant and
  surface `error.message`, not the whole event.
- **Measurement side effects.** Send only `initialize`; never call tools. Kill
  child processes on timeout and close stdin.
- **Session metadata and rule merging.** When applying a profile, read the
  session first, diff out the previously-applied rules (tracked in metadata),
  add the new overlay, and write atomically. Never overwrite — foreign rules
  may be present. Reapplying is idempotent; unapply removes only the marker
  and rules. Native agent application stores `applied_agent`/`previous_agent`
  in the marker; unapply restores the previous agent only when the applied
  agent is still the session's current agent.
- **Desktop scheme and deep links.** The scheme (opencode-desktop:// vs opencode://) must be
  detected at launch time. Session IDs in the URL must be validated before
  passing to xdg-open. Stdio must be detached so the launcher process exits
  immediately after spawning.
- **workspace.rs API transport.** Use `opencode api` (or direct HTTP with
  inherited service password), not raw SQLite reads. Tolerate unknown fields in
  JSON responses. Set a 15 s timeout. Surface `error.message` on failure.
- **Do not commit** `target/`, `~/.config/ocstudio`, or screenshots of a user's
  private profile names.

## Related docs

- `docs/DESIGN.md` — architecture, OpenCode mechanics, failure modes, alternatives.
- `docs/AGENT_API.md` — MCP tool catalog and HTTP/REST transport analysis.
- `docs/PLUGINS.md` — plugin surfaces (OpenCode / opencode-desktop): bridge trade-offs, `ocstudio-cli plugin` maintenance commands.
- `docs/USERGUIDE+TUTORIAL.md` — install, tutorials, CLI reference, troubleshooting.
- `README.md` — one-page overview.
- `docs/design-revision/REPORT-ocstudio-advisory.md` — design revision brief (read first).
- `docs/design-revision/REPORT-chat-input.md`, `docs/design-revision/REPORT.md` — background OpenCode/host reports.
- `docs/design-revision/P2-PLAN.md` — P2 watch/upstream plan (triggers, probes, per-release re-check).
- `docs/design-revision/PUBLISH-PREP.md` — plugin npm publish readiness and the owner decisions it needs.
