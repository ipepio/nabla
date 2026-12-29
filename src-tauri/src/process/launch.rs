//! Resolve per-spawn policy, arguments and the allowlisted environment.

#[cfg(windows)]
use super::CREATE_NO_WINDOW;
use super::prompt::compose_spawn_prompt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What pi is started with, model-wise: the provider and model the composer
/// chose (S7) and the thinking level the effort selector left on (S2 of
/// `composer-inputs.md`). One value because the three travel together and are
/// read from the same settings file on every spawn; `thinking` is already
/// validated by the caller, so an unknown word is `None` here and never reaches
/// pi's argv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionModel<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    /// `--thinking <level>`: a NEW session starts where the human left the
    /// selector; `None` omits the flag and leaves pi on its own default.
    pub thinking: Option<&'a str>,
}

/// What a child needs to find Nabla's own extensions and the data dir the
/// permission gate reads its projection from (L4 of `permission-modes.md`).
/// Bundled in one value so `spawn_args`/`build_command` stay readable instead of
/// carrying three more positional `Option`s each.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SpawnLayout<'a> {
    pub(super) ask_extension: Option<&'a Path>,
    pub(super) tool_image_context_extension: Option<&'a Path>,
    pub(super) compaction_extension: Option<&'a Path>,
    pub(super) permissions_extension: Option<&'a Path>,
    pub(super) task_access: Option<&'a crate::tasks::access::TaskAccess>,
    /// The subagent helpers (`subagent-helpers.md`, H2), ALREADY decided for this
    /// spawn: `None` when the master switch of `agent-profiles.md` is off or no
    /// profile is enabled (S3, S8).
    pub(super) subagents_extension: Option<&'a Path>,
    /// Absolute `<data_dir>`; the MODE itself is never part of it.
    pub(super) data_dir: Option<&'a Path>,
    /// A supervised child receives the numeric row plus a per-launch suffix
    /// via `NABLA_SESSION_ID`. Only the local approval gate sees the suffix;
    /// the dispatcher strips it before routing ordinary drawer tools.
    pub(super) session_id: Option<&'a str>,
    /// S7: whether the delegating routing table joins the system prompt. Same
    /// decision as the extension, so the two can never disagree.
    pub(super) delegating: bool,
}

/// S3/S7/S8 of `agent-profiles.md`: what one spawn takes from the profile store.
#[derive(Debug, Clone, Default)]
pub(super) struct Delegation {
    /// The helpers to load, or `None` for no delegation tools at all.
    pub(super) extension: Option<PathBuf>,
    /// Whether the routing table joins the system prompt.
    pub(super) routing_table: bool,
}

/// Reads `<data_dir>/agents.json` at spawn time and answers what this child
/// gets. The read is fresh on purpose (S3): a cached decision would keep a gate
/// the human closed open, or a gate they opened shut, for the life of the app.
pub(super) fn delegation_for_spawn(
    data_dir: Option<&Path>,
    materialized: Option<&Path>,
    transcript: &Path,
) -> Delegation {
    let config = crate::agents::config_for_spawn(data_dir);
    // Keep the extension loaded under the global gate so a session reset can
    // restore its own tools on the next turn without restarting the agent.
    let extension = materialized.and_then(|path| crate::agents::extension_for_spawn(&config, path));
    let routing_table = extension.is_some() && data_dir
        .and_then(|dir| crate::agents::session::read(dir, transcript).ok())
        .is_some_and(|delta| crate::agents::routing_table_enabled(&delta.apply(config)));
    Delegation { extension, routing_table }
}

