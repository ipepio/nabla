//! In-app GitHub Releases updater.
//!
//! Checks `https://api.github.com/repos/ipepio/nabla/releases/latest` directly from
//! Rust, matches the installer for the current OS/arch, streams the download with
//! progress events, verifies the SHA-256 digest published by GitHub, and installs
//! the new version without going through a browser (so macOS does not attach
//! `com.apple.quarantine`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::Emitter;

static INSTALL_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES_API_URL: &str = "https://api.github.com/repos/ipepio/nabla/releases/latest";
const CHECK_TIMEOUT: Duration = Duration::from_secs(12);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
pub const PROGRESS_EVENT: &str = "updater-progress";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub available: bool,
    pub release_url: String,
    pub notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: Option<u64>,
    pub asset_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressEvent {
    /// `"downloading"` | `"verifying"` | `"installing"` | `"relaunching"` | `"error"`
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    /// Set when the verified package must be installed by the human (Arch native):
    /// the exact shell command to run.
    pub manual_command: Option<String>,
    /// Absolute path to the verified package kept for that manual command.
    pub package_path: Option<String>,
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let core = clean.split('-').next()?.split('+').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch))
}

fn has_prerelease(raw: &str) -> bool {
    let clean = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let without_build = clean.split('+').next().unwrap_or(clean);
    without_build.contains('-')
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) if l != c => l > c,
        // Stable `0.5.0` is newer than pre-release `0.5.0-rc.1`.
        (Some(_), Some(_)) => !has_prerelease(latest) && has_prerelease(current),
        _ => false,
    }
}

fn validate_asset_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || Path::new(trimmed).is_absolute()
    {
        return Err("Refused invalid installer filename.".to_string());
    }
    Ok(trimmed)
}

fn validate_download_url(raw: &str) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw)
        .map_err(|_| "Refused invalid update download URL.".to_string())?;
    let host_ok = parsed.scheme() == "https" && parsed.host_str() == Some("github.com");
    let path_ok = parsed
        .path()
        .starts_with("/ipepio/nabla/releases/download/");
    let has_traversal = parsed
        .path_segments()
        .is_none_or(|mut segs| segs.any(|s| s == ".." || s.is_empty()));
    if !host_ok || !path_ok || has_traversal {
        return Err("Refused untrusted update download URL.".to_string());
    }
    Ok(parsed)
}

fn is_arch_os_release(content: &str) -> bool {
    for line in content.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_lowercase();
        match key.trim() {
            "ID" if value == "arch" => return true,
            "ID_LIKE" if value.split_whitespace().any(|id| id == "arch") => return true,
            _ => {}
        }
    }
    false
}

fn is_arch_native_install(exe: Option<&Path>, os_release: Option<&str>, appimage: bool) -> bool {
    if appimage {
        return false;
    }
    let in_usr_bin = exe.is_some_and(|path| path.parent() == Some(Path::new("/usr/bin")));
    in_usr_bin && os_release.is_some_and(is_arch_os_release)
}

