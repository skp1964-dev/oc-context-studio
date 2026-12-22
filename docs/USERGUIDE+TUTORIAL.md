# User Guide & Tutorial

OC Context Studio keeps OpenCode's fixed prompt small and task-shaped. You
define **profiles** (which skills and MCP servers a session may see), see what
each one costs in tokens, and launch or switch with one action.

- CLI: `ocstudio-cli`
- GUI: `ocstudio`

![Skills tab](screenshot-skills.png)

## 1. Install

From the latest GitHub release:

```sh
# Debian / Ubuntu: installs /usr/bin/ocstudio-cli, /usr/bin/ocstudio, desktop file, man pages
sudo apt install ./oc-context-studio_<version>_amd64.deb
# launch "OC Context Studio" from the system menu (Development section)

# portable tarball
tar xzf oc-context-studio-<version>-linux-x86_64.tar.gz
install -m755 oc-context-studio-<version>-linux-x86_64/{ocstudio-cli,ocstudio} ~/.local/bin/
```

From this repository:

```sh
cargo build --release
make install                 # ~/.local/bin/ocstudio-cli and ~/.local/bin/ocstudio
make install-desktop         # menu entry + icon
make install-completions     # bash completion for ocstudio-cli
make install-autostart       # also start the GUI on login (optional)
```

With [mise](https://mise.jdx.dev) the same installs are tasks (`mise trust`
once, `mise tasks` lists them all):

```sh
mise run install-local       # release build, then make install + install-desktop (~/.local)
mise run uninstall-local     # remove exactly those files; ~/.config/ocstudio is kept

mise run package             # build ../oc-context-studio_<version>_amd64.deb
mise run verify-deb          # inspect + smoke-test the .deb in a temp dir (no sudo)
mise run install-deb         # package -> verify-deb -> sudo apt install
mise run reinstall-deb       # clean rebuild -> verify-deb -> sudo apt install --reinstall
mise run uninstall-deb       # sudo apt remove (profiles and config are kept)
```

`mise run install` is only `cargo fetch` (other tasks depend on it); it does
not install the app. To try an install without touching `~/.local`, redirect it:
`PREFIX=/tmp/t/bin PLUGIN_DIR=/tmp/t/plugins DESKTOP_DIR=/tmp/t/apps
ICON_DIR=/tmp/t/icons BASH_COMPLETION_DIR=/tmp/t/bc mise run install-local`
(plain `make install install-desktop` accepts the same variables). Without
mise, the package equivalents are `make deb-pkg`, `make deb-install`,
`make deb-reinstall` and `make deb-uninstall`. `docs/PACKAGING.md` has the full
task graph.

Upgrading an older source install may leave `~/.local/bin/ocs`. Verify it is
the previous OC Context Studio CLI before removing it, since cscope also uses
that command name.

`make install` enables **dynamic** bash completion automatically: it writes a
small bootstrap to `~/.local/share/bash-completion/completions/ocstudio-cli` that calls
`COMPLETE=bash ocstudio-cli`, so completions stay correct after upgrades and include live
values:

- profile names (`ocstudio-cli apply <TAB>`, `ocstudio-cli profile set <TAB>`)
- skill IDs (`--add-skill`, `--rm-skill`)
- MCP server names (`--add-mcp`, `--rm-mcp`, `--hard-off`, `mcp enable/disable/export/remove`)
- recent and detected models (`--model`, `test-model`)
- subcommands, flags, presets and shell names

Start a new shell (bash-completion loads the file automatically). To reinstall
just the completion file:

```sh
make install-completions
# equivalent manual bootstrap:
printf '%s\n' 'source <(COMPLETE=bash '"$HOME"'/.local/bin/ocstudio-cli)' \
  > ~/.local/share/bash-completion/completions/ocstudio-cli
```

Static scripts are still available for any shell:

```sh
ocstudio-cli completions bash   # bash, zsh, fish, powershell, elvish
```

Requirements: Rust 1.81+, and for the GUI the usual X11/Wayland + OpenGL
libraries. The CLI has no GUI dependencies. MCP measurement of remote servers
uses `curl`. Packaging and releases are covered in `docs/PACKAGING.md`.

Remove autostart later with `make uninstall-autostart`.

### Full stack: OpenCode + OC Context Studio (normal use)

OC Context Studio sits next to OpenCode; a daily-driver machine needs four
parts, installed in this order (procedure verified end-to-end 2026-12-20 on
OpenCode `0.0.0-dev-1500`):

1. **OpenCode Desktop** (system package):

   ```sh
   sudo apt install ./opencode-desktop-linux-amd64.dev-<build>.deb
   ```

2. **OpenCode TUI** (user install). The official installer pins a version —
   the dev feed hosts dev builds — and `--no-modify-path` skips the shell-rc
   edit (drop it to let the installer add `~/.opencode/bin` to `PATH`):

   ```sh
   curl -fsSL https://opencode.ai/install | bash -s -- \
     --version 0.0.0-dev-<build> --no-modify-path
   ln -sf ~/.opencode/bin/opencode ~/.local/bin/opencode   # onto an existing PATH dir
   ```

3. **OC Context Studio** — the release `.deb`/tarball, or `make install` from
   this repository as above, plus `make install-desktop` / `make install-autostart`
   as wanted.

4. **Plugin registration** through the native management path:

   ```sh
   opencode plugin add ocstudio-plugin
   ```

   Then make sure the entry in `~/.config/opencode/opencode.json(c)` points at
   the installed CLI. Detection order: `options.ocsBin` → `OCSTUDIO_CLI_BIN` →
   legacy `OCSTUDIO_BIN` → `PATH`:

   ```json
   {
     "plugins": [
       { "package": "ocstudio-plugin",
         "options": { "ocsBin": "/home/me/.local/bin/ocstudio-cli" } }
     ]
   }
   ```

Verify the stack:

```sh
opencode plugin list        # ocstudio-plugin present
ocstudio-cli plugin status  # registered, ocsBin resolved
ocstudio-cli plugin doctor  # package layout
```

End-to-end check against a live service (optional):

```sh
(opencode serve >/tmp/oc-serve.log 2>&1 &) ; sleep 3
ocstudio-cli projects       # authenticates against the running service
pkill -f "opencode serve"
```

Notes:

- A running OpenCode service/Desktop keeps whatever plugins it loaded at
  start — restart it after registering or updating the plugin.
- `opencode serve` can print the local service password; never paste or
  commit its output. `~/.config/opencode/service.json` (0600) stores it;
  deleting the file makes the next start generate a fresh password.
- Package installs and reinstalls do not touch `~/.config/opencode` (config,
  auth, plugin registration) or `~/.local/share/opencode` (state, sessions).
- Shells spawned by AppImage-wrapped agent harnesses inherit `APPIMAGE`,
  `APPDIR`, `ARGV0` and `OWD` pointing into the harness; unset them before
  invoking opencode/ocstudio: `env -u APPIMAGE -u APPDIR -u ARGV0 -u OWD <cmd>`.

### Further-development setup

Everything above, plus:

- Rust 1.81+ and the GUI libraries (X11/Wayland + OpenGL); `curl` for remote
  MCP measurement. Node.js/npm only for plugin-package work and publishing.
