// OC Context Studio — OpenCode Desktop GUI part (window half).
//
// A small profile switcher and budget panel. All data comes from the server
// part's RPC methods; the GUI never shells out to the CLI itself.

const plugin = require("@opencode/plugin");
const ui = require("@opencode/ui");

/**
 * @typedef {{ name: string, description?: string, model?: string | null, skills?: number, servers?: number, model_context?: number }} ProfileSummary
 */

module.exports = plugin.defineWindow((ctx) => {
    const Server = ctx.GetService("Server");
    const Layout = ctx.GetService("Layout");
    const Toast = ctx.GetService("Toast");
    const changed = ctx.CreateSignal();

    /** @type {{ attempt: number, loading: boolean, profiles: ProfileSummary[], output: string, error: string }} */
    let state = { attempt: 0, loading: false, profiles: [], output: "", error: "" };

    function describe(error) {
        return String(error && error.message ? error.message : error);
    }

    async function rpc(method, input) {
        if (!Server.IsLive()) {
            return { ok: false, error: "No live OpenCode server is connected." };
        }
        try {
            const res = await Server.RpcAsync("ocstudio", method, input || {});
            if (!res || !res.ok) {
                return { ok: false, error: (res && (res.error || res.message)) || "OC Context Studio request failed." };
            }
            const json = res.json || {};
            const text = typeof json === "string" ? json : json.text || "";
            return { ok: true, text };
        } catch (error) {
            return { ok: false, error: describe(error) };
        }
    }

    function refresh() {
        const attempt = state.attempt + 1;
        state = { ...state, attempt, loading: true, error: "" };
        changed.Fire();
        task.spawn(async () => {
            const result = await rpc("listProfiles");
            if (state.attempt !== attempt) return;
            if (!result.ok) {
                state = { ...state, loading: false, error: result.error };
                changed.Fire();
                return;
            }
            let profiles = [];
            try {
                profiles = JSON.parse(result.text);
            } catch (_) {
                profiles = [];
            }
            state = {
                ...state,
                loading: false,
                profiles: Array.isArray(profiles) ? profiles : [],
                output: "",
                error: "",
            };
            changed.Fire();
        });
    }

    function showBudget(name) {
        const attempt = state.attempt + 1;
        state = { ...state, attempt, loading: true, error: "" };
        changed.Fire();
        task.spawn(async () => {
            const result = await rpc("budget", { name });
            if (state.attempt !== attempt) return;
            state = {
                ...state,
                loading: false,
                error: result.ok ? "" : result.error,
                output: result.ok ? result.text : "",
            };
            changed.Fire();
        });
    }

    function doctor() {
        const attempt = state.attempt + 1;
        state = { ...state, attempt, loading: true, error: "" };
        changed.Fire();
        task.spawn(async () => {
            const result = await rpc("doctor");
            if (state.attempt !== attempt) return;
            state = {
                ...state,
                loading: false,
                error: result.ok ? "" : result.error,
                output: result.ok ? result.text : "",
            };
            changed.Fire();
        });
    }

    function register(name) {
        const attempt = state.attempt + 1;
        state = { ...state, attempt, loading: true, error: "" };
        changed.Fire();
        task.spawn(async () => {
            const result = await rpc("registerProfileAgent", { name });
            if (state.attempt !== attempt) return;
            if (result.ok) {
                state = { ...state, loading: false, output: `Registered agent ${result.text} for ${name}.`, error: "" };
                Toast.Success("OC Context Studio", `Registered ${result.text}`);
            } else {
                state = { ...state, loading: false, error: result.error };
                Toast.Error("OC Context Studio", result.error);
            }
            changed.Fire();
        });
    }

    function apply(name) {
        const attempt = state.attempt + 1;
        state = { ...state, attempt, loading: true, error: "" };
        changed.Fire();
        task.spawn(async () => {
            const result = await rpc("applyProfile", { name });
            if (state.attempt !== attempt) return;
            if (result.ok) {
                state = { ...state, loading: false, output: result.text || `Applied ${name}.`, error: "" };
                Toast.Success("OC Context Studio", `Applied ${name}`);
            } else {
                state = { ...state, loading: false, error: result.error };
                Toast.Error("OC Context Studio", result.error);
            }
            changed.Fire();
        });
    }

    ctx.AddCommand({
        id: "profiles",
        title: "OC Context Studio: Profiles and budget",
        group: "OC Studio",
        keywords: "context profile budget studio ocstudio",
        bind: "mod+shift+o",
        run: () => {
            Layout.OpenPanel("ocstudio");
            refresh();
        },
    });

    ctx.AddCommand({
        id: "doctor",
        title: "OC Context Studio: Doctor",
        group: "OC Studio",
        keywords: "context doctor waste studio ocstudio",
        run: () => {
            Layout.OpenPanel("ocstudio");
            doctor();
        },
    });

    ctx.AddPanel({
        id: "ocstudio",
        title: "Context Studio",
        description: "OC Context Studio profiles and context budget",
        icon: "status",
        launcher: true,
        render: (view) =>
            view.Memo(
                "ocstudio-panel",
                `${changed.Version()}:${state.loading}:${state.profiles.length}:${state.output.length}`,
                () => {
                    /** @type {import("@opencode/ui").UiNode[]} */
                    const rows = [
                        ui.text("OC Context Studio", { size: 15, weight: "semibold" }),
                        ui.text(
                            state.loading ? "Working…" : "Choose a profile to inspect its budget or apply it.",
                            { size: 12, color: "text-weak" }
                        ),
                    ];
                    if (state.error) {
                        rows.push(ui.text(state.error, { size: 12, color: "status-danger" }));
                    }
                    for (const profile of state.profiles) {
                        rows.push(
                            ui.row({ key: `row-${profile.name}`, w: "full", gap: 6 }, [
                                ui.col({ grow: 1, gap: 2 }, [
                                    ui.text(profile.name, { size: 13, weight: "medium" }),
                                    ui.text(
                                        `${profile.model || "provider default"} · ${profile.skills || 0} skills · ${
                                            profile.servers || 0
                                        } servers · window ${profile.model_context || 0}`,
                                        { size: 11, color: "text-weak" }
                                    ),
                                ]),
                                ui.button({
                                    key: `budget-${profile.name}`,
                                    text: "Budget",
                                    size: "small",
                                    variant: "ghost",
                                    disabled: state.loading,
                                    onPress: view.Handler(() => showBudget(profile.name)),
                                }),
                                ui.button({
                                    key: `register-${profile.name}`,
                                    text: "Register",
                                    size: "small",
                                    variant: "ghost",
                                    disabled: state.loading,
                                    onPress: view.Handler(() => register(profile.name)),
                                }),
                                ui.button({
                                    key: `apply-${profile.name}`,
                                    text: "Apply",
                                    size: "small",
                                    disabled: state.loading,
                                    onPress: view.Handler(() => apply(profile.name)),
                                }),
                            ])
                        );
                    }
                    if (state.output) {
                        rows.push(ui.text(state.output, { size: 12 }));
                    }
                    rows.push(
                        ui.row({ key: "ocstudio-actions", w: "full", gap: 6 }, [
                            ui.button({
                                key: "refresh",
                                text: "Refresh",
                                size: "small",
                                disabled: state.loading,
                                onPress: view.Handler(() => refresh()),
                            }),
                        ])
                    );
                    return ui.col({ w: "full", gap: 8, pad: 12, fill: "bg-base" }, rows);
                }
            ),
    });

    if (Server.IsLive()) {
        refresh();
    }
});
