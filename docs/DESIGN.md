# Design

> How OC Context Studio decides what OpenCode sees, why it is built this way,
> and where the sharp edges are.

## 1. Problem

OpenCode assembles a fixed prompt before the user's first token:

1. harness instructions and tool signatures;
2. `<available_skills>` — one entry per skill the current policy permits;
3. `<mcp_instructions>` — one block per connected MCP server that still has at
   least one tool in the session snapshot;
4. `AGENTS.md` / `instructions` files.

None of it is free, and none of it is scoped to the task. The table below is the
historical measurement that motivated the project (2026-12 snapshot); run
`ocstudio-cli scan` for current values.

| Metric | Before | After the first cleanup |
|---|---|---|
| Advertised skills | 299 | 250 (46 denied in config) |
| Visible skill catalog | ~28.5k tokens | ~22.3k tokens |
| MCP servers | 38 connected | 9 connected, 28 disabled |
| MCP instruction cost | ~2.5–4k (estimated) | 2.16k measured |
| Fixed prompt | ~35k tokens | ~25k tokens |
| 32k-context model | could not start a turn | `lean` profile starts at ~3.2k |

The root causes were not exotic:

- `~/.claude/skills` and `~/.agents/skills` are compatibility roots; OpenCode
  reads them automatically. 133 skills arrived from tools the user had not
  configured for OpenCode.
- MCP servers were configured with the **V1** field `"enabled": true`. V2 reads
  `"disabled"`, so nothing was ever off.
- Skill descriptions are advertised verbatim and are not truncated.

## 2. Goals and non-goals

**Goals**

- Show the real cost of the fixed prompt, per block.
- Let one person keep several context profiles (lean, web, CAD, embedded…)
  without hand-editing `opencode.jsonc`.
- Switch per launch (strict isolation) and per session (native agent, or the
  experimental permission overlay).
- Measure MCP instruction cost instead of guessing.
- Never corrupt the user's config; everything generated is named and removable.

**Non-goals**

- Reimplementing OpenCode's config loader.
- Managing model credentials, sessions, or providers.
- Editing `opencode.jsonc` in place (JSONC comments make that lossy).
- A hosted or multi-user service.

## 3. How OpenCode builds the prompt (verified in V2 source)

Three facts drive the whole design.

### 3.1 The skill list is policy-filtered at every step

`packages/core/src/skill/instructions.ts`:

> Lists skills the given policy does not deny; callers pass the session's
> effective permission policy.

`Skill.available(skills, policy)` filters by `PermissionPolicy.evaluate(policy,
"skill", id)`. A `deny` hides the skill from the model and rejects loading it; an
`allow` advertises it. Rules are ordered and the **last match wins**.

### 3.2 The tool snapshot decides MCP instruction inclusion

`packages/core/src/mcp/instructions.ts` keeps a server's instruction block only
if at least one of its tools survives the session's tool snapshot, in direct
form or in the Code Mode catalog. `Tool.snapshot(policy)` skips tools whose
permission action is denied (`packages/core/src/tool.ts`).

Consequence: **denying every tool of a server removes its namespace, its tools
and its instruction block from the next request**, even while the server stays
connected.

### 3.3 MCP servers merge by name across configuration documents

`packages/core/src/config/plugin/mcp.ts` iterates documents from lowest to
highest precedence and calls `servers.set(name, server)`. A higher-precedence
file replaces the whole server object with the same name. Omitting a server does
**not** remove a global one: it must be disabled explicitly.

## 4. Levers and their scope

| Lever | Scope | Removes | Written by |
|---|---|---|---|
| `permissions` `skill` rules | agent + session | skill catalog entry | native agent (or experimental overlay) |
| `permissions` `<server>_*` rules | agent + session | tools + MCP instructions | native agent (or experimental overlay) |
| `agents.<id>.permissions` | agent, switchable live | both of the above | native agent |
| `mcp.servers.<n>.disabled: true` | location | connection, startup, instructions | strict runtime; explicit onboarding |
| `policies` `mcp.use` / `skill.use` | location, hard deny | connection / skill | not used by default |
| `metadata.opencode/autoinvoke: false` | per SKILL.md | list entry, still loadable | inventory/doctor advice |
| `skills: [...]` | location | adds roots (additive only) | runtime config / native config |
| `OPENCODE_CONFIG_DIR` + `--standalone` | process | isolates the whole config | strict runtime |

