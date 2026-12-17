// OC Context Studio — opencode-desktop plugin, window half.
//
// Thin wrapper over the `ocstudio-cli` CLI. The binary path is written next to this file
// as `config.js` by `ocstudio-cli plugin register-desktop`; fall back to
// `OCSTUDIO_CLI_BIN`, the legacy `OCSTUDIO_BIN`, and then `ocstudio-cli` on PATH.
//
// Contract 1.14: uses AddCommand, AddPanel, Toast, Process.RunAsync and
// Dialog.PromptAsync.

const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

let cfg = {};
try {
  cfg = require("./config.js");
} catch (_) {
  // No config.js: rely on PATH or the CLI binary environment overrides.
}

function ocsBin() {
  return cfg.ocsBin || process.env.OCSTUDIO_CLI_BIN || process.env.OCSTUDIO_BIN || "ocstudio-cli";
}

module.exports = plugin.defineWindow((ctx) => {
  const { Process, Toast, Dialog } = ctx.services;

  function run(args) {
    return Process.RunAsync({ program: ocsBin(), args, timeout: 60 });
  }

  async function show(args, okTitle) {
    const out = await run(args);
    if (out.ok) {
      Toast.Success(okTitle, out.stdout.trim() || "done");
    } else {
      Toast.Error("OC Context Studio", out.stderr.trim() || out.error || "ocstudio-cli failed");
    }
  }

  ctx.AddCommand({
    id: "open",
    title: "OC Context Studio: Show status",
    group: "OC Studio",
    keywords: "context profile budget studio ocstudio-cli",
    bind: "mod+shift+o",
    slash: { name: "ocstudio" },
    run: () => show(["plugin", "status"], "OC Context Studio"),
  });

  ctx.AddCommand({
    id: "apply",
    title: "OC Context Studio: Apply a profile",
    group: "OC Studio",
    keywords: "context profile apply studio ocstudio-cli",
    run: async () => {
      const name = await Dialog.PromptAsync({
        title: "Apply a profile",
        body: "Write the profile's agent file and isolated runtime config.",
        placeholder: "e.g. lean",
        confirmLabel: "Apply",
      });
      if (!name) return;
      await show(["apply", name], `Applied profile ${name}`);
    },
  });

  ctx.AddPanel({
    id: "studio",
    title: "Context Studio",
    launcher: true,
    render: () =>
      ui.col(
        { gap: 8 },
        ui.text("OC Context Studio", { size: 15 }),
        ui.text("Run /ocstudio to inspect profiles and budgets.", { color: "text-weak" }),
        ui.text("Use the “Apply a profile” command to activate one.", { color: "text-weak" }),
      ),
  });
});