- Isolate state while experimenting — never test against real sessions or
  the global config without explicit intent:

  ```sh
  OCSTUDIO_HOME=/tmp/ocstudio-test ./target/release/ocstudio-cli profile new x --preset lean
  OPENCODE_CONFIG_DIR=/tmp/fake-config ./target/release/ocstudio-cli scan
  ```

- The plugin package is plain JS (`plugins/ocstudio/`). For the development
  loop, register the package **directory** directly in the `plugins` array —
  the native manager handles npm/Git specs, not local paths (PLUGINS.md §2):

  ```json
  { "package": "/abs/path/to/plugins/ocstudio",
    "options": { "ocsBin": "/home/me/.local/bin/ocstudio-cli" } }
  ```

  Edits need no build step; restart the OpenCode service/Desktop to reload.
  `ocstudio-cli plugin register-opencode` writes the same entry through the
  validated, backed-up editor.

- Contract scripts exercise the installed surfaces against stable and dev
  OpenCode:

  ```sh
  scripts/plugin-contract.sh /usr/share/opencode-dev/opencode-cli dev-1500
  scripts/agent-contract.sh target/release/ocstudio-cli /usr/share/opencode-dev/opencode-cli dev-1500
  scripts/library-contract.sh target/release/ocstudio-cli
  scripts/context-contract.sh target/release/ocstudio-cli
  ```

  `PLUGIN_CONTRACT_PKG` points `plugin-contract.sh` at an installed package
  copy (npm cache or local directory) instead of the working tree.

### Recommended development flow

1. Keep changes small, testable and reversible; record design decisions in
   `docs/design-revision/` or `PLAN.md` before large ones.
2. Quality gates first (`mise run release-check` / `make release-check` runs
   all of them plus the version-consistency check):

   ```sh
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test
   ```

3. `cargo build --release`, then `make install` or `mise run install-local`
   (plus desktop/autostart when the surface changed).
4. Run the contract scripts above against stable **and** dev OpenCode.
5. GUI changes need a display: launch, confirm the window
   (`xwininfo -root -tree | grep "OC Context Studio"`), screenshot layout
   changes. `cargo build` alone is not enough.
6. Plugin-package changes: iterate through the local-path entry, then
   validate the packaged copy with `PLUGIN_CONTRACT_PKG` before publishing.
7. Releases: one version in `Cargo.toml`, `Cargo.lock`, `debian/changelog`,
   `plugins/ocstudio/package.json`, `plugins/ocstudio/gui/plugin.toml` and the
   `v*` tag; `scripts/release.sh` (via `mise run bump-*` / `release`, or the
   matching `make` targets) keeps them in step and CI builds the assets and
   publishes the npm package. See *Releasing* below and `docs/PACKAGING.md`.
8. Never commit `target/`, `~/.config/ocstudio`, private profile names, or
   secrets in logs, commits or docs.

### Releasing (maintainers)

Releases are built entirely by GitHub Actions from a `v*` tag; nothing is
uploaded from a developer machine. The lifecycle is driven by
`scripts/release.sh`, exposed as mise tasks and Makefile targets so both give
the same result. It never pushes or triggers CI unless the command says so, and
every mutating command accepts `--dry-run`.

**The pieces**

| Piece | What it is | Run it with |
|---|---|---|
| Version files | `Cargo.toml`, `Cargo.lock`, `debian/changelog`, `package.json`, `plugin.toml` — one version, kept in sync | `mise run version` (show), `version-check` (verify) |
| Bump | rewrites all of them and prepends a changelog entry | `mise run bump-patch -- -m "msg"`; also `bump-minor`, `bump-major`, `bump-revision`, `bump -- 1.2.3` |
| Tags | annotated `vX.Y.Z`; other tags are allowed but never `v*` | `mise run tag`, `tags`, `tag-name -- NAME`, `untag -- NAME --remote`, `retag` |
| Local gate | fmt, clippy `-D warnings`, tests, version consistency | `mise run release-check` |
| Release | gate, bump, commit `release: vX.Y.Z`, tag, push | `mise run release -- <kind\|X.Y.Z> -m "msg"` |
| CI/CD | CI on every push/PR; Release on every `v*` tag; npm publish on demand | `ci-run`, `release-dispatch`, `publish-npm`, `release-watch`, `release-status` |

`revision` is an alias of `patch`: this is a native Debian package, so the
version is always `X.Y.Z` with no `-N` Debian revision, and pre-release
suffixes such as `-rc1` are rejected (they would not match between tag and
changelog). Make equivalents: `make bump-patch MSG="..."`,
`make bump BUMP=minor MSG="..."`, `make release BUMP=patch MSG="..."`,
`make release-check`, `make tags`, … Preview with `DRY=1`, skip prompts with
`YES=1`.

**Tutorial: release 0.2.0**

Start from a clean `main` that is up to date with `origin`.

```sh
mise run version
#   Cargo.toml                         0.1.1  (and the other four files)
#   latest version tag                 v0.1.1
#   tag v0.1.1 on origin               pushed
```

1. Confirm the tree builds and packages. This runs fmt, clippy, tests, builds
   the `.deb` and smoke-tests it in a temporary directory:

   ```sh
   mise run release-prepare
   ```

2. Preview the release. Nothing is written; you see which files change and the
   changelog entry that would be added:

   ```sh
   mise run release -- minor -m "Provider onboarding" -m "Plugin RPC fixes" --dry-run
   ```

   Each `-m` becomes one `*` line in `debian/changelog`. A message is required.
   `mise run release` runs the local gate (`release-check`) before the script, so
   even a dry run takes as long as the tests; the tree must be clean.

3. Create the release commit and tag **locally** first, then inspect it:

   ```sh
   mise run release -- minor -m "Provider onboarding" --no-push
   git show --stat HEAD            # "release: v0.2.0": the five version files (changelog included)
   mise run version-check          # versions consistent: 0.2.0
   mise run tags                   # v0.2.0   local only
   ```

   Changed your mind (before pushing)? `git reset --hard HEAD~1 && mise run untag -- v0.2.0`.

4. Push the branch and the tag. The tag push starts the Release workflow, so
   this asks for confirmation:

   ```sh
   mise run release-push
   mise run release-watch          # follows the run until it finishes (exit code = result)
   ```

   (`mise run release -- minor -m "..."` without `--no-push` does steps 3 and 4
   in one go.)

5. Verify what was published:

   ```sh
   mise run release-verify         # tag pushed, GitHub release complete, npm version visible (polls up to 10 min)
   mise run release-status         # CI runs, Release runs, "v0.2.0 published=... assets=10"
   npm view ocstudio-plugin version    # may lag for a few minutes; release-verify waits for you
   gh release download v0.2.0 -p '*.deb' -D /tmp/rel && dpkg-deb -I /tmp/rel/*.deb | head -3
   ```

