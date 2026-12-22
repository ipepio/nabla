//! Opt-in Phase 4 desktop background operation for Tasks (G09).
//! Closing the main window hides only when residence is opted in and a native
//! tray icon exists; Quit always exits through the host's existing shutdown.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent, Wry};

use super::login;
use crate::commands::AppState;

const PREFS_FILE: &str = "task-desktop.json";
const TRAY_ID: &str = "nabla-tasks-tray";
const ID_SHOW: &str = "task-desktop-show";
const ID_NEXT: &str = "task-desktop-next";
const ID_WAITING: &str = "task-desktop-waiting";
const ID_PAUSE: &str = "task-desktop-pause";
const ID_QUIT: &str = "task-desktop-quit";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesktopPrefs {
    #[serde(default)]
    pub resident: bool,
    #[serde(default)]
    pub login: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDesktop {
    pub resident: bool,
    pub login: bool,
    pub login_supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrayLabels {
    pub next: String,
    pub waiting: String,
    pub pause: &'static str,
    pub tooltip: String,
}

#[derive(Clone)]
struct TrayItems {
    next: MenuItem<Wry>,
    waiting: MenuItem<Wry>,
    pause: MenuItem<Wry>,
}

#[derive(Default)]
struct RuntimeInner {
    resident: bool,
    exiting: bool,
    next_unix: Option<i64>,
    waiting: usize,
    tray: Option<TrayItems>,
}

#[derive(Default)]
struct DesktopRuntime {
    inner: Mutex<RuntimeInner>,
    op_lock: Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) fn should_hide_on_close(
    resident_opt_in: bool,
    tray_active: bool,
    exiting: bool,
) -> bool {
    resident_opt_in && tray_active && !exiting
}

pub(crate) fn resolve_effective_state(
    prefs: DesktopPrefs,
    tray_active: bool,
    login_supported: bool,
    login_installed: bool,
) -> TaskDesktop {
    TaskDesktop {
        resident: prefs.resident && tray_active,
        login: login_supported && prefs.login && login_installed,
        login_supported,
    }
}

pub(crate) fn load_prefs(config_dir: &Path) -> Result<DesktopPrefs, String> {
    match fs::read_to_string(config_dir.join(PREFS_FILE)) {
        Ok(raw) => serde_json::from_str(&raw)
            .map_err(|e| format!("Failed to parse task desktop prefs: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(DesktopPrefs::default()),
        Err(e) => Err(format!("Failed to read task desktop prefs: {e}")),
    }
}

pub(crate) fn save_prefs(config_dir: &Path, prefs: DesktopPrefs) -> Result<(), String> {
    let body = serde_json::to_string_pretty(&prefs)
        .map_err(|e| format!("Failed to encode task desktop prefs: {e}"))?;
    crate::settings::write_atomic(&config_dir.join(PREFS_FILE), &body)
        .map_err(|e| format!("Failed to save task desktop prefs: {e}"))
}

pub(crate) fn tray_labels(
    next: Option<i64>,
    now_unix: i64,
    waiting: usize,
    paused: bool,
) -> TrayLabels {
    let next_label = if paused {
        "Next task: Paused".into()
    } else if let Some(ts) = next {
        match ts.saturating_sub(now_unix) {
            ..=0 => "Next task: Due now".into(),
            1..=59 => "Next task: in <1m".into(),
            d @ 60..=3_599 => format!("Next task: in {}m", d / 60),
            d @ 3_600..=86_399 => match (d / 3_600, (d % 3_600) / 60) {
                (h, 0) => format!("Next task: in {h}h"),
                (h, m) => format!("Next task: in {h}h {m}m"),
            },
            d => match (d / 86_400, (d % 86_400) / 3_600) {
                (days, 0) => format!("Next task: in {days}d"),
                (days, h) => format!("Next task: in {days}d {h}h"),
            },
        }
    } else {
        "Next task: None".into()
    };
    TrayLabels {
        next: next_label,
        waiting: if waiting == 0 {
            "Pending questions: None".into()
        } else {
            format!("Pending questions: {waiting}")
        },
        pause: if paused {
            "Resume schedules"
        } else {
            "Pause schedules"
        },
        tooltip: match (waiting, paused) {
            (1, _) => "Nabla — 1 pending question".into(),
            (n, _) if n > 1 => format!("Nabla — {n} pending questions"),
            (0, true) => "Nabla — Schedules paused".into(),
            _ => "Nabla".into(),
        },
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn service_suspended(app: &AppHandle) -> bool {
    app.try_state::<super::Service>()
        .and_then(|svc| svc.inner().as_ref().ok().and_then(|h| h.suspended().ok()))
        .unwrap_or(false)
}

pub(crate) fn present_main(app: &AppHandle) {
    let Some(window) = app.get_window("main") else {
        return;
    };
    #[cfg(target_os = "linux")]
    {
        // Present only the GTK toplevel so hidden embedded browser children stay hidden.
        use gtk::prelude::GtkWindowExt;
        let _ = app.run_on_main_thread(move || {
            if let Ok(shell) = window.gtk_window() {
                shell.present();
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(target_os = "macos")]
        let _ = app.show();
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn refresh_tray(app: &AppHandle) {
    let Some(runtime) = app.try_state::<DesktopRuntime>() else {
        return;
    };
    let (items, next, waiting) = {
        let inner = lock(&runtime.inner);
        let Some(items) = inner.tray.clone() else {
            return;
        };
        (items, inner.next_unix, inner.waiting)
    };
    let labels = tray_labels(next, now_unix(), waiting, service_suspended(app));
    let _ = items.next.set_text(labels.next);
    let _ = items.waiting.set_text(labels.waiting);
    let _ = items.waiting.set_enabled(waiting > 0);
    let _ = items.pause.set_text(labels.pause);
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(labels.tooltip));
    }
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    match id {
        ID_SHOW => present_main(app),
        ID_WAITING => crate::requests::present(app, None),
        ID_PAUSE => {
            if let Some(svc) = app.try_state::<super::Service>()
                && let Ok(host) = svc.inner().as_ref()
            {
                match host.suspended() {
                    Ok(cur) => {
                        if let Err(err) = host.suspend(!cur) {
                            eprintln!("tasks desktop: failed to toggle schedule pause: {err}");
                        }
                    }
                    Err(err) => eprintln!("tasks desktop: failed to read schedule pause: {err}"),
                }
            }
            refresh_tray(app);
        }
        ID_QUIT => {
            if let Some(rt) = app.try_state::<DesktopRuntime>() {
                lock(&rt.inner).exiting = true;
            }
            app.exit(0);
        }
        _ => {}
    }
}

fn build_tray(app: &AppHandle, next: Option<i64>, waiting: usize) -> Result<TrayItems, String> {
    let labels = tray_labels(next, now_unix(), waiting, service_suspended(app));
    let item = |id, text: &str, enabled| {
        MenuItem::with_id(app, id, text, enabled, None::<&str>).map_err(|e| e.to_string())
    };
    let show = item(ID_SHOW, "Show Nabla", true)?;
    let s1 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let next_item = item(ID_NEXT, &labels.next, false)?;
    let waiting_item = item(ID_WAITING, &labels.waiting, waiting > 0)?;
    let s2 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let pause_item = item(ID_PAUSE, labels.pause, true)?;
    let s3 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let quit = item(ID_QUIT, "Quit Nabla", true)?;
    let menu = Menu::with_items(
        app,
        &[
            &show,
            &s1,
            &next_item,
            &waiting_item,
            &s2,
            &pause_item,
            &s3,
            &quit,
        ],
    )
    .map_err(|e| e.to_string())?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(labels.tooltip)
        .on_menu_event(|app, event| handle_menu_event(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                present_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.to_owned());
    }
    builder.build(app).map_err(|e| e.to_string())?;
    Ok(TrayItems {
        next: next_item,
        waiting: waiting_item,
        pause: pause_item,
    })
}

fn remove_tray(app: &AppHandle) {
    if let Some(tray) = app.remove_tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(false);
    }
}

/// Installs close-to-tray wiring on the existing main window after `AppState`
/// and `crate::tasks::Service` are managed. Never creates a new window and
/// avoids touching the native tray unless the user opted in.
pub(crate) fn install(app: &AppHandle) {
    if app.try_state::<DesktopRuntime>().is_some() {
        return;
    }
    let prefs = load_prefs(&app.state::<AppState>().config_dir).unwrap_or_else(|err| {
        eprintln!("tasks desktop: failed to load preferences, using defaults: {err}");
        DesktopPrefs::default()
    });
    app.manage(DesktopRuntime::default());

    if let Some(window) = app.get_window("main") {
        let (handle, win) = (app.clone(), window.clone());
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && let Some(rt) = handle.try_state::<DesktopRuntime>()
            {
                let hide = {
                    let inner = lock(&rt.inner);
                    should_hide_on_close(inner.resident, inner.tray.is_some(), inner.exiting)
                };
                if hide {
                    api.prevent_close();
                    let _ = win.hide();
                }
            }
        });
    }

    if prefs.resident {
        match build_tray(app, None, 0) {
            Ok(items) => {
                let runtime = app.state::<DesktopRuntime>();
                let mut inner = lock(&runtime.inner);
                inner.resident = true;
                inner.tray = Some(items);
            }
            Err(err) => {
                eprintln!("tasks desktop: tray unavailable at startup, hiding disabled: {err}")
            }
        }
    }
}

/// Updates cached status and refreshes tray labels when tray residence is active.
pub(crate) fn update(app: &AppHandle, next: Option<i64>) {
    let Some(runtime) = app.try_state::<DesktopRuntime>() else {
        return;
    };
    lock(&runtime.inner).next_unix = next;
    refresh_tray(app);
}

/// The tray count includes normal chats and ACP sessions, not just Task runs.
pub(crate) fn pending(app: &AppHandle, count: usize) {
    let Some(runtime) = app.try_state::<DesktopRuntime>() else {
        return;
    };
    lock(&runtime.inner).waiting = count;
    refresh_tray(app);
}

pub(crate) fn get_task_desktop(app: AppHandle) -> Result<TaskDesktop, String> {
    let state = app.state::<AppState>();
    let prefs = load_prefs(&state.config_dir)?;
    let tray_active = app
        .try_state::<DesktopRuntime>()
        .map(|rt| lock(&rt.inner).tray.is_some())
        .unwrap_or(false);
    Ok(resolve_effective_state(
        prefs,
        tray_active,
        login::is_supported(),
        login::is_installed(&state.data_dir),
    ))
}

pub(crate) fn set_task_desktop(
    app: AppHandle,
    resident: bool,
    login: bool,
) -> Result<TaskDesktop, String> {
    let login_supported = login::is_supported();
    if login && !login_supported {
        return Err(login::UNSUPPORTED_MSG.into());
    }
    let runtime = app
        .try_state::<DesktopRuntime>()
        .ok_or("Task desktop controller is not initialized.")?;
    let _op = lock(&runtime.op_lock);
    let state = app.state::<AppState>();
    let prev_prefs = load_prefs(&state.config_dir).unwrap_or_default();
    let prev_login = login::is_installed(&state.data_dir);
    let (had_tray, next_unix, waiting) = {
        let inner = lock(&runtime.inner);
        (inner.tray.is_some(), inner.next_unix, inner.waiting)
    };

    let new_items = if resident && !had_tray {
        Some(
            build_tray(&app, next_unix, waiting)
                .map_err(|e| format!("System tray is unavailable: {e}"))?,
        )
    } else {
        None
    };

    if login_supported
        && (login != prev_login || login != prev_prefs.login)
        && let Err(err) = login::apply(&state.data_dir, login)
    {
        if new_items.is_some() {
            remove_tray(&app);
        }
        return Err(err);
    }

    if let Err(err) = save_prefs(&state.config_dir, DesktopPrefs { resident, login }) {
        if new_items.is_some() {
            remove_tray(&app);
        }
        if login_supported && login != prev_login {
            let _ = login::apply(&state.data_dir, prev_login);
        }
        return Err(err);
    }

    {
        let mut inner = lock(&runtime.inner);
        inner.resident = resident;
        if resident {
            if let Some(items) = new_items {
                inner.tray = Some(items);
            }
        } else {
            inner.tray = None;
        }
    }
    if resident {
        refresh_tray(&app);
    } else if had_tray {
        remove_tray(&app);
    }
    Ok(TaskDesktop {
        resident,
        login,
        login_supported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = getrandom::u64().unwrap();
            let path = std::env::temp_dir().join(format!("nabla-task-desktop-{tag}-{id:x}"));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn hide_on_close_policy_requires_opt_in_active_tray_and_no_exit() {
        assert!(!should_hide_on_close(false, false, false));
        assert!(!should_hide_on_close(false, true, false));
        assert!(!should_hide_on_close(true, false, false));
        assert!(should_hide_on_close(true, true, false));
        assert!(!should_hide_on_close(true, true, true));
        assert!(!should_hide_on_close(false, false, true));
    }

    #[test]
    fn effective_state_honors_defaults_tray_failures_and_platform_support() {
        assert_eq!(
            resolve_effective_state(DesktopPrefs::default(), false, true, false),
            TaskDesktop {
                resident: false,
                login: false,
                login_supported: true
            }
        );
        assert_eq!(
            resolve_effective_state(
                DesktopPrefs {
                    resident: true,
                    login: true
                },
                false,
                true,
                true
            ),
            TaskDesktop {
                resident: false,
                login: true,
                login_supported: true
            }
        );
        assert_eq!(
            resolve_effective_state(
                DesktopPrefs {
                    resident: true,
                    login: true
                },
                true,
                false,
                true
            ),
            TaskDesktop {
                resident: true,
                login: false,
                login_supported: false
            }
        );
        assert_eq!(
            resolve_effective_state(
                DesktopPrefs {
                    resident: false,
                    login: true
                },
                false,
                true,
                false
            ),
            TaskDesktop {
                resident: false,
                login: false,
                login_supported: true
            }
        );
    }

    #[test]
    fn prefs_round_trip_atomically_and_tolerate_unknown_fields() {
        let dir = TempDir::new("prefs");
        assert_eq!(load_prefs(&dir.0).unwrap(), DesktopPrefs::default());

        let saved = DesktopPrefs {
            resident: true,
            login: false,
        };
        save_prefs(&dir.0, saved).unwrap();
        assert_eq!(load_prefs(&dir.0).unwrap(), saved);
        assert!(!dir.0.join(PREFS_FILE).with_extension("json.tmp").exists());

        fs::write(
            dir.0.join(PREFS_FILE),
            r#"{"resident":true,"login":true,"futureFlag":42}"#,
        )
        .unwrap();
        assert_eq!(
            load_prefs(&dir.0).unwrap(),
            DesktopPrefs {
                resident: true,
                login: true
            }
        );

        fs::write(dir.0.join(PREFS_FILE), "not-json").unwrap();
        assert!(load_prefs(&dir.0).is_err());
    }

    #[test]
    fn task_desktop_dto_serializes_camel_case() {
        let value = serde_json::to_value(TaskDesktop {
            resident: true,
            login: false,
            login_supported: true,
        })
        .unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "resident": true, "login": false, "loginSupported": true })
        );
    }

    #[test]
    fn tray_labels_reflect_schedule_pause_and_question_states() {
        let now = 1_700_000_000;
        let paused = tray_labels(Some(now + 120), now, 0, true);
        assert_eq!(paused.next, "Next task: Paused");
        assert_eq!(paused.waiting, "Pending questions: None");
        assert_eq!(paused.pause, "Resume schedules");
        assert_eq!(paused.tooltip, "Nabla — Schedules paused");

        assert_eq!(tray_labels(None, now, 0, false).next, "Next task: None");
        assert_eq!(
            tray_labels(Some(now), now, 0, false).next,
            "Next task: Due now"
        );
        assert_eq!(
            tray_labels(Some(now + 45), now, 0, false).next,
            "Next task: in <1m"
        );
        assert_eq!(
            tray_labels(Some(now + 300), now, 0, false).next,
            "Next task: in 5m"
        );
        assert_eq!(
            tray_labels(Some(now + 7_200), now, 0, false).next,
            "Next task: in 2h"
        );
        assert_eq!(
            tray_labels(Some(now + 8_100), now, 0, false).next,
            "Next task: in 2h 15m"
        );
        assert_eq!(
            tray_labels(Some(now + 90_000), now, 0, false).next,
            "Next task: in 1d 1h"
        );

        let one_q = tray_labels(None, now, 1, false);
        assert_eq!(one_q.waiting, "Pending questions: 1");
        assert_eq!(one_q.tooltip, "Nabla — 1 pending question");
        assert_eq!(one_q.pause, "Pause schedules");

        let many_q = tray_labels(None, now, 3, true);
        assert_eq!(many_q.waiting, "Pending questions: 3");
        assert_eq!(many_q.tooltip, "Nabla — 3 pending questions");
    }
}
