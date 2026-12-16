//! Native, one-operation consent. Neither the model nor a webview can supply a
//! command line, package path, environment or password. Called off the UI thread.
use crate::commands::{AppState, effective_permission_mode};
use serde::Deserialize;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

#[cfg(target_os = "linux")]
pub(crate) mod appearance;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    action: Action,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Action {
    InstallFfmpeg,
    InstallPdftotext,
    FlushDns,
}

struct Plan {
    description: String,
    command: Command,
}

fn command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir("/")
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

#[cfg(any(target_os = "linux", test))]
fn polkit(program: &'static str, args: &[&str]) -> Plan {
    let mut cmd = command("/usr/bin/pkexec");
    cmd.args(["--disable-internal-agent", program]).args(args);
    Plan {
        description: format!("{program} {}", args.join(" ")),
        command: cmd,
    }
}

#[cfg(any(target_os = "linux", test))]
fn linux_plan(action: Action, distro: &str) -> Result<Plan, String> {
    let ffmpeg = match action {
        Action::FlushDns => return Ok(polkit("/usr/bin/resolvectl", &["flush-caches"])),
        Action::InstallFfmpeg => true,
        Action::InstallPdftotext => false,
    };
    let package = if ffmpeg { "ffmpeg" } else { "poppler-utils" };
    match distro {
        "arch" | "manjaro" | "endeavouros" => Ok(polkit(
            "/usr/bin/pacman",
            &[
                "-S",
                "--needed",
                "--noconfirm",
                if ffmpeg { "ffmpeg" } else { "poppler" },
            ],
        )),
        "debian" | "ubuntu" | "linuxmint" => Ok(polkit(
            "/usr/bin/apt-get",
            &["install", "--no-remove", "-y", package],
        )),
        "fedora" => Ok(polkit(
            "/usr/bin/dnf",
            &[
                "install",
                "-y",
                if ffmpeg { "ffmpeg-free" } else { package },
            ],
        )),
        _ => Err("Unsupported package manager; no operation was started.".into()),
    }
}

#[cfg(any(target_os = "macos", test))]
fn mac_plan(action: Action) -> Result<Plan, String> {
    if !matches!(action, Action::FlushDns) {
        return Err("Installing these packages as root is not supported on macOS.".into());
    }
    let mut cmd = command("/usr/bin/osascript");
    cmd.args(["-e", r#"do shell script "/usr/bin/dscacheutil -flushcache && /usr/bin/killall -HUP mDNSResponder" with administrator privileges"#]);
    Ok(Plan {
        description: "/usr/bin/dscacheutil -flushcache && /usr/bin/killall -HUP mDNSResponder"
            .into(),
        command: cmd,
    })
}

fn plan(action: Action) -> Result<Plan, String> {
    #[cfg(target_os = "linux")]
    {
        let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let id = os.lines().find_map(|s| s.strip_prefix("ID=")).unwrap_or("");
        linux_plan(action, id.trim_matches('"'))
    }
    #[cfg(target_os = "macos")]
    {
        mac_plan(action)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = action;
        Err("Native authorization is not supported on this OS.".into())
    }
}

fn permitted(app: &AppHandle) -> Result<(), String> {
    let state = app.try_state::<AppState>().ok_or("App is not ready")?;
    match effective_permission_mode(&state.config_dir, &state.data_dir)?.as_str() {
        "write" | "yolo" => Ok(()),
        _ => Err("Administrative actions are disabled in read mode.".into()),
    }
}

fn confirm(app: &AppHandle, description: &str) -> Result<(), String> {
    let spanish = app.try_state::<AppState>().is_some_and(|state| {
        crate::settings::load(&crate::commands::settings_file(&state.config_dir))
            .is_ok_and(|settings| settings.language == "es")
    });
    let (title, approve, cancel, note) = if spanish {
        (
            "Nabla — Permisos de administrador",
            "Autorizar una vez",
            "Cancelar",
            "Puede que se instalen dependencias. Introduce la contraseña solo en la ventana del sistema.",
        )
    } else {
        (
            "Nabla — Administrator access",
            "Allow once",
            "Cancel",
            "Dependencies may also be installed. Only enter your password in the system window.",
        )
    };
    let (tx, rx) = mpsc::channel();
    app.dialog()
        .message(format!("{description}\n\n{note}"))
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(approve.into(), cancel.into()))
        .show(move |allowed| {
            let _ = tx.send(allowed);
        });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(true) => Ok(()),
        _ => Err("Authorization cancelled or expired. Nothing was run.".into()),
    }
}

