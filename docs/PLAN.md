# Session-aware launch and profile application

Status: finalized 2026-12-16 · Scope: ocstudio 0.1.x working tree · Owner: build agent
Read first: AGENTS.md, docs/DESIGN.md, docs/USERGUIDE+TUTORIAL.md

> **P1 revision (2026-12-20):** the native profile agent is now the default
> application (`ProfileMode::Agent`): new sessions use the agent only, and
> resume switches the session via `POST /api/session/{id}/agent`. The session
> permission overlay is experimental/explicit (`--overlay` or the GUI
> checkbox), kept for preserving plan/build. Strict runtime is opt-in
> (`--strict`). `design-revision/P1-DECISIONS.md` and AGENTS invariants 11-12
> supersede the overlay-first wording below.

## 0. Why the design changed

The product objective is: define a set of profiles (skills, MCP, settings that
drive token count / context space / cost), then quickly create a session with a
profile, or change the profile of a session that is already open.

The first draft treated a profile as a config directory (`OPENCODE_CONFIG_DIR`)
and reached for the agent file or a service restart to make Desktop follow it. That
is the wrong primitive. OpenCode already supports session-scoped policy:

```
policy = Permission.Policy.fromRules(agent.permissions, session.permissions ?? [])
```
(packages/core/src/session/context.ts:195, last-match-wins layers)

That policy filters, per request:

* the **skill catalog** in the prompt — `Skill.available(list, policy)`,
  packages/core/src/skill/instructions.ts:62. Denied skills are not rendered.
* the **tool snapshot** — `registry.snapshot(policy)` removes tools whose action
  is denied, packages/core/src/tool.ts:637 and session/context.ts:224. This
  includes MCP tools (`<server>_<tool>`) and their instruction slices.
* the **skill tool** itself when `skill` is fully denied.

`session.permission` is a persisted column (session_v2), patchable at runtime:

```
PATCH /api/session/{id}   { permissions: Rule[], metadata: object }
POST  /api/session        { location, agent, model, permissions, metadata, title }
POST  /api/session/{id}/agent   { agent }
POST  /api/session/{id}/fork
```

So a profile can be applied to a live session in one call, with no restart and
no config-dir switch, and it works for both the terminal and Desktop. That is the
mechanism this plan adopts.

## 1. Locked decisions

1. **Primary mechanism:** the generated native profile agent, selected when a
   session is created or switched. The session-scoped permission overlay is an
   experimental explicit option for preserving the current agent; the runtime
   config directory remains for opt-in strict mode only.
2. **Apply in place:** applying a profile to an existing session switches its
   agent (no fork) by default; `--overlay` patches session permissions instead.
   Fork stays an advanced option for *new* sessions.
3. **Default launch:** native agent for both targets. Strict mode is opt-in
   (`--strict` / a GUI checkbox); the overlay is explicit (`--overlay` / a GUI
   checkbox).
4. **Rule generation fix:** replace the broad `*_*` MCP deny with per-server
   denies (`<server>_*`). The broad pattern also hides non-MCP tools whose names
   contain an underscore (`generate_image`, `session_search`, ...).
5. **Toolkit:** keep egui 0.31 for this work. A visual refresh (iced, or a web
   view) is a separate decision, not a prerequisite.

## 2. What a profile can and cannot do (honest limits)

| Effect | Native agent switch | Session overlay (experimental) | Runtime config (strict) |
| --- | --- | --- | --- |
| Hide unselected skills from the prompt | yes | yes | yes |
| Hide unselected MCP tool schemas and instructions | yes | yes | yes |
| Avoid connecting unselected MCP servers | no | no | yes |
| Profile instruction files / AGENTS content | no (see 9) | no (see 9) | yes |
| Apply to a session already open | yes | yes | no |
| Work in Desktop without restarting its server | yes | yes | no |
| Survive resume of the session | yes (agent persisted) | yes (rules persisted) | no |
| Set the model | yes (new / agent switch) | no | yes |
| Keep the session's agent (plan/build) | no | yes | n/a |

