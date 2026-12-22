use anyhow::{Context, Result};
use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::engine::{ArgValueCompleter, CompletionCandidate};
use ocstudio_core::doctor::{doctor, Level};
use ocstudio_core::{
    agent_api, agent_loop, apply, inventory, llm, ops, plugin, profile, providers, workspace,
    Inventory, Profile,
};
use std::ffi::OsStr;
use std::io::Read;
mod console;

use std::path::PathBuf;

fn candidates<I>(values: I, current: &OsStr) -> Vec<CompletionCandidate>
where
    I: IntoIterator<Item = String>,
{
    let current = current.to_string_lossy();
    let mut values: Vec<String> = values
        .into_iter()
        .filter(|v| v.starts_with(current.as_ref()))
        .collect();
    values.sort();
    values.dedup();
    values.into_iter().map(CompletionCandidate::new).collect()
}

fn complete_profile(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(
        profile::list_profiles()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.name),
        current,
    )
}

fn inventory_here() -> Inventory {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    inventory::scan(&cwd)
}

fn complete_skill_ids(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(inventory_here().skills.into_iter().map(|s| s.id), current)
}

fn complete_mcp_names(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(
        inventory_here().servers.into_iter().map(|s| s.name),
        current,
    )
}

fn complete_managed_skills(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(
        ocstudio_core::library::list_skills()
            .into_iter()
            .map(|(id, _)| id),
        current,
    )
}

fn complete_managed_mcps(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(
        ocstudio_core::library::installed_servers()
            .into_iter()
            .map(|server| server.name),
        current,
    )
}

fn complete_models(current: &OsStr) -> Vec<CompletionCandidate> {
    let current = current.to_string_lossy();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for model in ocstudio_core::models::load_recent()
        .models
        .into_iter()
        .chain(ocstudio_core::models::load_cache().models)
        .chain(providers::configured_model_refs())
    {
        if model.starts_with(current.as_ref()) && seen.insert(model.clone()) {
            out.push(CompletionCandidate::new(model));
        }
    }
    out
}

fn complete_providers(current: &OsStr) -> Vec<CompletionCandidate> {
    candidates(
        providers::list_providers()
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.id),
        current,
    )
}

