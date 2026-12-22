// @ts-check
// OC Context Studio — OpenCode server part.
//
// Management lives in user-invoked surfaces: server commands, the typed RPC
// contract and the Desktop GUI part. No mutating tool is ever registered with
// the model. Read-only agent tools (`ocstudio_*`) are opt-in through the
// plugin options: { "agentTools": true }.
//
// Binary discovery order: plugin `options.ocsBin`, `OCSTUDIO_CLI_BIN`, the
// legacy `OCSTUDIO_BIN`, then `ocstudio-cli` on PATH.

import { execFile } from "node:child_process";
import { Ocstudio } from "./rpc.js";

const TIMEOUT_MS = 120_000;

/** @param {any} ctx */
function ocsBin(ctx) {
  return (
    ctx?.options?.ocsBin ||
    process.env.OCSTUDIO_CLI_BIN ||
    process.env.OCSTUDIO_BIN ||
    "ocstudio-cli"
  );
}

/**
 * Run `ocstudio-cli <args...>` asynchronously and resolve its trimmed stdout.
 * The plugin never blocks the server event loop.
 * @param {any} ctx
 * @param {string[]} args
 * @returns {Promise<string>}
 */
function runOcs(ctx, args) {
  const bin = ocsBin(ctx);
  const directory = ctx?.location?.directory;
  return new Promise((resolve, reject) => {
    execFile(
      bin,
      args,
      {
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
        timeout: TIMEOUT_MS,
        ...(typeof directory === "string" && directory ? { cwd: directory } : {}),
      },
      (error, stdout, stderr) => {
        if (error) {
          const detail = String(stderr || "").trim() || error.message;
          reject(new Error(`ocstudio-cli ${args.join(" ")} failed: ${detail}`));
          return;
        }
        resolve(String(stdout).trim());
      },
    );
  });
}

/** @param {unknown} error */
function describe(error) {
  return error instanceof Error ? error.message : String(error);
}

/** @param {any} ctx */
async function toolSnapshot(ctx) {
  const tools = await ctx.tool.list();
  return tools.map((tool) => ({
    id: tool.id,
    name: tool.name,
    namespace: tool.options?.namespace ?? null,
    description_chars: typeof tool.description === "string" ? tool.description.length : 0,
    input_chars: serializedLength(tool.input),
  }));
}

/** @param {unknown} value */
function serializedLength(value) {
  if (value === undefined) return 0;
  try {
    return JSON.stringify(value)?.length ?? 0;
  } catch {
    return 0;
  }
}

/** @param {any} ctx */
async function skillSnapshot(ctx) {
  // Effective native skills: roots, explicit config sources, catalogs, MCP
  // skills (`<server>:<skill>`) and embedded skills (`skill://...`).
  const listed = await ctx.skill.list();
  const items = Array.isArray(listed)
    ? listed
    : Array.isArray(listed?.data)
      ? listed.data
      : [];
  return items.map((skill) => ({
    id: skill.id,
    name: skill.name ?? skill.id,
    description: skill.description ?? "",
    autoinvoke: skill.autoinvoke !== false,
    path: String(skill.path ?? ""),
    content_chars: typeof skill.content === "string" ? skill.content.length : 0,
  }));
}

/** @param {any} ctx */
async function modelSnapshot(ctx) {
  if (!ctx.model || typeof ctx.model.list !== "function") return [];
  let listed;
  try {
    listed = await ctx.model.list();
  } catch {
    return [];
  }
  const items = Array.isArray(listed)
    ? listed
    : Array.isArray(listed?.data)
      ? listed.data
      : [];
  return items
    .map((model) => ({
      provider: model.providerID ?? "",
      id: model.id ?? model.modelID ?? "",
      name: model.name ?? model.id ?? model.modelID ?? "",
      context: Number(model.limit?.context ?? 0),
      input:
        model.limit?.input === undefined || model.limit?.input === null
          ? null
          : Number(model.limit.input),
      output: Number(model.limit?.output ?? 0),
    }))
    .filter((model) => model.provider && model.id);
}

// Read-only agent tools, registered only when options.agentTools === true.
const READ_ONLY_TOOLS = [
  {
    name: "ocstudio_scan",
    description: "Scan skills, MCP servers and instruction files with token estimates (JSON).",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["scan", "--json"],
  },
  {
    name: "ocstudio_doctor",
    description: "Report context-waste problems in the current project.",
    input: {
      type: "object",
      properties: { profile: { type: "string" } },
      additionalProperties: false,
    },
    args: (/** @type {any} */ input) =>
      input.profile ? ["doctor", String(input.profile)] : ["doctor"],
  },
  {
    name: "ocstudio_profile_list",
    description: "List OC Context Studio profiles.",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["profile", "list"],
  },
  {
    name: "ocstudio_profile_show",
    description: "Show one OC Context Studio profile.",
    input: {
      type: "object",
      properties: { name: { type: "string" } },
      required: ["name"],
      additionalProperties: false,
    },
    args: (/** @type {any} */ input) => ["profile", "show", String(input.name)],
  },
  {
    name: "ocstudio_budget",
    description: "Show a profile's context budget as JSON.",
    input: {
      type: "object",
      properties: { name: { type: "string" } },
      required: ["name"],
      additionalProperties: false,
    },
    args: (/** @type {any} */ input) => ["budget", String(input.name), "--json"],
  },
  {
    name: "ocstudio_skill_list",
    description: "List skills installed by OC Context Studio.",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["skill", "list"],
  },
  {
    name: "ocstudio_mcp_list",
    description: "List MCP servers installed by OC Context Studio.",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["mcp", "list"],
  },
  {
    name: "ocstudio_models_list",
    description: "List detected provider/model strings as JSON.",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["models", "--json"],
  },
];