The native agent and the overlay both cover the dominant context costs (skill
catalog, MCP tool schemas). The UI must say so; do not advertise "zero MCP
cost". Full isolation is strict mode.

## 3. Profile overlay specification

New method on `Profile` (crates/core/src/profile.rs):

```rust
/// Rules that express this profile as a session-scoped overlay.
/// Unlike rules(), it never uses the broad *_* deny.
pub fn overlay_rules(&self, known_servers: &[String]) -> Vec<Rule> {
    let mut rules = Vec::new();
    rules.push(Rule::new("skill", "*", "deny"));
    for id in &self.skills {
        rules.push(Rule::new("skill", id, "allow"));
    }
    // Deny every known server this profile does not select.
    for server in known_servers {
        if !self.servers.iter().any(|s| s == server) {
            rules.push(Rule::new(&format!("{server}_*"), "*", "deny"));
        }
    }
    // Re-allow selected servers after the denies (last match wins).
    for server in &self.servers {
        if !self.hard_off.contains(server) {
            rules.push(Rule::new(&format!("{server}_*"), "*", "allow"));
        }
    }
    rules
}
```

`known_servers` comes from `Inventory` (all discovered MCP servers, including
disabled ones), so a server added later cannot slip through as allowed.

Also fix `Profile::rules()` (used by the runtime config and the exported agent)
to emit the same per-server deny set instead of `("*_*", "*", "deny")`. Keep the
allow-after-deny order. Update the `rules_order` test and AGENTS.md invariant 1.

### 3.1 Marker and merge

Session `metadata` is a free-form object (confirmed in the OpenAPI schema).
Store exactly what ocstudio wrote, so a later apply can preserve foreign rules:

```json
{
  "ocstudio": {
    "profile": "lean",
    "applied_at": 1765000000000,
    "rules": [ { "action": "skill", "resource": "*", "effect": "deny" } ]
  }
}
```

Apply algorithm (`ops::apply_profile_to_session`):

1. `GET /api/session/{id}`; read `permissions` and `metadata`.
2. `base = existing.permissions` minus the multiset of
   `metadata.ocstudio.rules` (removes a previously applied profile, keeps any
   rules another client wrote).
3. `next = base + profile.overlay_rules(known_servers)`.
4. `PATCH` with `{ permissions: next, metadata: { ...old, ocstudio: marker } }`.
5. Re-read and verify the ruleset and marker; return the applied count.

Unapply (`ops::clear_profile_from_session`): same steps 1–2, write
`permissions: base`, remove the `ocstudio` key from metadata (keep other keys).

Idempotency: if the ruleset already matches, do not PATCH; report "already
applied". Never write a rule with `effect` outside `allow|deny|ask`.

### 3.2 Detection for the UI

A session carries profile X when `metadata.ocstudio.profile == X` and the rules
in `metadata.ocstudio.rules` are still present at the tail of
`session.permissions`. If metadata is missing, fall back to an exact tail match
against each profile's `overlay_rules`. Show "profile: lean" or "custom rules"
otherwise.

## 4. New core module: `crates/core/src/workspace.rs`

Transport: the installed CLI, not raw HTTP, so service auth is inherited:

```rust
fn opencode_bin() -> PathBuf            // OPENCODE_BIN override, else "opencode"
fn api(args: &[&str], timeout: Duration) -> Result<serde_json::Value>
```

Rules: argument vector (never a shell), 15 s timeout, parse stdout as JSON,
surface `error.message` from a non-zero exit, tolerate unknown fields.

Types (serde, `#[serde(default)]` everywhere):

```rust
pub struct ProjectRef { id, canonical: PathBuf, name: Option<String>,
                        vcs: Option<String>, active: u64, updated: u64 }
pub struct SessionRef { id, project_id, parent_id: Option<String>,
                        title: String, directory: PathBuf,
                        agent: Option<String>, model: Option<String>,
                        created: u64, updated: u64, busy: bool,
                        archived: bool, permissions: Vec<Rule>,
                        metadata: serde_json::Value }
```

