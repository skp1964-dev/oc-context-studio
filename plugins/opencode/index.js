// OC Context Studio — OpenCode server plugin.
//
// A thin wrapper: every action shells out to the `ocstudio-cli` CLI and renders the
// result. It is a plain ESM file with no SDK import, matching the shape the
// installed OpenCode 2 server loads (a default export with `id` + `setup(ctx)`),
// the same pattern the graphify plugin uses. OpenCode 1 (1.3.4+) would read the
// `server()` form instead; we keep a no-op one for completeness.
//
// Binary discovery order: plugin `options.ocsBin` (written by
// `ocstudio-cli plugin register-opencode`), `OCSTUDIO_CLI_BIN`, the legacy
// `OCSTUDIO_BIN`, then `ocstudio-cli` on PATH.

import { execFileSync } from "node:child_process";

function ocsBin(ctx) {
  return ctx?.options?.ocsBin || process.env.OCSTUDIO_CLI_BIN || process.env.OCSTUDIO_BIN || "ocstudio-cli";
}

// Run `ocstudio-cli <args...>` and return its combined stdout as a string. Throws with a
// readable message on failure (including the non-zero-exit stderr).
function runOcs(ctx, args) {
  const bin = ocsBin(ctx);
  try {
    return execFileSync(bin, args, {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }).trim();
  } catch (err) {
    const detail = err?.stderr ? String(err.stderr).trim() : String(err?.message || err);
    throw new Error(`ocstudio-cli ${args.join(" ")} failed: ${detail}`);
  }
}

// Tool definitions: one per `ocstudio-cli` subcommand, with a JSON Schema input. The
// `args` builder maps the tool input to an argv list.
const TOOLS = [
  {
    name: "ocstudio_profile_list",
    description: "List OC Context Studio profiles (name, model, skills, servers).",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["profile", "list"],
  },
  {
    name: "ocstudio_profile_show",
    description: "Show one OC Context Studio profile's full JSON.",
    input: {
      type: "object",
      properties: { name: { type: "string" } },
      required: ["name"],
      additionalProperties: false,
    },
    args: (i) => ["profile", "show", i.name],
  },
  {
    name: "ocstudio_budget",
    description: "Show a profile's context budget (base, skills, MCP, instructions).",
    input: {
      type: "object",
      properties: { name: { type: "string" } },
      required: ["name"],
      additionalProperties: false,
    },
    args: (i) => ["budget", i.name, "--json"],
  },
  {
    name: "ocstudio_doctor",
    description: "Report context-waste problems in the current project.",
    input: { type: "object", properties: {}, additionalProperties: false },
    args: () => ["doctor"],
  },
  {
    name: "ocstudio_apply_profile",
    description: "Apply a profile: write its agent file and isolated runtime config.",
    input: {
      type: "object",
      properties: { name: { type: "string" } },
      required: ["name"],
      additionalProperties: false,
    },
    args: (i) => ["apply", i.name],
  },
];

export default {
  id: "ocstudio",

  // OpenCode 2: reads `id` and `setup()` from the default export.
  async setup(ctx) {
    if (ctx.command?.transform) {
      await ctx.command.transform((editor) => {
        editor.add({
          name: "ocstudio",
          description: "Show OC Context Studio profiles and context budget",
          execute: async ({ sessionID, prompt, delivery }) => {
            const text = runOcs(ctx, ["profile", "list"]);
            if (ctx.session?.prompt) {
              await ctx.session.prompt({
                ...prompt,
                sessionID,
                text: `OC Context Studio profiles:\n${text}`,
                delivery,
              });
            }
          },
        });
      });
    }

    if (ctx.tool?.transform) {
      await ctx.tool.transform((editor) => {
        for (const tool of TOOLS) {
          editor.add({
            name: tool.name,
            description: tool.description,
            input: tool.input,
            async execute(input) {
              const content = runOcs(ctx, tool.args(input ?? {}));
              return { content };
            },
          });
        }
      });
    }
  },

  // OpenCode 1 (1.3.4+): the `server()` form. Unused on the installed server.
  async server() {
    return {};
  },
};
