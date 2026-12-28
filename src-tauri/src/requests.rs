//! In-memory index of unanswered RPC dialogs across all workspaces. A native
//! notification holds an opaque navigation ticket, never an approval or a path.
use crate::rpc::{AgentEvent, RuntimeStatus};
use std::sync::{Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::{Action, ActionType, NotificationExt, PermissionState};

const REVIEW: &str = "nabla-review";
const EXTRA: &str = "nablaRequest";

#[derive(Clone)]
pub(crate) struct Entry {
    pub ticket: String,
    pub session: i64,
    pub request: String,
    pub question: AgentEvent,
}

#[derive(Default)]
pub(crate) struct Index {
    pending: Vec<Entry>,
    next: u64,
    destination: Option<String>,
}

impl Index {
    fn insert(&mut self, session: i64, question: &AgentEvent) -> Option<String> {
        let AgentEvent::ExtensionUiRequest { id, .. } = question else {
            return None;
        };
        if id.is_empty()
            || self
                .pending
                .iter()
                .any(|e| e.session == session && e.request == *id)
        {
            return None;
        }
        self.next += 1;
        let ticket = self.next.to_string();
        self.pending.push(Entry {
            ticket: ticket.clone(),
            session,
            request: id.clone(),
            question: question.clone(),
        });
        Some(ticket)
    }

    fn remove(&mut self, session: i64, request: Option<&str>) -> bool {
        let before = self.pending.len();
        self.pending
            .retain(|e| e.session != session || request.is_some_and(|id| id != e.request));
        self.pending.len() != before
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.pending.clone()
    }

    pub fn lookup(&self, ticket: &str) -> Option<&Entry> {
        self.pending.iter().find(|e| e.ticket == ticket)
    }

    fn review(&mut self, ticket: Option<&str>) {
        self.destination = Some(ticket.unwrap_or_default().into());
    }

    /// Empty ticket means the general inbox. A stale click must never follow
    /// another request, even one issued by the same session a moment later.
    pub fn take_review(&mut self) -> Option<String> {
        let key = self.destination.take()?;
        Some(
            self.lookup(&key)
                .map(|e| e.ticket.clone())
                .unwrap_or_default(),
        )
    }
}

#[derive(Default)]
pub(crate) struct Inbox(Mutex<Index>);

impl Inbox {
    pub fn lock(&self) -> MutexGuard<'_, Index> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(crate) fn observe(app: &AppHandle, key: &str, event: &AgentEvent) {
    match event {
        AgentEvent::ExtensionUiRequest { .. } => {
            let Ok(id) = key.parse::<i64>() else { return };
            let Some(ticket) = app.state::<Inbox>().lock().insert(id, event) else {
                return;
            };
            changed(app);
            let handle = app.clone();
            // Avoid querying native focus or reading settings on a Pi pipe reader.
            tauri::async_runtime::spawn_blocking(move || notify(&handle, ticket));
        }
        AgentEvent::ProcessExit { .. }
        | AgentEvent::AgentEnd { .. }
        | AgentEvent::ProcessStatus {
            status: RuntimeStatus::Crashed | RuntimeStatus::Stopped,
            ..
        } => {
            if let Ok(id) = key.parse() {
                app.state::<crate::privilege::chat::Pending>().cancel(id);
                settle(app, id, None);
            }
        }
        _ => {}
    }
}

pub(crate) fn settle(app: &AppHandle, session: i64, request: Option<&str>) {
    if app.state::<Inbox>().lock().remove(session, request) {
        changed(app);
    }
}

fn changed(app: &AppHandle) {
    let _ = app.emit_to("main", "requests-changed", ());
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let count = handle.state::<Inbox>().lock().pending.len();
        crate::tasks::desktop::pending(&handle, count);
    });
}

pub(crate) fn present(app: &AppHandle, ticket: Option<&str>) {
    app.state::<Inbox>().lock().review(ticket);
    crate::tasks::desktop::present_main(app);
    let _ = app.emit_to("main", "review-request", ());
}

fn review_ticket<'a>(action: &str, ticket: Option<&'a str>) -> Option<&'a str> {
    match action {
        "tap" | REVIEW => ticket.filter(|s| !s.is_empty()),
        _ => None,
    }
}

pub(crate) fn install(app: &AppHandle) {
    app.manage(Inbox::default());
    let handle = app.clone();
    let notifier = app.notification();
    if let Err(e) = notifier.on_action(move |event| {
        let key = event
            .notification()
            .and_then(|n| n.extra().get(EXTRA))
            .and_then(|v| v.as_str());
        if let Some(ticket) = review_ticket(event.action_id(), key) {
            present(&handle, Some(ticket));
        }
    }) {
        eprintln!("Notification activation is unavailable: {e}");
    }
    let kinds = [
        ("request-en", "Review request"),
        ("request-es", "Revisar solicitud"),
    ];
    let types = kinds
        .into_iter()
        .map(|(id, title)| {
            ActionType::builder(id)
                .actions(vec![Action::builder(REVIEW, title).build()])
                .build()
        })
        .collect();
    if let Err(e) = notifier.register_action_types(types) {
        eprintln!("Notification buttons unavailable: {e}");
    }
}

fn notify(app: &AppHandle, ticket: String) {
    let Some(window) = app.get_window("main") else {
        return;
    };
    if window.is_visible().unwrap_or(true)
        && !window.is_minimized().unwrap_or(false)
        && window.is_focused().unwrap_or(true)
    {
        return;
    }
    let state = app.state::<crate::commands::AppState>();
    let Ok(prefs) = crate::settings::load(&crate::commands::settings_file(&state.config_dir))
    else {
        return;
    };
    if !prefs.notifications.enabled || !prefs.notifications.on_question {
        return;
    }
    let notifier = app.notification();
    if !matches!(notifier.permission_state(), Ok(PermissionState::Granted)) {
        return;
    }
    let Some(entry) = app.state::<Inbox>().lock().lookup(&ticket).cloned() else {
        return;
    };
    let permission = matches!(entry.question, AgentEvent::ExtensionUiRequest { ref method, .. } if method == "confirm" || method == "local_admin");
    let es = prefs.language.starts_with("es");
    let body = match (es, permission) {
        (true, true) => "Una sesión necesita tu autorización.",
        (true, false) => "Una sesión necesita tu respuesta.",
        (false, true) => "A session needs your approval.",
        (false, false) => "A session needs your answer.",
    };
    let _ = notifier
        .builder()
        .title("Nabla")
        .body(body)
        .action_type_id(if es { "request-es" } else { "request-en" })
        .extra(EXTRA, ticket)
        .show();
}

#[cfg(test)]
mod tests;
