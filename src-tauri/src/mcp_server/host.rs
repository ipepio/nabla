use crate::embed::EmbedError;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::Emitter;

/// One live child webview, as a tool sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveView {
    pub id: String,
    pub url: String,
}

/// The seam between the MCP tools and whatever actually drives a webview.
///
/// A trait, not a direct call, because the dispatcher is the part worth testing:
/// it decides which view a tool acts on, what a tool failure looks like on the
/// wire, and what an unknown method answers. None of those need a webview — or
/// even a window — to be verified.
pub trait WebviewDriver: Send + Sync + 'static {
    /// Every open view, in a stable order.
    fn views(&self) -> Vec<LiveView>;

    /// Asks the app to open the browser pane and waits at most `timeout` for a
    /// view the platform has actually built to exist (`auto-open-pane.md`,
    /// S1/S3/S4). `true` means a view is there and driveable.
    ///
    /// "Built" is the point: the app registers the label before the child webview
    /// exists, and a tool that acted on that reservation reached the platform
    /// too early. Required, not defaulted: a driver that cannot open a pane must
    /// say so, otherwise a tool would report "no view" without ever having asked.
    fn ensure_view(&self, timeout: Duration) -> bool;

    /// Navigates one existing view. The url is validated by the driver, which is
    /// where the `http`/`https`/`about:blank` rule already lives.
    fn navigate(&self, view_id: &str, url: &str) -> Result<(), DriverFailure>;

    /// Runs a script in one existing view and answers what the platform
    /// serialized from it.
    fn eval(&self, view_id: &str, script: &str) -> Result<String, DriverFailure>;
}

pub trait DesktopAccess {
    fn admin_action(&self, _request: crate::privilege::Request) -> Result<(), String> {
        Err("Native authorization unavailable".into())
    }

    /// Notifies the UI to open/focus a Markdown document in the right drawer.
    fn open_document(&self, _path: &str) {}

    /// Fire-and-forget tools only. Terminal requests require the correlated
    /// TerminalAccess handoff instead of an unacknowledged drawer change.
    fn open_tool(&self, _tool: &str, _path: Option<&str>) {}

    /// Path to the Markdown document currently open in Nabla's Document pane.
    fn active_document_path(&self) -> Option<String> {
        None
    }
}

pub trait TerminalAccess {
    fn allow_terminal_write(&self) -> Result<(), String> {
        Err("Terminal writes unavailable".into())
    }

    fn terminal_target(
        &self,
        _intent: crate::shell::target::Intent,
        _asked: Option<&str>,
    ) -> Result<crate::shell::target::Reply, String> {
        Err("Terminal drawer unavailable".into())
    }

    /// Access to the live Terminal PTY registry (`ShellSessions`), if available.
    fn shells(&self) -> Option<crate::shell::ShellSessions> {
        None
    }
}

pub trait MemoryAccess {
    /// Access to the persistent agent memory store (`memory.db`), if available.
    fn memory_store(&self) -> Option<Arc<crate::memory::MemoryStore>> {
        None
    }
}

pub trait AgentPaths {
    /// Access to Nabla's data directory (for `agents.json` subagent profiles).
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Access to Nabla's config directory (for global `skills/*.md`).
    fn config_dir(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// Path to the active Nabla session's JSONL transcript (for `session_context`).
    fn active_session_path(&self) -> Option<std::path::PathBuf> {
        None
    }
}

pub trait WorkspaceAccess {
    /// Registers a newly created git worktree as a Nabla workspace and notifies
    /// the sidebar to refresh.
    fn register_workspace(&self, _path: &str, _name: Option<&str>) {}

    /// Unregisters a removed git worktree workspace from Nabla and notifies
    /// the sidebar to refresh.
    fn unregister_workspace_by_path(&self, _path: &str) {}
}

// Only the dispatcher needs the whole host. A tool handler takes one capability.
pub trait ToolHost:
    WebviewDriver + DesktopAccess + TerminalAccess + MemoryAccess + AgentPaths + WorkspaceAccess
{
}

/// A driver failure, typed so the dispatcher can tell an accident from an answer.
///
/// Flattening both into one string is what used to let a platform detail reach the
/// model as if the app were broken. The split is the dispatcher's whole retry rule:
/// [`DriverFailure::ViewGone`] is the one failure worth one more attempt, because
/// the human may have closed the pane between resolving the view and using it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverFailure {
    /// The view the tool resolved is no longer driveable: the registry lost it, or
    /// its webview did. The driver has already evicted the dead entry.
    ViewGone,
    /// Everything the driver actually answered — a script error, a refused url, a
    /// page that never replied. Rendered to the model verbatim.
    Other(String),
}

