# User Guide & Tutorial

OC Context Studio keeps OpenCode's fixed prompt small and task-shaped. You
define **profiles** (which skills and MCP servers a session may see), see what
each one costs in tokens, and launch or switch with one action.

- CLI: `ocs`
- GUI: `ocstudio`

![Skills tab](screenshot-skills.png)

## 1. Install

From the latest GitHub release:

```sh
# Debian / Ubuntu: installs /usr/bin/ocs, /usr/bin/ocstudio, desktop file, man pages
sudo apt install ./oc-context-studio_<version>_amd64.deb
# launch "OC Context Studio" from the system menu (Development section)

# portable tarball
tar xzf oc-context-studio-<version>-linux-x86_64.tar.gz
install -m755 oc-context-studio-<version>-linux-x86_64/{ocs,ocstudio} ~/.local/bin/
```

From this repository:

```sh
cargo build --release
make install                 # ~/.local/bin/ocs and ~/.local/bin/ocstudio
make install-desktop         # menu entry + icon
make install-completions     # bash completion for ocs
make install-autostart       # also start the GUI on login (optional)
```

`make install` enables **dynamic** bash completion automatically: it writes a
small bootstrap to `~/.local/share/bash-completion/completions/ocs` that calls
`COMPLETE=bash ocs`, so completions stay correct after upgrades and include live
values:

- profile names (`ocs apply <TAB>`, `ocs profile set <TAB>`)
- skill IDs (`--add-skill`, `--rm-skill`)
- MCP server names (`--add-mcp`, `--rm-mcp`, `--hard-off`, `mcp export/remove`)
- recent and detected models (`--model`, `test-model`)
- subcommands, flags, presets and shell names

Start a new shell (bash-completion loads the file automatically). To reinstall
just the completion file:

```sh
make install-completions
# equivalent manual bootstrap:
printf '%s\n' 'source <(COMPLETE=bash '"$HOME"'/.local/bin/ocs)' \
  > ~/.local/share/bash-completion/completions/ocs
```

Static scripts are still available for any shell:

```sh
ocs completions bash   # bash, zsh, fish, powershell, elvish
```

Requirements: Rust 1.81+, and for the GUI the usual X11/Wayland + OpenGL
libraries. The CLI has no GUI dependencies. MCP measurement of remote servers
uses `curl`. Packaging and releases are covered in `docs/PACKAGING.md`.

Remove autostart later with `make uninstall-autostart`.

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
ocs scan
```

```
skills: 297 (250 advertised, 46 denied globally)
  catalog tokens: ~22321 (visible)
mcp servers: 37 (9 enabled, 9 measured)
instructions: ~620 tokens (1 files)
```

`ocs doctor` explains what is wrong:

```sh
ocs doctor
```

Typical output: large catalog, compatibility roots, long descriptions, a fixed
prompt that cannot fit 32k.

### Step 2 — measure the MCP servers

```sh
ocs measure                 # enabled servers
ocs measure --all           # include disabled ones
ocs measure --server context7 --server codegraph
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
ocs profile new lean --preset lean
ocs profile new work --preset full
ocs profile list
```

`lean` selects `opencode`, `report`, `find-skills` and no servers.
`full` selects every curated `opencode`/project skill and every globally enabled
server.

### Step 4 — check the budget

```sh
ocs budget lean
ocs budget work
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

### Step 5 — apply and launch

```sh
ocs apply work
ocs launch work
```

`apply` writes:

- `~/.config/opencode/agents/ocstudio-work.md` — soft agent
- `~/.config/ocstudio/runtime/work/` — hard config

`launch` starts `opencode --standalone` with
`OPENCODE_CONFIG_DIR=~/.config/ocstudio/runtime/work`. OpenCode now sees only
the profile's skills and servers. It also creates a session with the profile's
model and agent and opens it, so the TUI cannot substitute its last-used model;
inherited `OPENCODE_MODEL`/`OPENCODE_CONFIG*` variables are cleared for the
launch. It runs in the profile's launch directory —
set it with the GUI's **Dir…** button, or override it per launch with
`--directory` (which must come before the `--` passthrough arguments).