export default {
  id: "ocstudio",

  /** @param {any} ctx */
  async setup(ctx) {
    /** @type {Record<string, (input: any) => Promise<string>>} */
    const handlers = {
      listProfiles: () => runOcs(ctx, ["profile", "list", "--json"]),
      showProfile: (input) => runOcs(ctx, ["profile", "show", String(input.name)]),
      budget: (input) => runOcs(ctx, ["budget", String(input.name)]),
      doctor: () => runOcs(ctx, ["doctor"]),
      applyProfile: async (input) => {
        const out = await runOcs(ctx, ["apply", String(input.name)]);
        // Agent files changed on disk: refresh the running server's agent list
        // so the profile agent is usable without a restart (P2 W2-D1).
        await ctx.agent?.reload?.();
        return out;
      },
      revertProfile: async (input) => {
        const out = await runOcs(ctx, ["revert", String(input.name)]);
        await ctx.agent?.reload?.();
        return out;
      },
      registerProfileAgent: async (input) => {
        const raw = await runOcs(ctx, ["agent", "render", String(input.name), "--json"]);
        const info = JSON.parse(raw);
        const id = String(info.name || info.id || "");
        if (!id) throw new Error("agent render returned no agent name");
        if (!ctx.agent?.transform) {
          throw new Error("this OpenCode host has no agent registration API");
        }
        await ctx.agent.transform((/** @type {any} */ editor) => {
          editor.update(id, (/** @type {any} */ agent) => {
            if (info.description) agent.description = info.description;
            agent.mode = info.mode || "primary";
            if (info.model) {
              const model = String(info.model);
              const slash = model.indexOf("/");
              if (slash > 0) {
                agent.model = {
                  providerID: model.slice(0, slash),
                  id: model.slice(slash + 1),
                };
              }
            }
            if (Array.isArray(info.permissions)) agent.permissions = info.permissions;
          });
        });
        return id;
      },
      switchSessionAgent: async (input) => {
        if (!ctx.session?.switchAgent) {
          throw new Error("this OpenCode host has no session agent API");
        }
        await ctx.session.switchAgent({
          sessionID: String(input.sessionID),
          agent: String(input.agent),
        });
        return `switched session ${input.sessionID} to agent ${input.agent}`;
      },
      status: () => runOcs(ctx, ["plugin", "status"]),
      tools: async () => JSON.stringify(await toolSnapshot(ctx)),
      skills: async () => JSON.stringify(await skillSnapshot(ctx)),
      snapshot: async () =>
        JSON.stringify({
          version: 1,
          tools: await toolSnapshot(ctx),
          skills: await skillSnapshot(ctx),
          models: await modelSnapshot(ctx),
        }),
    };

    // Typed RPC: the contract the GUI part and other clients call.
    await ctx.rpc.register(
      Ocstudio,
      Object.fromEntries(
        Object.entries(handlers).map(([name, run]) => [
          name,
          async (/** @type {any} */ input, /** @type {any} */ context) => {
            try {
              return { text: await run(input) };
            } catch (error) {
              return context.error("failed", "ocstudio-cli failed", { message: describe(error) });
            }
          },
        ]),
      ),
    );

    // Slash command in the composer. The output is delivered as a prompt so the
    // current session can see it; nothing is mutated.
    if (ctx.command?.transform) {
      await ctx.command.transform((/** @type {any} */ editor) => {
        editor.add({
          name: "ocstudio",
          description: "Show OC Context Studio profiles and context budget",
          execute: async (/** @type {any} */ { sessionID, prompt, delivery }) => {
            let text;
            try {
              text = await runOcs(ctx, ["profile", "list"]);
            } catch (error) {
              text = describe(error);
            }
            await ctx.session.prompt({
              ...prompt,
              sessionID,
              text: `OC Context Studio profiles:\n\n${text}`,
              delivery,
            });
          },
        });
      });
    }

    // Agent tools are opt-in and read-only. No mutating tool is registered.
    if (ctx.options?.agentTools === true && ctx.tool?.transform) {
      await ctx.tool.transform((/** @type {any} */ editor) => {
        for (const tool of READ_ONLY_TOOLS) {
          editor.add({
            name: tool.name,
            description: tool.description,
            input: tool.input,
            execute: async (/** @type {any} */ input) => ({
              content: await runOcs(ctx, tool.args(input ?? {})),
            }),
          });
        }
      });
    }
  },
};