impl DriverFailure {
    /// A failure that is an answer, not an accident: nothing to retry.
    pub fn other(message: impl Into<String>) -> DriverFailure {
        DriverFailure::Other(message.into())
    }
}

impl std::fmt::Display for DriverFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // Replaced by the honest no-view message before it reaches the model;
            // readable here so a test or a log line still says what happened.
            DriverFailure::ViewGone => write!(f, "the browser view is no longer open"),
            DriverFailure::Other(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for DriverFailure {}

/// The real driver: the app's own `embed` registry on the main window.
///
/// The adapter is this thin on purpose — the tools call exactly what the UI's
/// commands call, so the agent can never reach a webview the human cannot.
pub struct EmbedDriver {
    app: tauri::AppHandle,
    embeds: crate::embed::EmbedSessions,
    memory: Arc<crate::memory::MemoryStore>,
    shells: crate::shell::ShellSessions,
    data_dir: std::path::PathBuf,
    active_session_path: Arc<Mutex<Option<std::path::PathBuf>>>,
    active_document_path: Arc<Mutex<Option<String>>>,
}

impl EmbedDriver {
    pub fn new(
        app: tauri::AppHandle,
        embeds: crate::embed::EmbedSessions,
        memory: Arc<crate::memory::MemoryStore>,
        shells: crate::shell::ShellSessions,
        data_dir: std::path::PathBuf,
        active_session_path: Arc<Mutex<Option<std::path::PathBuf>>>,
        active_document_path: Arc<Mutex<Option<String>>>,
    ) -> EmbedDriver {
        EmbedDriver {
            app,
            embeds,
            memory,
            shells,
            data_dir,
            active_session_path,
            active_document_path,
        }
    }

    /// What one embed failure means to the dispatcher, and what is corrected
    /// before answering it.
    ///
    /// Two signals, in this order:
    /// 1. the registry, which this app owns: an id it no longer holds is gone by
    ///    definition;
    /// 2. [`missing_webview`], for the orphan the registry cannot see — an entry
    ///    that outlived its webview.
    ///
    /// A `ViewGone` evicts the entry before answering, so the same dead id cannot
    /// be resolved, listed or driven twice. Nothing else is evicted: a script error
    /// or a refused url leaves a perfectly good view in place.
    fn failure(&self, view_id: &str, error: EmbedError) -> DriverFailure {
        if self.embeds.is_ready(view_id) && !missing_webview(&error) {
            return DriverFailure::Other(error.to_string());
        }
        // The registry is the thing being corrected, not the webview: the webview
        // is already gone (that is why we are here), while the entry would keep
        // answering `views()` and keep being resolved by the next tool call.
        debug_line!("evicting missing view {view_id}");
        self.embeds.evict(view_id);
        DriverFailure::ViewGone
    }

    /// Whether a call may run at all: the registry is checked first, before the
    /// platform is asked anything, because it is the primary signal. A reserved
    /// entry is not enough — `mark_ready` is what says the webview exists.
    fn driveable(&self, view_id: &str) -> Result<(), DriverFailure> {
        match self.embeds.is_ready(view_id) {
            true => Ok(()),
            false => Err(DriverFailure::ViewGone),
        }
    }
}

/// Whether the platform said the **webview itself** is missing.
///
/// The registry check in [`EmbedDriver::failure`] is the primary signal and is
/// enough for the common case; this exists because one case is invisible to it: an
/// entry can outlive its webview (a creation that failed halfway through, or a
/// close racing the call), and then `views()` lists `embed-1` while Tauri has no
/// such webview.
///
/// `EmbedError::UnknownView` is this crate's own words for exactly that — the
/// registry had the id, the platform did not. The string is
/// `tauri::Error::WebviewNotFound`'s `Display`, which is what an operation on a
/// vanished webview answers. Both checks are deliberately narrow: a script error
/// or a refused url that happens to mention a webview must stay an answer, never
/// become a retry.
pub(super) fn missing_webview(error: &EmbedError) -> bool {
    match error {
        EmbedError::UnknownView(_) => true,
        EmbedError::Navigate(message) | EmbedError::Eval(message) => {
            message.contains("webview not found")
        }
        _ => false,
    }
}

impl WebviewDriver for EmbedDriver {
    fn views(&self) -> Vec<LiveView> {
        // The READY views: a label reserved for a webview the platform is still
        // building names nothing a tool can drive, and listing it would hand the
        // model an id that answers "no embedded browser" on first use.
        self.embeds
            .ready_views()
            .into_iter()
            .map(|view| LiveView {
                id: view.id,
                url: view.url,
            })
            .collect()
    }

    fn ensure_view(&self, timeout: Duration) -> bool {
        // Ask, then wait, in that order. The app UI owns the geometry (S3): this
        // only says "a tool needs a view", and the pane that opens creates it with
        // the rect it measured. The wait answers on a view the platform has BUILT
        // (see `EmbedSessions::mark_ready`), so the tool that follows cannot reach
        // a label whose webview is still being created. A failed emit is not
        // special-cased: the wait then answers the same way as a pane nobody
        // opened.
        let _ = self.app.emit(crate::embed::NEED_VIEW_EVENT, ());
        let started = Instant::now();
        let opened = self.embeds.wait_for_first_view(timeout);
        let ids: Vec<String> = self.views().into_iter().map(|view| view.id).collect();
        debug_line!(
            "ensure_view asked, answer={opened} after {}ms, ready views={ids:?}",
            started.elapsed().as_millis()
        );
        opened
    }

    fn navigate(&self, view_id: &str, url: &str) -> Result<(), DriverFailure> {
        self.driveable(view_id)?;
        self.embeds
            .navigate(&self.app, view_id, url)
            .map_err(|error| self.failure(view_id, error))
    }

    fn eval(&self, view_id: &str, script: &str) -> Result<String, DriverFailure> {
        self.driveable(view_id)?;
        self.embeds
            .eval(&self.app, view_id, script)
            .map_err(|error| self.failure(view_id, error))
    }
}

impl DesktopAccess for EmbedDriver {
    fn admin_action(&self, request: crate::privilege::Request) -> Result<(), String> {
        crate::privilege::execute(&self.app, request)
    }

    fn open_document(&self, path: &str) {
        if let Ok(mut guard) = self.active_document_path.lock() {
            *guard = Some(path.to_string());
        }
        let _ = self.app.emit("doc-open", json!({ "path": path }));
    }

    fn open_tool(&self, tool: &str, path: Option<&str>) {
        let _ = self
            .app
            .emit("drawer-open-tool", json!({ "tool": tool, "path": path }));
    }

    fn active_document_path(&self) -> Option<String> {
        self.active_document_path
            .lock()
            .ok()
            .and_then(|g| g.clone())
    }
}

impl TerminalAccess for EmbedDriver {
    fn allow_terminal_write(&self) -> Result<(), String> {
        let state = tauri::Manager::try_state::<crate::commands::AppState>(&self.app)
            .ok_or("App is not ready")?;
        let mode = crate::commands::effective_permission_mode(&state.config_dir, &state.data_dir)?;
        match mode.as_str() {
            "write" | "yolo" => Ok(()),
            _ => Err("Terminal writes are disabled in read mode.".into()),
        }
    }

    fn terminal_target(
        &self,
        intent: crate::shell::target::Intent,
        asked: Option<&str>,
    ) -> Result<crate::shell::target::Reply, String> {
        self.shells.targets.resolve(
            intent,
            asked,
            |request| self.app.emit_to("main", "terminal-target", request).is_ok(),
            Duration::from_secs(8),
        )
    }

    fn shells(&self) -> Option<crate::shell::ShellSessions> {
        Some(self.shells.clone())
    }
}

impl MemoryAccess for EmbedDriver {
    fn memory_store(&self) -> Option<Arc<crate::memory::MemoryStore>> {
        Some(Arc::clone(&self.memory))
    }
}

impl AgentPaths for EmbedDriver {
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        Some(self.data_dir.clone())
    }

    fn config_dir(&self) -> Option<std::path::PathBuf> {
        let state = tauri::Manager::state::<crate::commands::AppState>(&self.app);
        Some(state.config_dir.clone())
    }

    fn active_session_path(&self) -> Option<std::path::PathBuf> {
        self.active_session_path.lock().ok().and_then(|g| g.clone())
    }
}

impl WorkspaceAccess for EmbedDriver {
    fn register_workspace(&self, path: &str, name: Option<&str>) {
        let state = tauri::Manager::state::<crate::commands::AppState>(&self.app);
        let _ = state.store.add_workspace(path, name);
        let _ = self.app.emit("workspaces-changed", json!({ "path": path }));
    }

    fn unregister_workspace_by_path(&self, path: &str) {
        let state = tauri::Manager::state::<crate::commands::AppState>(&self.app);
        if let Ok(list) = state.store.list_workspaces()
            && let Some(ws) = list.into_iter().find(|w| w.path == path)
        {
            let _ = state.store.remove_workspace(ws.id);
        }
        let _ = self
            .app
            .emit("workspaces-changed", json!({ "removedPath": path }));
    }
}

impl ToolHost for EmbedDriver {}