**npm lags behind the workflow.** `release-watch` succeeds when `npm publish`
is *accepted*; npm then says "your package is being processed and may take a
few minutes to become available". For 0.2.0 the publish was accepted at
09:01:04Z and the version appeared in the registry at 09:03:10Z (about two
minutes), so an `npm view` right after the run still printed the previous
version. Run `mise run release-verify` (`make release-verify`): it checks that the
tag is on `origin`, that the GitHub release is not a draft and has all six
expected assets, then polls npm (`--timeout SEC`, default 600; e.g.
`mise run release-verify -- v0.2.0 --timeout 900`) until the version is
visible and reports the `latest` dist-tag and the provenance attestation. It is
read-only and exits non-zero on failure. If it times out, check the run log for
`+ ocstudio-plugin@X.Y.Z` / `published ... with provenance` (proof of
acceptance); when that line is missing, re-run the Release for the tag
(`mise run release-dispatch -- vX.Y.Z`), which skips versions already on npm.

What the Release workflow does for the tag (`.github/workflows/release.yml`):
verifies `tag == Cargo.toml == debian/changelog == package.json`, builds the
workspace, stages the portable tarball, builds the `.deb` and the Debian source
package, assembles a source archive and `SHA256SUMS.txt`, creates (or updates)
the GitHub release with generated notes, then publishes `ocstudio-plugin` to
npm with provenance. If any of the three checked versions differs the run fails
before building anything, which is why `release` and `push` run `check` first.

**Guards you will meet**

| Message | Cause and fix |
|---|---|
| `working tree has uncommitted changes` | commit or stash; `release`, `tag` and `push` need a clean tracked tree |
| `not on main` | switch branches, or `RELEASE_BRANCH=<name>` for a deliberate release branch |
| `main is N commit(s) behind origin/main` | `git pull --ff-only`, re-run the gate |
| `version files disagree` | `mise run version` shows each file; `bump` rewrites them all |
| `release: missing version kind` | `release` needs `<major\|minor\|patch\|revision\|X.Y.Z>` and `-m "..."`; the message lists the current and next versions |
| `version files are already bumped to X but not committed` | a `bump-*` task was run on its own. `release` bumps **again**, so do not use it now: commit the bump as `release: vX`, then `mise run tag` and `mise run release-push`, or undo with the `git checkout -- ...` command the message prints |
| `release needs a changelog message (-m)` | add `-m "what changed"` (a bare `bump` without `-m` writes the placeholder entry "Release X.Y.Z.") |
| `X.Y.Z is not newer than ...` / `tag vX already exists` | choose a higher version; never reuse a version |
| `verify`: `GitHub release vX is still a draft` | the release exists but is unpublished; publish it with `gh release edit vX --draft=false` (or delete it) |
| `is not on origin; the workflow never creates tags` | `release-dispatch` only re-runs an existing remote tag; push it first |

**When a release fails**

- *Environment failure (secret, npm registry hiccup, runner) and the tag is
  correct:* fix the cause, then `mise run release-dispatch -- v0.2.0`. The
  GitHub-release step is idempotent and npm skips versions already published.
- *Tag needs a fix and the version was never published to npm:* commit the fix,
  `mise run retag`, then `git push origin :refs/tags/v0.2.0 && git push origin v0.2.0`
  (delete + push reliably re-triggers the workflow).
- *The version already exists on npm:* never move the tag. Bump to the next patch
  and release again; npm versions are immutable.
- *Tag pushed by mistake:* `mise run untag -- v0.2.0 --remote`, then
  `gh release delete v0.2.0` if a release was created.

The npm-only workflow is a separate, manual path:
`mise run publish-npm` (or `make publish-npm`) dispatches
`.github/workflows/publish-npm.yml` from the current branch, e.g. for a
pre-release or a retry; already-published versions are skipped. Both paths need
the `NODE_AUTH_TOKEN` repository secret described under *Publishing the plugin
package* in section 6.

## 2. Concepts

| Term | Meaning |
|---|---|
| **Inventory** | Everything OpenCode can see: skills from every root, MCP servers, instruction files, with token costs |
| **Profile** | An allowlist of skill IDs and MCP servers + a model and a context window |
| **Soft apply** | Writes a normal OpenCode agent with permission rules. Switch to it with Tab/`/agent`. Instant, per session, leaves servers connected |
| **Hard apply** | Writes an isolated runtime config with unselected servers `disabled` and launches a private server. Saves context *and* connections |
| **Fixed prompt** | Base harness + skill catalog + MCP instructions + instruction files, before any conversation |
| **Measured / estimated** | MCP cost from a real `initialize` probe, or the 120-token fallback |

Profiles are plain JSON in `~/.config/ocstudio/profiles/`. Nothing is hidden.

## 3. Tutorial: from 300 skills to a profile that fits

### Step 1 — look at the damage

```sh
ocstudio-cli scan
```

```
skills: 297 (250 advertised, 46 denied globally)
  catalog tokens: ~22321 (visible)
mcp servers: 37 (9 enabled, 9 measured)
instructions: ~620 tokens (1 files)
```

`ocstudio-cli doctor` explains what is wrong:

```sh
ocstudio-cli doctor
```

Typical output: large catalog, compatibility roots, long descriptions, a fixed
prompt that cannot fit 32k.

### Step 2 — measure the MCP servers

```sh
ocstudio-cli measure                 # enabled servers
ocstudio-cli measure --all           # include disabled ones
ocstudio-cli measure --server context7 --server codegraph
```

```
server                 tokens   chars  status
ingetrazo                1037    4046  ok
context7                  466    1761  ok
codegraph                 370    1377  ok
```

The estimate was 120/server. Real values can be 8× higher, which is why the
budget moved after measuring. Results are cached in
`~/.config/ocstudio/measurements.json`.

### Step 3 — create profiles

```sh
ocstudio-cli profile new lean --preset lean
ocstudio-cli profile new work --preset full
ocstudio-cli profile list
```

`lean` selects `opencode`, `report`, `find-skills` and no servers.
`full` selects every curated `opencode`/project skill and every globally enabled
server.

### Step 4 — check the budget

```sh
ocstudio-cli budget lean
ocstudio-cli budget work
```

```
profile: lean  (window 32000)
  base             2500
  skills             82
  mcp                 0
  instructions      620
  total            3202  10%
```

If the total is above ~60% of the window, remove skills/servers or pick a leaner
profile.

When `scan --native` has cached model metadata, `budget` also prints the native
model window and, if it differs from the profile window, a hint to adopt it with
`ocstudio-cli profile set PROFILE --window auto`. The estimate remains a fast
preflight; compare it with a live session:

```sh
ocstudio-cli compare lean --session <session-id>
ocstudio-cli compare lean --session <session-id> --json
```

`compare` reads OpenCode's experimental context-usage endpoint and shows the
native prompt (system + tool definitions), bucket breakdown (including Code
Mode/skills/MCP), estimated total, step usage/cache, and the delta from the
studio estimate. Without `--session`, it compares the estimate with cached
native model/skill/tool metadata only.

`launch` warns when the profile's fixed prompt exceeds its configured window,
and the GUI launcher marks that profile in red; the profile is not changed
automatically. Adopt native model metadata explicitly with `--window auto`, or
raise the window/adjust the profile.

### Step 5 — apply and launch

```sh
ocstudio-cli apply work
ocstudio-cli launch work
```

`apply` writes:

- `~/.config/opencode/agents/ocstudio-work.md` — native profile agent
- `~/.config/ocstudio/runtime/work/` — isolated runtime (used by `--strict`)