Functions:

```rust
pub fn list_projects(include_archived: bool) -> Result<Vec<ProjectRef>>;
pub fn list_sessions(project: Option<&str>, directory: Option<&Path>,
                     limit: usize, root_only: bool, include_archived: bool,
                     search: Option<&str>) -> Result<Vec<SessionRef>>;
pub fn get_session(id: &str) -> Result<SessionRef>;
pub fn create_session(dir: &Path, agent: Option<&str>, model: Option<&str>,
                      permissions: &[Rule], metadata: serde_json::Value,
                      title: Option<&str>) -> Result<SessionRef>;
pub fn patch_session(id: &str, permissions: Option<&[Rule]>,
                     metadata: Option<serde_json::Value>) -> Result<()>;
pub fn set_session_agent(id: &str, agent: &str) -> Result<()>;
pub fn fork_session(id: &str) -> Result<SessionRef>;
pub fn service_reachable() -> bool;
```

Endpoints and query shapes verified on 2026-12-16:
`GET /api/project?archived=false`; `GET /api/session?project=<id>&parentID=null&archived=false&limit=30&order=desc[&search=]`;
`GET /api/session/{id}`; `POST /api/session`; `PATCH /api/session/{id}`;
`POST /api/session/{id}/agent`; `POST /api/session/{id}/fork`.

Model strings: `provider/id` or `provider/id#variant` ->
`{ providerID, id, variant? }`. Reuse the existing parser if
`models.rs` already has one; otherwise add `ModelRef::parse` with tests.

Add `pub mod workspace;` to crates/core/src/lib.rs.

## 5. Launch orchestration (`ops.rs` + `apply.rs`)

One plan type shared by CLI and GUI:

```rust
pub enum LaunchMode { Resume, New, Fork }
pub enum ProfileMode { None, Overlay, Strict }
pub struct LaunchPlan<'a> {
    pub target: LaunchTarget,          // Terminal | Desktop
    pub project: &'a ProjectRef,
    pub session: Option<&'a SessionRef>,
    pub directory: PathBuf,            // session.location or project.canonical
    pub profile: Option<&'a Profile>,
    pub profile_mode: ProfileMode,
    pub mode: LaunchMode,
}
pub enum LaunchOutcome { OpenedSession(String), CreatedSession(String), OpenedProject }
pub fn execute_launch(plan: &LaunchPlan, inv: &Inventory) -> Result<LaunchOutcome>;
```

Sequence:

1. Resolve `directory` (session.location.directory when a session is chosen,
   else project.canonical). Refuse a missing directory with a clear error.
2. Profile handling:
   * existing session + Overlay -> `apply_profile_to_session` (no new session).
   * New + Overlay -> `create_session(directory, profile.agent_id?, model,
     overlay_rules, marker, title)`.
   * Strict (terminal only) -> the existing `prepare_launch` + runtime config
     path with `--standalone`.
3. Open:
   * Desktop: `opencode-desktop://session/<id>` via `xdg-open`, detached stdio.
     Scheme detection: `xdg-mime query default x-scheme-handler/opencode-desktop`
     non-empty -> `opencode-desktop`, else `opencode`. Validate the session id
     against `^ses[A-Za-z0-9._-]+$`.
   * Terminal: `opencode --session <id>` with cwd = directory, inherited
     `OPENCODE_MODEL`/`OPENCODE_CONFIG*`/`OPENCODE_SESSION_ID` cleared.
4. Return the outcome so the GUI can toast it.

Fix `launch_in_desktop` first. Today it passes `--session`, which Desktop's CLI does
not accept and silently ignores (bug). Replace it with `desktop_session_url`; add
`desktop_new_session_url(dir)` for the rare "let Desktop create it" path (it prompts,
so only use it when the API is unreachable).