Deliberate choice: **profiles are expressed as permissions, not policies.**
Policies are authority-ordered (broader files outrank narrower ones and cannot
be lifted by a session), which makes them wrong for a switchable profile. The
global config uses policies/permissions only for a small deny-list of
compatibility imports; profiles start with `deny *` and allow what they need, so
a skill denied globally can still be re-enabled deliberately.

## 5. Architecture

```
                 ┌─────────────────────┐
~/.config/opencode│ opencode.jsonc      │──read──┐
  skills/ etc.   │ skills/, AGENTS.md   │         │
                 └─────────────────────┘         ▼
                                        ┌──────────────────┐
                                        │ ocstudio-core    │
                                        │  inventory.rs    │ scan roots, config,
                                        │  measure.rs      │ JSON-RPC probes
                                        │  profile.rs      │ budget + rules
                                        │  apply.rs        │ agent/runtime/launch
                                        │  doctor.rs       │ findings
                                        └───────┬──────────┘
                                ┌───────────────┴───────────────┐
                                ▼                               ▼
                        ┌──────────────┐                ┌───────────────┐
                        │ ocstudio-cli (CLI)    │                │ ocstudio (GUI)│
                        └──────────────┘                └───────────────┘
```

The GUI and CLI share the same core and the same on-disk state. There is no
daemon, no database, no hidden state.

### Module map

| File | Responsibility |
|---|---|
| `inventory.rs` | skill roots, frontmatter, dedupe, config parsing, instruction files, global deny matching |
| `measure.rs` | MCP `initialize` probes over stdio and HTTP, cache |
| `models.rs` | `opencode models` discovery, model cache, recent-model list |
| `library.rs` | native-first skill/MCP onboarding, provenance catalog, legacy migration |
| `profile.rs` | profile schema, presets, ordered permission rules, budget |
| `compare.rs` | fast fixed-prompt estimate vs native context/usage comparison |
| `workspace.rs` | OpenCode project/session API client and response types |
| `ops.rs` | launch orchestration, profile-to-session permission merge and unapply |
| `apply.rs` | agent Markdown, isolated runtime config, terminal/Desktop launch |
| `doctor.rs` | heuristics for waste and misconfiguration |
| `../cli` | argument surface and human output |
| `../gui` | egui app, background measurement/model/launcher workers |

## 6. Inventory

### 6.1 Skill roots (precedence order)

1. `~/.claude/skills` (compatibility)
2. `~/.agents/skills` (compatibility)
3. `$OPENCODE_CONFIG_DIR/skills` (default `~/.config/opencode/skills`)
4. project `.opencode/skills`, `.claude/skills`, `.agents/skills` from the
   farthest ancestor to the current directory
5. (not enumerated) explicit `skills` config entries

Each root is canonicalised and deduped so the home compatibility roots are not
scanned twice when the project is under `$HOME`.

### 6.2 Skill IDs and shadowing

IDs are path-derived and case-sensitive:

- `<root>/git-release/SKILL.md` → `git-release`
- `<root>/teams/release/SKILL.md` → `release`
- `<root>/review.md` → `review`

A directory containing `SKILL.md` is one skill; the walk does not descend into
it. Depth is capped at 6, hidden directories and `node_modules` are skipped,
and **symlinks are followed** (matching OpenCode).

Later roots overwrite earlier ones by ID. The scanner keeps the winner and
records a `shadowed` count for the doctor.

### 6.3 Global deny matching

The global config's top-level `permissions` are replayed for each skill ID with
whole-value globs (`*`, `?`), last match wins. This is what marks the 46
compatibility imports as `globally_denied` in the UI; profiles created by the
app exclude them by default.

### 6.4 Config parsing

`json5` is used as a tolerant JSONC reader (comments, trailing commas). Only the
global document plus project documents from the current directory upward are
read. Servers declared under `mcp.servers` and legacy servers declared directly
under `mcp` (all keys except `servers` and `timeout`) are collected; the latter
are flagged `legacy` because that shape is V1.

