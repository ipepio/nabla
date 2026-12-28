//! One-operation chat consent and separate OS authentication. The host owns the
//! prepared operation; the UI cannot edit its command or collect a password.
use crate::commands::{AppState, effective_permission_mode};
use serde::Deserialize;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
use tauri::{AppHandle, Manager};
#[cfg(target_os = "linux")]
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

pub(crate) mod chat;
pub(crate) mod origin;

#[cfg(target_os = "linux")]
pub(crate) mod appearance;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    action: Action,
}

/// Host-side standalone sudo execution request (no shell string, no sudo flags,
/// no credentials). Used by the `admin_sudo` MCP tool so both Pi and ACP agents
/// authenticate through Nabla's graphical askpass gate instead of a TTY.
#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SudoRequest {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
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

// The user-triggered updater has no originating agent chat. Never route a
// sessionless MCP call through this separate, verified-package dialog.
#[cfg(target_os = "linux")]
fn confirm_update(app: &AppHandle, description: &str) -> Result<(), String> {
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
        .buttons(MessageDialogButtons::OkCancelCustom(
            approve.into(),
            cancel.into(),
        ))
        .show(move |allowed| {
            let _ = tx.send(allowed);
        });
    match rx.recv_timeout(Duration::from_secs(60)) {
        Ok(true) => Ok(()),
        _ => Err("Authorization cancelled or expired. Nothing was run.".into()),
    }
}

fn authorize<T>(
    check: impl Fn() -> Result<(), String>,
    approve: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    check()?;
    let permit = approve()?;
    check()?; // The user may have switched back to read while deciding.
    Ok(permit)
}

static BUSY: AtomicBool = AtomicBool::new(false);
struct Reservation;
impl Drop for Reservation {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

fn run<'a>(
    app: &'a AppHandle,
    mut plan: Plan,
    source: Option<origin::Origin<'a>>,
) -> Result<(), String> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("An administrative action is already pending.".into());
    }
    let guard = Reservation;
    let mut child = match source {
        Some(origin) => authorize(
            || permitted(app),
            || chat::confirm(app, origin, &plan.description),
        )?
        .spawn(&mut plan.command)?,
        // Only install_arch below can supply this plan and no agent session.
        #[cfg(target_os = "linux")]
        None => {
            authorize(|| permitted(app), || confirm_update(app, &plan.description))?;
            plan.command
                .spawn()
                .map_err(|e| format!("Native authorization unavailable: {e}"))?
        }
        #[cfg(not(target_os = "linux"))]
        None => return Err("An originating chat is required".into()),
    };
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

pub(crate) fn execute(
    app: &AppHandle,
    origin: origin::Origin<'_>,
    request: Request,
) -> Result<(), String> {
    run(app, plan(request.action)?, Some(origin))
}

const MAX_SUDO_ARGS: usize = 64;
const MAX_SUDO_LEN: usize = 2048;
const MAX_SUDO_OUTPUT_BYTES: u64 = 64 * 1024;
#[cfg(any(target_os = "linux", test))]
const PKEXEC: &str = "/usr/bin/pkexec";
#[cfg(any(target_os = "linux", test))]
const ASKPASS: &str = "/usr/lib/ssh/x11-ssh-askpass";

fn is_plain_arg_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'_' | b'.' | b'/' | b':' | b'=' | b',' | b'+' | b'@' | b'%' | b'-'
        )
}

fn is_program_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

/// Validates a host-side sudo request: one plain executable (never a shell,
/// `sudo`, or credential helper) and plain arguments with no shell operators.
pub(crate) fn validate_sudo_request(request: &SudoRequest) -> Result<String, String> {
    let program = request.program.as_str();
    if program.is_empty() || program.len() > 256 {
        return Err("Invalid program name for admin_sudo.".into());
    }
    let base = program
        .strip_prefix("/usr/bin/")
        .or_else(|| program.strip_prefix("/bin/"))
        .unwrap_or(program);
    let mut bytes = base.bytes();
    let valid_base = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && bytes.all(is_program_byte);
    if !valid_base {
        return Err(
            "Invalid program for admin_sudo: supply a plain executable name or /usr/bin|/bin path."
                .into(),
        );
    }
    let lower_base = base.to_ascii_lowercase();
    if matches!(
        lower_base.as_str(),
        "sudo" | "sudo-rs" | "pkexec" | "su" | "env" | "sh" | "bash" | "zsh" | "dash" | "fish"
    ) || lower_base.contains("askpass")
    {
        return Err(
            "admin_sudo cannot invoke shells, nested sudo, or credential helpers; pass the target program and plain arguments directly."
                .into(),
        );
    }
    if request.args.len() > MAX_SUDO_ARGS {
        return Err("Too many arguments for admin_sudo.".into());
    }
    let mut rendered = format!("sudo -- {program}");
    for arg in &request.args {
        if arg.is_empty() || !arg.bytes().all(is_plain_arg_byte) {
            return Err(
                "Invalid argument for admin_sudo: only plain arguments without spaces, shell operators, or control characters are allowed."
                    .into(),
            );
        }
        rendered.push(' ');
        rendered.push_str(arg);
        if rendered.len() > MAX_SUDO_LEN {
            return Err("Command is too long for admin_sudo.".into());
        }
    }
    Ok(rendered)
}

