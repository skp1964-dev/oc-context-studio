# Agent API: MCP server and HTTP/REST analysis

OC Context Studio now exposes its main context-management capabilities as an
agent-facing tool catalog. The first transport is an MCP server over stdio;
the capability layer is transport-agnostic so a future HTTP transport can reuse
it.

## Implemented surface

Run the server with:

```sh
ocstudio-cli mcp serve            # full tool set
ocstudio-cli mcp serve --read-only
```

MCP clients discover tools with `tools/list` and invoke them with
`tools/call`. The server speaks newline-delimited JSON-RPC 2.0, advertises
protocol version `2025-11-25` (and negotiates the older MCP versions), and
implements `initialize`, `ping`, `tools/list` and `tools/call`. It does not
listen on a network socket and needs no authentication: it inherits the local
user's process permissions.

### Adding it to an OpenCode profile

```sh
ocstudio-cli mcp add-local ocstudio -- ocstudio-cli mcp serve
ocstudio-cli profile set <profile> --add-mcp ocstudio
ocstudio-cli apply <profile>
```

For a smaller read-only surface, use
`ocstudio-cli mcp serve --read-only` in the server command. The managed library
is still profile-only; use `ocstudio-cli mcp export ocstudio --enable` if a
plain OpenCode session should discover the server too.

### Architecture

| Module | Responsibility |
|---|---|
| `crates/core/src/agent_api.rs` | Tool specs, argument validation and dispatch; returns JSON and has no transport code |
| `crates/core/src/mcp_server.rs` | JSON-RPC stdio transport, discovery, result framing and read-only filtering |
| `crates/cli/src/main.rs` | `ocstudio-cli mcp serve [--read-only]` |

The tool catalog is also the contract for any future REST or Streamable HTTP
adapter. A new transport only has to frame `agent_api::tool_specs()` and
`agent_api::call_tool()` in its own protocol.

### Tool catalog

Tool names are unprefixed; OpenCode prefixes them with the configured server
name (for example `ocstudio_scan`). Every successful result is JSON text in the
MCP `content` field. Invalid inputs are JSON-RPC `-32602` errors; execution
failures return `isError: true` with the error text.

Read-only tools:

| Tool | Purpose |
|---|---|
| `scan` | Inventory skills, MCP servers, instruction files and token estimates |
| `doctor` | Report context-waste and configuration problems, optionally for one profile |
| `profile_list` | List profiles with model, window and skill/server counts |
| `profile_show` | Return one profile's full JSON |
| `budget` | Compute a profile's fixed-prompt budget |
| `skill_list` | List managed-library skills |
| `mcp_list` | List managed-library MCP servers |
| `models_list` | List cached, recent or detected models without writing the cache |

Tools that change state or run work:

| Tool | Purpose |
|---|---|
| `profile_set` | Add/remove skills or MCP servers, set model/window/description, then re-apply |
| `profile_new` | Create a profile from `full`, `lean`, `empty` or an existing profile, then apply |
| `profile_delete` | Delete a profile and its generated files |
| `skill_new` | Create and install a starter `SKILL.md` in the managed library |
| `skill_add` | Install a skill from a local path, URL, GitHub source or catalog |
| `skill_remove` | Remove a managed skill |
| `mcp_add_local` | Add a local (stdio) MCP server |
| `mcp_add_remote` | Add a remote (Streamable HTTP) MCP server |
| `mcp_export` | Copy a managed server into the global OpenCode config (explicit global write) |
| `mcp_remove` | Remove a managed server |
| `apply` | Write a profile's agent and isolated runtime config |
| `revert` | Remove a profile's generated agent and runtime files |
| `measure` | Probe MCP server instructions and cache token costs |
| `model_test` | Test a model connection with a tiny isolated prompt |

The MCP server uses standard tool annotations (`readOnlyHint`,
`destructiveHint`, `openWorldHint`) so clients can surface the risk. Interactive
commands (`launch`, project/session browsing and plugin management) are
deliberately not exposed as tools.

### Read-only mode

`--read-only` removes all non-read-only tools from `tools/list`, rejects calls
to them, and changes the server instructions. This is useful when an agent only
needs discovery and budget inspection.

## Could ocstudio expose a REST API?

Yes, but MCP is the better first transport for agents. A REST API is a
reasonable later adapter for non-MCP clients (dashboards, CI, remote
integrations), not a prerequisite for agent tool use.

### Recommendation

1. Keep MCP over stdio as the default. It gives agents tool discovery and
   invocation with no port, no listener and no token handling; the client
   inherits the user's local permissions.
2. If remote or cross-process access is needed, add **Streamable HTTP MCP**
   next, reusing the existing MCP tool catalog. It is one protocol and one
   capability contract rather than a second API shape.
3. Add a bespoke REST API only if a non-MCP consumer needs resource-oriented
   endpoints and an OpenAPI document. The existing `agent_api` dispatch can be
   wrapped in that layer.

### Design constraints for an HTTP transport

- **Authorization:** bind to `127.0.0.1` by default and require a bearer token
  (generated into a `0600` file or passed by the launcher). Never expose a
  mutating endpoint unauthenticated. Validate `Origin`/`Host` to block DNS
  rebinding when a browser could reach the loopback port.
- **Capability contract:** keep one registry for schemas and handlers. A REST
  facade can expose `GET /v1/profiles`, `GET /v1/skills`, `GET /v1/mcp-servers`,
  `GET /v1/capabilities` and resource-style `POST`/`DELETE` operations, but it
  should not duplicate validation or business logic.
- **Concurrency and state:** this is a single-user tool with file-backed state.
  The HTTP server will need request concurrency, serialized profile writes
  (locking or a single writer), atomic saves, and a strategy for cache
  invalidation after mutations. Stdio's sequential loop avoids this problem.
- **Working directory:** scans and profile validation are project-relative.
  A daemon needs an explicit `cwd` per request or per snapshot; it cannot
  simply inherit the CLI process directory forever.
- **Long operations:** `measure` and `model_test` can spawn processes or make
  network calls. HTTP needs timeouts, cancellation and a request model that
  accepts long-running operations.
- **Versioning and auth scopes:** separate read and write tokens/scopes if the
  service is reachable by multiple agents; keep the tool names stable and
  version the schema explicitly.

MCP is already usable by OpenCode and other agent clients, and it supports the
same capability set without a bespoke REST schema. The package therefore
implements MCP stdio now and leaves HTTP as an optional transport rather than a
hard dependency.
