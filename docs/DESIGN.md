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

None of it is free, and none of it is scoped to the task. On the machine this
project was built for:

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
- Switch per launch (hard isolation) and per session (soft policy).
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
| `permissions` `skill` rules | agent + session | skill catalog entry | soft apply |
| `permissions` `<server>_*` rules | agent + session | tools + MCP instructions | soft apply |
| `agents.<id>.permissions` | agent, switchable live | both of the above | soft apply |
| `mcp.servers.<n>.disabled: true` | location | connection, startup, instructions | hard apply |
| `policies` `mcp.use` / `skill.use` | location, hard deny | connection / skill | not used by default |
| `metadata.opencode/autoinvoke: false` | per SKILL.md | list entry, still loadable | inventory/doctor advice |
| `skills: [...]` | location | adds roots (additive only) | runtime config |
| `OPENCODE_CONFIG_DIR` + `--standalone` | process | isolates the whole config | hard apply |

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
                        │ ocs (CLI)    │                │ ocstudio (GUI)│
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
| `library.rs` | onboarding of managed skills and MCP definitions |
| `profile.rs` | profile schema, presets, ordered permission rules, budget |
| `apply.rs` | agent Markdown, isolated runtime config, launch |
| `doctor.rs` | heuristics for waste and misconfiguration |
| `../cli` | argument surface and human output |
| `../gui` | egui app, background measurement thread |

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

## 8. Measurement subsystem

### Protocol

Each server receives one JSON-RPC request:

```json
{"jsonrpc":"2.0","id":1,"method":"initialize",
 "params":{"protocolVersion":"2025-11-25","capabilities":{},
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
- { action: "*_*", resource: "*", effect: deny }                # every MCP tool
- { action: "<server>_*", resource: "*", effect: allow }        # per server
```

`*_*` also catches the two MCP resource tools; the intent is "no MCP by
default". Server tool names are normalised by OpenCode to `<server>_<tool>`,
which is why the allow rule is a prefix glob.

## 9.5 Onboarding library

`library.rs` owns `~/.config/ocstudio/library/`:

```
library/
├── skills/<id>/            # copied skill directories (SKILL.md + assets)
└── mcp.json                # { "servers": { name: <OpenCode server config> } }
```

Skills are installed from a local directory/file, an HTTPS `SKILL.md`, an OpenCode
HTTP catalog (`index.json`, all entries, `<base>/<name>/<file>` downloads), or
`github:owner/repo[/path]` (shallow clone). Installation stages into
`~/.config/ocstudio/tmp`, validates the frontmatter description, caps the tree
at 5 MB / 500 files, and never follows symlinks out of the source. The default id
comes from the original source name (not the staging directory), slugified.

The MCP library is a small JSON object using OpenCode's server schema. It is
written atomically with mode 0600 because headers and environment values may
contain secrets. Adding an entry never executes the server.

Integration is deliberately one-way:

- `inventory::scan` adds the managed skill root (source `managed`) and overlays
  managed servers (same name wins) into the effective server map.
- `apply::runtime_config` appends the library skills directory to `skills` and
  writes every inventory server; the profile's selection decides `disabled`.
- The global `opencode.jsonc` is not touched. Managed items are therefore
  available to profile launches, not to default sessions or soft agents.

This keeps onboarding safe and reversible: deleting a directory or an entry in
`mcp.json` removes the item, and no global configuration has to be unwound.

### Exporting to the global config

`config_edit.rs` is a small comment-preserving JSONC editor used by
`ocs mcp export` and the MCP tab's `export` button. It locates `mcp.servers`
(or creates `mcp`/`servers` when missing), inserts the server block, optionally
replaces an existing entry (`--force`), and validates the whole document with
`json5` before writing. The original file is copied to
`~/.config/opencode/backups/export-<timestamp>/` first. Exports are written
disabled unless `--enable` is given, so a global export does not add context
cost or a connection by itself.

The editor only understands the structural subset it needs (objects, arrays,
strings, comments); scalar values are skipped while walking. It is unit-tested
for insertion into empty/root/`mcp`-only/`mcp.servers` documents, duplicate
replacement and comment preservation.

## 10. Applying a profile

### Soft apply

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

### Hard apply

Writes `~/.config/ocstudio/runtime/<slug>/`:

```
opencode.jsonc        # merged global config + profile overrides + inline agent
agents/<agent>.md     # same agent for file-based discovery
```

The runtime config starts from the user's **global** config and overrides only
what the profile owns:

- `model`, `default_agent`
- `skills`, `instructions`
- top-level `permissions` (the profile rules)
- `mcp.servers` (every inventory server, disabled unless selected)
- `agents.<profile>` (description, mode, model, permissions)

