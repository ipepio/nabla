//! Opt-in launch-at-login registration for Tasks Phase 4 (G09).
//! Linux-only via a profile-owned XDG autostart `.desktop` entry; unsupported
//! platforms reject activation explicitly and perform no other OS registration.

use std::path::Path;

pub(crate) const UNSUPPORTED_MSG: &str = "Launch at login is supported on Linux desktops only.";

pub(crate) const fn is_supported() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(any(target_os = "linux", test))]
mod xdg {
    use std::fs;
    use std::path::{Path, PathBuf};

    pub(super) fn profile_id(profile_dir: &Path) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in profile_dir.as_os_str().as_encoded_bytes() {
            h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    pub(super) fn entry_filename(profile_dir: &Path) -> String {
        format!("nabla-tasks-{}.desktop", profile_id(profile_dir))
    }

    /// Escapes an `Exec=` argument per the Freedesktop Desktop Entry Spec
    /// (desktop-string backslashes, double-quoted `Exec` chars, and `%%`).
    pub(super) fn escape_exec_arg(arg: &str) -> Result<String, String> {
        if arg.is_empty() {
            return Err("Executable path cannot be empty.".into());
        }
        if arg.chars().any(char::is_control) {
            return Err("Executable path contains unsupported control characters.".into());
        }
        let mut out = String::with_capacity(arg.len() + 2);
        out.push('"');
        for ch in arg.chars() {
            match ch {
                '\\' => out.push_str("\\\\\\\\"),
                '"' => out.push_str("\\\\\""),
                '$' => out.push_str("\\\\$"),
                '`' => out.push_str("\\\\`"),
                '%' => out.push_str("%%"),
                _ => out.push(ch),
            }
        }
        out.push('"');
        Ok(out)
    }

    pub(super) fn render_entry(profile_dir: &Path, exec_path: &Path) -> Result<String, String> {
        if !exec_path.is_absolute() {
            return Err("Executable path must be absolute.".into());
        }
        let raw = exec_path
            .to_str()
            .ok_or("Executable path must be valid UTF-8.")?;
        let exec = escape_exec_arg(raw)?;
        let id = profile_id(profile_dir);
        Ok(format!(
            "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Nabla\n\
             Comment=Launch Nabla at login\nExec={exec}\nTerminal=false\n\
             StartupNotify=false\nX-GNOME-Autostart-enabled=true\nX-Nabla-Profile-Id={id}\n"
        ))
    }

    pub(super) fn autostart_dir_from(
        xdg: Option<&str>,
        home: Option<&str>,
    ) -> Result<PathBuf, String> {
        let abs = |raw: Option<&str>| {
            raw.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        if let Some(cfg) = abs(xdg) {
            return Ok(cfg.join("autostart"));
        }
        if let Some(h) = abs(home) {
            return Ok(h.join(".config").join("autostart"));
        }
        Err("Cannot locate XDG autostart directory (XDG_CONFIG_HOME and HOME are unset).".into())
    }

    pub(super) fn sync_in_dir(
        dir: &Path,
        profile: &Path,
        exec: Option<&Path>,
    ) -> Result<(), String> {
        let target = dir.join(entry_filename(profile));
        match exec {
            Some(exec) => crate::settings::write_atomic(&target, &render_entry(profile, exec)?)
                .map_err(|e| format!("Failed to write XDG autostart entry: {e}")),
            None => match fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Failed to remove XDG autostart entry: {e}")),
            },
        }
    }

    pub(super) fn is_installed_in_dir(dir: &Path, profile: &Path) -> bool {
        dir.join(entry_filename(profile)).is_file()
    }
}

pub(crate) fn apply(profile_dir: &Path, enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let dir = linux_autostart_dir()?;
        let exec = if enabled {
            Some(resolve_executable()?)
        } else {
            None
        };
        xdg::sync_in_dir(&dir, profile_dir, exec.as_deref())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = profile_dir;
        if enabled {
            Err(UNSUPPORTED_MSG.into())
        } else {
            Ok(())
        }
    }
}

pub(crate) fn is_installed(profile_dir: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_autostart_dir()
            .map(|d| xdg::is_installed_in_dir(&d, profile_dir))
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = profile_dir;
        false
    }
}

#[cfg(target_os = "linux")]
fn linux_autostart_dir() -> Result<std::path::PathBuf, String> {
    xdg::autostart_dir_from(
        std::env::var("XDG_CONFIG_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
}

#[cfg(target_os = "linux")]
fn resolve_executable() -> Result<std::path::PathBuf, String> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from)
        && appimage.is_absolute()
    {
        return Ok(appimage);
    }
    std::env::current_exe().map_err(|e| format!("Failed to locate Nabla executable: {e}"))
}