`disabled` is V2; `enabled: false` is accepted as the V1 equivalent. An
`enabled: true` field is ignored — the doctor calls this out.

## 7. Token model

All text is estimated as `ceil(chars / 4)`. It is deliberately simple and stable;
it is not a tokenizer. Calibration from this machine: skill entries measured
at ~382 characters average, ~96 tokens — consistent with the model's actual
count.

```
fixed = BASE_TOKENS + Σ selected skills + Σ selected MCP + instruction files
percent = fixed / model_context
```

`BASE_TOKENS = 2500` covers harness text, tool signatures, deferred-catalog
headers and built-in docs. It is a constant, not a measurement.

MCP defaults to 120 tokens/server until measured. Measurement adds 25 tokens for
the Code Mode wrapper line OpenCode renders around instructions.

The budget intentionally ignores the conversation itself: the question is
"will this profile fit before we start?", not "what does this session cost now?".

The window is stored in the profile (`model_context`). Native model metadata
(context/output limits from the live model catalog) is cached with the native
snapshot; `budget`/`doctor` show that native window beside the configured one,
and an explicit `profile set --window auto` adopts it. The estimate never
silently changes its window.

## 8. Measurement subsystem

### Protocol

Each server receives one JSON-RPC request:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize",
 "params":{"protocolVersion":"2026-07-28","capabilities":{},
           "clientInfo":{"name":"ocstudio","version":"0.1.0"}}}