To use the soft agent in your normal OpenCode window, press Tab (or `/agent`)
and choose `ocstudio-work`. No restart is needed.

### Step 6 — verify it worked

```sh
ocs budget work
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
  control has a tooltip. **Dir…** sets the profile-first launch directory; the
  Launch… dialog uses the selected project or session directory.
- **Left panel** — profiles with skill/server counts; inventory summary.
- **Skills tab** — checkbox per skill, exact cost, source root, `denied globally`
  tag, filter, All/None.
- **MCP servers tab** — checkbox per server, measured or estimated cost,
  **Measure enabled** / **Measure all**, spinner while probing.

![MCP tab with measured costs](screenshot-mcp.png)

In the screenshot, `context7` costs 466 tokens and `ingetrazo` 1037 because both
were measured; the `~120t` rows are unmeasured estimates. `globally off` marks
servers disabled in the global config — they are still listed so a profile can
turn them back on.
- **Instructions tab** — files merged into every request with token counts;
  add extra files per profile.
- **Findings tab** — the same checks as `ocs doctor`.
- **Bottom bar** — budget vs window with a colored bar and the breakdown.

### Launching projects and sessions

**Launch…** opens the session browser. Projects and sessions load in the
background from the same OpenCode service used by Rune. Recent projects appear
first; global, temporary and missing directories are hidden unless **Show
archived, global and missing projects** is enabled. Select a project to see its
sessions, then choose a session or **+ New session**. **Include child sessions**
adds forked sessions to the list. The filter matches project names/directories
and session titles/directories.

- **None — keep the session’s rules** resumes without changing a session. A
  selected profile applies that profile’s permission overlay before opening.
- **New session** creates a session in the selected project directory; a chosen
  profile sets its agent, model, permissions and OC Context Studio marker.
- **Fork session** creates and opens a child conversation. A chosen profile is
  applied to the child, not the parent.
- **Strict terminal isolation** is available only for new terminal sessions with
  a profile. It uses the profile runtime config and `--standalone`; it does not
  target Rune or change an existing session.

Terminal uses the shared OpenCode service. Rune opens the selected session via a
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
   actually reach;
4. a `refresh` action re-runs detection; the list is also refreshed in the
   background at startup and cached in `~/.config/ocstudio/models.json`.

The detected catalog has its own scroll area below the recent entries, so the
three recents stay visible while you browse the full list.

![Model picker: recents and the detected catalog](screenshot-model-picker.png)

`Use provider default` clears the model so the session keeps whatever the
session/model selector chose. The list is filtered as you type.

Recents are shared with the CLI: `ocs profile set ... --model` and `ocs apply`
also record them. Inspect them with `ocs models --recent`.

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
ocs test-model console-deepseek/deepseek-flash
```

![Model connection test](screenshot-test-connection.png)

The budget bar turns amber above 55% and red above 80%. The GUI runs measurement
on a background thread, so costs update while it works.

Applying from the GUI saves the profile first. `Launch` applies, writes the
runtime directory and opens OpenCode in a terminal emulator — the session
stays visible — in the profile's launch directory. **Dir…** at the end of the
top bar sets that directory; the tooltip shows the current value.

## 5. Recipes

Copy these as starting points and adjust with `ocs profile set`.

### 32k local model

```sh
ocs profile new tiny --preset lean
ocs profile set tiny --window 32000 --model ollama/qwen3:8b
ocs budget tiny
```

Keep 3–5 skills and zero MCP servers. Add only the server whose instructions you
measured and need.

### Embedded / firmware

```sh
ocs profile new embedded --preset lean
ocs profile set embedded \
  --add-skill esp-idf --add-skill zephyr-core --add-skill domain-embedded \
  --add-mcp espressif-docs --add-mcp context7 \
  --window 64000
```

### Web / API

```sh
ocs profile new web --preset lean
ocs profile set web \
  --add-skill axum-rust --add-skill api-design --add-skill postgres-best-practices \
  --add-skill jwt-handling --add-mcp context7 --add-mcp gh_grep
```

### CAD / BIM

```sh
ocs profile new cad --preset lean
ocs profile set cad \
  --add-skill kicad --add-skill freecad --add-skill ifc --add-skill bim \
  --add-mcp kicad-mcp --add-mcp freecad --add-mcp ifc
```