`launch work` creates a new session through the shared OpenCode service with the
generated native agent and model, then opens it in the current terminal. The
agent carries the profile's permission rules; the TUI cannot substitute its
last-used model. `launch work --strict` keeps the legacy isolated path: it
starts `opencode --standalone` with
`OPENCODE_CONFIG_DIR=~/.config/ocstudio/runtime/work`, where OpenCode sees only
the profile's skills and servers. Inherited
`OPENCODE_MODEL`/`OPENCODE_CONFIG*` variables are cleared for both paths. Both
run in the profile's launch directory — set it with the GUI's **Dir…** button,
or override it per launch with `--directory` (which must come before the `--`
passthrough arguments).

To use the native profile agent in your normal OpenCode window, press Tab (or
`/agent`) and choose `ocstudio-work`. No restart is needed.

### Step 6 — verify it worked

```sh
ocstudio-cli budget work
```

and in OpenCode:

```
/agent          → ocstudio-work
```

The first request's fixed prompt is now the profile's total, not the full
inventory.

## 4. GUI tour

Launch:

```sh
ocstudio
ocstudio --profile work
ocstudio --profile work --tab mcp
```

- **Top bar** — profile picker, New/Clone/Delete, Refresh, Save, Apply, Revert,
  Launch…, Dir…; name, model and context window (32k/128k/200k/1M presets). Every
  control has a tooltip. **Dir…** sets the profile launch directory; the
  Launch… dialog uses the selected project or session directory. **Providers**
  switches to the global provider tab (scan localhost, probe, test, add, edit,
  remove).
- **Left panel** — profiles with skill/server counts; inventory summary.
- **Skills tab** — checkbox per skill, exact cost, source root, `denied globally`
  tag, filter, All/None.
- **MCP servers tab** — checkbox per server, measured or estimated cost,
  **Measure enabled** / **Measure all**, spinner while probing.
- **Providers tab** — global list of configured providers with model buttons,
  Test/Edit/Remove; **Scan localhost** probes Basalt (:8080), Ollama (:11434),
  LM Studio (:1234) and vLLM (:8000); quick-add presets and an add/edit form.
  It works without selecting a profile.

![MCP tab with measured costs](screenshot-mcp.png)

In the screenshot, `context7` costs 466 tokens and `ingetrazo` 1037 because both
were measured; the `~120t` rows are unmeasured estimates. `globally off` marks
servers disabled in the global config — they are still listed so a profile can
turn them back on.
- **Instructions tab** — files merged into every request with token counts;
  add extra files per profile.
- **Findings tab** — the same checks as `ocstudio-cli doctor`.
- **Bottom bar** — budget vs window with a colored bar and the breakdown.

### Launching projects and sessions

**Launch…** opens the session browser. Projects and sessions load in the
background from the same OpenCode service used by Desktop. Recent projects appear
first; global, temporary and missing directories are hidden unless **Show
archived, global and missing projects** is enabled. Select a project to see its
sessions, then choose a session or **+ New session**. **Include child sessions**
adds forked sessions to the list. The filter matches project names/directories
and session titles/directories.

- **None** resumes without changing a session. A selected profile switches the
  session to the profile’s native agent before opening. The experimental
  **permission overlay** checkbox keeps the current agent and applies session
  permission rules instead.
- **New session** creates a session in the selected project directory; a chosen
  profile sets its agent and model (native agent only; no session permission
  copy or overlay marker).
- **Fork session** creates and opens a child conversation. A chosen profile is
  switched onto the child agent (or the experimental overlay), not the parent.
- **Strict terminal isolation** is available only for new terminal sessions with
  a profile. It uses the profile runtime config and `--standalone`; it does not
  target Desktop or change an existing session.

Terminal uses the shared OpenCode service. Desktop opens the selected session via a
validated deep link. Project/session requests and launch preparation run off the
render thread. Applying a profile to a busy session takes effect at its next
step boundary. Keyboard shortcuts: `/` focuses the filter, Up/Down moves the
selection, Enter runs the primary action, and Esc closes the dialog. Changing
target resets the profile selection; choose it again if needed.

### Model picker

The model field is an editable dropdown, not a plain text box:

1. type any `provider/model` and press Enter (free text always wins);
2. the first three entries are the models most recently **saved, applied,
   launched or selected** in OC Context Studio;
3. a separator follows, then the models detected from
   `opencode models` — the providers and accounts the installed OpenCode can
   actually reach — plus any models declared by custom providers in the active
   config;
4. a `refresh` action re-runs detection; the list is also refreshed in the
   background at startup and cached in `~/.config/ocstudio/models.json`.

The detected catalog has its own scroll area below the recent entries, so the
three recents stay visible while you browse the full list.

![Model picker: recents and the detected catalog](screenshot-model-picker.png)

`Use provider default` clears the model so the session keeps whatever the
session/model selector chose. The list is filtered as you type.

Recents are shared with the CLI: `ocstudio-cli profile set ... --model` and `ocstudio-cli apply`
also record them. Inspect them with `ocstudio-cli models --recent`.

### Test connection

The **Test connection** button next to the model field is enabled only when a
syntactically valid `provider/model` is present (both halves non-empty, no
whitespace). Pressing it sends one tiny prompt through a temporary config that
denies every tool and every skill, so the probe costs only the base prompt
(typically ~300–700 tokens, a fraction of a cent) and cannot run tools.

The result window shows:

- **Connected** or **Connection failed**;
- the model, wall-clock latency, input/output tokens and cost;
- the model's reply (usually `OK`) or the provider's error message.

The probe uses `opencode run --standalone` with a temporary
`OPENCODE_CONFIG_DIR`. Your profiles and global config are not modified, the
session is created archived and deleted afterwards. A test can take up to 90
seconds on slow providers.

The same check is available from the shell:

```sh
ocstudio-cli test-model console-deepseek/deepseek-flash
```

![Model connection test](screenshot-test-connection.png)

### Custom model providers

The **Providers** tab and `ocstudio-cli provider` probe, test and declare
arbitrary **OpenAI-compatible** or **Anthropic-compatible** endpoints (for
example a local Basalt server or a gateway) in the active native OpenCode
config. The tab is global: it works without selecting a profile and lists every
provider written to the active config.

For a local ad-hoc server:

1. Start the server yourself (OC Context Studio does not supervise it).
2. Open **Providers** and click **Scan localhost**, or pick a quick-add preset
   (Basalt, Ollama, LM Studio, vLLM). A custom URL is also accepted.
3. Review the probed models and click **Add provider**.
4. Click a `provider/model` button to put it in the current profile, or
   **Test** / **Edit** / **Remove** it later.

Probe, test, add, edit and remove work the same way as the CLI:

- **Probe** fetches the model list with `curl`. A root URL tries `/v1/models`
  then `/models`; a path base URL tries `<base>/models`, then `/v1/models`.
  An `/models` URL is used as-is. Model metadata (name, context/output
  limits, modalities, reasoning efforts, tools) is parsed when present.
- **Add** writes a V2 `providers.<id>` entry through the comment-preserving,
  validated, backed-up config editor, using
  `@opencode/ai/providers/openai-compatible` or
  `@opencode/ai/providers/anthropic-compatible` with `settings.baseURL` and
  explicit model metadata.