```

The reply's `result.instructions` is the text OpenCode would inject. Cost is
`chars/4 + 25`.

### Transports

- **Local (stdio):** spawn `command`, write the request line, read newline
  delimited JSON on stdout in a reader thread, wait with a deadline, kill the
  child. `cwd` and `environment` from the server config are honoured;
  `{env:NAME}` placeholders are resolved.
- **Remote (HTTP):** one `curl` POST with
  `Accept: application/json, text/event-stream`, config headers resolved, a
  timeout, and a `__STATUS__` trailer for the HTTP code. Both plain JSON and SSE
  (`data:` lines) are parsed.

### Cache

`~/.config/ocstudio/measurements.json`:

```json
{
  "version": 1,
  "servers": {
    "context7": { "tokens": 466, "chars": 1761, "measured_at": 1765... }
  }
}
```

`inventory::scan` overlays successful measurements onto server costs, so the
budget, the GUI and every profile see real numbers. Failures are stored with an
`error` and do not override the estimate.

Measured on the reference machine:

| Server | Tokens | Chars |
|---|---:|---:|
| ingetrazo | 1037 | 4046 |
| context7 | 466 | 1761 |
| codegraph | 370 | 1377 |
| mise | 102 | 307 |
| pdf-toolbox | 86 | 241 |
| crates, epub, gh_grep, gitnexus | 25 | 0 (no instructions) |

The estimate of 120/server was low by 2× overall and by 8× for `ingetrazo`,
which is exactly why the feature exists.

Limitations: servers that require OAuth return 401 through `curl` and are
recorded as errors; a probe sends `initialize` but not
`notifications/initialized`, which is enough for the instruction payload and
avoids side effects.

### Native comparison

`compare.rs` keeps the fast estimate and places it beside native observations:

- the cached native model catalog supplies provider/model context limits
  (also surfaced by `budget`/`doctor` and adopted only explicitly through
  `profile set --window auto`);
- the native tool/skill snapshot supplies live tool and skill counts and
  native tool-schema estimates;
- for a concrete session, `/api/experimental/session/:id/context/usage` supplies
  the prompt source (`live`/`estimated`), system and tool-definition token
  totals, window/measured limits, bucket breakdown (including `codemode`,
  `skills`, `mcp`, `baseline`, `agents`), step usage/cache and estimated total
  occupancy.

`ocstudio-cli compare PROFILE --session ID` reports the estimate, native prompt
total, delta, prompt parts (including Code Mode and tool definitions), buckets,
last-step usage and cache. Without a session it compares against cached native
metadata only. The endpoint is experimental and its availability/CLI contract
is tested against stable 2.6.4 and dev-1500; failures are returned to the
caller, never treated as zero.

## 9. Profiles

```json
{
  "name": "lean",
  "description": "No MCP, three skills",
  "model": null,
  "model_context": 32000,
  "skills": ["opencode", "report", "find-skills"],
  "servers": [],
  "hard_off": ["context7", "..."],
  "extra_instructions": [],
  "launch_cwd": "~/code/work"
}
```

Presets:

- **full** — skills from the `opencode`/`project` roots that are not globally
  denied; servers enabled globally. A realistic "everything I curated" baseline,
  still ~20k tokens because the curated catalog is large.
- **lean** — `opencode`, `report`, `find-skills`; no servers; everything in
  `hard_off`.
- **empty** — nothing selected.

Permission generation is order-sensitive:

```yaml
- { action: skill, resource: "*", effect: deny }
- { action: skill, resource: "<selected>", effect: allow }      # per skill
- { action: subagent, resource: "*", effect: deny }             # new profiles
- { action: subagent, resource: "<allowed>", effect: allow }    # allowlist
- { action: "<server>_*", resource: "*", effect: deny }         # per known server
- { action: "<server>_*", resource: "*", effect: allow }        # per server
```

Per-server denies cover every known server that is not selected; a broad `*_*`
deny is deliberately avoided because it also hides built-in underscore-named
tools. Server tool names are normalised by OpenCode to `<server>_<tool>`, which
is why the allow rule is a prefix glob. New profiles deny subagents by default
(a child uses its own permissions); list IDs in `Profile.subagents` to allow
them. Native policies are a hard outer bound and are not expressed as
permission rules.

## 9.5 Native-first onboarding and the catalog

`library.rs` owns the provenance catalog at
`~/.config/ocstudio/library/catalog.json` and the legacy migration inputs.
Installs target native OpenCode locations:

- Skills: the active native skills root (`OPENCODE_CONFIG_DIR/skills`, normally
  `~/.config/opencode/skills`).
- MCP: `mcp.servers.<name>` in the active native config, edited through
  `config_edit` and written disabled by default (`--enable` opts in).

The catalog records `{version, skills: {id: {source, installed_at}}, servers:
{name: {source, installed_at}}}` with mode 0600. It stores no skill bodies or
server configs. `inventory::scan` and `apply::runtime_config` no longer merge
`library/skills` or `library/mcp.json`; native roots/config are the effective
source. `skill remove` / `mcp remove` act only on catalog-tracked entries, so
untracked native skills or servers are preserved; explicit `mcp remove --force`
is the backed-up exception. `mcp enable/disable` flips the native `disabled`
flag for a tracked server.

Skills install from a local directory/file, an HTTPS `SKILL.md`, an OpenCode
HTTP catalog (`index.json`, all entries, `<base>/<name>/<file>` downloads), or
`github:owner/repo[/path]` (shallow clone). Installation stages into
`~/.config/ocstudio/tmp`, validates the frontmatter description, caps the tree
at 5 MB / 500 files, and never follows symlinks out of the source. The default id
comes from the original source name (not the staging directory), slugified.
`skill new` scaffolds a starter `SKILL.md` (required `name` and `description`
frontmatter plus workflow sections) directly in the native root.

Legacy `library/skills/` and `library/mcp.json` entries are migration inputs.
`ocstudio-cli library project` backs up the legacy library, copies skills into
the native root, projects servers disabled, records catalog entries, skips
conflicts without `--force` (and backs up a replaced native destination), and
skips the deprecated `ocstudio` self MCP. `doctor` warns while legacy entries
remain. The catalog's `source`/`installed_at` fields make the provenance
explicit; removing a catalog entry removes the native item only if it is still
present.

Native profile agents gate skills and MCP tools with permissions, but they do
not change the global `disabled` state of an MCP server: enable it globally
(`mcp enable NAME`) to connect it in normal sessions. Strict runtime profiles
write their own config and can enable selected servers for that process.

### Editing the native config

`config_edit.rs` is a small comment-preserving JSONC editor used by all native
config writes: onboarding, enable/disable/remove, legacy projection, the
`mcp export` compatibility path, and plugin registration. It locates
`mcp.servers` (or creates `mcp`/`servers` when missing), inserts, replaces
(`--force`) or removes a server block, and validates the whole document with
`json5` before writing. The original file is copied to a timestamped backup
directory under the config dir first. New servers are written disabled unless
explicitly enabled, so onboarding does not add context cost or a connection by
itself.

The editor only understands the structural subset it needs (objects, arrays,
strings, comments); scalar values are skipped while walking. It is unit-tested
for insertion into empty/root/`mcp`-only/`mcp.servers` documents, duplicate
replacement and comment preservation.

## 9.6 Agent interface (MCP)

`agent_api.rs` is a transport-agnostic tool catalog: it describes the
input schemas, read-only/destructive flags and handlers for the context
operations, and returns JSON. `mcp_server.rs` wraps that catalog in an MCP
stdio server: newline-delimited JSON-RPC 2.0, protocol version `2026-07-28`
(with older-version negotiation), `initialize`, `ping`, `tools/list` and
`tools/call`. `ocstudio-cli mcp serve` starts it **read-only by default**;
`--allow-mutations` restores the legacy mutating tool set.

The server is local-only and needs no authentication because it inherits the
caller's user permissions. There is no listener. Read-only is the default
(mutating tools are removed from discovery and calls to them are rejected);
`--allow-mutations` restores the legacy full tool set. The catalog covers
inventory, profiles, budgets, skills, studio-installed native MCP servers, applying/reverting,
measurement and model tests; interactive launch, project/session browsing and
plugin management stay CLI-only.

The server is a compatibility surface, not the primary integration. Adding the
legacy `ocstudio` server to a profile still gives that profile's agent the
ocstudio tools; presets no longer select it, and `doctor` warns when it is
selected. The primary surface is the plugin package (`docs/PLUGINS.md`). HTTP and REST
transport options are analyzed in `docs/AGENT_API.md`; the recommendation is
to add Streamable HTTP MCP before a bespoke REST facade, and to keep
`agent_api` as the single capability contract.

## 10. Applying a profile

### Native agent apply (formerly soft)

Writes `~/.config/opencode/agents/ocstudio-<slug>.md`:

```markdown
---
name: ocstudio-lean
description: ...
mode: primary
permissions:
- action: skill
  resource: '*'
  effect: deny