Everything else is inherited: custom providers (this is how a provider such as
`basalt` remains usable), `formatters`, `lsp`, `references`, and other
environment settings. `plugins`/`plugin` are deliberately removed: they can
inject context and are not needed for provider definitions. The runtime file is
written with mode `0600` because the global providers may contain API keys.

Every inventory server appears in `mcp.servers` with `disabled` set to
`true` unless the profile selects it. Because servers merge by name, this is the
only reliable way to switch a global server off without editing the global file.

`ocs launch` runs:

```
OPENCODE_CONFIG_DIR=<runtime> opencode --standalone --session <prepared>
```

Before launching, it creates a session through the shared server with the
profile's model and agent and the target directory. The TUI opens that session;
without this, its startup model picker can replace the profile model with its
last used model. It also clears inherited `OPENCODE_MODEL`,
`OPENCODE_CONFIG`/`OPENCODE_CONFIG_CONTENT` and `OPENCODE_SESSION_ID` from the
child, and seeds the TUI's recent-model list as a fallback. `--session`,
`--continue`, `-s` and `-c` are respected and skip the preparation; `--prompt`
skips session creation because an immediate prompt runs before the TUI loads
(the recent-model fallback still applies).

The working directory is the profile's `launch_cwd` (a leading `~/` is
expanded, relative paths resolve against the current directory), or the
`--directory` override, which wins over the stored value.

The GUI's Launch button instead opens that command inside a terminal emulator
so the session stays visible. Detection honours `$TERMINAL` when it names a
known terminal, then falls back to kitty, foot, alacritty, xterm, konsole,
wezterm, gnome-terminal; `st` is excluded because it is frequently Sublime
Text rather than a terminal. The command is wrapped as
`sh -c 'cd <dir> && OPENCODE_CONFIG_DIR=<runtime> exec opencode --standalone …'`
with every path and argument single-quoted: inline `cd` and environment avoid
the per-terminal differences in cwd/env flags, and `exec` keeps the shell from
outliving the session.

`--standalone` guarantees a private server that inherited the environment; the
shared background service would keep its original config. Credentials and
sessions live in the data directory and remain shared — profiles are context
choices, not accounts.

### Consequences and caveats

- Plugins under `~/.config/opencode/plugins` are **not** loaded in a profile
  launch, because the config directory is replaced. This is deliberate
  isolation; an `inherit_plugins` option is on the roadmap.
- The global `skills/` directory is re-added to the generated config explicitly,
  because replacing `OPENCODE_CONFIG_DIR` would otherwise hide it.
- Project `opencode.jsonc` still merges in the launched directory. To keep a
  repo out of a profile, add explicit denies to the profile; the current version
  does not set a discovery policy.
- Built-in virtual skills (`opencode`, `report`) are not filesystem entries, but
  their IDs can be listed in a profile and resolve at runtime.

## 11. GUI

Immediate-mode egui (eframe 0.31) with no async runtime.

- Top bar: profile picker, New/Clone/Delete, Refresh, Save, Apply, Revert,
  Launch, Dir… (folder picker for the profile's `launch_cwd`), name, model,
  window with presets. Every control carries an explanatory tooltip (what it
  changes, what it costs, and the relevant file path). The folder picker runs
  `rfd` on a worker thread so the portal dialog never blocks the render loop.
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
exposes it as `ocs test-model`.

## 12. Safety and reversibility

- Generated agents are named `ocstudio-*`; `ocs revert` removes them and the
  runtime directory. Profiles are never deleted implicitly.
- The app never writes the user's `opencode.jsonc`; config is read-only.
- Runtime directories are disposable and regenerated on every apply/launch.
- The cleanup pass that preceded the app left a timestamped backup under
  `~/.config/opencode/backups/`.
- Measurement sends only `initialize`; no tool calls are executed.

## 13. Failure modes

| Symptom | Cause | Handling |
|---|---|---|
| Profile skill list empty | `default_agent` not the generated agent, or session kept an old agent | switch to `ocstudio-<name>`; `/agent` |
| MCP tools still visible | profile applied only as soft agent and session rules allowed them | use hard launch or check rule order |
| Budget differs from reality | unmeasured servers (120 default) or tokenizer drift | `ocs measure` |
| `profile launch` shows old config | shared service reused | always `--standalone` (the launcher does) |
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

1. `inherit_plugins` for runtime launches.
2. Per-project overlay and a discovery policy (`ignore project config`).
3. Description trimming with backups, guided by measured cost.
4. Usage-driven suggestions from the OpenCode session DB (skills never loaded).
5. Import/export from OCX and Kasetto.
6. Provider/model table so the window picker comes from the model catalog.