/// Tool names allowed without an interactive confirmation.
fn auto_tools(raw: Option<&str>) -> std::collections::BTreeSet<String> {
    raw.unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// Ask before a mutating tool runs. Non-interactive input denies.
fn confirm_tool(spec: &agent_api::ToolSpec, arguments: &serde_json::Value) -> bool {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        return false;
    }
    let args: String = arguments.to_string().chars().take(200).collect::<String>();
    eprintln!("allow tool '{}' with {args}? [y/N]", spec.name);
    let mut answer = String::new();
    if std::io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Resolve a model reference and build the chat client used by `ask` and
/// the interactive console.
fn chat_client(
    model: Option<String>,
    api_key_env: Option<String>,
    api_key_stdin: bool,
) -> Result<(llm::OpenAiModel, String)> {
    let model_ref = model
        .or_else(|| std::env::var("OPENCODE_MODEL").ok())
        .filter(|value| !value.trim().is_empty())
        .context("pass --model provider/model (or set OPENCODE_MODEL)")?;
    let endpoint = providers::resolve_model_endpoint(&model_ref)?;
    anyhow::ensure!(
        endpoint.kind == providers::ApiKind::OpenAi,
        "the agent console currently supports OpenAI-compatible providers only ({} is {})",
        endpoint.provider,
        endpoint.kind.label()
    );
    let token = if api_key_stdin {
        Some(read_stdin_token()?)
    } else {
        None
    };
    let client = llm::OpenAiModel::new(
        &endpoint.base_url,
        api_key_env.or(endpoint.api_key_env),
        token,
    );
    Ok((client, model_ref))
}

fn read_stdin_token() -> Result<String> {
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .context("read transient API token from stdin")?;
    let token = text.trim();
    anyhow::ensure!(
        !token.is_empty(),
        "--api-key-stdin: no token was provided on stdin"
    );
    Ok(token.to_string())
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ProviderKindArg {
    Openai,
    Anthropic,
}

impl ProviderKindArg {
    fn api_kind(self) -> providers::ApiKind {
        match self {
            Self::Openai => providers::ApiKind::OpenAi,
            Self::Anthropic => providers::ApiKind::Anthropic,
        }
    }
}

fn filter_probe_models(
    models: &mut Vec<providers::ModelInfo>,
    wanted: &[String],
    source: &str,
) -> Result<()> {
    if wanted.is_empty() {
        return Ok(());
    }
    let available = models
        .iter()
        .map(|m| m.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut chosen: Vec<providers::ModelInfo> = Vec::new();
    for wanted in wanted {
        let wanted = wanted.trim();
        let found = models.iter().find(|m| m.id == wanted).with_context(|| {
            format!("model '{wanted}' was not reported by {source} (available: {available})")
        })?;
        if !chosen.iter().any(|m| m.id == found.id) {
            chosen.push(found.clone());
        }
    }
    *models = chosen;
    Ok(())
}

fn merge_configured_provider_models(list: &mut Vec<String>) {
    for reference in providers::configured_model_refs() {
        if !list.contains(&reference) {
            list.push(reference);
        }
    }
}

#[derive(Parser)]
#[command(
    name = "ocstudio-cli",
    version,
    about = "OC Context Studio CLI: profile OpenCode's context"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Scan skills, MCP servers and instruction files, with token estimates.
    Scan {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Fetch and cache the effective native tool and skill snapshots from
        /// the live ocstudio plugin RPC (includes app/client MCP servers and
        /// MCP/catalog skills).
        #[arg(long)]
        native: bool,
    },
    /// List projects exposed by the running OpenCode service.
    Projects {
        /// Include archived projects.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// List recent sessions, optionally scoped to a project or directory.
    Sessions {
        #[arg(long)]
        project: Option<String>,
        #[arg(long, value_name = "DIR")]
        cwd: Option<PathBuf>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Include archived sessions.
        #[arg(long)]
        all: bool,
        /// Include child sessions as well as root sessions.
        #[arg(long)]
        children: bool,
        #[arg(long)]
        json: bool,
    },
    /// Report context-waste problems.
    Doctor {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        profile: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Measure each MCP server's instruction block with a real initialize call.
    Measure {
        /// Include servers that are disabled in the config.
        #[arg(long)]
        all: bool,
        /// Measure only these servers (repeatable).
        #[arg(long = "server", action = clap::ArgAction::Append)]
        server: Vec<String>,
        /// Per-server timeout in seconds.
        #[arg(long, default_value_t = 30)]
        timeout: u64,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Install or create skills in the native OpenCode skills root.
    Skill {
        #[command(subcommand)]
        cmd: SkillCmd,
    },
    /// Install/toggle MCP servers in the native config or serve ocstudio as MCP.
    Mcp {
        #[command(subcommand)]
        cmd: McpCmd,
    },
    /// Migrate legacy studio library entries into native roots/config.
    Library {
        #[command(subcommand)]
        cmd: LibraryCmd,
    },
    /// Test a model connection with a tiny isolated prompt.
    TestModel {
        #[arg(add = ArgValueCompleter::new(complete_models))]
        model: String,
    },
    /// Print a static shell completion script (dynamic: COMPLETE=bash ocstudio-cli).
    Completions {
        /// Shell to generate for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Show detected models or the recently used list.
    Models {
        /// Print the recent models instead of the detected catalog.
        #[arg(long)]
        recent: bool,
        /// Re-run `opencode models` instead of using the cache.
        #[arg(long)]
        refresh: bool,
        #[arg(long)]
        json: bool,
    },
    /// Probe and onboard OpenAI- or Anthropic-compatible model providers.
    Provider {
        #[command(subcommand)]
        cmd: ProviderCmd,
    },
    /// Manage profiles (sets of skills + MCP servers).
    Profile {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// Render the native agent a profile generates.
    Agent {
        #[command(subcommand)]
        cmd: AgentCmd,
    },
    /// Show a profile's context budget.
    Budget {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        cwd: Option<PathBuf>,
    },
    /// Compare a profile's estimate with native-measured context and usage.
    Compare {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
        /// Existing session whose native context/usage to compare.
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Apply a profile: write the agent file and the isolated runtime config.
    Apply {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
    },
    /// Ask a model to drive ocstudio's read-only tools.
    Ask {
        /// Prompt text.
        prompt: Vec<String>,
        /// Model reference provider/model (defaults to OPENCODE_MODEL).
        #[arg(long)]
        model: Option<String>,
        /// Override the provider's stored API key environment variable.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin (never stored).
        #[arg(long)]
        api_key_stdin: bool,
        /// Maximum model turns before the run stops.
        #[arg(long)]
        max_steps: Option<usize>,
        /// Trace file path (default: <ocstudio>/traces/agent-<stamp>.jsonl).
        #[arg(long)]
        trace: Option<PathBuf>,
        /// Do not write a trace.
        #[arg(long)]
        no_trace: bool,
        /// Allow mutating tools after an interactive confirmation.
        #[arg(long)]
        allow_mutations: bool,
        /// Tool names to run without asking (comma-separated; implies mutations).
        #[arg(long, value_name = "TOOL[,TOOL]")]
        auto: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Interactive agent console (TUI).
    Console {
        /// Model reference provider/model (defaults to OPENCODE_MODEL).
        #[arg(long)]
        model: Option<String>,
        /// Override the provider's stored API key environment variable.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin (never stored).
        #[arg(long)]
        api_key_stdin: bool,
        /// Maximum model turns per request.
        #[arg(long)]
        max_steps: Option<usize>,
        /// Allow mutating tools after an in-console confirmation.
        #[arg(long)]
        allow_mutations: bool,
        /// Tool names to run without asking (comma-separated; implies mutations).
        #[arg(long, value_name = "TOOL[,TOOL]")]
        auto: Option<String>,
    },
    /// Open an existing session, switch its profile agent, or create a new
    /// native-agent session from a profile.
    Launch {
        /// Profile for a new session (native agent). Add --strict for the legacy
        /// isolated runtime.
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: Option<String>,
        /// Open or update this existing session.
        #[arg(long)]
        session: Option<String>,
        /// Apply this profile to --session, or create a new session with this profile.
        #[arg(long, add = ArgValueCompleter::new(complete_profile))]
        profile: Option<String>,
        /// Working directory for a new profile session.
        #[arg(long, value_name = "DIR")]
        directory: Option<PathBuf>,
        /// Experimental: with --session and --profile, apply the profile as
        /// session permissions instead of switching to the profile agent
        /// (preserves the current agent, e.g. plan/build).
        #[arg(long)]
        overlay: bool,
        /// Use the legacy isolated runtime (--standalone) for a new profile
        /// session. Requires a profile and no --session.
        #[arg(long)]
        strict: bool,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
        /// Open in OpenCode Desktop through its registered deep-link handler.
        #[arg(long, alias = "use-rune")]
        use_desktop: bool,
        /// Auto-prompt to choose between OpenCode and OpenCode Desktop (if available).
        #[arg(long)]
        choose: bool,
    },
    /// Remove the generated agent and runtime directory for a profile.
    Revert {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
    },
    /// Register and manage the plugin surfaces (OpenCode + Desktop).
    Plugin {
        #[command(subcommand)]
        cmd: PluginCmd,
    },
    /// Machine-readable handshake for the plugin surfaces.
    PluginHandshake,
}

#[derive(Subcommand)]
enum AgentCmd {
    /// Print the generated agent for one profile.
    Render {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
        /// Print the Agent.Info fields as JSON instead of the Markdown file.
        #[arg(long)]
        json: bool,
    },
    /// Export JSONL traces as fine-tuning samples.
    Export {
        /// Trace directory (default: <ocstudio>/traces).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Output file (default: stdout).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run fixture prompts and score the tools the model calls.
    Eval {
        /// Fixtures JSON: [{"prompt": "...", "expect_tools": ["scan"]}]
        fixtures: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        #[arg(long)]
        api_key_stdin: bool,
        #[arg(long)]
        max_steps: Option<usize>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// List saved profiles.
    List {
        /// Print machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove the OC Context Studio profile overlay from a session.
    Unapply {
        /// Session ID to remove the OC Context Studio overlay from.
        #[arg(long)]
        session: String,
    },
    New(NewArgs),
    Show {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
    },
    Delete {
        #[arg(add = ArgValueCompleter::new(complete_profile))]
        name: String,
    },
    Set(SetArgs),
}

#[derive(Subcommand)]
enum SkillCmd {
    /// Install a skill into the native OpenCode skills root.
    #[command(alias = "install")]
    Add {
        #[arg(value_hint = clap::ValueHint::AnyPath)]
        source: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Create and install a new SKILL.md in the native skills root.
    #[command(alias = "create")]
    New {
        id: String,
        #[arg(long)]
        description: String,
        #[arg(long)]
        force: bool,
    },
    /// List skills installed by OC Context Studio.
    List,
    /// Remove an installed skill from the native skills root.
    Remove {
        #[arg(add = ArgValueCompleter::new(complete_managed_skills))]
        id: String,
    },
}

#[derive(Subcommand)]
enum McpCmd {
    /// Run ocstudio as a read-only MCP server on stdio (compatibility surface).
    /// Mutating management tools require --allow-mutations.
    Serve {
        /// Accepted for compatibility; read-only is now the default.
        #[arg(long)]
        read_only: bool,
        /// Expose the legacy mutating management tools (22 tools). Off by default.
        #[arg(long)]
        allow_mutations: bool,
    },
    /// Add a remote (Streamable HTTP) MCP server to the native config.
    AddRemote {
        name: String,
        #[arg(long)]
        url: String,
        /// HTTP header, repeatable: --header 'Authorization=Bearer {env:TOKEN}'
        #[arg(long = "header", action = clap::ArgAction::Append)]
        header: Vec<String>,
        #[arg(long)]
        force: bool,
        /// Write the server enabled instead of disabled.
        #[arg(long)]
        enable: bool,
    },
    /// Add a local (stdio) MCP server to the native config.
    AddLocal {
        name: String,
        #[arg(long = "env", action = clap::ArgAction::Append)]
        env: Vec<String>,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(long)]
        force: bool,
        /// Write the server enabled instead of disabled.
        #[arg(long)]
        enable: bool,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Deprecated: project a legacy server or flip a tracked native server.
    Export {
        #[arg(add = ArgValueCompleter::new(complete_managed_mcps))]
        name: String,
        /// Export it enabled instead of disabled.
        #[arg(long)]
        enable: bool,
        #[arg(long)]
        force: bool,
    },
    /// Enable a server installed in the native config.
    Enable {
        #[arg(add = ArgValueCompleter::new(complete_managed_mcps))]
        name: String,
    },
    /// Disable a server installed in the native config.
    Disable {
        #[arg(add = ArgValueCompleter::new(complete_managed_mcps))]
        name: String,
    },
    /// List MCP servers installed by OC Context Studio and their native state.
    List,
    /// Remove an installed MCP server (or an untracked native entry with --force).
    Remove {
        #[arg(add = ArgValueCompleter::new(complete_managed_mcps))]
        name: String,
        /// Remove a native server even if OC Context Studio did not install it.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum LibraryCmd {
    /// Project legacy library skills/servers into native roots/config.
    Project {
        /// Replace existing native destinations after backing them up.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ProviderCmd {
    /// Probe an OpenAI- or Anthropic-compatible endpoint's model list.
    Probe {
        /// Base URL or model-list URL (for example http://127.0.0.1:8080/v1).
        url: String,
        /// Wire protocol of the endpoint.
        #[arg(long, value_enum, default_value = "openai")]
        kind: ProviderKindArg,
        /// Environment variable holding the API token for the probe.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin (never stored or passed in argv).
        #[arg(long)]
        api_key_stdin: bool,
        /// Limit to these model IDs (repeatable).
        #[arg(long = "model", action = clap::ArgAction::Append)]
        model: Vec<String>,
        /// Send one tiny completion/message request to the first selected model.
        #[arg(long)]
        test: bool,
        #[arg(long)]
        json: bool,
    },
    /// Probe a provider and add it to the native config.
    Add {
        /// Provider id: letters, digits, '-' or '_'.
        id: String,
        /// Base URL or model-list URL (for example http://127.0.0.1:8080/v1).
        #[arg(long)]
        url: String,
        /// Display name (defaults to the provider id).
        #[arg(long)]
        name: Option<String>,
        /// Wire protocol of the endpoint.
        #[arg(long, value_enum, default_value = "openai")]
        kind: ProviderKindArg,
        /// Environment variable holding the API token; stored as {env:VAR}.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin for probing/testing (never stored).
        #[arg(long)]
        api_key_stdin: bool,
        /// Limit to these model IDs (repeatable). Defaults to all probed models.
        #[arg(long = "model", action = clap::ArgAction::Append)]
        model: Vec<String>,
        /// Skip probing; requires --model IDs and writes them directly.
        #[arg(long)]
        no_probe: bool,
        /// Send one tiny completion/message request to the first selected model
        /// before writing the provider.
        #[arg(long)]
        test: bool,
        /// Replace an existing provider with the same id.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Test a configured provider with one tiny completion/message request.
    Test {
        #[arg(add = ArgValueCompleter::new(complete_providers))]
        id: String,
        /// Model to test (defaults to the provider's first declared model).
        #[arg(long)]
        model: Option<String>,
        /// Override the environment variable holding the API token for this test only.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin (never stored).
        #[arg(long)]
        api_key_stdin: bool,
        #[arg(long)]
        json: bool,
    },
    /// Validate a configured provider's model list and prune stale ids.
    Sanitize {
        #[arg(add = ArgValueCompleter::new(complete_providers))]
        id: String,
        /// Override the environment variable holding the API token for this run.
        #[arg(long, value_name = "VAR")]
        api_key_env: Option<String>,
        /// Read a one-time API token from stdin (never stored).
        #[arg(long)]
        api_key_stdin: bool,
        /// Send one tiny request per declared model to catch listed-but-unserved ids.
        #[arg(long)]
        test: bool,
        /// Rewrite the provider entry, keeping only models that passed.
        #[arg(long)]
        apply: bool,
        /// Exit non-zero when anything would be pruned (for cron/systemd timers).
        #[arg(long)]
        check: bool,
        #[arg(long)]
        json: bool,
    },
    /// List providers in the active native config.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Probe common local model servers (Basalt, Ollama, LM Studio, vLLM).
    Discover {
        #[arg(long)]
        json: bool,
    },
    /// Enable a declared provider without editing its definition.
    Enable {
        #[arg(add = ArgValueCompleter::new(complete_providers))]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Disable a declared provider without deleting its definition.
    Disable {
        #[arg(add = ArgValueCompleter::new(complete_providers))]
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Remove a provider from the active native config.
    Remove {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Scope {
    Global,
    Project,
}

#[derive(Subcommand)]
enum PluginCmd {
    /// Report plugin registration state.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Register the unified plugin package (server + RPC + Desktop GUI) in the
    /// OpenCode config. Native `opencode plugin add` is the preferred path for
    /// published packages; this command writes a local package entry.
    RegisterOpencode {
        /// Which config to write: the real global config, or the project's.
        #[arg(long, value_enum, default_value = "global")]
        scope: Scope,
        /// Plugin package path to write (default: the resolved install path).
        #[arg(long, value_name = "SPEC")]
        package: Option<String>,
        /// Override the target config file (for testing).
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
        /// Replace an existing entry with the same package.
        #[arg(long)]
        force: bool,
        /// Print the edited config without writing it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove the OpenCode plugin entry this tool wrote.
    UnregisterOpencode {
        /// Override the target config file (for testing).
        #[arg(long, value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// Deprecated: register the unified package so Desktop loads its GUI part
    /// (same plugins entry as register-opencode).
    #[command(alias = "register-rune")]
    RegisterDesktop {
        /// Package folder to register (default: the resolved install path).
        #[arg(long, value_name = "PATH")]
        dir: Option<PathBuf>,
        /// Ignored (kept for CLI compatibility).
        #[arg(long, value_name = "PATH")]
        target: Option<PathBuf>,
    },
    /// Deprecated: remove the unified package entry (same as unregister-opencode).
    #[command(alias = "unregister-rune")]
    UnregisterDesktop,
    /// Validate plugin registrations and discoverability.
    Doctor,
}

#[derive(Args)]
struct NewArgs {
    name: String,
    /// Start from an existing profile.
    #[arg(long, add = ArgValueCompleter::new(complete_profile))]
    from: Option<String>,
    /// full | lean | empty
    #[arg(long, default_value = "full")]
    preset: String,
}

#[derive(Args)]
struct SetArgs {
    #[arg(add = ArgValueCompleter::new(complete_profile))]
    name: String,
    #[arg(long = "add-skill", action = clap::ArgAction::Append, add = ArgValueCompleter::new(complete_skill_ids))]
    add_skill: Vec<String>,
    #[arg(long = "rm-skill", action = clap::ArgAction::Append, add = ArgValueCompleter::new(complete_skill_ids))]
    rm_skill: Vec<String>,
    #[arg(long = "add-mcp", action = clap::ArgAction::Append, add = ArgValueCompleter::new(complete_mcp_names))]
    add_mcp: Vec<String>,
    #[arg(long = "rm-mcp", action = clap::ArgAction::Append, add = ArgValueCompleter::new(complete_mcp_names))]
    rm_mcp: Vec<String>,
    #[arg(long = "hard-off", action = clap::ArgAction::Append, add = ArgValueCompleter::new(complete_mcp_names))]
    hard_off: Vec<String>,
    #[arg(long, add = ArgValueCompleter::new(complete_models))]
    model: Option<String>,
    /// Context window in tokens, or "auto" to use native model metadata.
    #[arg(long, value_name = "N|auto")]
    window: Option<String>,
    #[arg(long)]
    description: Option<String>,
    /// Allow these subagent IDs (repeatable). Others stay denied.
    #[arg(long = "subagent", action = clap::ArgAction::Append)]
    subagent: Vec<String>,
    /// Deny every subagent (the default for new profiles).
    #[arg(long, conflicts_with = "subagent")]
    deny_all_subagents: bool,
}

fn print_probe(probe: &providers::ProbeResult) {
    println!("kind:       {}", probe.kind.label());
    println!("base URL:   {}", probe.base_url);
    println!("models URL: {}", probe.models_url);
    println!("models ({}):", probe.models.len());
    for model in &probe.models {
        let mut details = Vec::new();
        if let Some(context) = model.context {
            details.push(format!("context={context}"));
        }
        if let Some(output) = model.output {
            details.push(format!("output={output}"));
        }
        if !model.input_modalities.is_empty() {
            details.push(format!("input={}", model.input_modalities.join(",")));
        }
        if !model.output_modalities.is_empty() {
            details.push(format!("output={}", model.output_modalities.join(",")));
        }
        if model.reasoning_supported == Some(true) {
            if model.reasoning_efforts.is_empty() {
                details.push("reasoning=yes".to_string());
            } else {
                details.push(format!("reasoning={}", model.reasoning_efforts.join(",")));
            }
        }
        if let Some(tools) = model.tools {
            details.push(format!("tools={tools}"));
        }
        if let Some(owner) = &model.owned_by {
            details.push(format!("owned_by={owner}"));
        }
        if details.is_empty() {
            println!("  {}", model.id);
        } else {
            println!("  {:<28} {}", model.id, details.join("  "));
        }
    }
    if let Some(test) = &probe.test {
        print_test(test);
    }
}

fn print_test(test: &providers::EndpointTest) {
    if test.ok {
        println!(
            "test: OK  {}  {}  {}ms  {}",
            test.model,
            test.url,
            test.elapsed_ms,
            test.text.trim()
        );
    } else {
        println!(
            "test: FAILED  {}  {}  HTTP {}  {}",
            test.model,
            test.url,
            test.status,
            test.error.trim()
        );
    }
}

fn print_sanitize(report: &providers::SanitizeReport) {
    println!("provider:    {}", report.id);
    println!("kind:        {}", report.kind.label());
    println!("base URL:    {}", report.base_url);
    println!("models URL:  {}", report.models_url);
    println!(
        "declared:    {}  live: {}  kept: {}",
        report.declared.len(),
        report.live.len(),
        report.kept.len()
    );
    if !report.missing.is_empty() {
        println!("missing ({}):", report.missing.len());
        for model in &report.missing {
            println!("  {model}");
        }
    }
    if !report.failing.is_empty() {
        println!("failing ({}):", report.failing.len());
        for check in &report.failing {
            println!(
                "  {:<40} {}",
                check.model,
                check.error.as_deref().unwrap_or("request failed")
            );
        }
    }
    if report.missing.is_empty() && report.failing.is_empty() {
        println!("all declared models are served");
    } else if let Some(path) = &report.path {
        println!("pruned provider {} in {}", report.id, path.display());
    } else {
        println!("dry run; pass --apply to prune");
    }
}

fn toggle_provider(id: &str, enabled: bool, json: bool) -> Result<()> {
    let result = providers::set_enabled(id, enabled)?;
    if result.changed {
        let _ = ops::detect_models_cached();
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else if result.changed {
        println!(
            "{} provider {}",
            if enabled { "enabled" } else { "disabled" },
            result.id
        );
    } else {
        println!(
            "provider {} is already {}",
            result.id,
            if enabled { "enabled" } else { "disabled" }
        );
    }
    Ok(())
}

fn inv(cwd: Option<PathBuf>) -> Result<Inventory> {
    let cwd = match cwd {
        Some(p) => p,
        None => std::env::current_dir()?,
    };
    Ok(inventory::scan(&cwd))
}

fn main() {
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    if let Err(e) = run() {
        eprintln!("ocstudio-cli: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Scan { json, cwd, native } => {
            let dir = match cwd {
                Some(p) => p,
                None => std::env::current_dir()?,
            };
            let mut i = if native {
                inventory::scan_offline(&dir)
            } else {
                inventory::scan(&dir)
            };
            if native {
                match (
                    workspace::effective_snapshot(),
                    workspace::effective_policies(),
                ) {
                    (Ok((tools, skills, models)), Ok(policies)) => {
                        inventory::augment_with_native_snapshot(
                            &mut i,
                            tools.clone(),
                            skills.clone(),
                            policies.clone(),
                            models.clone(),
                        );
                        if let Err(error) =
                            inventory::store_native_snapshot(tools, skills, policies, models)
                        {
                            i.warnings
                                .push(format!("could not save native snapshot cache: {error}"));
                        }
                    }
                    (snapshot, policies) => {
                        // Fall back to the previous cached snapshot, if any.
                        let mut cached = inventory::scan(&dir);
                        if let Err(error) = snapshot {
                            cached
                                .warnings
                                .push(format!("native snapshot unavailable: {error}"));
                        }
                        if let Err(error) = policies {
                            cached
                                .warnings
                                .push(format!("effective config policies unavailable: {error}"));
                        }
                        i = cached;
                    }
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&i)?);
            } else {
                print_scan(&i);
            }
        }
        Cmd::Projects { all, json } => {
            let mut projects = workspace::list_projects(all)?;
            projects.sort_by_key(|project| std::cmp::Reverse(project.active));
            if json {
                println!("{}", serde_json::to_string_pretty(&projects)?);
            } else if projects.is_empty() {
                println!("No projects found.");
            } else {
                println!("{:<24} {:<28} directory", "project", "name");
                for project in projects {
                    println!(
                        "{:<24} {:<28} {}",
                        project.id,
                        project_display_name(&project),
                        project.canonical.display()
                    );
                }
            }
        }
        Cmd::Sessions {
            project,
            cwd,
            limit,
            all,
            children,
            json,
        } => {
            anyhow::ensure!(limit > 0, "--limit must be at least 1");
            let mut sessions = workspace::list_sessions(
                project.as_deref(),
                cwd.as_deref(),
                limit,
                !children,
                all,
                None,
            )?;
            sessions.sort_by_key(|session| std::cmp::Reverse(session.updated));
            if json {
                println!("{}", serde_json::to_string_pretty(&sessions)?);
            } else if sessions.is_empty() {
                println!("No sessions found.");
            } else {
                println!(
                    "{:<22} {:<36} {:<10} {:<18} model",
                    "session", "title", "updated", "agent"
                );
                for session in sessions {
                    println!(
                        "{:<22} {:<36} {:<10} {:<18} {}",
                        session.id,
                        truncate(&session.title, 36),
                        relative_time(session.updated),
                        session.agent.as_deref().unwrap_or("-"),
                        session.model.as_deref().unwrap_or("-")
                    );
                    println!("  directory: {}", session.directory.display());
                }
            }
        }
        Cmd::Doctor { profile, cwd } => {
            let i = inv(cwd)?;
            let p = match profile {
                Some(n) => Some(profile::load(&n)?),
                None => None,
            };
            for f in doctor(&i, p.as_ref()) {
                let tag = match f.level {
                    Level::Info => "info",
                    Level::Warn => "warn",
                    Level::Critical => "CRIT",
                };
                println!("[{tag}] {}\n       {}", f.title, f.detail);
            }
        }
        Cmd::Measure {
            all,
            server,
            timeout,
            json,
            cwd,
        } => {
            let i = inv(cwd)?;
            let picked = ops::pick_servers(&i, all, &server);
            if picked.is_empty() {
                println!("nothing to measure");
                return Ok(());
            }
            if !json {
                println!(
                    "measuring {} server(s), {}s timeout each...",
                    picked.len(),
                    timeout
                );
            }
            let (_, fresh) = ocstudio_core::measure::measure_and_store(
                &picked,
                std::time::Duration::from_secs(timeout),
            );
            if json {
                println!("{}", serde_json::to_string_pretty(&fresh)?);
            } else {
                let mut rows = fresh;
                rows.sort_by_key(|(_, m)| std::cmp::Reverse(m.tokens));
                println!("{:<22} {:>6} {:>7}  status", "server", "tokens", "chars");
                for (name, m) in rows {
                    match m.error {
                        Some(e) => println!("{name:<22} {:>6} {:>7}  error: {e}", "-", "-"),
                        None => println!("{name:<22} {:>6} {:>7}  ok", m.tokens, m.chars),
                    }
                }
            }
        }
        Cmd::Skill { cmd } => match cmd {
            SkillCmd::Add { source, id, force } => {
                let installed = ocstudio_core::library::add_skills(&source, id.as_deref(), force)?;
                for skill in &installed {
                    println!(
                        "installed {} ({} files, {} bytes)\n  {}\n  from {}",
                        skill.id,
                        skill.files,
                        skill.bytes,
                        skill.path.display(),
                        skill.source
                    );
                }
                if installed.len() == 1 {
                    println!(
                        "select it with: ocstudio-cli profile set <profile> --add-skill {}",
                        installed[0].id
                    );
                } else {
                    println!("installed {} skills from the catalog", installed.len());
                }
            }
            SkillCmd::New {
                id,
                description,
                force,
            } => {
                let skill = ocstudio_core::library::create_skill(&id, &description, force)?;
                println!(
                    "created {} ({} files, {} bytes)\n  {}",
                    skill.id,
                    skill.files,
                    skill.bytes,
                    skill.path.display()
                );
                println!(
                    "select it with: ocstudio-cli profile set <profile> --add-skill {}",
                    skill.id
                );
            }
            SkillCmd::List => {
                for (id, path) in ocstudio_core::library::list_skills() {
                    println!("{id:<24} {}", path.display());
                }
                let (legacy, _) = ocstudio_core::library::legacy_pending();
                if !legacy.is_empty() {
                    println!(
                        "\nlegacy library skills are not loaded: {}. Run `ocstudio-cli library project`.",
                        legacy.len()
                    );
                }
            }
            SkillCmd::Remove { id } => {
                ocstudio_core::library::remove_skill(&id)?;
                println!("removed {id}");
            }
        },
        Cmd::Mcp { cmd } => match cmd {
            McpCmd::Serve {
                read_only,
                allow_mutations,
            } => {
                let read_only = read_only || !allow_mutations;
                ocstudio_core::mcp_server::serve(read_only)?;
            }
            McpCmd::AddRemote {
                name,
                url,
                header,
                force,
                enable,
            } => {
                let headers = ops::kv(&header)?;
                let mut cfg = ocstudio_core::library::remote_config(&url, headers)?;
                if enable {
                    cfg["disabled"] = serde_json::json!(false);
                }
                let path = ocstudio_core::library::add_mcp(&name, cfg, force)?;
                println!(
                    "added remote MCP server {name} to {} ({})",
                    path.display(),
                    if enable { "enabled" } else { "disabled" }
                );
            }
            McpCmd::AddLocal {
                name,
                env,
                cwd,
                force,
                enable,
                command,
            } => {
                let env = ops::kv(&env)?;
                let mut cfg = ocstudio_core::library::local_config(command, env, cwd)?;
                if enable {
                    cfg["disabled"] = serde_json::json!(false);
                }
                let path = ocstudio_core::library::add_mcp(&name, cfg, force)?;
                println!(
                    "added local MCP server {name} to {} ({})",
                    path.display(),
                    if enable { "enabled" } else { "disabled" }
                );
            }
            McpCmd::Export {
                name,
                enable,
                force,
            } => {
                let path = ocstudio_core::library::export_mcp(&name, enable, force)?;
                println!(
                    "projected {name} to {} ({})",
                    path.display(),
                    if enable { "enabled" } else { "disabled" }
                );
            }
            McpCmd::Enable { name } => {
                let path = ocstudio_core::library::set_mcp_enabled(&name, true)?;
                println!("enabled {name} in {}", path.display());
            }
            McpCmd::Disable { name } => {
                let path = ocstudio_core::library::set_mcp_enabled(&name, false)?;
                println!("disabled {name} in {}", path.display());
            }
            McpCmd::List => {
                for server in ocstudio_core::library::installed_servers() {
                    let config = server.config.as_ref();
                    let kind = config
                        .and_then(|cfg| cfg.get("type"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("-");
                    let target = config
                        .and_then(|cfg| cfg.get("url"))
                        .and_then(|x| x.as_str())
                        .map(str::to_string)
                        .or_else(|| {
                            config
                                .and_then(|cfg| cfg.get("command"))
                                .and_then(|x| x.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|v| v.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                })
                        })
                        .unwrap_or_default();
                    let status = if !server.native {
                        "missing"
                    } else if server.disabled == Some(false) {
                        "enabled"
                    } else {
                        "disabled"
                    };
                    println!(
                        "{:<22} {:<7} {:<8} {} [{}]",
                        server.name, kind, status, target, server.source
                    );
                }
                let (_, legacy) = ocstudio_core::library::legacy_pending();
                if !legacy.is_empty() {
                    println!(
                        "\nlegacy library servers are not loaded: {}. Run `ocstudio-cli library project`.",
                        legacy.len()
                    );
                }
            }
            McpCmd::Remove { name, force } => {
                if ocstudio_core::library::remove_mcp_with_force(&name, force)? {
                    println!("removed {name}");
                } else {
                    println!("no installed server named {name}");
                }
            }
        },
        Cmd::Library { cmd } => match cmd {
            LibraryCmd::Project { force, json } => {
                let report = ocstudio_core::library::project_legacy(force)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    if let Some(backup) = &report.backup {
                        println!("legacy library backup: {}", backup.display());
                    }
                    if !report.skills.is_empty() {
                        println!("projected skills: {}", report.skills.join(", "));
                    }
                    if !report.servers.is_empty() {
                        println!("projected servers: {}", report.servers.join(", "));
                    }
                    for skipped in &report.skipped {
                        println!("skipped: {skipped}");
                    }
                    for warning in &report.warnings {
                        println!("warning: {warning}");
                    }
                    if report.skills.is_empty() && report.servers.is_empty() {
                        println!("no entries were projected");
                    } else {
                        println!(
                            "projected {} skill(s) and {} server(s); MCP servers are disabled by default; enable with `ocstudio-cli mcp enable NAME`.",
                            report.skills.len(),
                            report.servers.len()
                        );
                    }
                }
            }
        },
        Cmd::TestModel { model } => {
            println!("testing {model} with a minimal isolated config...");
            let r = ops::test_model(&model)?;
            println!(
                "OK  {}  {:.1}s  {} in / {} out  ${:.6}",
                r.model,
                r.elapsed_ms as f64 / 1000.0,
                r.input_tokens,
                r.output_tokens,
                r.cost
            );
            if !r.text.trim().is_empty() {
                println!("response: {}", r.text.trim());
            }
        }
        Cmd::Completions { shell } => {
            let mut cmd = Cli::command();
            clap_complete::generate(shell, &mut cmd, "ocstudio-cli", &mut std::io::stdout());
        }
        Cmd::Models {
            recent,
            refresh,
            json,
        } => {
            if recent {
                let list = ocstudio_core::models::load_recent().models;
                if json {
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else {
                    for m in list {
                        println!("{m}");
                    }
                }
                return Ok(());
            }
            let mut list = if refresh {
                Vec::new()
            } else {
                ocstudio_core::models::load_cache().models
            };
            if list.is_empty() {
                list = ops::detect_models_cached();
            } else {
                merge_configured_provider_models(&mut list);
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for m in list {
                    println!("{m}");
                }
            }
        }
        Cmd::Provider { cmd } => match cmd {
            ProviderCmd::Probe {
                url,
                kind,
                api_key_env,
                api_key_stdin,
                model,
                test,
                json,
            } => {
                let kind = kind.api_kind();
                let token = if api_key_stdin {
                    Some(read_stdin_token()?)
                } else {
                    None
                };
                let mut probe = providers::probe_endpoint_with(
                    &url,
                    kind,
                    api_key_env.as_deref(),
                    token.as_deref(),
                )?;
                filter_probe_models(&mut probe.models, &model, &probe.models_url)?;
                if test {
                    let first = probe.models.first().context(
                        "no probed model available to test; pass --model or configure one",
                    )?;
                    let result = providers::test_endpoint(
                        kind,
                        &probe.base_url,
                        &first.id,
                        api_key_env.as_deref(),
                        token.as_deref(),
                    )?;
                    let ok = result.ok;
                    let error = result.error.clone();
                    probe.test = Some(result);
                    if json {
                        println!("{}", serde_json::to_string_pretty(&probe)?);
                    } else {
                        print_probe(&probe);
                    }
                    anyhow::ensure!(ok, "connection test failed: {error}");
                } else if json {
                    println!("{}", serde_json::to_string_pretty(&probe)?);
                } else {
                    print_probe(&probe);
                }
            }
            ProviderCmd::Add {
                id,
                url,
                name,
                kind,
                api_key_env,
                api_key_stdin,
                model,
                no_probe,
                test,
                force,
                json,
            } => {
                let token = if api_key_stdin {
                    Some(read_stdin_token()?)
                } else {
                    None
                };
                let options = providers::OnboardOptions {
                    id: &id,
                    name: name.as_deref(),
                    url: &url,
                    kind: kind.api_kind(),
                    api_key_env: api_key_env.as_deref(),
                    api_key: token.as_deref(),
                    model_filter: &model,
                    no_probe,
                    force,
                    test,
                };
                let result = providers::onboard(&options)?;
                let refreshed = ops::detect_models_cached();
                if json {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    println!("added provider {} to {}", result.id, result.path.display());
                    println!("  kind: {}", result.kind.label());
                    println!("  base URL: {}", result.base_url);
                    println!("  models: {}", result.models.join(", "));
                    if let Some(env) = &result.api_key_env {
                        println!("  credentials: {{env:{env}}}");
                    }
                    if let Some(test) = &result.test {
                        print_test(test);
                    }
                    if let Some(first) = result.models.first() {
                        println!("  try: ocstudio-cli test-model {}/{}", result.id, first);
                        println!("  or:  ocstudio-cli provider test {}", result.id);
                    }
                    if refreshed
                        .iter()
                        .any(|m| m.starts_with(&format!("{}/", result.id)))
                    {
                        println!("  model catalog refreshed ({} models)", refreshed.len());
                    } else {
                        println!(
                            "  run 'ocstudio-cli models --refresh' after restarting OpenCode if the provider does not appear yet"
                        );
                    }
                }
            }
            ProviderCmd::Test {
                id,
                model,
                api_key_env,
                api_key_stdin,
                json,
            } => {
                let token = if api_key_stdin {
                    Some(read_stdin_token()?)
                } else {
                    None
                };
                let result = providers::test_configured(
                    &id,
                    model.as_deref(),
                    api_key_env.as_deref(),
                    token.as_deref(),
                )?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&result)?);
                } else {
                    print_test(&result);
                }
                anyhow::ensure!(
                    result.ok,
                    "connection test failed for {id}: {}",
                    result.error
                );
            }
            ProviderCmd::Sanitize {
                id,
                api_key_env,
                api_key_stdin,
                test,
                apply,
                check,
                json,
            } => {
                let token = if api_key_stdin {
                    Some(read_stdin_token()?)
                } else {
                    None
                };
                let report = providers::sanitize_provider(&providers::SanitizeOptions {
                    id: &id,
                    api_key_env: api_key_env.as_deref(),
                    api_key: token.as_deref(),
                    test,
                    apply,
                })?;
                if apply {
                    let _ = ops::detect_models_cached();
                }
                if json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    print_sanitize(&report);
                }
                if check && !(report.missing.is_empty() && report.failing.is_empty()) {
                    anyhow::bail!(
                        "provider {id} has {} missing and {} failing model(s)",
                        report.missing.len(),
                        report.failing.len()
                    );
                }
            }
            ProviderCmd::List { json } => {
                let providers = providers::list_providers()?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&providers)?);
                } else if providers.is_empty() {
                    println!(
                        "no providers configured in {}",
                        ocstudio_core::config_edit::native_config_path().display()
                    );
                } else {
                    for p in providers {
                        let mut line = format!(
                            "{:<18} {:<9} [{}] {}",
                            p.id,
                            p.kind.as_str(),
                            p.block,
                            p.name.as_deref().unwrap_or("-")
                        );
                        if let Some(base) = &p.base_url {
                            line.push_str(&format!("  {base}"));
                        }
                        if !p.models.is_empty() {
                            line.push_str(&format!("  models={}", p.models.join(",")));
                        }
                        if let Some(env) = &p.api_key_env {
                            line.push_str(&format!("  key={{env:{env}}}"));
                        }
                        if p.disabled {
                            line.push_str("  disabled");
                        }
                        println!("{line}");
                    }
                }
            }
            ProviderCmd::Discover { json } => {
                let found = providers::discover_local();
                if json {
                    println!("{}", serde_json::to_string_pretty(&found)?);
                } else if found.is_empty() {
                    println!(
                        "no local model server answered (tried {})",
                        providers::LOCAL_PRESETS
                            .iter()
                            .map(|preset| format!("{} {}", preset.label, preset.url))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                } else {
                    for (index, probe) in found.iter().enumerate() {
                        if index > 0 {
                            println!();
                        }
                        print_probe(probe);
                    }
                }
            }
            ProviderCmd::Enable { id, json } => {
                toggle_provider(&id, true, json)?;
            }
            ProviderCmd::Disable { id, json } => {
                toggle_provider(&id, false, json)?;
            }
            ProviderCmd::Remove { id, json } => {
                let removed = providers::remove_provider(&id)?;
                if removed {
                    let _ = ops::detect_models_cached();
                }
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "id": id,
                            "removed": removed,
                        }))?
                    );
                } else if removed {
                    println!("removed provider {id}");
                } else {
                    println!("no provider named {id}");
                }
            }
        },
        Cmd::Profile { cmd } => match cmd {
            ProfileCmd::List { json } => {
                let profiles = profile::list_profiles()?;
                if json {
                    let items: Vec<serde_json::Value> = profiles
                        .iter()
                        .map(|p| {
                            serde_json::json!({
                                "name": p.name,
                                "description": p.description,
                                "model": p.model,
                                "model_context": p.model_context,
                                "skills": p.skills.len(),
                                "servers": p.servers.len(),
                                "hard_off": p.hard_off.len(),
                                "launch_cwd": p.launch_cwd,
                            })
                        })
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&items)?);
                } else {
                    let width = profiles
                        .iter()
                        .map(|p| {
                            p.model
                                .as_deref()
                                .unwrap_or("(provider default)")
                                .chars()
                                .count()
                        })
                        .max()
                        .unwrap_or(20)
                        .clamp(20, 60);
                    for p in &profiles {
                        println!(
                            "{:<20} {:<width$} skills={:<4} servers={:<3} window={:<7} {}",
                            p.name,
                            p.model.as_deref().unwrap_or("(provider default)"),
                            p.skills.len(),
                            p.servers.len(),
                            p.model_context,
                            p.description,
                            width = width
                        );
                    }
                }
            }
            ProfileCmd::Unapply { session } => {
                let session = ops::clear_profile_from_session(&session)?;
                println!(
                    "cleared OC Context Studio profile overlay from {}",
                    session.id
                );
            }
            ProfileCmd::New(a) => {
                let i = inv(None)?;
                let p = ops::new_profile(&a.name, a.from.as_deref(), &a.preset, &i)?;
                let path = profile::save(&p)?;
                apply::apply(&p, &i)?;
                println!("created {} ({})", p.name, path.display());
            }
            ProfileCmd::Show { name } => {
                let p = profile::load(&name)?;
                println!("{}", serde_json::to_string_pretty(&p)?);
            }
            ProfileCmd::Delete { name } => {
                let p = profile::load(&name)?;
                apply::remove_agent(&p)?;
                profile::delete(&name)?;
                println!("deleted {name}");
            }
            ProfileCmd::Set(a) => {
                let i = inv(None)?;
                let mut p = profile::load(&a.name)?;
                let window = match a.window.as_deref() {
                    None => None,
                    Some("auto") => {
                        let model = a.model.as_deref().or(p.model.as_deref()).context(
                            "--window auto needs a model; pass --model or set one first",
                        )?;
                        let context = i
                            .native_models
                            .iter()
                            .find(|item| item.matches(model))
                            .map(|native| native.context)
                            .filter(|context| *context > 0)
                            .or_else(|| providers::configured_model_context(model));
                        Some(context.with_context(|| {
                            format!(
                                "no native model metadata or declared provider context for {model}; run `ocstudio-cli scan --native` with the provider configured, or pass --window N"
                            )
                        })?)
                    }
                    Some(value) => {
                        let value: usize = value.parse().with_context(|| {
                            format!("--window must be a positive number or 'auto', got '{value}'")
                        })?;
                        anyhow::ensure!(value > 0, "--window must be greater than zero");
                        Some(value)
                    }
                };
                let edits = ops::ProfileEdits {
                    add_skills: a.add_skill,
                    rm_skills: a.rm_skill,
                    add_mcps: a.add_mcp,
                    rm_mcps: a.rm_mcp,
                    hard_off: a.hard_off,
                    model: a.model,
                    window,
                    description: a.description,
                    subagents: if !a.subagent.is_empty() {
                        Some(a.subagent)
                    } else if a.deny_all_subagents {
                        Some(Vec::new())
                    } else {
                        None
                    },
                };
                for w in ops::apply_profile_edits(&mut p, &edits, &i) {
                    eprintln!("warning: {w}");
                }
                profile::save(&p)?;
                apply::apply(&p, &i)?;
                ops::remember_profile_model(&p);
                println!(
                    "updated {} (skills={} servers={})",
                    p.name,
                    p.skills.len(),
                    p.servers.len()
                );
            }
        },
        Cmd::Budget { name, json, cwd } => {
            let i = inv(cwd)?;
            let p = profile::load(&name)?;
            let b = p.budget(&i);
            if json {
                println!("{}", serde_json::to_string_pretty(&b)?);
            } else {
                print_budget(&p, &b, &i);
            }
        }
        Cmd::Compare {
            name,
            session,
            cwd,
            json,
        } => {
            let session_info = match &session {
                Some(id) => Some(workspace::get_session(id)?),
                None => None,
            };
            let directory = cwd.or_else(|| {
                session_info
                    .as_ref()
                    .map(|session| session.directory.clone())
            });
            let i = inv(directory)?;
            let p = profile::load(&name)?;
            let usage = match &session {
                Some(id) => Some(workspace::context_usage(id)?),
                None => None,
            };
            let mut comparison = ocstudio_core::compare::compare(&p, &i, usage.as_ref());
            if let Some(session) = &session_info {
                if session.agent.as_deref() != Some(p.agent_id().as_str()) {
                    comparison.warnings.push(format!(
                        "session agent is '{}' but profile '{}' uses '{}'; switch/apply the profile before comparing",
                        session.agent.as_deref().unwrap_or("default"),
                        p.name,
                        p.agent_id()
                    ));
                }
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&comparison)?);
            } else {
                print_comparison(&comparison);
            }
        }
        Cmd::Agent { cmd } => match cmd {
            AgentCmd::Render { name, json } => {
                let i = inv(None)?;
                let p = profile::load(&name)?;
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&apply::agent_info(&p, &i))?
                    );
                } else {
                    print!("{}", apply::agent_markdown(&p, &i)?);
                }
            }
            AgentCmd::Export { dir, out } => {
                let directory = dir.unwrap_or_else(|| {
                    let (profiles, _) = apply::studio_paths();
                    profiles.parent().unwrap_or(&profiles).join("traces")
                });
                let samples = agent_loop::export_samples(&directory)?;
                let lines: Vec<String> = samples
                    .iter()
                    .map(serde_json::to_string)
                    .collect::<Result<_, _>>()?;
                let text = format!("{}\n", lines.join("\n"));
                match out {
                    Some(path) => {
                        std::fs::write(&path, text)?;
                        eprintln!("wrote {} sample(s) to {}", samples.len(), path.display());
                    }
                    None => print!("{text}"),
                }
            }
            AgentCmd::Eval {
                fixtures,
                model,
                api_key_env,
                api_key_stdin,
                max_steps,
                json,
            } => {
                let (client, model_ref) = chat_client(model, api_key_env, api_key_stdin)?;
                let raw = std::fs::read_to_string(&fixtures)
                    .with_context(|| format!("read fixtures {}", fixtures.display()))?;
                let fixtures: serde_json::Value =
                    serde_json::from_str(&raw).context("parse fixtures JSON")?;
                let fixtures = fixtures
                    .as_array()
                    .context("fixtures must be a JSON array")?
                    .iter()
                    .map(|fixture| {
                        let prompt = fixture
                            .get("prompt")
                            .and_then(|value| value.as_str())
                            .unwrap_or_default()
                            .to_string();
                        let expected: Vec<String> = fixture
                            .get("expect_tools")
                            .and_then(|value| value.as_array())
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| item.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        (prompt, expected)
                    })
                    .collect::<Vec<_>>();
                let mut reports = Vec::new();
                for (prompt, expected) in fixtures {
                    let mut agent = agent_loop::Agent::new(&client, &model_ref);
                    agent.read_only = true;
                    if let Some(steps) = max_steps {
                        agent.max_steps = steps;
                    }
                    let (called, error) = match agent.run(&prompt) {
                        Ok(outcome) => (
                            outcome
                                .tool_calls
                                .iter()
                                .map(|record| record.name.clone())
                                .collect::<Vec<_>>(),
                            None,
                        ),
                        Err(error) => (Vec::new(), Some(format!("{error:#}"))),
                    };
                    let passed =
                        error.is_none() && expected.iter().all(|tool| called.contains(tool));
                    reports.push(serde_json::json!({
                        "prompt": prompt,
                        "expected": expected,
                        "called": called,
                        "passed": passed,
                        "error": error,
                    }));
                }
                if json {
                    println!("{}", serde_json::to_string_pretty(&reports)?);
                } else {
                    for report in &reports {
                        println!(
                            "{} {}",
                            if report["passed"].as_bool().unwrap_or(false) {
                                "PASS"
                            } else {
                                "FAIL"
                            },
                            report["prompt"].as_str().unwrap_or_default()
                        );
                        if let Some(error) = report["error"].as_str() {
                            println!("  error: {error}");
                        }
                    }
                    let passed = reports
                        .iter()
                        .filter(|report| report["passed"].as_bool().unwrap_or(false))
                        .count();
                    println!("{passed}/{} fixture(s) passed", reports.len());
                }
                let failed = reports
                    .iter()
                    .filter(|report| !report["passed"].as_bool().unwrap_or(false))
                    .count();
                anyhow::ensure!(failed == 0, "{failed} fixture(s) failed");
            }
        },
        Cmd::Apply { name } => {
            let i = inv(None)?;
            let p = profile::load(&name)?;
            let r = apply::apply(&p, &i)?;
            ops::remember_profile_model(&p);
            println!("agent:   {}", r.agent_file.display());
            println!("runtime: {}", r.runtime_dir.display());
            println!(
                "skills:  {}  servers: {}  disabled: {}",
                r.skills, r.servers, r.disabled_servers
            );
            println!("launch:  ocstudio-cli launch {name}");
        }
        Cmd::Ask {
            prompt,
            model,
            api_key_env,
            api_key_stdin,
            max_steps,
            trace,
            no_trace,
            allow_mutations,
            auto,
            json,
        } => {
            let prompt = prompt.join(" ");
            anyhow::ensure!(!prompt.trim().is_empty(), "ask needs a prompt");
            let (client, model_ref) = chat_client(model, api_key_env, api_key_stdin)?;
            let trace_writer = if no_trace {
                None
            } else if let Some(path) = trace {
                Some(agent_loop::TraceWriter::at(path))
            } else {
                let (profiles, _) = apply::studio_paths();
                let root = profiles.parent().unwrap_or(&profiles);
                Some(agent_loop::TraceWriter::create(&root.join("traces"))?)
            };
            let auto = auto_tools(auto.as_deref());
            let approve = |spec: &agent_api::ToolSpec, arguments: &serde_json::Value| {
                auto.contains(spec.name) || (allow_mutations && confirm_tool(spec, arguments))
            };
            let mut agent = agent_loop::Agent::new(&client, &model_ref);
            agent.read_only = auto.is_empty() && !allow_mutations;
            agent.approve = Some(&approve);
            if let Some(steps) = max_steps {
                agent.max_steps = steps;
            }
            agent.trace = trace_writer.as_ref();
            let outcome = agent.run(&prompt)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&outcome)?);
            } else {
                println!("{}", outcome.text);
                eprintln!(
                    "({} step(s), {} tool call(s), {} input / {} output tokens)",
                    outcome.steps,
                    outcome.tool_calls.len(),
                    outcome.usage.input,
                    outcome.usage.output
                );
                if let Some(trace) = &trace_writer {
                    eprintln!("trace: {}", trace.path().display());
                }
            }
        }
        Cmd::Console {
            model,
            api_key_env,
            api_key_stdin,
            max_steps,
            allow_mutations,
            auto,
        } => {
            let (client, model_ref) = chat_client(model, api_key_env, api_key_stdin)?;
            let (profiles, _) = apply::studio_paths();
            let root = profiles.parent().unwrap_or(&profiles);
            console::run(console::ConsoleOptions {
                client,
                model_ref,
                max_steps: max_steps.unwrap_or(agent_loop::DEFAULT_MAX_STEPS),
                trace_dir: Some(root.join("traces")),
                allow_mutations,
                auto: auto_tools(auto.as_deref()),
            })?;
        }
        Cmd::Launch {
            name,
            session,
            profile: profile_name,
            directory,
            args,
            use_desktop,
            choose,
            overlay,
            strict,
        } => {
            if let Some(session_id) = session {
                anyhow::ensure!(
                    name.is_none(),
                    "do not combine a profile name with --session"
                );
                anyhow::ensure!(
                    directory.is_none(),
                    "--directory is not used with --session"
                );
                anyhow::ensure!(!strict, "--strict is only for a new profile session");
                let session = workspace::get_session(&session_id)?;
                anyhow::ensure!(
                    session.directory.is_dir(),
                    "session directory does not exist: {}",
                    session.directory.display()
                );
                if let Some(profile_name) = profile_name {
                    let inventory = inv(Some(session.directory.clone()))?;
                    let selected_profile = profile::load(&profile_name)?;
                    warn_profile_window(&selected_profile, &inventory);
                    if overlay {
                        ops::apply_profile_to_session(&session.id, &selected_profile, &inventory)?;
                        println!(
                            "applied experimental profile overlay '{}' to session {}",
                            selected_profile.name, session.id
                        );
                    } else {
                        ops::apply_profile_agent_to_session(
                            &session.id,
                            &selected_profile,
                            &inventory,
                        )?;
                        println!(
                            "switched session {} to profile agent '{}'",
                            session.id, selected_profile.name
                        );
                    }
                } else {
                    anyhow::ensure!(!overlay, "--overlay requires --profile and --session");
                }

                let target = if use_desktop {
                    apply::LaunchTarget::OpenCodeDesktop
                } else if choose {
                    apply::choose_launch_target()?
                } else {
                    apply::LaunchTarget::OpenCode
                };
                match target {
                    apply::LaunchTarget::OpenCode => {
                        apply::open_session_in_terminal(&session.id, &session.directory, &args)?;
                    }
                    apply::LaunchTarget::OpenCodeDesktop => {
                        apply::open_session_in_desktop(&session.id)?;
                    }
                }
            } else {
                anyhow::ensure!(!overlay, "--overlay requires --session and --profile");
                anyhow::ensure!(
                    !(name.is_some() && profile_name.is_some()),
                    "provide either a positional profile or --profile, not both"
                );
                let name = profile_name
                    .or(name)
                    .context("provide a profile name or --session <id>")?;
                let i = inv(None)?;
                let p = profile::load(&name)?;
                warn_profile_window(&p, &i);
                ops::remember_profile_model(&p);
                let dir = directory
                    .as_deref()
                    .map(|d| d.to_str().context("--directory must be valid UTF-8"))
                    .transpose()?;
                let cwd = ops::effective_launch_cwd(&p, dir)?;
                let target = if use_desktop {
                    apply::LaunchTarget::OpenCodeDesktop
                } else if choose {
                    apply::choose_launch_target()?
                } else {
                    apply::LaunchTarget::OpenCode
                };
                if strict {
                    // Legacy explicit escape hatch: isolated runtime + terminal.
                    match target {
                        apply::LaunchTarget::OpenCode => {
                            apply::launch(&p, &i, &args, true, cwd.as_deref())?;
                        }
                        apply::LaunchTarget::OpenCodeDesktop => {
                            if let Some(desktop_bin) = apply::opencode_desktop_bin() {
                                apply::launch_in_desktop(
                                    &desktop_bin,
                                    &p,
                                    &i,
                                    &args,
                                    cwd.as_deref(),
                                )?;
                                println!("launched {} in OpenCode Desktop", p.name);
                            } else {
                                eprintln!(
                                    "warning: opencode-desktop not found, falling back to opencode"
                                );
                                apply::launch(&p, &i, &args, true, cwd.as_deref())?;
                            }
                        }
                    }
                } else {
                    // Native-agent session through the shared OpenCode service.
                    anyhow::ensure!(
                        !args.iter().any(|arg| matches!(
                            arg.as_str(),
                            "--session" | "-s" | "--continue" | "-c"
                        ) || arg.starts_with("--session=")),
                        "session-selection arguments require --session <id> or --strict"
                    );
                    let cwd = match cwd {
                        Some(cwd) => cwd,
                        None => std::env::current_dir().context("current directory")?,
                    };
                    apply::write_agent(&p, &i)?;
                    let created = workspace::create_session(
                        &cwd,
                        Some(&p.agent_id()),
                        p.model.as_deref(),
                        &[],
                        serde_json::json!({}),
                        Some(&format!("{} (profile)", p.name)),
                    )
                    .context(
                        "could not create a native session; start the OpenCode service or pass --strict",
                    )?;
                    match target {
                        apply::LaunchTarget::OpenCode => {
                            apply::open_session_in_terminal(&created.id, &cwd, &args)?;
                        }
                        apply::LaunchTarget::OpenCodeDesktop => {
                            apply::open_session_in_desktop(&created.id)?;
                            println!("opened session {} in OpenCode Desktop", created.id);
                        }
                    }
                }
            }
        }
        Cmd::Revert { name } => {
            let p = profile::load(&name)?;
            apply::remove_agent(&p)?;
            println!("removed generated files for {name}");
        }
        Cmd::Plugin { cmd } => match cmd {
            PluginCmd::Status { json } => {
                let s = plugin::status()?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&s)?);
                } else {
                    print_plugin_status(&s);
                }
            }
            PluginCmd::RegisterOpencode {
                scope,
                package,
                config,
                force,
                dry_run,
            } => {
                let args = plugin::OpencodeArgs {
                    scope: match scope {
                        Scope::Global => "global".into(),
                        Scope::Project => "project".into(),
                    },
                    package,
                    config,
                    force,
                    dry_run,
                };
                let r = plugin::register_opencode(&args)?;
                if r.dry_run {
                    if let Some(p) = &r.preview {
                        print!("{p}");
                    }
                    eprintln!("(dry run — nothing written)");
                } else {
                    println!("registered OpenCode plugin:");
                    println!("  package: {}", r.package);
                    println!("  config:  {}", r.config.display());
                    println!("  ocsBin:  {}", r.ocs_bin);
                }
            }
            PluginCmd::UnregisterOpencode { config } => {
                let removed = plugin::unregister_opencode(config)?;
                println!(
                    "{}",
                    if removed {
                        "unregistered OpenCode plugin"
                    } else {
                        "OpenCode plugin was not registered"
                    }
                );
            }
            PluginCmd::RegisterDesktop { dir, target } => {
                let r = plugin::register_desktop(dir, target)?;
                eprintln!(
                    "note: `register-desktop` is deprecated; the Desktop GUI part ships in the unified package and registers with the same plugins entry"
                );
                println!("registered OC Context Studio plugin (server + GUI):");
                println!("  package:  {}", r.source.display());
                println!("  gui:      {}", r.dir.display());
                println!("  contract: {}", r.contract_min);
                println!("Restart OpenCode Desktop, then find OC Context Studio in the extensions/settings or run /ocstudio.");
            }
            PluginCmd::UnregisterDesktop => {
                let removed = plugin::unregister_desktop()?;
                println!(
                    "{}",
                    if removed {
                        "unregistered Desktop plugin"
                    } else {
                        "Desktop plugin was not registered"
                    }
                );
            }
            PluginCmd::Doctor => {
                for f in plugin::doctor() {
                    println!("{:<5} {}", f.level, f.message);
                }
            }
        },
        Cmd::PluginHandshake => {
            println!("{}", serde_json::to_string_pretty(&plugin::handshake())?);
        }
    }
    Ok(())
}