...
---
```

This is a normal file-based V2 agent. It appears in `/agent` and Tab switching,
and its permissions are applied to the session that selects it. No restart and
no global config change are required. OpenCode watches the agents directory.

### Strict runtime apply (formerly hard)

Writes `~/.config/ocstudio/runtime/<slug>/`:

```
opencode.jsonc        # merged global config + profile overrides + inline agent
agents/<agent>.md     # same agent for file-based discovery
```

The runtime config starts from the user's **global** config and overrides only
what the profile owns:

- `model`, `default_agent`
- `skills`, `instructions` (merged with the user's explicit sources)
- `mcp.servers` (every inventory server, disabled unless selected)
- `agents.<profile>` (description, mode, model, profile permissions)

Everything else is inherited, including `plugins`, `policies` and top-level
`permissions`: global rules stay first and the generated agent's profile rules
append after them (last-match-wins). Literal provider credentials
(`settings.apiKey`, TLS passphrases, sensitive headers) are stripped from the
runtime copy; `{env:...}`/`{identity:...}` references and the native auth store
remain the credential source. The global config is read once and treated as
immutable; the user can edit it while profiles are active.

Native profile agents and strict-runtime agents carry the profile rules as:

```yaml
permissions:
  - action: skill
    resource: '*'
    effect: deny
  - action: skill
    resource: '<selected>'
    effect: allow
  - action: '<server>_*'
    resource: '*'
    effect: deny
  - action: '<server>_*'
    resource: '*'
    effect: allow