#[cfg(any(target_os = "linux", test))]
fn valid_x_display(display: &str) -> bool {
    let Some(rest) = display.strip_prefix(':') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let mut parts = rest.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match (parts.next(), parts.next()) {
        (None, _) => true,
        (Some(second), None) => !second.is_empty() && second.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    }
}

#[cfg(target_os = "linux")]
fn trusted_root_file(path: &str, executable: bool) -> bool {
    use std::os::unix::fs::MetadataExt;
    let parents: &[&str] = match path {
        ASKPASS => &["/usr", "/usr/lib", "/usr/lib/ssh"],
        PKEXEC | "/usr/bin/sudo" => &["/usr", "/usr/bin"],
        _ => &[
            "/usr",
            "/usr/share",
            "/usr/share/nabla",
            "/usr/share/nabla/auth",
        ],
    };
    for dir in parents {
        let Ok(meta) = std::fs::symlink_metadata(dir) else {
            return false;
        };
        if !meta.is_dir() || meta.uid() != 0 || (meta.mode() & 0o022) != 0 {
            return false;
        }
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    meta.is_file()
        && meta.uid() == 0
        && (meta.mode() & 0o022) == 0
        && (!executable || (meta.mode() & 0o111) != 0)
}

#[cfg(target_os = "linux")]
fn resolve_sudo_program(program: &str) -> String {
    if program.starts_with("/usr/bin/") || program.starts_with("/bin/") {
        return program.to_string();
    }
    for dir in ["/usr/bin", "/bin"] {
        let candidate = format!("{dir}/{program}");
        if std::path::Path::new(&candidate).is_file() {
            return candidate;
        }
    }
    program.to_string()
}

#[cfg(target_os = "linux")]
fn sudo_theme_asset(app: &AppHandle) -> Option<&'static str> {
    let state = app.try_state::<AppState>()?;
    let settings =
        crate::settings::load(&crate::commands::settings_file(&state.config_dir)).ok()?;
    match settings.theme.as_str() {
        "light" => Some("/usr/share/nabla/auth/askpass-light.ad"),
        "dark" => Some("/usr/share/nabla/auth/askpass-dark.ad"),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn execute_sudo(
    app: &AppHandle,
    origin: origin::Origin<'_>,
    request: SudoRequest,
) -> Result<String, String> {
    use std::io::Read;

    let description = validate_sudo_request(&request)?;
    permitted(app)?;

    // Prefer Polkit (`pkexec --disable-internal-agent`) so authentication runs
    // through the desktop's native Wayland/X11 Polkit agent with proper UTF-8
    // keyboard handling and a real password field; fall back to `x11-ssh-askpass`
    // only when `pkexec` is absent.
    let use_pkexec = trusted_root_file(PKEXEC, true);
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let use_askpass = !use_pkexec
        && valid_x_display(&display)
        && trusted_root_file(ASKPASS, true)
        && trusted_root_file("/usr/bin/sudo", true);
    if !use_pkexec && !use_askpass {
        return Err(
            "Graphical authorization is unavailable. Check Polkit (pkexec) or the local X11/XWayland display and x11-ssh-askpass package. Do not retry in a terminal or request a password."
                .into(),
        );
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("An administrative action is already pending.".into());
    }
    let guard = Reservation;
    let permit = authorize(
        || permitted(app),
        || chat::confirm(app, origin, &description),
    )?;

    let mut cmd = if use_pkexec {
        if !trusted_root_file(PKEXEC, true) {
            return Err("Polkit helper changed during approval. Nothing was run.".into());
        }
        let resolved = resolve_sudo_program(&request.program);
        let mut c = command(PKEXEC);
        c.args(["--disable-internal-agent", &resolved])
            .args(&request.args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    } else {
        if !trusted_root_file(ASKPASS, true) || !trusted_root_file("/usr/bin/sudo", true) {
            return Err("Graphical sudo helper changed during approval. Nothing was run.".into());
        }
        let mut c = command("/usr/bin/sudo");
        c.env("DISPLAY", &display)
            .env("SUDO_ASKPASS", ASKPASS)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Ok(lang) = std::env::var("LANG")
            && !lang.trim().is_empty()
        {
            c.env("LANG", lang);
        }
        if let Some(asset) = sudo_theme_asset(app)
            && trusted_root_file(asset, false)
        {
            c.env("XENVIRONMENT", asset);
        }
        c.args(["-k", "-A", "-p", "Nabla - sudo: %u", "--", &request.program])
            .args(&request.args);
        c
    };

    let mut child = permit.spawn(&mut cmd)?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout_pipe {
            let _ = pipe.take(MAX_SUDO_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr_pipe {
            let _ = pipe.take(MAX_SUDO_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = child.wait();
        drop(guard);
        let _ = tx.send(result);
    });
    match rx.recv_timeout(Duration::from_secs(180)) {
        Ok(Ok(status)) => {
            let stdout = String::from_utf8_lossy(&stdout_reader.join().unwrap_or_default())
                .trim()
                .to_string();
            let stderr = String::from_utf8_lossy(&stderr_reader.join().unwrap_or_default())
                .trim()
                .to_string();
            if status.success() {
                let mut out = format!("Authorized and ran `{description}`.");
                if !stdout.is_empty() {
                    out.push_str("\n\n");
                    out.push_str(&stdout);
                }
                if !stderr.is_empty() {
                    out.push_str("\n\nstderr:\n");
                    out.push_str(&stderr);
                }
                Ok(out)
            } else {
                let detail = if !stderr.is_empty() {
                    format!(": {stderr}")
                } else if !stdout.is_empty() {
                    format!(": {stdout}")
                } else {
                    String::new()
                };
                Err(format!(
                    "Authorization cancelled or command failed ({status}){detail}. Do not retry automatically."
                ))
            }
        }
        _ => Err("Operation may still be running. Verify system state before retrying.".into()),
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn execute_sudo(
    _app: &AppHandle,
    _origin: origin::Origin<'_>,
    request: SudoRequest,
) -> Result<String, String> {
    let _ = validate_sudo_request(&request)?;
    Err(
        "Graphical sudo via admin_sudo is currently supported on Linux with x11-ssh-askpass; use admin_action for supported operations."
            .into(),
    )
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
    run(app, plan, None)?;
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
        assert!(authorize::<()>(|| Err("read".into()), || panic!("must not ask")).is_err());
        assert!(authorize::<()>(|| Ok(()), || Err("cancel".into())).is_err());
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

    #[test]
    fn admin_sudo_validates_programs_args_and_display_strictly() {
        let valid = SudoRequest {
            program: "/usr/bin/pacman".into(),
            args: vec![
                "-U".into(),
                "--noconfirm".into(),
                "/home/user/nabla-bin-0.5.0-1-x86_64.pkg.tar.zst".into(),
            ],
        };
        assert_eq!(
            validate_sudo_request(&valid).unwrap(),
            "sudo -- /usr/bin/pacman -U --noconfirm /home/user/nabla-bin-0.5.0-1-x86_64.pkg.tar.zst"
        );
        assert!(
            validate_sudo_request(&SudoRequest {
                program: "systemctl".into(),
                args: vec!["restart".into(), "docker.service".into()],
            })
            .is_ok()
        );

        for bad_program in [
            "",
            "sudo",
            "/usr/bin/sudo",
            "bash",
            "/bin/sh",
            "env",
            "pkexec",
            "x11-ssh-askpass",
            "./local-bin",
            "/tmp/evil",
            "pacman -U",
        ] {
            assert!(
                validate_sudo_request(&SudoRequest {
                    program: bad_program.into(),
                    args: vec![],
                })
                .is_err(),
                "expected program {bad_program:?} to be rejected"
            );
        }

        for bad_arg in ["", "a;b", "$(id)", "has space", "line\nbreak", "a|b", "a&b"] {
            assert!(
                validate_sudo_request(&SudoRequest {
                    program: "pacman".into(),
                    args: vec![bad_arg.into()],
                })
                .is_err(),
                "expected arg {bad_arg:?} to be rejected"
            );
        }

        // Unknown fields (passwords, env, shell command) are rejected at deserialization.
        for raw in [
            r#"{"program":"pacman","password":"secret"}"#,
            r#"{"program":"pacman","env":{"SUDO_ASKPASS":"/tmp/x"}}"#,
            r#"{"command":"sudo pacman -U pkg"}"#,
        ] {
            assert!(serde_json::from_str::<SudoRequest>(raw).is_err());
        }

        assert!(valid_x_display(":0"));
        assert!(valid_x_display(":0.0"));
        assert!(valid_x_display(":10"));
        for bad in ["", "0", ":a", ":0.0.0", "localhost:0", ":0;id"] {
            assert!(
                !valid_x_display(bad),
                "expected display {bad:?} to be invalid"
            );
        }
    }
}