#[cfg(test)]
mod tests {
    use super::xdg::*;
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = getrandom::u64().unwrap();
            let path = std::env::temp_dir().join(format!("nabla-task-login-{tag}-{id:x}"));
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
    fn platform_support_is_linux_only() {
        assert_eq!(is_supported(), cfg!(target_os = "linux"));
    }

    #[test]
    fn exec_escaping_handles_reserved_chars_and_blocks_injection() {
        assert_eq!(
            escape_exec_arg("/usr/bin/nabla").unwrap(),
            "\"/usr/bin/nabla\""
        );
        assert_eq!(
            escape_exec_arg("/opt/My Apps/100%u/nabla").unwrap(),
            "\"/opt/My Apps/100%%u/nabla\""
        );
        assert_eq!(
            escape_exec_arg(r#"/tmp/$HOME/`id`/a"b\c/nabla"#).unwrap(),
            r#""/tmp/\\$HOME/\\`id\\`/a\\"b\\\\c/nabla""#
        );
        assert!(escape_exec_arg("").is_err());
        assert!(escape_exec_arg("/usr/bin/nabla\nExec=evil").is_err());
        assert!(escape_exec_arg("/usr/bin/nabla\r\n").is_err());
        assert!(escape_exec_arg("/usr/bin/nabla\0extra").is_err());
    }

    #[test]
    fn desktop_entry_is_profile_scoped_and_rejects_relative_exec() {
        let (p1, p2) = (Path::new("/tmp/profile-a"), Path::new("/tmp/profile-b"));
        assert_ne!(entry_filename(p1), entry_filename(p2));
        assert!(entry_filename(p1).starts_with("nabla-tasks-"));
        assert!(entry_filename(p1).ends_with(".desktop"));
        assert!(!entry_filename(p1).contains('/'));
        assert!(render_entry(p1, Path::new("relative/nabla")).is_err());

        let rendered = render_entry(p1, Path::new("/opt/Nabla %f/nabla")).unwrap();
        assert!(rendered.contains("[Desktop Entry]\n"));
        assert!(rendered.contains("Exec=\"/opt/Nabla %%f/nabla\"\n"));
        assert!(rendered.contains(&format!("X-Nabla-Profile-Id={}\n", profile_id(p1))));
        assert!(rendered.contains("X-GNOME-Autostart-enabled=true\n"));
    }

    #[test]
    fn temp_fixture_install_and_remove_preserve_unrelated_entries() {
        let dir = TempDir::new("autostart");
        let profile = dir.0.join("profile");
        let sibling = dir.0.join("other-app.desktop");
        fs::write(&sibling, "[Desktop Entry]\nName=Other\n").unwrap();

        assert!(!is_installed_in_dir(&dir.0, &profile));
        sync_in_dir(&dir.0, &profile, Some(Path::new("/usr/bin/nabla"))).unwrap();
        assert!(is_installed_in_dir(&dir.0, &profile));
        assert!(
            !dir.0
                .join(entry_filename(&profile))
                .with_extension("json.tmp")
                .exists()
        );

        sync_in_dir(&dir.0, &profile, None).unwrap();
        assert!(!is_installed_in_dir(&dir.0, &profile));
        sync_in_dir(&dir.0, &profile, None).unwrap();
        assert!(sibling.is_file());
    }

    #[test]
    fn xdg_autostart_resolution_follows_spec() {
        assert_eq!(
            autostart_dir_from(Some("/tmp/xdg"), Some("/tmp/home")).unwrap(),
            PathBuf::from("/tmp/xdg/autostart")
        );
        assert_eq!(
            autostart_dir_from(Some("relative/xdg"), Some("/tmp/home")).unwrap(),
            PathBuf::from("/tmp/home/.config/autostart")
        );
        assert_eq!(
            autostart_dir_from(Some(" "), Some("/tmp/home")).unwrap(),
            PathBuf::from("/tmp/home/.config/autostart")
        );
        assert!(autostart_dir_from(None, None).is_err());
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn unsupported_platforms_block_enable_and_allow_disable() {
        let profile = Path::new("/tmp/nabla-unsupported");
        assert!(apply(profile, true).is_err());
        assert!(apply(profile, false).is_ok());
        assert!(!is_installed(profile));
    }
}