```

The deny-all / allow-selected pattern matches OpenCode's permission semantics
(last-match-wins layers) and prevents rule collision between profiles.

## 11. Native profile agents and (experimental) session overlays

### Native agent first

The generated native agent is the primary profile application:

- A new profile session (GUI **New session**, CLI `launch <profile>` or
  `launch --profile NAME`) is created with `agent: profile.agent_id` and
  `model: profile.model`. No profile permission rules are copied into the
  session.
- Resuming with a profile switches the session through
  `POST /api/session/{id}/agent` (`workspace::set_session_agent`). The agent
  carries the profile's model and permission rules.
- `session.metadata.ocstudio` records `{profile, applied_at, rules}`. A native
  agent application uses `rules: []` plus `applied_agent` and `previous_agent`;
  `profile unapply` removes the marker/rules and restores the previous agent
  only when the applied agent is still the session's current agent.

### Experimental overlay: how it works

The session permission overlay remains for preserving the current agent (for
example plan/build) on an existing session. CLI `--overlay` and the GUI
"Experimental: permission overlay" checkbox select it.

OpenCode applies permissions in a last-match-wins layer:

```rust
// packages/core/src/session/context.ts:195
policy = Permission.Policy.fromRules(agent.info.permissions, session.permissions ?? [])
```

That means a session can hold its own `permission` column (`session_v2.permission`)
that layers on top of the agent's permissions. When a profile is "applied" to a
session, ocstudio writes the profile's overlay rules to the session via:

```
PATCH /api/session/{id}  { permissions: Rule[], metadata: { ocstudio: {...} } }
```

No restart, no config-dir switch, works in both terminal and Desktop.

### Experimental overlay on an existing session

1. `GET /api/session/{id}` → read `permissions` and `metadata`.
2. `base = existing.permissions` minus `metadata.ocstudio.rules` (removes the
   previously applied profile, keeps foreign rules).
3. `next = base + overlay_rules(profile, known_servers)`.
4. `PATCH` with new permissions and updated metadata marker.
5. Re-read and verify.

The marker tracks `{ profile: name, applied_at: timestamp, rules: [...] }`,
allowing unapply to remove exactly the rules ocstudio added and idempotent
re-apply. Foreign rules/metadata are preserved.

### Native-agent new session (default)

```
POST /api/session  {
  location: { directory },
  agent: profile.agent_id,
  model: profile.model,
  title: ...
}
```

### Limitations (documented in the UI)

- **MCP servers still connect.** Agent permission rules and the overlay gate
  tool access (`<server>_*`) but do not prevent connections. Full isolation
  requires the opt-in runtime config + `--standalone` (strict mode).
- **Shared instruction files/providers remain config-wide.** Switching to the
  native profile agent changes the agent and its model; profile-specific
  instructions/providers still need strict mode.
- **Applies at the next step boundary,** not retroactively.

The native agent covers the dominant context costs (the skill catalog and MCP
tool access) without a shadow runtime. Full isolation is opt-in for cases
where every byte and connection matters.

## 12. Project and session browsing

New command-line and GUI surfaces let the user browse OpenCode's project and
session history via `GET /api/project` and `GET /api/session`:

```
ocstudio-cli projects [--all] [--json]
ocstudio-cli sessions [--project ID] [--limit N] [--json]
```

The GUI launcher dialog lists projects by recent activity and loads the selected
project's sessions on a background thread. Global, temporary and missing
projects are hidden by default; archived entries and child sessions can be
included. It allows the user to:

1. **Resume** a session unchanged (deep link to Desktop, `--session` to terminal).
2. **Apply** a profile to that session: switch it to the profile agent by
   default, or use the experimental permission overlay to keep the current
   agent.
3. **Create** a session in the selected project with the profile agent.
4. **Fork** a selected session and optionally switch the child to a profile
   agent (or the experimental overlay).
5. **Strict launch** through the profile runtime and `--standalone`. When a
   profile has a model, the existing launch helper may prepare a model-bound
   session through `opencode api`; strict mode does not apply the shared-service
   overlay flow. It is not available for Desktop or existing sessions.

Profile choice defaults to **None**, giving a clean session-switch experience.
Choosing a profile changes the primary action to switch-and-open or
create-and-open. The overlay checkbox is available only when resuming with a
profile. Changing target resets the profile selection. Busy sessions
remain selectable, with a warning that changes take effect at the next step
boundary. `/`, Up/Down, Enter and Esc control filter, selection, primary action
and dialog closure. All API and launch operations stay off the render thread.

## 13. Desktop deep linking and launch

OpenCode Desktop launching now uses deep links
instead of CLI flags. Session IDs are validated against `^ses[A-Za-z0-9._-]+$`
before building the URL:

```
opencode-desktop://session/<ses_id>      # open an existing session
opencode://session/<ses_id>           # on stable OpenCode (older Desktop)
opencode-desktop://new-session?directory=<abs path>&title=...  # new session (shows dialog)
```

The launcher process spawns `xdg-open` with `Stdio::null()` and returns
immediately, allowing it to exit without blocking on Desktop's startup.

Scheme detection (`opencode-desktop` vs `opencode`) happens at launch time by
checking:

```sh
xdg-mime query default x-scheme-handler/opencode-desktop
```

If registered, we use `opencode-desktop://`; otherwise `opencode://`. This handles
both development (Desktop not yet default) and stable (older Desktop that uses
`opencode://`).