Keep the existing `OCSTUDIO_HOME`/profile plumbing untouched.

## 6. CLI surface (`crates/cli/src/main.rs`)

```
ocstudio-cli projects [--all] [--json]
ocstudio-cli sessions [--project ID] [--cwd DIR] [--limit N] [--all] [--children] [--json]
ocstudio-cli launch [PROFILE] [--profile NAME] [--directory DIR] [--strict] [--use-desktop] [--choose] [-- OPENCODE ARGS...]
ocstudio-cli launch --session ID [--profile NAME] [--overlay] [--use-desktop] [--choose]
ocstudio-cli profile unapply --session ID
```

* Human output by default, `--json` mirrors the structs (repo style).
* `ocstudio-cli launch PROFILE` (or `launch --profile NAME` without `--session`)
  creates a new native-agent session through the shared service.
* `--profile` with an existing session switches it to the profile agent before
  opening it. `--overlay` applies session permissions instead (experimental).
  `--strict` on a new session keeps the legacy isolated runtime.
* Errors: missing session directory and unavailable OpenCode service are
  reported without writing session data.

## 7. GUI (egui 0.31)

Phase 2 ships a **Launch dialog**; phase 4 promotes it to the primary view.
Do not rip up the profile editor.

Layout (dialog, ~900x600):

```
Target:  (•) Terminal   ( ) Desktop
+------------------+  +---------------------------+
| Projects [find]  |  | Sessions [find]           |
| ● oc-context-... |  | ○ + New session           |
| ○ dotfiles       |  | ● Fix clippy ... 2m lean  |
| ...              |  | ...                       |
+------------------+  +---------------------------+
Profile: [ None - keep the session's own rules  v ]
now: 41 skills / 5 servers ~31k   lean: 3 / 1 ~9.4k
[ Resume ]   [ Apply lean & open ]   [ New session with lean ]
```

State (new `crates/gui/src/launcher.rs`):

```rust
struct LauncherState {
    open: bool, target: LaunchTarget,
    projects: Vec<ProjectRef>, sessions: Vec<SessionRef>,
    projects_rx: Option<Receiver<Result<Vec<ProjectRef>>>>,
    sessions_rx: Option<Receiver<Result<Vec<SessionRef>>>>,
    selected_project: Option<String>, selected_session: Option<String>,
    profile_choice: Option<String>,          // None every time the dialog opens
    strict: bool, show_all: bool, show_children: bool,
    filter: String, busy: bool, error: Option<String>, toast: Option<String>,
}
```

Behaviour:

* Load projects + sessions on open / target change / project change, on a
  `std::thread` with `mpsc`; drain in `update`, `ctx.request_repaint()` while
  loading. Same pattern as `start_measure`/`drain_measurements`.
* `profile_choice` resets to `None` on open and on target change (requirement).
* Primary button label depends on state: `Resume`, `Apply lean & open`,
  `New session with lean`, `Fork with lean`.
* Sessions show: title, relative updated time, agent, model, busy dot, profile
  chip, cost/tokens, directory badge when it differs from the project root.
* Projects: hide `canonical == global`, `/tmp/*` and missing directories unless
  "Show all". Sort by `time.active` desc.
* `Apply` on a busy session: allow, but warn that another client may be driving.
* Errors inline: "service not reachable - Start service / Retry", "No projects",
  "No sessions - start one".
* Keyboard: `/` focus filter, up/down, Enter = primary, Esc = close.
* Do not use colour alone for busy/missing; add glyph + tooltip.

GUI wiring:

* `Launch…` opens the project/session dialog; the profile-first CLI launch path
  remains unchanged.
* Read `session.metadata` to show which profile is applied.
* Project/session requests and launch preparation run in workers; drain results
  from `update` and request repaints.
* Never mutate `self` while iterating profiles (existing trap).

## 8. Phases