fn project_display_name(project: &workspace::ProjectRef) -> String {
    project
        .name
        .clone()
        .or_else(|| {
            project
                .canonical
                .file_name()
                .map(|name| name.to_string_lossy().into())
        })
        .unwrap_or_else(|| project.canonical.display().to_string())
}

fn relative_time(timestamp_ms: u64) -> String {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let seconds = now_ms.saturating_sub(timestamp_ms) / 1_000;
    match seconds {
        0..=59 => "now".to_string(),
        60..=3_599 => format!("{}m ago", seconds / 60),
        3_600..=86_399 => format!("{}h ago", seconds / 3_600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars.saturating_sub(1)).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        text.to_string()
    }
}
fn print_plugin_status(s: &plugin::PluginStatus) {
    println!("ocstudio-cli: {}", s.ocs_bin);
    println!("OpenCode plugin:");
    println!("  registered: {}", s.opencode.registered);
    if let Some(pkg) = &s.opencode.package {
        println!("  package: {pkg}");
    }
    if let Some(scope) = &s.opencode.scope {
        println!("  scope:   {scope}");
    }
    if let Some(cfg) = &s.opencode.config {
        println!("  config:  {cfg}");
    }
    for e in &s.opencode.entries {
        let ours = if e.ours { " (ours)" } else { "" };
        match &e.options {
            Some(o) => println!("  entry: {}{} options={}", e.spec, ours, o),
            None => println!("  entry: {}{}", e.spec, ours),
        }
    }
    println!("Desktop plugin:");
    println!("  registered: {}", s.rune.registered);
    if let Some(d) = &s.rune.dir {
        println!(
            "  dir:      {d} ({})",
            if s.rune.present { "present" } else { "missing" }
        );
    }
    if let Some(c) = &s.rune.contract_min {
        println!("  contract: {c}");
    }
}

