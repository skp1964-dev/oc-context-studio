# AGENTS.md — oc-context-studio

Context-profile manager for OpenCode V2. The app scans what OpenCode advertises
(skills, MCP servers, instruction files), estimates the fixed prompt in tokens,
and writes **profiles** that hide everything the user did not select.

Read `docs/DESIGN.md` before changing behaviour and `docs/USERGUIDE+TUTORIAL.md`
before changing the CLI or UI surface.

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
make install                   # ~/.local/bin
make install-desktop           # menu entry + icon
```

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
crates/core/src/library.rs     managed skill/MCP onboarding, HTTP catalogs
crates/core/src/agent_api.rs   agent-facing tool catalog and dispatch
crates/core/src/mcp_server.rs  MCP stdio JSON-RPC server over the tool catalog
crates/core/src/config_edit.rs comment-preserving JSONC export to global config
crates/core/src/profile.rs     Profile schema, presets, ordered rules, budget
crates/core/src/apply.rs       agent Markdown, runtime config, launch, Desktop deep links
crates/core/src/workspace.rs   OpenCode project/session API client, overlay rules
crates/core/src/doctor.rs      findings
crates/core/src/plugin.rs      plugin registration and maintenance
crates/cli/src/main.rs         clap surface, project/session/launch commands
crates/gui/src/main.rs         egui app, measurement thread, launcher dialog
crates/gui/src/launcher.rs     launch target, project/session picker, profile overlay
packaging/                     .desktop templates, icon
docs/                          DESIGN.md, USERGUIDE+TUTORIAL.md, session-aware-launch.md
```

## Invariants (do not break)

1. **Permission order** is deny-first, allow-last: `skill *` deny → per-skill
   allows, then per-server `<server>_*` deny → per-server allows. No broad
   `*_*` deny in profiles (it also hides built-in underscore-named tools).
   OpenCode uses last-match-wins.
2. **MCP tool permission names** are `<server>_<tool>` (normalised by OpenCode).
   Never assume the raw tool name. Per-server denies use `<server>_*` globs.
3. **Generated files are prefixed `ocstudio-`** and live in
   `~/.config/opencode/agents/` or `~/.config/ocstudio/runtime/`. The app must
   never write `~/.config/opencode/opencode.jsonc`.
4. **Runtime configs list every known server**, with `disabled: true` for the
   unselected ones. Servers merge by name across config documents; omission
   cannot remove a global server.
5. **Measurements** are `chars/4 + 25` tokens from `result.instructions` of a
   JSON-RPC `initialize` (id 1, protocol 2025-11-25). Failures are stored with
   `error` and must not override the estimate.
6. **Profile JSON is user data.** Add fields with `#[serde(default)]`; never
   require migrations.
7. **`scripts`/paths in the runtime config are absolute.** `~` is expanded by
   the helper, not by the shell.
8. **The model list is advisory.** `models.rs` caches `opencode models` output;
   free-typed provider/model strings must be accepted unchanged. Recents are
   capped at 8 and the picker shows the first 3.
9. **Onboarding is library-only.** Managed skills live in
   `~/.config/ocstudio/library/skills` and servers in `library/mcp.json`; never
   write the user's global `opencode.jsonc` from an install. The library is
   merged into the inventory and runtime configs, not into default sessions.
   Cap skill trees (5 MB/500 files), skip symlinks, and keep `mcp.json` at 0600.
   Catalog installs download every entry's files under the same caps; reject
   unsafe relative paths.
10. **The runtime config is a merge, not a replacement.** Start from the
    user's real global config (`dirs::config_dir()/opencode`, not the
    `OPENCODE_CONFIG_DIR` override) so custom providers such as `basalt` stay
    usable; override only model/agent/skills/instructions/permissions/mcp and
    inline the profile agent. Strip `plugin`/`plugins`, and write the runtime
    file `0600`.
11. **Session-scoped profile overlays.** `session.permission` persists a profile
    ruleset that layers on top of the agent's permissions (last-match-wins). The
    overlay is applied via `PATCH /api/session/{id}` and survives resume without
    service restart or config-dir isolation. A marker in `session.metadata` tracks
    which profile was applied; merge must preserve foreign rules (not overwrite).
12. **Launch preparation.** `ocstudio-cli launch` now supports three modes:
    - Resume: open an existing session unchanged.
    - Overlay: apply a profile to a session via the API, or to a new session.
    - Strict: use the runtime config + `--standalone` for full isolation.
    Clear inherited `OPENCODE_MODEL`/`OPENCODE_CONFIG*`/`OPENCODE_SESSION_ID`.
    Respect explicit `--session`/`--profile`/`--strict`.