### Phase 0 - make Desktop launching correct (0.5 d)
- [ ] `desktop_scheme()`, `desktop_session_url(id)`, `desktop_new_session_url(dir)` in apply.rs.
- [ ] Replace the ignored `--session` argv with the deep link; detach stdio.
- [ ] Validate session ids; unit tests for URL building and scheme choice.
- [ ] Fix `Profile::rules()` per-server denies + test; update AGENTS.md invariant 1.
- [ ] `cargo test`, clippy, manual: `ocstudio-cli launch <demo> --use-desktop` opens Desktop.

### Phase 1 - workspace API + profile overlay (1.5 d)
- [ ] `workspace.rs` (transport, types, list/get/create/patch/agent/fork).
- [ ] `Profile::overlay_rules`, merge/unapply in `ops.rs`, marker metadata.
- [ ] CLI: `projects`, `sessions`, `launch --session --profile`, `profile unapply`.
- [ ] Stub `OPENCODE_BIN` tests (argv capture, malformed JSON, non-zero, timeout).
- [ ] Manual acceptance with `GET /api/experimental/session/{id}/context/raw`
      (see 10).

### Phase 2 - GUI launcher (2 d)
- [x] `launcher.rs` dialog; threaded project/session loads.
- [x] Resume / overlay / new wiring through `execute_launch`.
- [x] Profile chips, budget estimate, filters, loading/error/empty states, keyboard.
- [x] Interactive screenshot + visible-window check on the desktop session.
      Captured in `/tmp/opencode/ocstudio-desktop-smoke.png` (not in the repo).

### Phase 3 - new sessions, fork, strict mode (1.5 d)
- [x] New session creation via API in the selected project directory.
- [x] Fork option (child session; tooltip explains child behavior).
- [x] Model on new sessions (parse `provider/id[#variant]`).
- [x] Strict terminal mode (runtime config + `--standalone`) behind a toggle.
- [x] Service errors show retry and guidance to start/restart OpenCode.

Live create/fork/overlay acceptance was not run against the user's real service,
to avoid creating or changing their sessions during verification.

### Phase 4 - profile-first polish (1.5 d)
- [ ] Promote the launcher to the primary screen (profiles left, launch right).
- [ ] `ocstudio-cli doctor`: sessions whose marker names a deleted profile; stale dirs.
- [ ] Docs: DESIGN.md, USERGUIDE, README, AGENTS.md invariants.
- [ ] Optional `ocstudio --launch`; optional context-usage delta card.

## 9. Explicitly out of scope (for now)

* Per-session instruction files. `PATCH /api/experimental/config` does not accept
  `instructions`; `/api/experimental/session/{id}/instructions/entries` exists but
  its value semantics are undocumented. Investigate in phase 4; until then,
  profile instructions require strict mode.
* Changing the model of an existing session: `PATCH /api/session/{id}` accepts
  title/metadata/permissions/archived only.
* Global runtime MCP disable through `/api/experimental/mcp/{server}`: it is a
  process-wide in-memory overlay, not per session. Do not use it for profiles.
* Desktop plugin UI: ships in the unified plugin package
  (`plugins/ocstudio/gui`, contract 1.22); separate registration is retired
  (P0 design revision, 2026-12-19).

## 10. Tests and acceptance

Unit tests:
- overlay rules: no `*_*`, deny for every unselected known server, allows after
  denies, selected+deselected order.
- merge/unapply: foreign rules preserved, marker removed, idempotent re-apply.
- model parsing: `provider/id`, `provider/id#high`, invalid.
- session id validation and URL building for both schemes.

Stub transport (`OPENCODE_BIN` = shell script):
- fixture project/session JSON (including nulls and unknown fields),
- exact argv for patch/create,
- non-zero exit + JSON `error.message`,
- timeout path (short) returns an error without hanging.