fn print_scan(i: &Inventory) {
    let advertised = i
        .skills
        .iter()
        .filter(|s| s.advertised() && !s.globally_denied && !s.policy_denied)
        .count();
    println!(
        "skills: {} ({} advertised, {} denied globally)",
        i.skills.len(),
        advertised,
        i.skills.iter().filter(|s| s.globally_denied).count()
    );
    println!(
        "  catalog tokens: ~{} (visible)",
        i.skills
            .iter()
            .filter(|s| s.advertised() && !s.globally_denied && !s.policy_denied)
            .map(|s| s.tokens)
            .sum::<usize>()
    );
    if i.skills.iter().any(|s| s.policy_denied) || i.servers.iter().any(|s| s.policy_denied) {
        println!(
            "  blocked by policy: {} skills, {} MCP servers",
            i.skills.iter().filter(|s| s.policy_denied).count(),
            i.servers.iter().filter(|s| s.policy_denied).count()
        );
    }
    let native_skills = i
        .skills
        .iter()
        .filter(|s| matches!(s.source.as_str(), "embedded" | "mcp" | "native"))
        .count();
    if native_skills > 0 {
        println!(
            "  native snapshot: {native_skills} skills ({} embedded, {} MCP, {} other native)",
            i.skills.iter().filter(|s| s.source == "embedded").count(),
            i.skills.iter().filter(|s| s.source == "mcp").count(),
            i.skills.iter().filter(|s| s.source == "native").count(),
        );
    }
    println!(
        "  roots: {}",
        i.roots
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let configured_servers = i.servers.iter().filter(|s| s.source != "native");
    println!(
        "mcp servers: {} ({} enabled, {} measured)",
        configured_servers.clone().count(),
        configured_servers.clone().filter(|s| !s.disabled).count(),
        configured_servers.filter(|s| s.measured).count()
    );
    if !i.native_tools.is_empty() {
        let native_namespaces = i.servers.iter().filter(|s| s.source == "native").count();
        println!(
            "native tool snapshot: {} tools in {} namespace group(s) (app/client MCP and plugin tools)",
            i.native_tools.len(),
            native_namespaces
        );
    }
    if !i.providers.is_empty() {
        println!(
            "custom providers: {} ({} models declared)",
            i.providers.len(),
            i.providers.iter().map(|p| p.models.len()).sum::<usize>()
        );
        for provider in &i.providers {
            let mut line = format!(
                "  {} [{}] {}",
                provider.id,
                provider.kind.as_str(),
                provider.base_url.as_deref().unwrap_or("-")
            );
            if !provider.models.is_empty() {
                line.push_str(&format!("  models={}", provider.models.join(",")));
            }
            println!("{line}");
        }
    }
    println!(
        "instructions: ~{} tokens ({} files)",
        i.instruction_tokens,
        i.instruction_files.len()
    );
    println!();
    println!("heaviest skills:");
    let mut s: Vec<_> = i.skills.iter().collect();
    s.sort_by_key(|x| std::cmp::Reverse(x.tokens));
    for x in s.iter().take(12) {
        println!("  {:>6}  {:<28} {}", x.tokens, x.id, x.source);
    }
    if !i.warnings.is_empty() {
        println!("\nwarnings:");
        for w in &i.warnings {
            println!("  {w}");
        }
    }
}

fn warn_profile_window(profile: &Profile, inv: &ocstudio_core::Inventory) {
    if let Some(warning) = profile.window_warning(inv) {
        eprintln!("warning: {warning}");
    }
}

fn print_budget(p: &Profile, b: &ocstudio_core::Budget, inv: &ocstudio_core::Inventory) {
    println!("profile: {}  (window {})", p.name, b.window);
    println!("  base          {:>7}", b.base);
    println!(
        "  skills        {:>7}  ({} selected)",
        b.skills,
        p.skills.len()
    );
    let servers = p.servers.iter().filter(|n| !p.hard_off.contains(n)).count();
    println!("  mcp           {:>7}  ({} selected)", b.mcp, servers);
    println!("  instructions  {:>7}", b.instructions);
    println!("  total         {:>7}  {:.0}%", b.total, b.percent * 100.0);
    let width = 40;
    let filled = ((b.percent * width as f32) as usize).min(width);
    println!("  [{}]{}", "#".repeat(filled), " ".repeat(width - filled));
    if let Some(model) = p
        .model
        .as_deref()
        .and_then(|model| inv.native_models.iter().find(|item| item.matches(model)))
    {
        if model.context > 0 {
            let note = if model.context != b.window {
                format!("; configured window is {}", b.window)
            } else {
                String::new()
            };
            println!(
                "  native window {:>7}  ({}{})",
                model.context,
                model.reference(),
                note
            );
            if model.context != b.window {
                println!(
                    "  hint: `ocstudio-cli profile set {} --window auto` adopts native model metadata",
                    p.name
                );
            }
        }
    }
}

fn print_prompt_parts(label: &str, parts: &[ocstudio_core::workspace::ContextPromptPart]) {
    let mut sorted: Vec<_> = parts.iter().filter(|part| part.tokens > 0).collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.tokens));
    if sorted.is_empty() {
        return;
    }
    let shown = sorted
        .iter()
        .take(5)
        .map(|part| format!("{} ({}t)", part.label, part.tokens))
        .collect::<Vec<_>>()
        .join(", ");
    println!("  native {label} parts ({}): {shown}", parts.len());
}