13. **Global export goes through `config_edit`.** It must validate the edited
    document with `json5`, verify the server is present, back the original up,
    and write atomically. Exports default to `disabled: true` to avoid context
    and connection cost.
14. **Connection tests must stay isolated and cheap.** The probe config denies
    every permission (`action: "*"`), has no MCP servers, runs with
    `OPENCODE_CONFIG_DIR` + `--standalone`, uses `--archived`, and is deleted
    afterwards. Never test against the global config or the selected profile's
    runtime: that would pay the full catalog and could run tools.
15. **Desktop deep links.** Scheme detection via `xdg-mime query default x-scheme-handler/opencode-desktop`
    chooses `opencode-desktop://` (dev) or `opencode://` (stable). Session IDs
    are validated as `^ses[A-Za-z0-9._-]+# AGENTS.md — oc-context-studio

Context-profile manager for OpenCode V2. The app scans what OpenCode advertises
(skills, MCP servers, instruction files), estimates the fixed prompt in tokens,
and writes **profiles** that hide everything the user did not select.

Read `docs/DESIGN.md` before changing behaviour and `docs/USERGUIDE+TUTORIAL.md`
before changing the CLI or UI surface.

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
make install                   # ~/.local/bin
make install-desktop           # menu entry + icon
```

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
crates/core/src/library.rs     managed skill/MCP onboarding, HTTP catalogs
crates/core/src/config_edit.rs comment-preserving JSONC export to global config
crates/core/src/profile.rs     Profile schema, presets, ordered rules, budget
crates/core/src/apply.rs       agent Markdown, runtime config, launch, Desktop deep links
crates/core/src/workspace.rs   OpenCode project/session API client, overlay rules
crates/core/src/doctor.rs      findings
crates/core/src/plugin.rs      plugin registration and maintenance
crates/cli/src/main.rs         clap surface, project/session/launch commands
crates/gui/src/main.rs         egui app, measurement thread, launcher dialog
crates/gui/src/launcher.rs     launch target, project/session picker, profile overlay
packaging/                     .desktop templates, icon
docs/                          DESIGN.md, USERGUIDE+TUTORIAL.md, session-aware-launch.md
```

 before building URLs. Desktop stdio
    must be detached (`Stdio::null()`) to avoid blocking the launcher.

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
./target/release/ocstudio-cli apply demo
./target/release/ocstudio-cli launch --session <id> --profile demo    # overlay apply
./target/release/ocstudio-cli launch --session <id>                  # resume unchanged
./target/release/ocstudio-cli profile unapply --session <id>
./target/release/ocstudio-cli launch demo -- --help   # proves env + exec path
./target/release/ocstudio-cli revert demo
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
- One version, three places: `Cargo.toml`, `debian/changelog`, and the `v*` tag.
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
- **`OPENCODE_CONFIG_DIR` hides the global plugins and skills.** Runtime configs
  re-add `skills` explicitly; plugins are a known limitation (see roadmap).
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
  MCP probes there. `CompleteEnv` must run before any stdout in `main`.
- **Never block the render loop.** Model detection, connection tests and MCP
  measurement run on threads with `mpsc`; drain them in `update` and request
  repaints.
- **Onboarding paths.** Derive the default skill id from the original source,
  never from the staging directory (`~/.config/ocstudio/tmp/skill`). Resolve
  `~` before reading local paths and never interpolate user input into a shell:
  `git` and `curl` are invoked with argument vectors.
- **JSONC export.** Do not rewrite the whole config or drop comments. The editor
  walks strings/comments and only touches `mcp.servers.<name>`; if a test fails,
  fix the walker rather than falling back to `serde_json` serialization.
- **Parser drift in test output.** The probe consumes `opencode run --format
  json` JSONL (`text`, `step_finish`, `error`). Keep the parser tolerant and
  surface `error.message`, not the whole event.
- **Measurement side effects.** Send only `initialize`; never call tools. Kill
  child processes on timeout and close stdin.
- **Session metadata and rule merging.** When applying a profile, read the
  session first, diff out the previously-applied rules (tracked in metadata),
  add the new overlay, and write atomically. Never overwrite — foreign rules
  may be present. Reapplying is idempotent; unapply removes only the marker.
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