fn detect_arch_native() -> bool {
    #[cfg(target_os = "linux")]
    {
        let appimage = std::env::var_os("APPIMAGE").is_some();
        if appimage {
            return false;
        }
        let exe = std::env::current_exe().ok();
        let os_release = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .ok();
        is_arch_native_install(exe.as_deref(), os_release.as_deref(), appimage)
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

fn pick_asset_for_target(
    assets: &[Value],
    os: &str,
    arch: &str,
    prefer_appimage: bool,
) -> Option<(String, String, Option<u64>, Option<String>)> {
    let preferred_suffixes: &[&str] = match (os, arch, prefer_appimage) {
        ("macos", "aarch64", _) => &["_aarch64.dmg", ".dmg"],
        ("macos", "x86_64", _) => &["_x64.dmg", ".dmg"],
        ("windows", _, _) => &["-setup.exe", ".exe"],
        ("linux", "aarch64", true) => &["_aarch64.appimage", "_arm64.appimage", "_arm64.deb"],
        ("linux", "aarch64", false) => &["_arm64.deb", "_aarch64.appimage", "_arm64.appimage"],
        ("linux", "x86_64", true) => &["_amd64.appimage", ".appimage", "_amd64.deb", ".deb"],
        ("linux", "x86_64", false) => &["_amd64.deb", ".deb", "_amd64.appimage", ".appimage"],
        _ => &[],
    };

    for suffix in preferred_suffixes {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !name.to_ascii_lowercase().ends_with(suffix) {
                continue;
            }
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                continue;
            };
            let size = asset.get("size").and_then(Value::as_u64);
            let sha256 = asset
                .get("digest")
                .and_then(Value::as_str)
                .and_then(|d| d.strip_prefix("sha256:"))
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| h.len() == 64);
            return Some((name.to_string(), url, size, sha256));
        }
    }
    None
}

fn pick_arch_native_asset(
    assets: &[Value],
    arch: &str,
    version: &str,
) -> Option<(String, String, Option<u64>, Option<String>)> {
    let arch_tag = match arch {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return None,
    };
    let version = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_ascii_lowercase();
    let prefix = format!("nabla-bin-{version}-");
    let suffix = format!("-{arch_tag}.pkg.tar.zst");
    for asset in assets {
        let Some(name) = asset.get("name").and_then(Value::as_str) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !lower.starts_with(&prefix) || !lower.ends_with(&suffix) {
            continue;
        }
        let Some(url) = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let size = asset.get("size").and_then(Value::as_u64);
        let sha256 = asset
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 64);
        return Some((name.to_string(), url, size, sha256));
    }
    None
}

fn pick_asset_for_target_with_arch_native(
    assets: &[Value],
    os: &str,
    arch: &str,
    prefer_appimage: bool,
    arch_native: bool,
    latest_version: &str,
) -> Option<(String, String, Option<u64>, Option<String>)> {
    if os == "linux" && arch_native {
        return pick_arch_native_asset(assets, arch, latest_version);
    }
    pick_asset_for_target(assets, os, arch, prefer_appimage)
}

pub fn parse_release_payload(body: &str, current_version: &str) -> Result<UpdateInfo, String> {
    let val: Value =
        serde_json::from_str(body).map_err(|e| format!("invalid GitHub release JSON: {e}"))?;
    let tag = val
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| "release missing tag_name".to_string())?;
    let latest_version = tag.trim().trim_start_matches('v').to_string();
    let available = is_newer_version(&latest_version, current_version);
    let release_url = val
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("https://github.com/ipepio/nabla/releases/latest")
        .to_string();
    let notes = val
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let assets = val
        .get("assets")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let prefer_appimage = std::env::var_os("APPIMAGE").is_some();
    let arch_native = detect_arch_native();
    let picked = pick_asset_for_target_with_arch_native(
        assets,
        std::env::consts::OS,
        std::env::consts::ARCH,
        prefer_appimage,
        arch_native,
        &latest_version,
    );
    let (asset_name, asset_url, asset_size, asset_sha256) = match picked {
        Some((n, u, s, h)) => (Some(n), Some(u), s, h),
        None => (None, None, None, None),
    };

    Ok(UpdateInfo {
        current_version: current_version.to_string(),
        latest_version,
        available,
        release_url,
        notes,
        asset_name,
        asset_url,
        asset_size,
        asset_sha256,
    })
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let client = reqwest::Client::builder()
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let resp = client
        .get(RELEASES_API_URL)
        .header("User-Agent", format!("Nabla/{CURRENT_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Could not reach GitHub Releases: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub Releases returned HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed reading release response: {e}"))?;
    parse_release_payload(&body, CURRENT_VERSION)
}

