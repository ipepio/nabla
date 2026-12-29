// Command layer: the only seam between the webview and Rust (S4).
// Rule: "Vue never talks to pi directly" — every read or write crosses this
// module, which reads and writes the store/settings owned by the app. Payloads
// are camelCase so the TS contracts (T6) can mirror them field by field.

use crate::cli::{CliSessions, CliSink};
use crate::mcp_server::RegistrationGate;
use crate::process::ProcessManager;
use crate::shell::{ShellSessions, ShellSink};
use crate::store::Store;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// State shared with every command: the SQLite store (app-owned state), the
/// config directory where settings.json lives (human-owned preferences, S2), the
/// app data directory that holds the pi-owned session files (S7), and the pi
/// process supervisor (S1, S3).
pub struct AppState {
    pub store: Store,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    /// Nabla's isolated pi agent directory (`<data_dir>/pi-agent`), forwarded
    /// via `PI_CODING_AGENT_DIR` so Nabla never shares `~/.pi/agent/`.
    pub pi_agent_dir: PathBuf,
    /// User home directory resolved once at startup by Tauri's path resolver.
    pub home_dir: PathBuf,
    pub runtime: ProcessManager,
    /// Supervisor for ACP (Agent Client Protocol) CLIs (Antigravity, Claude Code, Gemini CLI).
    pub acp: crate::acp::AcpManager,
    /// Path to the currently active Nabla session JSONL (read by `session_context` MCP tool).
    pub active_session_path: Arc<Mutex<Option<PathBuf>>>,
    /// Markdown document currently open per drawer session (read by the
    /// `get_open_document` MCP tool for the calling session). The empty key is
    /// the fallback for an unattributed call or a workspace-scoped drawer.
    pub active_document_path: Arc<Mutex<std::collections::HashMap<String, String>>>,
    /// S1/S3 of `pi-cli-bridge.md`: the allowlisted bridge to the `pi` command
    /// line and the registry of interactive sessions it started.
    pub cli: CliSessions,
    /// Emitter of the `pi-cli` event. The registry receives the sink per call,
    /// so nothing below this layer decides how an event reaches the webview.
    pub cli_sink: CliSink,
    /// S2 of `tool-drawer-and-mcp.md` (F2): the workspace terminals, one pty per
    /// tab, and the sink their `shell-output` events leave through.
    pub shells: ShellSessions,
    pub shell_sink: ShellSink,
    /// The embedded browser: one child webview per view, added to the main
    /// window, plus the last url each one reported. Tauri owns the webviews;
    /// this registry is the handle the commands address.
    pub embeds: crate::embed::EmbedSessions,
    /// `webview-control.md` T1: the local MCP server the agent connects to in
    /// order to drive those views, and the token of this run. `None` when the
    /// port could not be bound — the app works the same, only without agent
    /// control of the browser.
    pub mcp_endpoint: Option<crate::mcp_server::Endpoint>,
    /// S4 of `webview-control.md`: whether this run's endpoint reached pi's
    /// `mcp.json`, and the latch a session start waits on before spawning pi.
    ///
    /// pi reads that file once, when it starts (L8), so a session spawned before
    /// the registration lands inherits a config without `nabla-browser` and keeps
    /// it for its whole life. The gate is what makes that window impossible, and
    /// it keeps the outcome afterwards instead of swallowing it.
    pub mcp_registration: Arc<RegistrationGate>,
    /// The in-flight command probes, one per workspace: the guard that keeps a
    /// workspace from ever owning two probe children at once. Per app instance,
    /// never a process-wide static, so two stores can never share a slot.
    pub probes: Arc<CommandProbes>,
    /// Dedicated persistent agent memory store (`<data_dir>/memory.db`).
    pub memory: Arc<crate::memory::MemoryStore>,
    /// In-flight local voice model/voice downloads.
    pub voice_downloads: Arc<crate::voice::VoiceDownloadManager>,
    /// Emitter for `voice-download-progress` events.
    pub voice_download_sink: crate::voice::DownloadSink,
    /// Lazy-loaded local CPU Moonshine STT engine.
    pub voice_stt: Arc<crate::voice::VoiceSttEngine>,
    /// Lazy-loaded local CPU Kokoro TTS engine.
    pub voice_tts: Arc<crate::voice::VoiceTtsEngine>,
    /// Native cross-platform microphone recorder (`cpal`).
    pub voice_recorder: Arc<crate::voice::VoiceRecorderState>,
}

// Errors cross the bridge as plain strings for now: StoreError and SettingsError
// are mapped through Display. Typed error payloads, with a matching TS contract,
// arrive together with the runtime feature; nothing here freezes an error shape.
fn display_err<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

/// A mutex whose lock is taken even when the guard was poisoned: the state
/// behind these locks is replaced wholesale, so a poison flag left by an
/// unrelated panic must not turn every later caller into a failure.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Path of the user-editable preferences file inside a config directory.
/// `pub(crate)` because the setup hook resolves it once at boot to project the
/// permission mode for the loaded pi extension (`permission-modes.md`, L4).
pub(crate) fn settings_file(config_dir: &Path) -> PathBuf {
    config_dir.join("settings.json")
}

/// Path of the user-editable preferences file inside the app config directory.
fn settings_path(state: &AppState) -> PathBuf {
    settings_file(&state.config_dir)
}

pub(crate) mod context;
pub(crate) mod history;
pub(crate) mod transcript_tail;
pub use transcript_tail::*;

// Domain adapters. The facade keeps the existing Tauri command and macro paths.
mod acp;
mod browser;
mod cli_bridge;
mod composer;
mod desktop;
mod documents;
mod files;
pub(crate) mod forks;
mod lifecycle;
mod mcp_config;
mod memory;
mod model_switch;
mod open;
mod preferences;
mod preview;
mod probes;
mod prompts;
mod recall;
mod remote;
pub use remote::*;
pub(crate) mod requests;
pub(crate) mod tasks;
pub(crate) use recall::clear_stale_recall;
mod providers_api;
pub(crate) mod session_agents;
mod session_index;
mod session_info;
mod skills;
mod subagents;
mod suggestions;
mod terminal;
mod transcript;
mod usage;
mod voice;
mod workspaces;
mod worktrees;

pub use acp::*;
pub use browser::*;
pub use cli_bridge::*;
pub use composer::*;
pub use desktop::*;
pub use documents::*;
pub use files::*;
pub use lifecycle::*;
pub use mcp_config::*;
pub use memory::*;
pub use model_switch::*;
pub use open::*;
pub use preferences::*;
pub use preview::*;
pub use probes::*;
pub use prompts::*;
pub use providers_api::*;
pub use session_index::*;
pub use session_info::*;
pub use skills::*;
pub use subagents::*;
pub use suggestions::*;
pub use terminal::*;
pub use transcript::*;
pub use usage::*;
pub use voice::*;
pub use workspaces::*;
pub use worktrees::*;

#[cfg(test)]
mod tests;