## 14. API transport and error handling

The `workspace.rs` module uses the installed `opencode api` CLI to query
projects and sessions, inheriting its authentication and respecting the user's
`OPENCODE_BIN` override:

```rust
opencode api GET /api/project?archived=false
opencode api GET /api/session?project=<id>&parentID=null&archived=false&limit=30&order=desc
```

This avoids direct HTTP auth complexity and respects the service password. A
15 s timeout prevents hangs if the service is unresponsive. JSON response
parsing is tolerant of unknown fields (trailing fields added by newer OpenCode
versions are ignored).

Errors are surfaced plainly:

- Service unreachable → "OpenCode service not responding. Start it with `opencode serve --service` or run `opencode restart`."
- Empty results → "No projects" or "No sessions in this project".
- Malformed JSON → "Failed to parse session list (this is a bug)".

## 11.
## 11. GUI

Immediate-mode egui (eframe 0.31) with no async runtime.

- Top bar: profile picker, New/Clone/Delete, Refresh, Save, Apply, Revert,
  Launch…, Dir… (folder picker for the profile launch `launch_cwd`), name,
  model, window with presets. Launch… opens the project/session dialog; its
  selected project or session directory takes precedence over `launch_cwd`.
  The folder picker runs `rfd` on a worker thread so the portal dialog never
  blocks the render loop.
- Left: profile list with counts; inventory summary.
- Center tabs:
  - **Skills** — checkbox + exact cost + source + "denied globally" tag;
    filter; All/None; 400-row render cap.
  - **MCP servers** — selection, kind, measured-or-estimated cost, measure
    buttons, spinner.
  - **Instructions** — files merged into every request, with token counts;
    per-profile extra files.
  - **Findings** — doctor output for the current profile.
- Bottom: budget bar (green < 55%, amber < 80%, red above) with the breakdown
  and the unsaved marker.
- Launch dialog: recent project/session browser, profile overlay, new/fork and
  strict-terminal actions. API and launch work runs on worker threads with
  `mpsc`; `/`, Up/Down, Enter and Esc provide keyboard navigation.

Measurement runs on a `std::thread` with an `mpsc` channel; the UI drains results
with `try_recv` and requests a repaint every 250 ms. Server costs update live, so
the budget moves as probes complete. No blocking of the render loop.

### Model picker

`models.rs` runs `opencode models` (honouring `OPENCODE_BIN`) with a 10 s
deadline, parses one `provider/model` per line, dedupes, and caches the result in
`models.json`. The GUI loads the cache synchronously (so the picker is populated
before the first frame completes) and refreshes the list on a background thread.

The picker is an `egui::ComboBox` configured with
`PopupCloseBehavior::CloseOnClickOutside`, so the embedded `TextEdit` stays
focused while typing. Contents, in order: free-text field, clear button,
separator, the three most recent models, separator, then the detected catalog
(filtered by the typed text, capped at 300 rows). Selecting or pressing Enter
writes the profile and records the model in `recent_models.json`
(`push_recent`, cap 8, first three displayed). `Save`, `Apply` and `Launch`
record the profile's model too.

The model list is advisory: a typed string that is not detected is still stored
and passed to OpenCode unchanged.

