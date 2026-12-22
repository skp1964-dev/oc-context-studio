# P3 plan - integrated agentic console for ocstudio

> Started 2026-12-22. Owner intent stated the same day: ocstudio should become
> a model for a purpose-built Rust application with integrated agentic
> capabilities, driving its own functions with LLMs, SLMs or fine-tuned /
> post-trained models. Pi (the embeddable TS agent toolkit) was referenced for
> its architecture and capability shape, not as a required dependency; a
> maintained Rust framework/library is preferred.

## Goals

1. Let a model drive ocstudio's own capabilities beyond the hard-wired flows
   (scan, profiles, providers, budget, doctor, library, plugin maintenance).
2. Connect to any configured model: hosted LLMs, local SLMs, fine-tuned models
   served behind an OpenAI- or Anthropic-compatible endpoint.
3. Make the tool surface and traces good enough to fine-tune / post-train a
   small model on ocstudio tasks.
4. Give new and non-expert users a natural-language console instead of a
   command syntax.

## Non-goals

- Replacing or wrapping OpenCode's agent/session machinery. OpenCode stays
  opaque: ocstudio sees it through configuration, tests and validation only
  (the advisory's ownership boundary).
- A second always-on runtime inside the OpenCode plugin.
- Always-registered mutating agent tools (invariant 16). Mutations stay
  user-invoked with confirmation.
- A parallel policy engine. Native policies remain hard bounds; the agent
  uses permissions and the existing validated edit paths.

## Architecture

**Tool contract is the base, not a framework.** The durable asset is
`crates/core/src/agent_api.rs` (agent-facing tool catalog + dispatch), already
exposed over MCP by `mcp_server.rs` (`mcp serve`, read-only by default,
`--allow-mutations` opt-in). Every runtime - the Rust loop, Pi or a future
framework - consumes the same versioned tool schema.

```
        +--------------------------+
        | model (LLM / SLM / FT)    |
        +------------+-------------+
                     | tool calls (JSON schema)
        +------------v-------------+
        | agent loop (Rust)        |  crates/core/src/agent_loop.rs
        |  budget, steps, cancel,  |
        |  approval gate           |
        +------------+-------------+
                     | dispatch
        +------------v-------------+
        | agent_api tool catalog   |  existing management actions
        +------------+-------------+
                     | validated paths only
        +------------v-------------+
        | ocstudio core (config_edit, apply, providers, ...)
        +--------------------------+
```

- **Model client.** Reuse the provider configuration and probing in
  `providers.rs`. Evaluate maintained Rust crates (for example `rig`,
  `async-openai`, `llm`) against our needs - OpenAI and Anthropic wire
  protocols, streaming, tool calling - and keep the choice behind one small
  trait so it can be swapped. Local engines (Basalt, Ollama, llama.cpp) and
  fine-tuned checkpoints are all just OpenAI-compatible endpoints.
- **Loop.** Bounded: max steps, token budget, cancellation, deterministic tool
  ordering, and a hard stop when a tool needs approval that was not granted.
  No hidden retries.
- **Approval gate.** Read-only tools may run automatically. Mutating tools
  require an explicit confirmation (interactive `y/N`, or `--auto` with the
  exact tool list declared in the invocation). Every mutation still goes
  through `config_edit`'s validated, backed-up, atomic path.
- **Console surfaces.** `ocstudio-cli ask "..."` (one-shot and REPL, `--json`
  events) first; then an egui chat panel in the standalone GUI. The OpenCode
  plugin GUI may forward to the same RPC later.
- **Traces.** Append-only JSONL per run:
  `{ts, model, prompt_hash, tool, args, result, approved, tokens_in,
  tokens_out}` with secrets redacted by construction (never log env values or
  file contents). This doubles as the fine-tuning dataset and the eval corpus.
- **Evaluation.** Reuse the contract scripts and add fixed task fixtures
  (for example "prune stale provider models", "find the profile with the
  biggest fixed prompt") scored by outcome, not by prose.

## Phases

| Phase | Deliverable | Exit criteria |
|---|---|---|
| 0 | This plan + tool-contract audit (read-only vs mutating, schema completeness) | Every catalogued tool has effect classification, schema and a validated path |
| 1 | Rust agent loop + `ocstudio-cli ask` with read-only tools and one provider | A prompt can scan/query and answer; traces written; no mutation possible |
| 2 | Mutating tools behind confirmation + `--auto` allowlist; GUI console panel | A confirmed mutation is applied through the existing editor and appears in traces |
| 3 | Trace export + eval fixtures; baseline scores for the session's current models | Reproducible scores per model; regressions caught |
| 4 | Fine-tune / post-train a small model on exported traces (external pipeline), register it as a provider | Fine-tuned model beats the baseline on the eval set at lower cost |
| 5 | Optional MCP frontends (Pi or another runtime) over the same tool server | Same tools, same approval semantics, no second implementation |

## Phase 0 audit and refined design (2026-12-22)

**Audit.** `agent_api` already exposes exactly the contract the loop needs:
`ToolSpec { name, description, input_schema, read_only, destructive, open_world }`,
`tool_specs()` (22 tools: 8 read-only, 14 mutating) and
`call_tool(name, args) -> Result<Value, ToolError>` (`InvalidParams` vs
`Execution`). `mcp_server` already filters and gates on `read_only`. No tool is
missing an effect classification, so the Phase 0 exit criteria are met.

**Refinements adopted before implementation.**

1. `agent_api::tool_spec(name)` - one lookup helper, used by the MCP server
   and the loop instead of repeated linear scans of `tool_specs()`.
2. `llm.rs` - protocol types (`ChatMessage`, `ToolCall`, `ChatRequest`,
   `ChatResponse`, `Usage`) and a narrow `ChatModel` trait. The first
   implementation is OpenAI-compatible and reuses the providers transport
   (curl via stdin config, tokens never in argv); Anthropic is a second
   implementation of the same trait, not a fork of the loop.
3. `agent_loop.rs` - the bounded loop with a read-only gate, an approval
   callback for mutating tools, an injectable tool runner (so the loop is
   testable without touching the machine) and a JSONL trace sink. The loop
   depends on `agent_api`, never on a specific model transport.
4. `ocstudio-cli ask` - Phase 1 console: `--model provider/model` (resolved
   from the native provider config), read-only tools only, trace on by
   default under the ocstudio data root. `--json` emits one event per step.
5. Traces are written 0600, one file per run, with key/token/secret/password
   argument fields redacted before serialization.

**Reflection against the goals.** Goal 1 (drive ocstudio's own logic) is
covered by dispatching the existing 22-tool catalog, not a new action layer.
Goal 2 (any model) is covered by the `ChatModel` trait plus the existing
provider config/resolution. Goal 3 (fine-tuning) is covered by stable schemas
and the trace corpus. Goal 4 (natural-language console) starts with `ask` and
reuses the same loop in the GUI later. The non-goals are intact: OpenCode stays
opaque, no always-on mutating tool, no parallel policy engine.

## Status (2026-12-22)

| Phase | Status |
|---|---|
| 0 | Done — audit in the section above |
| 1 | Done — `llm.rs`, `agent_loop.rs`, `ocstudio-cli ask`, plus the `ocstudio-cli console` TUI (ratatui) |
| 2 | Done — `--allow-mutations` with interactive confirmation and `--auto TOOL[,TOOL]` in `ask`/`console`, in-console y/n approval bar, and the GUI **Agent** tab |
| 3 | In progress — traces include the prompt, `agent export` emits training samples, `agent eval FIXTURES` scores expected tool calls, and fixtures are checked in at `agent-eval/fixtures.json`. Baseline model scores are blocked: the configured NVIDIA endpoint was unreachable (timeouts/404) on 2026-12-22 |
| 4 | External pipeline (documented) |
| 5 | Optional; the MCP server already exposes the same tool contract |

## Open decisions (owner)

- Default model for the console, and whether local-only is the default.
- CLI first or GUI panel first (plan assumes CLI first).
- Which mutating tools are ever allowed under `--auto`.
- Where traces live (`~/.config/ocstudio/traces/` proposed) and their
  retention period.