Note that `kicad-mcp`, `freecad` and `ifc` are heavy; measure them first and
check the budget.

### Documents / books

```sh
ocs profile new books --preset lean
ocs profile set books \
  --add-skill pdf --add-skill epub --add-skill ebook2pdf \
  --add-mcp pdf-toolbox --add-mcp epub
```

## 6. Onboarding skills and MCP servers

OC Context Studio can install skills and register MCP servers for you. Everything
goes into a managed library under `~/.config/ocstudio/library/`; **the global
OpenCode config is never edited**. Managed items are available to profiles
launched by OC Context Studio (`ocs launch` / the GUI's Launch), where they are
selected like any other skill or server. Default OpenCode sessions and soft
agents do not see them.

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
ocs skill add /home/me/skills/review
ocs skill add github:owner/repo/skills/review --id review
ocs skill add https://example.com/skills/review/SKILL.md
ocs skill list
ocs skill remove review
```

The new skill is selected automatically in the current profile (the GUI marks it
unsaved; Save applies it).

![Onboarding a skill](screenshot-onboard.png)

### MCP servers

The MCP tab has an **Add MCP…** button:

- **Remote (HTTP)** — a Streamable HTTP URL, plus optional `KEY=VALUE` headers.
- **Local (stdio)** — a command (space-separated arguments), optional environment
  variables and a working directory.

Use `{env:NAME}` placeholders for tokens instead of pasting secrets. The library
file is written with mode `0600`. Adding a server never executes it; it only
writes configuration. Managed servers appear in the inventory with a green
`[managed]` tag and can be measured like any other server.

CLI:

```sh
ocs mcp add-remote context7 --url https://mcp.context7.com/mcp
ocs mcp add-remote private --url https://mcp.example.com/mcp \
  --header 'Authorization=Bearer {env:MCP_TOKEN}'
ocs mcp add-local my-server --env API_KEY={env:API_KEY} -- npx -y @scope/server
ocs mcp list
ocs mcp remove my-server
```

For local commands, arguments are split on spaces; quoting is not interpreted.

### Exporting a managed server to the global config

Managed servers are profile-only by default. To make one known to plain
OpenCode as well:

```sh
ocs mcp export my-server              # adds it disabled (no context cost)
ocs mcp export my-server --enable     # adds it enabled
ocs mcp export my-server --force      # replace an existing entry
```

The editor writes only `mcp.servers.<name>` in `opencode.jsonc`, preserves
comments, validates the result with a JSONC parser and backs the original up to
`~/.config/opencode/backups/export-<timestamp>/`. Exporting disabled is the safe
default: the server is listed but does not connect or add instructions until you
enable it or select it in a profile. In the GUI, managed servers have a small
`export` button in the MCP tab.

## 7. CLI reference

```
ocs completions <bash|zsh|fish|powershell|elvish>   # static script
# dynamic bash: source <(COMPLETE=bash ocs)
ocs scan [--json] [--cwd DIR]
ocs doctor [PROFILE] [--cwd DIR]
ocs models [--recent] [--refresh] [--json]
ocs skill add SOURCE [--id ID] [--force]
ocs skill list
ocs skill remove ID
ocs mcp add-remote NAME --url URL [--header K=V]... [--force]
ocs mcp add-local NAME [--env K=V]... [--cwd DIR] [--force] -- CMD [ARGS...]
ocs mcp export NAME [--enable] [--force]
ocs mcp list
ocs mcp remove NAME
ocs test-model <provider/model>
ocs measure [--all] [--server NAME]... [--timeout SECS] [--json] [--cwd DIR]
ocs budget PROFILE [--json] [--cwd DIR]
ocs apply PROFILE
ocs launch PROFILE [--directory DIR] [-- OPENCODE ARGS...]
ocs projects [--all] [--json]
ocs sessions [--project ID] [--cwd DIR] [--limit N] [--all] [--children] [--json]
ocs launch --session ID [--profile NAME] [--use-rune] [--choose]
ocs profile unapply --session ID
ocs revert PROFILE
ocs profile list
ocs profile new NAME [--preset full|lean|empty] [--from PROFILE]
ocs profile show NAME
ocs profile delete NAME
ocs profile set NAME [--add-skill ID]... [--rm-skill ID]...
                       [--add-mcp NAME]... [--rm-mcp NAME]...
                       [--hard-off NAME]... [--model P/M] [--window N]
                       [--description TEXT]
ocs plugin status [--json]
ocs plugin register-opencode [--scope global|project] [--package SPEC] [--force] [--dry-run]
ocs plugin unregister-opencode
ocs plugin register-rune [--dir PATH] [--target PATH]
ocs plugin unregister-rune
ocs plugin doctor
ocs plugin-handshake
```

Examples:

```sh
ocs profile set work --rm-skill azure-ai --add-skill kicad
ocs profile set work --window 200000 --model deepseek/deepseek-v4-pro
ocs launch work -- --continue
ocs launch work --directory ~/code/work -- --continue
ocs scan --json | jq '.servers[] | select(.measured)'
```

Exit codes: `0` success, `1` error (message on stderr).

### Plugin surfaces

The studio ships two thin JS plugin surfaces that shell out to `ocs`:

- **OpenCode plugin** (`plugins/opencode`) — registers an `/ocstudio` command
  plus tools (`ocstudio_profile_list`, `ocstudio_budget`, `ocstudio_apply_profile`,
  …) in the OpenCode server.
- **Rune plugin** (`plugins/rune`) — adds an "OC Context Studio" palette command,
  keybind and panel to the opencode-rune desktop client.

Register them with the `ocs plugin` commands above. `register-opencode` writes an
entry into your real `~/.config/opencode/opencode.jsonc` (backed up first, never
rewriting the rest of the file); `register-rune` copies the plugin folder into
`~/.config/ocstudio/runtime/rune-plugins/ocstudio` and records the `ocs` path for
it. `ocs plugin doctor` checks both registrations and binary discoverability.

```sh
ocs plugin register-opencode
ocs plugin register-rune     # then restart Rune and run /ocstudio
ocs plugin status            # what's registered and where
ocs plugin doctor            # consistency + discoverability checks
```

`ocs plugin-handshake` returns a machine-readable `{version, commands}` contract
so the plugins can detect schema drift.

## 8. Per-session switching without launching

The soft agent is the fastest path:

1. `ocs apply lean`
2. In OpenCode, press Tab or `/agent` and pick `ocstudio-lean`.

The next model step recomputes the skill list and MCP tool snapshot. Unselected
skills and MCP instruction blocks disappear; AGENTS.md and configured
instruction files remain, and the conversation stays.

This is the mechanism to use when a session is already open and the model starts
to struggle. You can also apply a profile to a live session from the CLI, then
open it in the terminal or Rune:

```sh
ocs projects
ocs sessions --project <project-id>
ocs launch --session <session-id> --profile lean
ocs profile unapply --session <session-id>
```

Applying a profile updates the session's permissions through the OpenCode
service. Existing foreign permission rules are preserved; unapply removes only
the rules OC Context Studio recorded. This hides unselected skills and MCP tools
on the next step but does not disconnect MCP servers or change the model or
instruction files. The profile-first `ocs launch PROFILE` path remains the
isolated runtime launch for a new process.

## 9. Files and state

| Path | Purpose |
|---|---|
| `~/.config/ocstudio/profiles/*.json` | profile definitions (edit or version them) |
| `~/.config/ocstudio/measurements.json` | cached MCP instruction costs |
| `~/.config/ocstudio/models.json` | detected model list (cache) |
| `~/.config/ocstudio/recent_models.json` | recently used models (first three are shown) |
| `~/.config/ocstudio/library/skills/` | managed skills installed by onboarding |
| `~/.config/ocstudio/library/mcp.json` | managed MCP servers (mode 0600) |
| `~/.config/ocstudio/runtime/<name>/` | generated isolated config for launches |
| `~/.config/opencode/agents/ocstudio-*.md` | generated soft agents |
| `~/.local/share/applications/ocstudio.desktop` | menu entry |
| `~/.config/autostart/ocstudio.desktop` | login autostart |
| `~/.config/opencode/backups/<timestamp>/` | pre-cleanup backups |

Everything generated is named `ocstudio-*` or lives under
`~/.config/ocstudio/runtime`. `ocs revert <name>` removes the agent and runtime
directory; `ocs profile delete <name>` also removes the profile definition.

## 10. Troubleshooting

**A 32k model still refuses to start.**
Run `ocs budget <profile>`. If the total is near the window, remove skills and
servers, or use `lean`. Remember that MCP costs only drop after measuring
unmeasured servers.

**Skills I denied globally still show up.**
A profile's `allow` rules are evaluated after the global `permissions`, and the
last match wins. Either remove the skill from the profile (the GUI checkbox) or
remove it from the profile's `skills` list.

**MCP tools are still visible after a soft apply.**
Check that the session is on the `ocstudio-*` agent. Existing sessions keep the
agent chosen when they were created. Use `/agent` or start a new session; use
`ocs launch` for hard isolation.

**`ocs launch` opened a different model.**
The launch pre-creates a session carrying the profile model/agent and passes
`--session`, which fixes the TUI's last-used-model behaviour. If the model still
shows as unavailable, its provider is not in `~/.config/ocstudio/runtime/<profile>/opencode.jsonc`;
the runtime is generated from your global config, so add the provider there and
re-apply. If you passed `--session`, `--continue`, `-s` or `-c`, the launch
respects your choice; `--prompt` opens without a prepared session.

**A server will not measure.**
`HTTP 401 (needs OAuth/headers)` means the probe does not have credentials.
Sign in with `/mcps` in OpenCode, or put the required header/API key in the
server config with `{env:NAME}`. The profile still works; the cost stays the
120-token estimate.

**The GUI measure button seems stuck.**
It probes sequentially with a 30s timeout per server. Watch the spinner and the
status line; use **Measure enabled** to skip disabled servers.

**Config got into a bad state after manual edits.**
Restore from `~/.config/opencode/backups/<timestamp>/`, then `opencode reload`.
The app itself never edits `opencode.jsonc`.

**The menu entry does not appear after `apt install`.**
The package installs `/usr/share/applications/ocstudio.desktop` and the icon
under `/usr/share/icons/hicolor`. A source install via `make install-desktop`
also writes `~/.local/share/applications/ocstudio.desktop`, which points at
`~/.local/bin/ocstudio` and takes precedence over the package entry; the
package entry points at `/usr/bin/ocstudio`. If the menu looks stale after
reinstalling, rebuild the cache (`kbuildsycoca6 --noincremental` on KDE) or log
out and back in. Confirm the package entry with
`desktop-file-validate /usr/share/applications/ocstudio.desktop`.

**Autostart is annoying.**
`make uninstall-autostart` (or delete
`~/.config/autostart/ocstudio.desktop`).

## 11. FAQ

**Does this replace OpenCode's config?**
No. It writes generated agents and a separate runtime directory. Your global
config is only read (the deliberate exception is the cleanup pass documented in
the backup directory).

**Do onboarded skills and MCP servers affect my normal OpenCode sessions?**
No. They live in `~/.config/ocstudio/library` and are added only to profile
runtime configs. `ocs launch` and the GUI's Launch see them; the global config,
default sessions and soft agents do not.

**Do profiles share credentials and sessions?**
Yes. `OPENCODE_CONFIG_DIR` changes configuration discovery, not the data
directory. Profiles are context choices, not accounts.

**Why not edit descriptions automatically?**
Descriptions carry the trigger phrases that make skill selection work. The app
reports long ones; trimming is a deliberate edit with a backup, not a bulk
rewrite.

**Can I use the same profile in two terminals?**
Yes, with `ocs launch`; each launch starts a private server. Soft agents are
per session and can differ in the same project.

**What about plugins?**
A hard launch replaces the config directory, so plugins under
`~/.config/opencode/plugins` do not load there. Use a soft agent if you need
them.

**Uninstall.**
`make uninstall-autostart`, remove `~/.local/bin/ocs` and
`~/.local/bin/ocstudio`, and delete `~/.config/ocstudio`. Generated
`ocstudio-*` agents can be removed with `ocs revert` before deleting the app.