/// Arguments of the pi RPC invocation. Mirror: Stark `process_manager.rs`
/// (steps 3 wrongly pin provider/model for every project, so only the two flags
/// Nabla needs are kept) and `pi-rpc-manager.ts` `buildPiArgs`.
/// S7 adds the explicit provider/model pair: the model selector decides them per
/// spawn, so pi never falls back to whatever provider it would pick itself.
///
/// The Nabla identity rides along as an appended system prompt so every session
/// knows what it is and what it can (and cannot) do; the text is versioned in
/// `resources/nabla-system-prompt.md` and embedded at compile time.
///
/// `layout.ask_extension` is the materialized `nabla-ask.ts` (see
/// `materialize_ask_extension`) and `layout.permissions_extension` the
/// materialized `nabla-permissions.ts` (`materialize_permissions_extension`):
/// `--no-extensions` turns off discovery, and `-e` loads only the extensions
/// explicitly selected by Nabla.
pub(super) fn spawn_args(
    session_file: &Path,
    model: SessionModel<'_>,
    layout: SpawnLayout<'_>,
) -> Vec<String> {
    let mut args = vec![
        "--mode".to_string(),
        "rpc".to_string(),
        "--session".to_string(),
        session_file.to_string_lossy().to_string(),
        "--provider".to_string(),
        model.provider.to_string(),
        "--model".to_string(),
        model.model.to_string(),
    ];
    if let Some(level) = model.thinking {
        // S2 of `composer-inputs.md`: a NEW session starts at the persisted
        // level. A live session changes through `set_thinking_level` instead (no
        // respawn), which is why this is a startup flag and not a settings file
        // pi reads later.
        args.push("--thinking".to_string());
        args.push(level.to_string());
    }
    // Nabla is its own harness: it must not inherit the user's terminal harness
    // extensions (gentle-ai injects an "el Gentleman" identity via
    // appendSystemPrompt), so extension discovery is disabled and only the
    // extensions Nabla itself needs are loaded back explicitly.
    args.push("--no-extensions".to_string());
    if crate::tasks::is_task_path(session_file) {
        // Do not load workspace-supplied extensions or implicitly expose the
        // foreground browser, terminal, delegation or MCP discovery tools.
        args.extend(
            [
                "--no-approve",
                "--no-context-files",
                "--no-skills",
                "--no-prompt-templates",
                "--no-themes",
            ]
            .map(str::to_owned),
        );
        if let Some(ask) = layout.ask_extension {
            args.extend(["-e".into(), ask.to_string_lossy().into_owned()]);
        }
        if let (Some(grant), Some(gate)) = (layout.task_access, layout.permissions_extension) {
            args.extend(["-e".into(), gate.to_string_lossy().into_owned()]);
            if grant.mcp_tools.is_empty() {
                args.push("--no-mcp".into());
            } else {
                args.extend(["-e", "builtin:mcp", "--exclude-tools",
                    "codemode,tool_search,list_mcp_resources,list_mcp_resource_templates,read_mcp_resource"].map(str::to_owned));
            }
            args.extend(["--tools".into(), grant.tools(layout.ask_extension.is_some())]);
        } else {
            args.push("--no-mcp".into());
            if layout.ask_extension.is_some() {
                args.extend(["--tools".into(), "ask_select,ask_input,ask_confirm".into()]);
            } else {
                args.push("--no-tools".into());
            }
        }
        return args;
    }
    args.push("-e".to_string());
    args.push("builtin:mcp".to_string());
    if let Some(path) = layout.tool_image_context_extension {
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.compaction_extension {
        // Includes live status and request projections. Pi keeps its native
        // summarizer unless the human explicitly selects an override.
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.ask_extension {
        // S1/S2 of `agent-question-bridge.md`: the three ask tools exist only
        // because this extension is loaded (`-e` survives `--no-extensions`).
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.permissions_extension {
        // M2 of `permission-modes.md`: the gate. Without this flag the agent's
        // tools run ungated, which is the one failure this feature must make
        // loud instead of silent.
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    if let Some(path) = layout.subagents_extension {
        // H2 of `subagent-helpers.md`: the four delegation tools. Without this
        // flag the agent simply cannot delegate — nothing else breaks, which is
        // why the caller reports a failed materialization instead of failing the
        // start. S3 of `agent-profiles.md`: the caller only passes this when the
        // human opened the gate, so a closed gate means no `run_agent` at all.
        args.push("-e".to_string());
        args.push(path.to_string_lossy().to_string());
    }
    args.push("--append-system-prompt".to_string());
    // S7/S8 of `agent-profiles.md`: with the gate closed this is the identity
    // byte for byte; open, it carries the routing table that tells the model
    // which profile answers which question. A session file left with an
    // unanswered tool call appends one honest note (see below).
    args.push(compose_spawn_prompt(
        layout.delegating,
        session_file,
        layout.data_dir,
    ));
    args
}

/// Exact variable names the engine needs to reach its providers and to run
/// (interpreter lookups, `~`, node modules).
const FORWARDED_ENV_EXACT: &[&str] = &[
    "PATH",
    "HOME",
    // Windows equivalents of the two above; the child would not start without them.
    "USERPROFILE",
    "SYSTEMROOT",
    "NODE_PATH",
    "COLORTERM",
    // pi's agent directory. Without it the child falls back to ~/.pi/agent, which
    // may not be where the user's pi keeps mcp.json, auth.json or models.json —
    // the symptom is an MCP list that answers "no servers configured" while the
    // user's own terminal sees them. Forwarding it also makes sessions and CLI
    // commands read the same configuration the user's pi reads.
    "PI_CODING_AGENT_DIR",
    "OPENAI_API_KEY",
    "CLAUDE_CODE_USE_VERTEX",
    "CLOUD_ML_REGION",
    "GCLOUD_PROJECT",
];

/// Provider families forwarded by prefix, whichever model the workspace uses.
const FORWARDED_ENV_PREFIXES: &[&str] = &["ANTHROPIC_", "GOOGLE_"];

/// Environment allowlist forwarded to pi. The child never inherits the whole
/// parent environment: only what the engine needs to reach its providers.
/// Mirror: Stark `process_manager.rs` `forwarded_env_vars`.
/// Shared with `cli.rs` (S1, S2 of `pi-cli-bridge.md`): the CLI bridge forwards
/// the very same allowlist instead of duplicating it.
pub(crate) fn forwarded_env<I>(vars: I) -> Vec<(String, String)>
where
    I: IntoIterator<Item = (String, String)>,
{
    vars.into_iter()
        .filter(|(name, _)| {
            FORWARDED_ENV_EXACT
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
                || FORWARDED_ENV_PREFIXES
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
        })
        .collect()
}

/// Builds the headless child: piped stdio, no terminal, allowlisted env, own
/// process group on Unix (S1, S5).
pub(super) fn build_command(
    pi_binary: &str,
    session_file: &Path,
    model: SessionModel<'_>,
    cwd: &Path,
    layout: SpawnLayout<'_>,
) -> Command {
    let resolved = crate::pi_runtime::resolve_pi(pi_binary);
    let mut command = Command::new(&resolved.program);
    command.args(&resolved.prefix_args);
    command.args(spawn_args(session_file, model, layout));
    command.current_dir(cwd);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.env_clear();
    for (name, value) in forwarded_env(std::env::vars()) {
        command.env(name, value);
    }
    if let Some(node_path) = resolved.node_path {
        command.env("NODE_PATH", node_path);
    }
    if let Some(agent_dir) = crate::pi_runtime::agent_dir() {
        command.env("PI_CODING_AGENT_DIR", agent_dir);
    }
    if let Some(access) = layout.task_access {
        // The serialized ceiling is immutable for this child. The projection
        // below is re-read by the hook so a profile restriction takes effect.
        if let Ok(snapshot) = serde_json::to_string(access) {
            command.env("NABLA_TASK_ACCESS", snapshot);
        }
    }
    if let Some(dir) = layout.data_dir {
        // L4 of `permission-modes.md`: the gate reads `<data_dir>/permissions.json`
        // on every tool call, so a mode change affects the very next call of a
        // live session. Only the DIRECTORY travels: the mode itself never does,
        // because the environment is fixed at spawn time.
        command.env("NABLA_DATA_DIR", dir);
        if layout.subagents_extension.is_some() && !crate::tasks::is_task_path(session_file) {
            command.env("NABLA_SESSION_AGENTS", crate::agents::session::path(dir, session_file));
        }
        // Sudo's own graphical helper needs the local X display on Linux.
        // Do not export DISPLAY, an inherited SUDO_ASKPASS, or a credential
        // to the headless runtime. Only the approved command sets DISPLAY.
        #[cfg(target_os = "linux")]
        if layout.permissions_extension.is_some() {
            let x11_display = std::env::var("DISPLAY").ok().filter(|display| {
                display.starts_with(':')
                    && display[1..]
                        .bytes()
                        .all(|b| b.is_ascii_digit() || b == b'.')
            });
            if let Some(ref display) = x11_display {
                command.env("NABLA_SUDO_DISPLAY", display);
            }
            let has_wayland = std::env::var("WAYLAND_DISPLAY")
                .ok()
                .is_some_and(|w| !w.trim().is_empty());
            if x11_display.is_some() || has_wayland {
                command.env("NABLA_SUDO_POLKIT", "1");
            }
        }
    }
    if let Some(session_id) = layout.session_id {
        // Per-session drawer attribution: the MCP registration resolves
        // `${NABLA_SESSION_ID}` into the `X-Nabla-Session` header of every tool
        // request, so a background session's tool calls apply to its own drawer.
        command.env("NABLA_SESSION_ID", session_id);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group (pgid == child pid) makes kill(-pid) reach pi
        // AND every descendant it spawned.
        // Mirror: `pi-rpc-manager.ts` `detached: !IS_WINDOWS`.
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // S1: no console window, ever.
        // SAFETY: a documented creation flag, no memory or pointer effects.
        unsafe {
            command.creation_flags(CREATE_NO_WINDOW);
        }
    }
    command
}