fn print_comparison(c: &ocstudio_core::Comparison) {
    println!(
        "profile: {}  model: {}",
        c.profile,
        c.model.as_deref().unwrap_or("(none)")
    );
    println!("  configured window {:>9}", c.configured_window);
    if let Some(window) = c.native_window {
        println!(
            "  native window     {:>9}  ({})",
            window,
            c.native_window_source.as_deref().unwrap_or("native")
        );
        if let Some(percent) = c.native_window_percent {
            println!("  estimate / native window {:>5.1}%", percent * 100.0);
        }
    }
    println!(
        "  estimate {:>7}  (base {}, skills {}, mcp {}, instructions {})  {:.0}% of configured window",
        c.estimate.total,
        c.estimate.base,
        c.estimate.skills,
        c.estimate.mcp,
        c.estimate.instructions,
        c.estimate.percent * 100.0
    );
    println!(
        "  native snapshot: {} tool(s), {} skill(s)",
        c.native_tools, c.native_skills
    );
    if let Some(session) = &c.session {
        println!("  session {}", session.session_id);
        println!(
            "  native prompt ({}) system {} + tools {} = {}",
            session.prompt_source,
            session.system_tokens,
            session.tools_tokens,
            session.prompt_tokens
        );
        let delta_percent = session
            .delta
            .percent
            .map(|value| format!("{value:+.1}% of native prompt"))
            .unwrap_or_else(|| "native prompt is 0".into());
        println!(
            "  estimate vs native prompt: {:+}  ({delta_percent})",
            session.delta.difference
        );
        println!(
            "  native total occupancy {}  (window limit {}, measured {})",
            session.estimated_total, session.window_limit, session.window_measured
        );
        println!(
            "  compaction trigger / reserve: {} / {}",
            session
                .compaction_trigger
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".into()),
            session
                .reserve
                .map(|value| value.to_string())
                .unwrap_or_else(|| "-".into())
        );
        print_prompt_parts("system", &session.prompt.system);
        print_prompt_parts("tools", &session.prompt.tools);
        if let Some(step) = &session.last_step {
            println!(
                "  last step #{}: prompt {} input {} output {} reasoning {} cache read {} write {} delta {:+} ({})",
                step.seq,
                step.prompt,
                step.input,
                step.output,
                step.reasoning,
                step.cache_read,
                step.cache_write,
                step.delta,
                step.label
            );
        }
        println!(
            "  cache session: input {} read {} write {}",
            session.cache_session.input,
            session.cache_session.cache_read,
            session.cache_session.cache_write
        );
        let mut buckets: Vec<_> = session
            .buckets
            .iter()
            .filter(|bucket| bucket.tokens > 0)
            .collect();
        buckets.sort_by_key(|a| std::cmp::Reverse(a.tokens));
        if !buckets.is_empty() {
            let text = buckets
                .iter()
                .take(8)
                .map(|bucket| format!("{} {} ({})", bucket.id, bucket.tokens, bucket.count))
                .collect::<Vec<_>>()
                .join(", ");
            println!("  buckets: {text}");
        }
    } else {
        println!("  no session supplied; no native prompt/usage comparison");
    }
    for warning in &c.warnings {
        println!("  warning: {warning}");
    }
}