fn emit_progress(
    app: &tauri::AppHandle,
    stage: &str,
    downloaded: u64,
    total: Option<u64>,
    message: Option<String>,
) {
    let _ = app.emit(
        PROGRESS_EVENT,
        UpdateProgressEvent {
            stage: stage.to_string(),
            downloaded,
            total,
            message,
        },
    );
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust SHA-256 (FIPS 180-4) — zero extra dependencies.
// ---------------------------------------------------------------------------

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len += data.len() as u64;
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len * 8;
        self.update(&[0x80]);
        if self.buf_len > 56 {
            let pad = 64 - self.buf_len;
            self.update(&vec![0u8; pad]);
        }
        let zeros = 56 - self.buf_len;
        if zeros > 0 {
            self.buf[self.buf_len..56].fill(0);
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        self.state.iter().map(|w| format!("{w:08x}")).collect()
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

struct InstallGuard;
impl Drop for InstallGuard {
    fn drop(&mut self) {
        INSTALL_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

fn is_arch_package_name(name: &str) -> bool {
    name.trim().to_ascii_lowercase().ends_with(".pkg.tar.zst")
}

fn is_arch_package_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_arch_package_name)
}

fn verify_downloaded_digest(
    actual: &str,
    expected: Option<&str>,
    require_digest: bool,
) -> Result<(), String> {
    match expected.map(|digest| digest.trim().to_ascii_lowercase()) {
        Some(normalized) if normalized.len() == 64 => {
            if actual.eq_ignore_ascii_case(&normalized) {
                Ok(())
            } else {
                Err("Downloaded update failed SHA-256 verification.".to_string())
            }
        }
        Some(_) => Err("Downloaded update failed SHA-256 verification.".to_string()),
        None if require_digest => Err(
            "The release does not publish a SHA-256 digest for this Arch package; download it manually from the GitHub release page and install it with sudo pacman -U."
                .to_string(),
        ),
        None => Ok(()),
    }
}

fn shell_quote(value: &str) -> Option<String> {
    if value.is_empty()
        || value
            .chars()
            .any(|ch| ch == '\0' || ch == '\n' || ch == '\r')
    {
        return None;
    }
    Some(format!("'{}'", value.replace('\'', "'\\''")))
}

fn arch_manual_pacman_command(path: &Path) -> Result<String, String> {
    let raw = path.to_str().ok_or_else(|| {
        "The downloaded Arch package path is unusable; download it from the GitHub release page instead."
            .to_string()
    })?;
    let quoted = shell_quote(raw).ok_or_else(|| {
        "The downloaded Arch package path is unsafe for a shell command; download it from the GitHub release page instead."
            .to_string()
    })?;
    Ok(format!("sudo pacman -U {quoted}"))
}

fn prepare_arch_package_handoff(
    tmp_dir: &Path,
    package_path: &Path,
) -> Result<UpdateInstallResult, String> {
    let canonical_tmp = fs::canonicalize(tmp_dir).map_err(|_| {
        "The update staging directory is missing; download the package again from the GitHub release page."
            .to_string()
    })?;
    let canonical = fs::canonicalize(package_path).map_err(|_| {
        "The downloaded Arch package is missing; download it again from the GitHub release page and run sudo pacman -U."
            .to_string()
    })?;
    if !canonical.is_file() || !canonical.starts_with(&canonical_tmp) {
        return Err(
            "The downloaded Arch package is missing or unsafe; download it from the GitHub release page and run sudo pacman -U."
                .to_string(),
        );
    }
    let command = arch_manual_pacman_command(&canonical)?;
    Ok(UpdateInstallResult {
        manual_command: Some(command),
        package_path: Some(canonical.to_string_lossy().to_string()),
    })
}

fn create_update_temp_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for attempt in 0..8u32 {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!("nabla-update-{pid}-{stamp}-{attempt}"));
        match fs::create_dir(&dir) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
                }
                return Ok(dir);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(format!("cannot create temp dir: {err}")),
        }
    }
    Err("cannot create temp dir".to_string())
}