fn authorize(
    check: impl Fn() -> Result<(), String>,
    approve: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    check()?;
    approve()?;
    check() // The user may have switched back to read while the dialog was open.
}

static BUSY: AtomicBool = AtomicBool::new(false);
struct Reservation;
impl Drop for Reservation {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn run(app: &AppHandle, mut plan: Plan) -> Result<(), String> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("An administrative action is already pending.".into());
    }
    let guard = Reservation;
    authorize(|| permitted(app), || confirm(app, &plan.description))?;
    let mut child = plan
        .command
        .spawn()
        .map_err(|e| format!("Native authorization unavailable: {e}"))?;
    // Never kill a package manager mid-transaction. Bound the caller's wait,
    // but keep the one-operation lock until the OS actually reports completion.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = child.wait();
        drop(guard);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(180)) {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!(
            "Authorization cancelled or operation failed ({status}). Check the OS authentication agent; do not retry automatically."
        )),
        _ => Err("Operation may still be running. Verify system state before retrying.".into()),
    }
}

pub(crate) fn execute(app: &AppHandle, request: Request) -> Result<(), String> {
    run(app, plan(request.action)?)
}

/// Only the trusted release downloader can supply these bytes and digest. The
/// packaged helper rechecks a private copy after authentication, before pacman.
#[cfg(target_os = "linux")]
pub(crate) fn install_arch(
    app: &AppHandle,
    file: std::fs::File,
    digest: &str,
) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;
    const HELPER: &str = "/usr/lib/nabla/install-arch-update";
    if !std::path::Path::new("/usr/bin/pkexec").is_file()
        || !std::fs::symlink_metadata(HELPER).is_ok_and(|m| {
            m.is_file() && m.uid() == 0 && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0
        })
    {
        return Ok(false); // Older packages retain the verified manual handoff.
    }
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid Arch package digest.".into());
    }
    let mut plan = polkit(HELPER, &[digest]);
    plan.description = format!(
        "Install the verified nabla-bin update with pacman -U --noconfirm and restart Nabla. Running sessions will stop.\nSHA-256: {digest}"
    );
    plan.command.stdin(file);
    run(app, plan)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_actions_never_accept_shell_input_or_passwords() {
        for raw in [
            r#"{"action":"sudo"}"#,
            r#"{"action":"flush_dns","password":"x"}"#,
            r#"{"action":"install_ffmpeg","args":["test"]}"#,
            r#"{"action":"update_arch"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(raw).is_err());
        }
        assert!(serde_json::from_str::<Request>(r#"{"action":"flush_dns"}"#).is_ok());
    }

    #[test]
    fn plans_are_fixed_and_never_request_terminal_input() {
        for (distro, program) in [("arch", "pacman"), ("ubuntu", "apt-get"), ("fedora", "dnf")] {
            let p = linux_plan(Action::InstallFfmpeg, distro).unwrap();
            assert_eq!(p.command.get_program(), "/usr/bin/pkexec");
            assert_eq!(
                p.command.get_args().next().unwrap(),
                "--disable-internal-agent"
            );
            assert!(p.description.starts_with(&format!("/usr/bin/{program} ")));
        }
        assert!(linux_plan(Action::InstallPdftotext, "unknown").is_err());
        assert!(mac_plan(Action::InstallFfmpeg).is_err());
        assert_eq!(
            mac_plan(Action::FlushDns).unwrap().command.get_program(),
            "/usr/bin/osascript"
        );
    }

    #[test]
    fn authorization_is_required_and_rechecked() {
        assert!(authorize(|| Err("read".into()), || panic!("must not ask")).is_err());
        assert!(authorize(|| Ok(()), || Err("cancel".into())).is_err());
        let allowed = std::cell::Cell::new(true);
        assert!(
            authorize(
                || allowed.get().then_some(()).ok_or("read".into()),
                || {
                    allowed.set(false);
                    Ok(())
                }
            )
            .is_err()
        );
    }
}