End-to-end acceptance (manual, documented in the PR):
1. `ocstudio-cli projects` lists projects, newest active first.
2. `ocstudio-cli sessions --project <id>` lists root sessions only.
3. With a Desktop/terminal session open: `ocstudio-cli launch --session <id> --profile lean`.
4. Verify the row: `opencode api GET /api/session/<id>` shows the profile agent,
   `metadata.ocstudio.profile`, `applied_agent` and `previous_agent` (rules are
   empty). For the experimental path, add `--overlay` and verify the permission
   rules plus marker instead.
5. Verify the context: `GET /api/experimental/session/<id>/context/raw` (see
   script below) shows only the profile's skills and no unselected MCP tool
   definitions. If the endpoint needs an epoch, send one cheap message and re-run.
6. `ocstudio-cli profile unapply --session <id>` restores the previous agent for
   a native application, or removes the overlay rules; context/raw shows the
   full catalog again.
7. `ocstudio-cli launch --session <id>` (no profile) opens the session unchanged.
8. New session with profile: appears in Desktop, carries the profile agent and
   no overlay marker.
9. Desktop not running: deep link starts it and opens the session.
10. Missing directory: clean error, no partial write.

Regression per AGENTS.md:
`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`,
`cargo test`, `cargo build --release`, `ocstudio-cli scan`, `ocstudio-cli doctor`,
`ocstudio-cli profile new demo --preset lean`, `ocstudio-cli budget demo`, `ocstudio-cli apply demo`,
`ocstudio-cli launch --session <id> --profile demo`, `... --overlay`,
`ocstudio-cli launch demo --strict -- --help`, `ocstudio-cli revert demo`,
`scripts/agent-contract.sh target/release/ocstudio-cli /usr/share/opencode-dev/opencode-cli dev-1500`,
GUI launch + screenshot.

Verification helper (phase 1, keep as a test fixture):
```sh
opencode api GET /api/experimental/session/<id>/context/raw?includePrompt=true \
  | jq '.data' | grep -o '<id>[^<]*</id>' | sort
```

## 11. Risks and mitigations

1. **Experimental API drift.** `/api/session` and context routes are marked
   experimental. Keep parsing tolerant, pin with fixtures, fail with a readable
   message, and keep the read-only SQLite fallback as a documented option (not
   implemented in phase 1).
2. **Desktop may rewrite session permissions.** Desktop's own UI can change a session.
   The marker + multiset diff preserves foreign rules, and the profile chip
   reads the tail. If Desktop drops the metadata key, detection falls back to the
   ruleset comparison; re-applying is safe.
3. **Busy session.** Policy applies at the next step boundary. Say so in the
   toast; do not claim it changes the current turn.
4. **Broad `*_*` change.** Fixing it re-enables built-in underscore tools for
   existing profiles. Call it out in the changelog; the overlay never relies on
   the broad rule.
5. **Service down.** `opencode api` fails; offer to start the service. Never
   write to SQLite directly.
6. **User data.** Applying a profile edits the user's session row. Always read
   first, diff, and provide unapply. No deletion.
7. **Desktop deep link validation.** Session ids must match
   `^ses[A-Za-z0-9._-]+$`; reject anything else before opening.
8. **egui thread rules.** Never block the render loop; reuse the mpsc pattern.

## 12. Documentation to update

- AGENTS.md: invariant 1 (per-server MCP denies), layout (`workspace.rs`,
  `launcher.rs`), testing checklist (new commands), traps (overlay semantics,
  Desktop deep links, experimental context routes).
- docs/DESIGN.md: the two application modes (overlay vs strict), policy layering,
  freshness/merge rules.
- docs/USERGUIDE+TUTORIAL.md: projects/sessions/launch/apply/unapply, what the
  overlay does and does not change.
- README: one screen of the launcher flow.
- Changelog/release notes: the `*_*` fix and the new commands.

## 13. Done criteria

A user can open ocstudio, pick a profile, see their projects and recent sessions,
and either resume a session unchanged, apply the profile to an open session, or
create a new session with it, in either target. The session row shows the applied
profile, unapply restores it, and context/raw proves the skill/MCP context is
reduced. All regression commands pass and the docs describe the two modes.