The native snapshot also carries model limits from the live catalog. The
estimate's window remains the profile's `model_context`; `compare`,
`budget` and `doctor` display the native window for calibration, and
`profile set --window auto` performs an explicit adoption.

### Connection test

`models::test_connection` writes a throw-away config under
`~/.config/ocstudio/run/probe-<pid>-<time>/`:

```json
{
  "permissions": [{ "action": "*", "resource": "*", "effect": "deny" }],
  "mcp": { "servers": {} }
}
```

It then runs, in that directory:

```
OPENCODE_CONFIG_DIR=<probe> opencode run --standalone --model <model>   --archived --format json --auto "Reply with exactly: OK"
```

Denying every tool keeps the prompt at the base size (measured 305–657 input
tokens, versus ~35k with the global catalog) and prevents a test from reading or
writing anything. The JSONL stream supplies the text, `step_finish` tokens and
cost; a `provider.*` error event supplies the failure message. The run has a 90 s
deadline, the archived session is deleted best-effort, and the probe directory is
removed. The GUI runs it on a thread and shows the outcome in a modal; the CLI
exposes it as `ocstudio-cli test-model`.

## 12. Safety and reversibility

- Generated agents are named `ocstudio-*`; `ocstudio-cli revert` removes them and the
  runtime directory. Profiles are never deleted implicitly.
- Normal apply/profile operations leave the user's `opencode.jsonc` untouched.
  Explicit onboarding (`mcp add-*`, enable/disable/remove), legacy migration,
  export and plugin registration edit only `mcp.servers`/`plugins` through the
  validated, backed-up `config_edit` path; skill onboarding writes the native
  skills root. Untracked native items are never removed.
- Runtime directories are disposable and regenerated on every apply/launch.
- The cleanup pass that preceded the app left a timestamped backup under
  `~/.config/opencode/backups/`.
- Measurement sends only `initialize`; no tool calls are executed.

## 13. Failure modes

| Symptom | Cause | Handling |
|---|---|---|
| Profile skill list empty | `default_agent` not the generated agent, or session kept an old agent | switch to `ocstudio-<name>`; `/agent` |
| MCP tools still visible | the server is enabled globally and the session is not using the profile agent | switch/apply the profile agent or verify tool deny rules |
| Budget differs from reality | unmeasured servers (120 default), tool-schema/Code Mode cost or tokenizer drift | `ocstudio-cli compare PROFILE --session ID` and `ocstudio-cli measure` |
| Native launch shows old agent/config | the session has not been switched to the profile agent | apply/switch the profile; use `--strict` only for isolation |
| Measure fails with 401 | OAuth-capable remote server | sign in with `/mcps`; probe uses config headers only |
| Duplicate skill IDs | same ID in multiple roots | later root wins; doctor reports shadowing |
| GUI measure button does nothing | already measuring (spinner) or no enabled servers | wait / use "Measure all" |

## 14. Alternatives considered

| Tool | Strength | Why not just use it |
|---|---|---|
| **OCX** | OpenCode V2 profiles as real config directories + private server | CLI only; no budget, no per-skill costs, no in-session switch |
| **ocp** | Git-backed profiles, safe apply/rollback | JVM; not context-aware |
| **Bridle** | Rust TUI, profiles across harnesses | generic; no OpenCode instruction accounting |
| **Kasetto** | Declarative YAML, lockfile, multi-agent | inventory/install focus; no OpenCode budget or GUI |
| **mcpm** | MCP profiles across clients | MCP only |
| OpenCode desktop | MCP manager, per-workspace toggle | runtime only, not persisted, no skills |

The app deliberately interoperates with these ideas rather than replacing them:
profiles are plain files, costs are visible, and the runtime layout is close
enough to OCX's to migrate.

## 15. Roadmap

1. Design revision P1: native-agent application, native-first onboarding and
   native context comparison (`docs/design-revision/P1-DECISIONS.md`).
2. Per-project profile binding via native project config (no custom project
   directory) and a discovery policy.
3. Description trimming with backups, guided by measured cost.
4. Usage-driven suggestions from the OpenCode session DB (skills never loaded).
5. Import/export from OCX and Kasetto.
6. Use native model limits in the window picker (`compare`/`--window auto`
   already consume them).