pub async fn install_update(
    app: &tauri::AppHandle,
    info: &UpdateInfo,
) -> Result<UpdateInstallResult, String> {
    if INSTALL_IN_PROGRESS
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("An update installation is already in progress.".to_string());
    }
    let _guard = InstallGuard;

    // A pacman handoff must be backed by GitHub metadata, not a digest and
    // filename supplied together by the webview. Re-select the native asset.
    let trusted;
    let info = if detect_arch_native() || info.asset_name.as_deref().is_some_and(is_arch_package_name) {
        trusted = check_for_update().await?;
        if !trusted.available || trusted.latest_version != info.latest_version
            || !trusted.asset_name.as_deref().is_some_and(is_arch_package_name)
        {
            return Err("No matching Arch update. Check for updates again.".into());
        }
        &trusted
    } else {
        info
    };
    let raw_url = info.asset_url.as_deref().ok_or_else(|| {
        "No compatible installer asset is available for this platform. Open the GitHub release page to download it manually."
            .to_string()
    })?;
    let raw_name = info
        .asset_name
        .as_deref()
        .ok_or_else(|| "Missing installer filename.".to_string())?;
    let url = validate_download_url(raw_url)?;
    let name = validate_asset_name(raw_name)?;
    if is_arch_package_name(name) && info.asset_sha256.is_none() {
        return Err(
            "The release does not publish a SHA-256 digest for this Arch package; download it manually from the GitHub release page and install it with sudo pacman -U."
                .to_string(),
        );
    }

    let tmp_dir = create_update_temp_dir()?;
    let dest_file = tmp_dir.join(name);

    let redirect_policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("Too many redirects while downloading update.");
        }
        let target = attempt.url();
        let allowed = target.scheme() == "https"
            && matches!(
                target.host_str(),
                Some(
                    "github.com"
                        | "objects.githubusercontent.com"
                        | "release-assets.githubusercontent.com"
                )
            );
        if allowed {
            attempt.follow()
        } else {
            attempt.error("Refused redirect to untrusted update host.")
        }
    });

    let client = reqwest::Client::builder()
        .timeout(DOWNLOAD_TIMEOUT)
        .redirect(redirect_policy)
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    emit_progress(app, "downloading", 0, info.asset_size, None);
    let mut resp = client
        .get(url)
        .header("User-Agent", format!("Nabla/{CURRENT_VERSION}"))
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download returned HTTP {}", resp.status().as_u16()));
    }
    let total = resp.content_length().or(info.asset_size);

    let mut file = File::create(&dest_file).map_err(|e| format!("cannot create file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emitted: u64 = 0;

    let write_res: Result<(), String> = async {
        while let Some(bytes) = resp
            .chunk()
            .await
            .map_err(|e| format!("Download interrupted: {e}"))?
        {
            file.write_all(&bytes)
                .map_err(|e| format!("Write failed: {e}"))?;
            hasher.update(&bytes);
            downloaded += bytes.len() as u64;
            if downloaded.saturating_sub(last_emitted) >= 256 * 1024 {
                last_emitted = downloaded;
                emit_progress(app, "downloading", downloaded, total, None);
            }
        }
        file.flush().map_err(|e| format!("Flush failed: {e}"))?;
        Ok(())
    }
    .await;
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    emit_progress(app, "verifying", downloaded, total, None);
    let actual = hasher.finalize_hex();
    if let Err(err) = verify_downloaded_digest(
        &actual,
        info.asset_sha256.as_deref(),
        is_arch_package_name(name),
    ) {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    emit_progress(app, "installing", downloaded, total, None);
    let app_clone = app.clone();
    let dest_clone = dest_file.clone();
    let tmp_clone = tmp_dir.clone();
    tokio::task::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        if detect_arch_native() && is_arch_package_path(&dest_clone) {
            use std::os::unix::fs::OpenOptionsExt;
            let package = File::options().read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&dest_clone).map_err(|e| format!("Cannot open Arch package: {e}"))?;
            if !package.metadata().is_ok_and(|m| m.is_file() && m.len() == downloaded) {
                return Err("Arch package changed after download.".into());
            }
            if crate::privilege::install_arch(&app_clone, package, &actual)? {
                let _ = fs::remove_dir_all(&tmp_clone);
                emit_progress(&app_clone, "relaunching", 0, None, None);
                app_clone.request_restart();
                return Ok(UpdateInstallResult::default());
            }
        }
        apply_platform_installer(&app_clone, &dest_clone, &tmp_clone)
    })
    .await
    .map_err(|e| format!("Installer task failed: {e}"))?
}