- **Test** sends one tiny completion (`POST /chat/completions`, or
  `POST /messages` with `x-api-key` and `anthropic-version` headers) and
  reports status, latency and reply/error.
- **List / Remove** show the kind, package block, base URL, models and
  credential reference, or remove an entry (backed up first).

Credentials are stored only as `{env:VAR}` references. A literal token can be
supplied for one probe/test via `--api-key-stdin` (the GUI's one-time field);
it stays in memory, is passed to `curl` through stdin config rather than
argv, and is never written. `provider add` refuses a literal token without
`--api-key-env VAR`.

```sh
# probe a no-auth local OpenAI-compatible endpoint and test the first model
ocstudio-cli provider probe http://127.0.0.1:8080/v1 --test

# declare it, storing only an env reference
ocstudio-cli provider add basalt --url http://127.0.0.1:8080/v1 \
  --api-key-env BASALT_API_KEY --test

# Anthropic-compatible endpoint; read the one-time token from stdin
printf '%s\n' "$ANTHROPIC_API_KEY" | ocstudio-cli provider add claude-local \
  --url http://127.0.0.1:9000/v1 --kind anthropic \
  --api-key-env ANTHROPIC_API_KEY --api-key-stdin --test

# test a configured provider (uses the declared env reference)
ocstudio-cli provider test basalt
ocstudio-cli provider test claude-local --model claude-local

# no /models endpoint: declare models manually
ocstudio-cli provider add manual --url http://127.0.0.1:9000/v1 \
  --kind anthropic --no-probe --model claude-local

# validate a declared provider's model list against the live endpoint
ocstudio-cli provider sanitize basalt           # dry run: report only
ocstudio-cli provider sanitize basalt --test    # also send one tiny request per model
ocstudio-cli provider sanitize basalt --apply   # rewrite the entry, keeping working models
ocstudio-cli provider sanitize basalt --check   # non-zero exit when anything is stale (timers)

ocstudio-cli provider list
ocstudio-cli provider remove basalt

# probe common localhost servers (Basalt, Ollama, LM Studio, vLLM)
ocstudio-cli provider discover
ocstudio-cli provider discover --json
```

Probe/test failures exit non-zero and report the HTTP status without echoing the
token. A slow local model that cold-starts may take up to 90 seconds to answer
a test. Added/removed providers are immediately included in `scan`, `models`
and completion candidates; declared `limit.context` values also feed
`profile set PROFILE --window auto`.

The budget bar turns amber above 55% and red above 80%. The GUI runs measurement
on a background thread, so costs update while it works.

Applying from the GUI saves the profile first. `Launch` creates or opens the
session through the shared OpenCode service with the native profile agent (or
the experimental overlay), in the selected project/session directory.
**Strict terminal isolation** remains an opt-in checkbox for new terminal
sessions and writes/uses the isolated runtime. **Dir…** at the end of the top
bar sets the profile launch directory; the tooltip shows the current value.

## 5. Recipes

Copy these as starting points and adjust with `ocstudio-cli profile set`.

### 32k local model

```sh
ocstudio-cli profile new tiny --preset lean
ocstudio-cli profile set tiny --window 32000 --model ollama/qwen3:8b
ocstudio-cli budget tiny
```

Keep 3–5 skills and zero MCP servers. Add only the server whose instructions you
measured and need.

### Embedded / firmware

```sh
ocstudio-cli profile new embedded --preset lean
ocstudio-cli profile set embedded \
  --add-skill esp-idf --add-skill zephyr-core --add-skill domain-embedded \
  --add-mcp espressif-docs --add-mcp context7 \
  --window 64000
```

### Web / API

```sh
ocstudio-cli profile new web --preset lean
ocstudio-cli profile set web \
  --add-skill axum-rust --add-skill api-design --add-skill postgres-best-practices \
  --add-skill jwt-handling --add-mcp context7 --add-mcp gh_grep
```

### CAD / BIM

```sh
ocstudio-cli profile new cad --preset lean
ocstudio-cli profile set cad \
  --add-skill kicad --add-skill freecad --add-skill ifc --add-skill bim \
  --add-mcp kicad-mcp --add-mcp freecad --add-mcp ifc
```

Note that `kicad-mcp`, `freecad` and `ifc` are heavy; measure them first and
check the budget.

### Documents / books

```sh
ocstudio-cli profile new books --preset lean
ocstudio-cli profile set books \
  --add-skill pdf --add-skill epub --add-skill ebook2pdf \
  --add-mcp pdf-toolbox --add-mcp epub
```

## 6. Onboarding skills and MCP servers

OC Context Studio installs directly into native OpenCode locations:

- **Skills** go into the active native skills root (`~/.config/opencode/skills/<id>`,
  or `$OPENCODE_CONFIG_DIR/skills` when that override is set).
- **MCP servers** go into `mcp.servers.<name>` in the active native config
  (`~/.config/opencode/opencode.jsonc` or `opencode.json`), **disabled by
  default**.

A provenance catalog at `~/.config/ocstudio/library/catalog.json` records which
entries OC Context Studio installed (source and time, mode 0600). Only those
catalog entries are removed by the studio commands. Inventory and profiles read
the native roots/config, so installed items behave like any other native skill
or MCP server.

Native profile agents still gate unselected skills and tools with permissions,
but an MCP server must also be enabled globally to connect in normal sessions
(`ocstudio-cli mcp enable NAME`). Strict runtime profiles can enable selected
servers for that process. The old `library/skills` and `library/mcp.json` are
legacy migration inputs and are not loaded automatically; see **Migrating the
legacy library** below.

### Skills

The Skills tab has an **Add skill…** button. The Source field accepts:

| Source | Example |
|---|---|
| Local directory containing `SKILL.md` | `/home/me/skills/review` |
| Local Markdown file | `~/Downloads/SKILL.md` |
| HTTPS URL to `SKILL.md` | `https://example.com/skills/review/SKILL.md` |
| OpenCode HTTP catalog (`index.json`) | `https://example.com/.well-known/skills/index.json` |
| GitHub repository or subdirectory | `github:owner/repo` or `github:owner/repo/skills/review` |

The id defaults to the source name, slugified; override it in the dialog. The
install copies supporting files too (references, scripts), skipping symlinks,
hidden files, `.git` and `node_modules`. Limits: 5 MB / 500 files. `SKILL.md`
must have a non-empty `description` in its frontmatter, otherwise OpenCode would
not advertise it.

CLI:

```sh
ocstudio-cli skill add /home/me/skills/review
ocstudio-cli skill add github:owner/repo/skills/review --id review
ocstudio-cli skill add https://example.com/skills/review/SKILL.md
ocstudio-cli skill list
ocstudio-cli skill remove review
```

To create a new skill and install its starter `SKILL.md` in the native skills root:

```sh
ocstudio-cli skill new review --description "Use when reviewing code changes"
```

`skill new` writes `~/.config/opencode/skills/review/SKILL.md`; `skill
create` aliases `skill new` and `skill install` aliases `skill add`. The starter
has the required `name` and `description` frontmatter plus sections to fill in.
It is not selected in a profile automatically, so add it with `profile set
<profile> --add-skill review` and re-apply the profile. The GUI's **Add skill…**
dialog installs existing skills; new scaffolds are created from the CLI.

`skill remove` removes the native directory and the catalog entry only for a
skill OC Context Studio installed. Untracked native skills are left alone.

The new skill is selected automatically in the current profile when installed
through the GUI (the GUI marks it unsaved; Save applies it).

![Onboarding a skill](screenshot-onboard.png)

### MCP servers

The MCP tab has an **Add MCP…** button:

- **Remote (HTTP)** — a Streamable HTTP URL, plus optional `KEY=VALUE` headers.
- **Local (stdio)** — a command (space-separated arguments), optional environment
  variables and a working directory.

Use `{env:NAME}` placeholders for tokens instead of pasting secrets. Adding a
server never executes it; it only writes configuration. The config write
preserves comments, validates with `json5` and backs up the original. New
servers are written **disabled** so they add no context cost or connection until
you enable them. In the inventory, servers disabled in the native config show a
`[disabled]` tag. The profile checkbox controls permission rules, not global
enablement.

CLI:

```sh
ocstudio-cli mcp add-remote context7 --url https://mcp.context7.com/mcp
ocstudio-cli mcp add-remote private --url https://mcp.example.com/mcp \
  --header 'Authorization=Bearer {env:MCP_TOKEN}'
ocstudio-cli mcp add-local my-server --env API_KEY={env:API_KEY} -- npx -y @scope/server
ocstudio-cli mcp add-local my-server --enable -- npx -y @scope/server   # write enabled
ocstudio-cli mcp list
ocstudio-cli mcp enable my-server
ocstudio-cli mcp disable my-server
ocstudio-cli mcp remove my-server
```

For local commands, arguments are split on spaces; quoting is not interpreted.

`mcp list` shows the source, native enabled/disabled state and target of servers
installed by OC Context Studio. `mcp remove` removes the server from the native
config and the catalog; untracked native servers are preserved unless you pass
`--force` (which removes the native entry through the backed-up config editor).

### Migrating the legacy library

Entries left in `~/.config/ocstudio/library/skills/` and
`~/.config/ocstudio/library/mcp.json` by older versions are no longer merged
into profiles. Project them explicitly:

```sh
ocstudio-cli library project
ocstudio-cli library project --force
ocstudio-cli library project --json
```

The command backs up the legacy library under
`~/.config/ocstudio/library/backups/legacy-<timestamp>/`, copies skills into the
native skills root, projects servers into the native config **disabled**, and
records provenance. Existing native destinations are skipped unless `--force`;
with `--force` they are backed up before being replaced. The deprecated
`ocstudio` self MCP is skipped and not projected. `doctor` warns while legacy
entries remain, and `skill list`/`mcp list` print a migration hint. Enable any
projected server with `ocstudio-cli mcp enable NAME`.

### Compatibility: `mcp export`

Native onboarding no longer needs an export step. `mcp export` remains for
legacy `library/mcp.json` entries and to flip the native `disabled` flag for a
tracked server:

```sh
ocstudio-cli mcp export my-server              # legacy -> native, disabled
ocstudio-cli mcp export my-server --enable     # legacy -> native, enabled
ocstudio-cli mcp export my-server --force      # overwrite an existing native entry
```

For a tracked native server, `mcp enable` / `mcp disable` are preferred. Config
edits write only `mcp.servers.<name>`, preserve comments, validate with a JSONC
parser, and back up the original under the active config dir's
`backups/mcp-<timestamp>/` (or `mcp-remove-<timestamp>/`).

### Use ocstudio from agents (plugin package, MCP compatibility)

The primary agent-facing surface is the plugin package (`plugins/ocstudio`):
composer commands, a typed RPC contract and opt-in read-only tools
(`agentTools: true`). See `PLUGINS.md`.

`ocstudio-cli mcp serve` remains as a compatibility MCP server on stdio for
clients that cannot load an OpenCode plugin. It is read-only by default
(`--allow-mutations` restores the legacy 22-tool management surface), and
profile presets no longer select it. To add it explicitly to a legacy profile:

```sh
ocstudio-cli mcp add-local ocstudio -- ocstudio-cli mcp serve --allow-mutations
ocstudio-cli mcp enable ocstudio
ocstudio-cli profile set <profile> --add-mcp ocstudio
ocstudio-cli apply <profile>
```

Tool names are prefixed by the MCP server name (for example `ocstudio_scan`).
Omit `--allow-mutations` for inspection only. Interactive launch,
project/session browsing and plugin management stay in the CLI. The full tool
catalog and the HTTP/REST analysis are in
[AGENT_API.md](AGENT_API.md).

The add command writes the native config disabled by default; `mcp enable` lets
normal OpenCode sessions connect to it. Prefer the plugin package; this server
is compatibility-only.

### Publishing the plugin package (maintainers)

The package publishes to npm as **`ocstudio-plugin`** (its version tracks the
app version). Publishing runs from CI:

- **Tagged release:** the Release workflow (`.github/workflows/release.yml`)
  publishes `plugins/ocstudio` after the release assets; the tag, Cargo,
  changelog and package.json versions must agree.
- **Manual, no tag:** dispatch the "Publish npm package" workflow
  (`.github/workflows/publish-npm.yml`) to publish from a branch — used for
  pre-releases and retries; versions already on npm are skipped.

```sh
mise run publish-npm            # or: make publish-npm
# equivalent: gh workflow run publish-npm.yml -R skp1964-dev/oc-context-studio
scripts/release.sh watch publish-npm.yml   # follow this workflow (release-watch follows Release)
```

The version has to be bumped and consistent first (*Releasing* in section 1).
Both paths need the `NODE_AUTH_TOKEN` repository secret: a **granular**
npm token (created on npmjs.com — the classic Automation type no longer
exists) with **"Bypass two-factor authentication" checked**, Read-and-write
permission and All-packages scope, because the account enforces 2FA for
publish. CI publishes also require `plugins/ocstudio/package.json` to
carry a `repository` field matching the GitHub repo — npm's provenance
check rejects a missing or mismatching one with E422. If the first
publish of a new package name fails with a transient E404, re-run the
job after a few minutes before changing the token. A local `npm publish`
is an interactive-terminal fallback only; CI publishes carry provenance,
local ones do not. Full procedure and the 2026-12-20 troubleshooting
log: [PACKAGING.md](PACKAGING.md) (npm package section) and
`docs/design-revision/PUBLISH-PREP.md`.

## 7. CLI reference

```
ocstudio-cli completions <bash|zsh|fish|powershell|elvish>   # static script
# dynamic bash: source <(COMPLETE=bash ocstudio-cli)
ocstudio-cli scan [--json] [--cwd DIR] [--native]
ocstudio-cli doctor [PROFILE] [--cwd DIR]
ocstudio-cli models [--recent] [--refresh] [--json]
ocstudio-cli skill add SOURCE [--id ID] [--force]
ocstudio-cli skill new ID --description TEXT [--force]
ocstudio-cli skill list
ocstudio-cli skill remove ID
ocstudio-cli mcp add-remote NAME --url URL [--header K=V]... [--force] [--enable]
ocstudio-cli mcp add-local NAME [--env K=V]... [--cwd DIR] [--force] [--enable] -- CMD [ARGS...]
ocstudio-cli mcp serve [--allow-mutations] [--read-only]
ocstudio-cli mcp enable NAME
ocstudio-cli mcp disable NAME
ocstudio-cli mcp export NAME [--enable] [--force]   # deprecated compatibility
ocstudio-cli mcp list
ocstudio-cli mcp remove NAME [--force]
ocstudio-cli library project [--force] [--json]
ocstudio-cli test-model <provider/model>
ocstudio-cli agent render PROFILE [--json]
ocstudio-cli agent export [--dir DIR] [--out FILE]
ocstudio-cli agent eval FIXTURES [--model PROVIDER/MODEL] [--api-key-env VAR]
                        [--api-key-stdin] [--max-steps N] [--json]
ocstudio-cli ask [PROMPT]... [--model PROVIDER/MODEL] [--api-key-env VAR]
                 [--api-key-stdin] [--max-steps N] [--trace FILE | --no-trace] [--json]
ocstudio-cli console [--model PROVIDER/MODEL] [--api-key-env VAR] [--api-key-stdin]
                     [--max-steps N]
ocstudio-cli provider probe URL [--kind openai|anthropic] [--api-key-env VAR] [--api-key-stdin]
                               [--model ID]... [--test] [--json]
ocstudio-cli provider add ID --url URL [--name NAME] [--kind openai|anthropic]
                            [--api-key-env VAR] [--api-key-stdin] [--model ID]...
                            [--no-probe] [--test] [--force] [--json]
ocstudio-cli provider test ID [--model ID] [--api-key-env VAR] [--api-key-stdin] [--json]
ocstudio-cli provider sanitize ID [--api-key-env VAR] [--api-key-stdin] [--test] [--apply] [--check] [--json]
ocstudio-cli provider list [--json]
ocstudio-cli provider discover [--json]
ocstudio-cli provider remove ID [--json]
ocstudio-cli measure [--all] [--server NAME]... [--timeout SECS] [--json] [--cwd DIR]
ocstudio-cli budget PROFILE [--json] [--cwd DIR]
ocstudio-cli compare PROFILE [--session ID] [--json] [--cwd DIR]
ocstudio-cli apply PROFILE
ocstudio-cli launch [PROFILE] [--profile NAME] [--directory DIR] [--strict] [--use-desktop] [--choose] [-- OPENCODE ARGS...]
ocstudio-cli projects [--all] [--json]
ocstudio-cli sessions [--project ID] [--cwd DIR] [--limit N] [--all] [--children] [--json]
ocstudio-cli launch --session ID [--profile NAME] [--overlay] [--use-desktop] [--choose]
ocstudio-cli profile unapply --session ID
ocstudio-cli revert PROFILE
ocstudio-cli profile list [--json]
ocstudio-cli profile new NAME [--preset full|lean|empty] [--from PROFILE]
ocstudio-cli profile show NAME
ocstudio-cli profile delete NAME
ocstudio-cli profile set NAME [--add-skill ID]... [--rm-skill ID]...
                       [--add-mcp NAME]... [--rm-mcp NAME]...
                       [--hard-off NAME]... [--model P/M] [--window N|auto]
                       [--description TEXT]
                       [--subagent ID]... [--deny-all-subagents]
ocstudio-cli plugin status [--json]
ocstudio-cli plugin register-opencode [--scope global|project] [--package SPEC] [--force] [--dry-run]
ocstudio-cli plugin unregister-opencode
ocstudio-cli plugin register-desktop [--dir PATH]   # deprecated alias, same entry
ocstudio-cli plugin unregister-desktop
ocstudio-cli plugin doctor
ocstudio-cli plugin-handshake
```

The former `--use-rune`, `register-rune` and `unregister-rune` names remain
accepted aliases.

Examples:

```sh
ocstudio-cli profile set work --rm-skill azure-ai --add-skill kicad
ocstudio-cli profile set work --window auto --model deepseek/deepseek-v4-pro
ocstudio-cli compare work --session <session-id>
ocstudio-cli launch work
ocstudio-cli launch work --strict --directory ~/code/work -- --continue
ocstudio-cli scan --json | jq '.servers[] | select(.measured)'
```

Exit codes: `0` success, `1` error (message on stderr).

### Plugin surfaces

The studio ships **one** plugin package (`plugins/ocstudio`):

- **Server part** — `/ocstudio` composer command, the typed RPC contract and
  opt-in read-only `ocstudio_*` tools (`agentTools: true`). No mutating agent
  tool is registered.
- **Desktop GUI part** — a Context Studio panel (profile list, budget, apply,
  refresh) and commands, using the RPC through `Server.RpcAsync` (contract
  1.22, `server-rpc` capability).

Management is native: add the package to the `plugins` array, or use
`opencode plugin add ocstudio-plugin` once published. Desktop loads the GUI part
from the same entry after approval. `ocstudio-cli plugin register-opencode`
writes that local entry (backed up first, never rewriting the rest of the
file); `register-desktop` is a deprecated alias that registers the same entry.
`ocstudio-cli plugin doctor` validates the package and reports binary
discoverability.

`ocstudio-cli scan --native` refreshes the cached native snapshot
(`~/.config/ocstudio/native-snapshot.json`) from the running plugin: effective
tools (including app/client MCP servers and plugin tool groups) and effective
skills (MCP `<server>:<skill>`, catalog and embedded `skill://` skills).
Ordinary scans and profile/apply rule generation read that cache for up to a
week, so resources that never appear in config are still covered by profile
rules.

```sh
ocstudio-cli plugin register-opencode
ocstudio-cli plugin status            # what's registered and where
ocstudio-cli plugin doctor            # consistency + discoverability checks
```

`ocstudio-cli plugin-handshake` returns a machine-readable `{version, commands}` contract
so the plugins can detect schema drift.

## 8. Per-session switching without launching

The native profile agent is the fastest path:

1. `ocstudio-cli apply lean`
2. In OpenCode, press Tab or `/agent` and pick `ocstudio-lean`.

The next model step recomputes the skill list and MCP tool snapshot. Unselected
skills and MCP instruction blocks disappear; AGENTS.md and configured
instruction files remain, and the conversation stays.

This is the mechanism to use when a session is already open and the model starts
to struggle. You can also apply a profile to a live session from the CLI, then
open it in the terminal or Desktop:

```sh
ocstudio-cli projects
ocstudio-cli sessions --project <project-id>
ocstudio-cli launch --session <session-id> --profile lean
ocstudio-cli profile unapply --session <session-id>
```

Applying a profile switches the session to the profile's native agent, which
also selects the profile's model; unapply restores the previous agent when it is
still the applied one. `--overlay` (experimental) keeps the current agent and
patches session permissions instead; unapply removes only the rules OC Context
Studio recorded and preserves foreign rules. Neither path disconnects MCP
servers or changes shared instruction files.

`ocstudio-cli launch PROFILE` and `launch --profile NAME` (without `--session`)
create a new native-agent session through the shared service. Add `--strict` for
the legacy isolated runtime + `--standalone` escape hatch.

## 9. Files and state

| Path | Purpose |
|---|---|
| `~/.config/ocstudio/profiles/*.json` | profile definitions (edit or version them) |
| `~/.config/ocstudio/measurements.json` | cached MCP instruction costs |
| `~/.config/ocstudio/models.json` | detected model list (cache) |
| `~/.config/ocstudio/recent_models.json` | recently used models (first three are shown) |
| `~/.config/ocstudio/library/catalog.json` | provenance catalog of native installs (mode 0600) |
| `~/.config/ocstudio/library/skills/` | legacy pre-P1 skills awaiting `library project` (not loaded) |
| `~/.config/ocstudio/library/mcp.json` | legacy pre-P1 MCP servers awaiting `library project` (not loaded) |
| `~/.config/ocstudio/library/backups/` | backups made by `library project` |
| `~/.config/opencode/skills/<id>/` | skills installed by onboarding (native root) |
| `~/.config/opencode/opencode.jsonc` | native config: MCP servers and custom `providers`, edited only by explicit onboarding/enable/disable/remove/export/project/provider add-remove |
| `~/.config/ocstudio/runtime/<name>/` | generated isolated config for launches |
| `~/.config/opencode/agents/ocstudio-*.md` | generated native profile agents |
| `~/.local/share/applications/ocstudio.desktop` | menu entry |
| `~/.config/autostart/ocstudio.desktop` | login autostart |
| `~/.config/opencode/backups/<label>-<timestamp>/` | pre-edit backups (config edits, plugin registration) |

Everything generated is named `ocstudio-*` or lives under
`~/.config/ocstudio/runtime`. `ocstudio-cli revert <name>` removes the agent and runtime
directory; `ocstudio-cli profile delete <name>` also removes the profile definition.

## 10. Troubleshooting

**A 32k model still refuses to start.**
Run `ocstudio-cli budget <profile>`. If the total is near the window, remove skills and
servers, or use `lean`. Remember that MCP costs only drop after measuring
unmeasured servers.

**Skills I denied globally still show up.**
A profile's `allow` rules are evaluated after the global `permissions`, and the
last match wins. Either remove the skill from the profile (the GUI checkbox) or
remove it from the profile's `skills` list.

**MCP tools are still visible after applying a profile.**
Check that the session is on the `ocstudio-*` agent. Existing sessions keep the
agent chosen when they were created. Use `/agent` or switch with
`ocstudio-cli launch --session ID --profile NAME`; use `--strict` for full
isolation. A globally enabled MCP server can still connect while its tools are
denied by the profile.

**`ocstudio-cli launch` opened a different model.**
The launch pre-creates a session carrying the profile model/agent and passes
`--session`, which fixes the TUI's last-used-model behaviour. If the model still
shows as unavailable, its provider is missing from the active config/auth store;
strict runtime configs are generated from the global config, so add the provider
there and re-apply. Native new sessions reject session-selection arguments;
use `--session ID` or `--strict` for those legacy flows. `--prompt` opens
without a prepared session.

**A server will not measure.**
`HTTP 401 (needs OAuth/headers)` means the probe does not have credentials.
Sign in with `/mcps` in OpenCode, or put the required header/API key in the
server config with `{env:NAME}`. The profile still works; the cost stays the
120-token estimate.

**The GUI measure button seems stuck.**
It probes sequentially with a 30s timeout per server. Watch the spinner and the
status line; use **Measure enabled** to skip disabled servers.

**Config got into a bad state after manual edits.**
Restore from `~/.config/opencode/backups/<label>-<timestamp>/`, then
`opencode reload`. Normal apply/profile operations do not edit `opencode.jsonc`;
explicit onboarding, migration, export and plugin-registration commands do, through
that backed-up path.

**The menu entry does not appear after `apt install`.**
The package installs `/usr/share/applications/ocstudio.desktop` and the icon
under `/usr/share/icons/hicolor`. A source install via `make install-desktop`
also writes `~/.local/share/applications/ocstudio.desktop`, which points at
`~/.local/bin/ocstudio` and takes precedence over the package entry; the
package entry points at `/usr/bin/ocstudio`. If the menu looks stale after
reinstalling, rebuild the cache (`kbuildsycoca6 --noincremental` on KDE) or log
out and back in. Confirm the package entry with
`desktop-file-validate /usr/share/applications/ocstudio.desktop`.

**`mise run <task>` fails with "config files ... are not trusted".**
Run `mise trust` once in the checkout. It also happens when `HOME` is
overridden (the mise `cargo` shim cannot find `~/.config/mise`), so redirect
installs with `PREFIX`/`PLUGIN_DIR`/... instead of changing `HOME`.

**`mise run install` did not install anything.**
It is only `cargo fetch`. Use `mise run install-local` (source install into
`~/.local`) or `mise run install-deb` (package).

**`mise run rebuild-deb` is slow.**
`clean-deb` also runs `cargo clean`, so rebuilds are cold. Use `mise run package`
or `install-deb` for incremental builds.

**`verify-deb` says the package was not found.**
It inspects `../oc-context-studio_<version>_<arch>.deb` for the version in
`debian/changelog`; run `mise run package` first (or `clean-deb` removed it).

**Release/CI task errors.**
`gh is not authenticated` -> `gh auth login`. `... is not on origin` ->
push the tag (`mise run release-push`) before `release-dispatch`. A failed
Release run for a correct tag -> `mise run release-dispatch -- vX.Y.Z`. Full
recovery table: `docs/PACKAGING.md`.

**Autostart is annoying.**
`make uninstall-autostart` (or delete
`~/.config/autostart/ocstudio.desktop`).

## 11. FAQ

**Does this replace OpenCode's config?**
No. Apply/profile operations write generated agents and a separate runtime
directory; your global config is read. Only explicit onboarding, migration,
export and plugin-registration commands edit `mcp.servers`/`plugins` through
the validated backup-and-atomic path.

**Do onboarded skills and MCP servers affect my normal OpenCode sessions?**
Yes, natively: skills land in the active skills root and MCP servers in the
native config (disabled by default). Enable a server with `mcp enable NAME`
before normal sessions connect. Legacy `~/.config/ocstudio/library` entries are
not loaded until `library project`, and profile agents still gate unselected
skills/tools with permissions.

**Do profiles share credentials and sessions?**
Yes. `OPENCODE_CONFIG_DIR` changes configuration discovery, not the data
directory. Profiles are context choices, not accounts. Custom providers store
only `{env:VAR}` references; export the variables in the environment OpenCode
runs in (and in your shell for `provider test`).

**Why not edit descriptions automatically?**
Descriptions carry the trigger phrases that make skill selection work. The app
reports long ones; trimming is a deliberate edit with a backup, not a bulk
rewrite.

**Can I use the same profile in two terminals?**
Yes: native profile sessions share the OpenCode service and can differ per
session. `--strict` starts a private `--standalone` runtime instead.

**What about plugins?**
Strict mode uses an isolated config directory, so local plugin folders under
`~/.config/opencode/plugins` are not loaded there (plugins explicitly listed in
the shared config are preserved). Use a normal native launch if you need local
plugins.

**Uninstall.**
`make uninstall-autostart`, remove `~/.local/bin/ocstudio-cli` and
`~/.local/bin/ocstudio`, and delete `~/.config/ocstudio`. Generated
`ocstudio-*` agents can be removed with `ocstudio-cli revert` before deleting the app.
Onboarded skills/MCP servers are native items: remove them first with
`ocstudio-cli skill remove` / `mcp remove` (or delete them directly), because
the studio catalog is the tracking record.