#[cfg(target_os = "macos")]
fn resolve_macos_app_target() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.extension().and_then(|e| e.to_str()) == Some("app") {
                return ancestor.to_path_buf();
            }
        }
    }
    PathBuf::from("/Applications/Nabla.app")
}

#[cfg(target_os = "macos")]
fn apply_platform_installer(
    app: &tauri::AppHandle,
    dmg_path: &Path,
    tmp_dir: &Path,
) -> Result<UpdateInstallResult, String> {
    let mount_point = tmp_dir.join("mnt");
    let _ = std::process::Command::new("hdiutil")
        .args(["detach", "-force", mount_point.to_str().unwrap_or("")])
        .status();
    let _ = fs::remove_dir_all(&mount_point);
    fs::create_dir_all(&mount_point).map_err(|e| format!("cannot create mount dir: {e}"))?;

    let attach = std::process::Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-mountpoint",
            mount_point.to_str().unwrap_or("/tmp/nabla-mnt"),
            dmg_path.to_str().unwrap_or(""),
        ])
        .output()
        .map_err(|e| format!("hdiutil attach failed: {e}"))?;
    if !attach.status.success() {
        return Err(format!(
            "Could not mount DMG: {}",
            String::from_utf8_lossy(&attach.stderr).trim()
        ));
    }

    let source_app = mount_point.join("Nabla.app");
    if !source_app.is_dir() {
        let _ = std::process::Command::new("hdiutil")
            .args(["detach", "-force", mount_point.to_str().unwrap_or("")])
            .status();
        return Err("Nabla.app was not found inside the downloaded DMG.".to_string());
    }

    let target_app = resolve_macos_app_target();
    let staging_app = target_app.with_extension("app.new");
    let backup_app = target_app.with_extension("app.old");
    let _ = fs::remove_dir_all(&staging_app);
    let _ = fs::remove_dir_all(&backup_app);

    let copy_status = std::process::Command::new("ditto")
        .args([&source_app, &staging_app])
        .status();
    let _ = std::process::Command::new("hdiutil")
        .args(["detach", "-force", mount_point.to_str().unwrap_or("")])
        .status();

    if !copy_status.map(|s| s.success()).unwrap_or(false) {
        let _ = fs::remove_dir_all(&staging_app);
        return Err(format!(
            "Could not copy update into {} (check folder permissions).",
            target_app.display()
        ));
    }

    if target_app.exists() {
        fs::rename(&target_app, &backup_app)
            .map_err(|e| format!("Could not move current app aside: {e}"))?;
    }
    if let Err(err) = fs::rename(&staging_app, &target_app) {
        let _ = fs::rename(&backup_app, &target_app);
        return Err(format!("Could not install new app bundle: {err}"));
    }
    let _ = fs::remove_dir_all(&backup_app);
    let _ = std::process::Command::new("xattr")
        .args(["-dr", "com.apple.quarantine", target_app.to_str().unwrap_or("")])
        .status();
    let _ = fs::remove_file(dmg_path);

    emit_progress(app, "relaunching", 0, None, None);
    let target_str = target_app.to_string_lossy().to_string();
    let _ = std::process::Command::new("sh")
        .args(["-c", "sleep 0.5 && open -n \"$1\"", "_", &target_str])
        .spawn();
    app.exit(0);
    Ok(UpdateInstallResult::default())
}

#[cfg(target_os = "windows")]
fn apply_platform_installer(
    app: &tauri::AppHandle,
    exe_path: &Path,
    _tmp_dir: &Path,
) -> Result<UpdateInstallResult, String> {
    emit_progress(app, "relaunching", 0, None, None);
    std::process::Command::new(exe_path)
        .spawn()
        .map_err(|e| format!("Could not launch installer: {e}"))?;
    app.exit(0);
    Ok(UpdateInstallResult::default())
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn apply_platform_installer(
    app: &tauri::AppHandle,
    package_path: &Path,
    tmp_dir: &Path,
) -> Result<UpdateInstallResult, String> {
    if is_arch_package_path(package_path) {
        return prepare_arch_package_handoff(tmp_dir, package_path);
    }

    let is_appimage = package_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".appimage"));

    if is_appimage {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(package_path, fs::Permissions::from_mode(0o755));
        }

        if let Some(current_appimage) = std::env::var_os("APPIMAGE").map(PathBuf::from)
            && let Some(parent) = current_appimage.parent()
        {
            let staging = parent.join(".nabla-update.AppImage.new");
            let backup = parent.join(".nabla-update.AppImage.old");
            let _ = fs::remove_file(&staging);
            let _ = fs::remove_file(&backup);

            fs::copy(package_path, &staging)
                .map_err(|e| format!("Could not stage new AppImage: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&staging, fs::Permissions::from_mode(0o755));
            }
            if current_appimage.exists() {
                fs::rename(&current_appimage, &backup)
                    .map_err(|e| format!("Could not move current AppImage aside: {e}"))?;
            }
            if let Err(err) = fs::rename(&staging, &current_appimage) {
                let _ = fs::rename(&backup, &current_appimage);
                return Err(format!("Could not install new AppImage: {err}"));
            }
            let _ = fs::remove_file(&backup);
            let _ = fs::remove_file(package_path);

            emit_progress(app, "relaunching", 0, None, None);
            let _ = std::process::Command::new(&current_appimage).spawn();
            app.exit(0);
            return Ok(UpdateInstallResult::default());
        }

        emit_progress(app, "relaunching", 0, None, None);
        std::process::Command::new(package_path)
            .spawn()
            .map_err(|e| format!("Could not launch downloaded AppImage: {e}"))?;
        app.exit(0);
        return Ok(UpdateInstallResult::default());
    }

    std::process::Command::new("xdg-open")
        .arg(package_path)
        .spawn()
        .map_err(|e| format!("Could not open .deb package: {e}"))?;
    Ok(UpdateInstallResult::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_prerelease_and_ordering() {
        assert!(is_newer_version("v0.5.0", "0.4.0"));
        assert!(is_newer_version("0.4.1", "0.4.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(is_newer_version("0.5.0", "0.5.0-rc.1"));
        assert!(!is_newer_version("0.5.0-rc.1", "0.5.0"));
        assert!(!is_newer_version("0.4.0", "0.4.0"));
        assert!(!is_newer_version("0.3.9", "0.4.0"));
    }

    #[test]
    fn updater_validation_rejects_traversal_and_untrusted_urls() {
        assert!(validate_asset_name("Nabla_0.5.0_amd64.deb").is_ok());
        assert!(validate_asset_name("../evil.deb").is_err());
        assert!(validate_asset_name("/etc/passwd").is_err());
        assert!(validate_asset_name("sub/file.deb").is_err());

        assert!(
            validate_download_url(
                "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.deb"
            )
            .is_ok()
        );
        assert!(
            validate_download_url(
                "https://github.com/ipepio/nabla/releases/download/../../other/repo/evil.deb"
            )
            .is_err()
        );
        assert!(validate_download_url("https://evil.example/file.deb").is_err());
    }

    #[test]
    fn parses_github_release_and_picks_platform_asset() {
        let payload = r#"{
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/ipepio/nabla/releases/tag/v0.5.0",
            "body": "Bug fixes and improvements",
            "assets": [
                {
                    "name": "Nabla_0.5.0_aarch64.dmg",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_aarch64.dmg",
                    "size": 190000000,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                },
                {
                    "name": "Nabla_0.5.0_x64-setup.exe",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_x64-setup.exe",
                    "size": 50000000
                },
                {
                    "name": "Nabla_0.5.0_amd64.deb",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.deb",
                    "size": 95000000
                }
            ]
        }"#;
        let info = parse_release_payload(payload, "0.4.0").unwrap();
        assert!(info.available);
        assert_eq!(info.latest_version, "0.5.0");
        assert!(info.asset_name.is_some());
        assert!(info.asset_url.is_some());
    }

    #[test]
    fn picks_appimage_or_deb_on_linux_depending_on_runtime() {
        let assets: Vec<Value> = serde_json::from_str(
            r#"[
                {
                    "name": "Nabla_0.5.0_amd64.deb",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.deb",
                    "size": 95000000
                },
                {
                    "name": "Nabla_0.5.0_amd64.AppImage",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.AppImage",
                    "size": 98000000
                }
            ]"#,
        )
        .unwrap();

        let deb = pick_asset_for_target(&assets, "linux", "x86_64", false).unwrap();
        assert_eq!(deb.0, "Nabla_0.5.0_amd64.deb");

        let appimage = pick_asset_for_target(&assets, "linux", "x86_64", true).unwrap();
        assert_eq!(appimage.0, "Nabla_0.5.0_amd64.AppImage");
    }

    #[test]
    fn detects_arch_native_only_for_usr_bin_arch_without_appimage() {
        let arch = "NAME=\"Arch Linux\"\nID=arch\nID_LIKE=arch\n";
        assert!(is_arch_os_release(arch));
        assert!(is_arch_os_release("ID=manjaro\nID_LIKE=\"arch\"\n"));
        assert!(!is_arch_os_release("ID=ubuntu\nID_LIKE=debian\n"));

        assert!(is_arch_native_install(
            Some(Path::new("/usr/bin/nabla")),
            Some(arch),
            false
        ));
        assert!(!is_arch_native_install(
            Some(Path::new("/usr/bin/nabla")),
            Some("ID=ubuntu\n"),
            false
        ));
        assert!(!is_arch_native_install(
            Some(Path::new("/usr/bin/nabla")),
            Some(arch),
            true
        ));
        assert!(!is_arch_native_install(
            Some(Path::new("/opt/nabla/nabla")),
            Some(arch),
            false
        ));
        assert!(!is_arch_native_install(None, Some(arch), false));
    }

    #[test]
    fn arch_native_selects_only_compatible_pkg_without_deb_or_appimage_fallback() {
        let assets: Vec<Value> = serde_json::from_str(
            r#"[
                {
                    "name": "Nabla_0.5.0_amd64.deb",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.deb",
                    "size": 95000000
                },
                {
                    "name": "Nabla_0.5.0_amd64.AppImage",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/Nabla_0.5.0_amd64.AppImage",
                    "size": 98000000
                },
                {
                    "name": "nabla-bin-0.4.9-1-x86_64.pkg.tar.zst",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/nabla-bin-0.4.9-1-x86_64.pkg.tar.zst",
                    "size": 90000000
                },
                {
                    "name": "nabla-bin-0.5.0-1-aarch64.pkg.tar.zst",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/nabla-bin-0.5.0-1-aarch64.pkg.tar.zst",
                    "size": 90000000
                },
                {
                    "name": "nabla-bin-0.5.0-1-x86_64.pkg.tar.zst",
                    "browser_download_url": "https://github.com/ipepio/nabla/releases/download/v0.5.0/nabla-bin-0.5.0-1-x86_64.pkg.tar.zst",
                    "size": 91000000,
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                }
            ]"#,
        )
        .unwrap();

        let pkg = pick_asset_for_target_with_arch_native(
            &assets, "linux", "x86_64", false, true, "0.5.0",
        )
        .unwrap();
        assert_eq!(pkg.0, "nabla-bin-0.5.0-1-x86_64.pkg.tar.zst");
        assert_eq!(
            pkg.3.as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );

        let arm = pick_asset_for_target_with_arch_native(
            &assets, "linux", "aarch64", false, true, "0.5.0",
        )
        .unwrap();
        assert_eq!(arm.0, "nabla-bin-0.5.0-1-aarch64.pkg.tar.zst");

        let no_pkg: Vec<Value> = assets
            .iter()
            .filter(|a| !a["name"].as_str().unwrap().ends_with(".pkg.tar.zst"))
            .cloned()
            .collect();
        assert!(
            pick_asset_for_target_with_arch_native(&no_pkg, "linux", "x86_64", true, true, "0.5.0")
                .is_none()
        );

        // AppImage and .deb selection remain untouched when not Arch native.
        assert_eq!(
            pick_asset_for_target_with_arch_native(
                &assets, "linux", "x86_64", false, false, "0.5.0"
            )
            .unwrap()
            .0,
            "Nabla_0.5.0_amd64.deb"
        );
        assert_eq!(
            pick_asset_for_target_with_arch_native(
                &assets, "linux", "x86_64", true, false, "0.5.0"
            )
            .unwrap()
            .0,
            "Nabla_0.5.0_amd64.AppImage"
        );
    }

    #[test]
    fn arch_package_requires_valid_published_digest_but_other_targets_keep_optional_digest() {
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert!(verify_downloaded_digest(digest, Some(&digest.to_uppercase()), true).is_ok());
        assert!(verify_downloaded_digest("deadbeef", Some(digest), true).is_err());
        assert!(verify_downloaded_digest(digest, Some("short"), true).is_err());
        assert!(verify_downloaded_digest(digest, None, false).is_ok());
        let missing = verify_downloaded_digest(digest, None, true).unwrap_err();
        assert!(missing.contains("SHA-256") && missing.contains("GitHub release"));
    }

    #[test]
    fn arch_handoff_quotes_the_safe_path_and_explains_missing_fallback() {
        let root =
            std::env::temp_dir().join(format!("nabla-arch-handoff-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let tmp = root.join("tmp dir");
        std::fs::create_dir_all(&tmp).unwrap();
        let package = tmp.join("nabla-bin-0.5.0-1-x86_64.pkg.tar.zst");
        std::fs::write(&package, b"package").unwrap();

        let result = prepare_arch_package_handoff(&tmp, &package).unwrap();
        let canonical = std::fs::canonicalize(&package).unwrap();
        assert_eq!(result.package_path.as_deref(), canonical.to_str());
        let command = result.manual_command.unwrap();
        assert!(command.starts_with("sudo pacman -U '"));
        assert!(command.contains(canonical.to_str().unwrap()));
        assert!(command.ends_with(".pkg.tar.zst'"));

        let quoted = shell_quote("/tmp/it's here/nabla.pkg.tar.zst").unwrap();
        assert_eq!(quoted, "'/tmp/it'\\''s here/nabla.pkg.tar.zst'");
        assert!(shell_quote("bad\npath").is_none());

        let missing = tmp.join("missing.pkg.tar.zst");
        let err = prepare_arch_package_handoff(&tmp, &missing).unwrap_err();
        assert!(err.contains("GitHub release") && err.contains("pacman -U"));

        let outside = root.join("outside.pkg.tar.zst");
        std::fs::write(&outside, b"outside").unwrap();
        let err = prepare_arch_package_handoff(&tmp, &outside).unwrap_err();
        assert!(err.contains("GitHub release"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sha256_matches_standard_test_vector() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
