//! Bundled `pi` runtime resolution (`@earendil-works/pi-coding-agent` + portable Node).
//!
//! Resolution order when Nabla spawns `pi` (RPC sessions, CLI commands, probes):
//!
//! 1. If `settings.pi_binary` is a custom path (anything other than `"pi"` or empty),
//!    honor that override verbatim.
//! 2. Otherwise, check the embedded runtime bundled into standalone installers:
//!    `<resource_dir>/pi-runtime/bin/node(.exe)` (preferred — keeping Node under
//!    `Resources/` instead of macOS `Contents/MacOS/` prevents LaunchServices
//!    from spawning a duplicate `exec` Dock icon for every pi session) or the
//!    legacy sidecar `<exe_dir>/nabla-node(.exe)`, together with
//!    `<resource_dir>/pi-runtime/node_modules/@earendil-works/pi-coding-agent/dist/cli.js`.
//!    When both exist, Nabla invokes `<node> <cli.js> ...` with `NODE_PATH`
//!    pointing at `<resource_dir>/pi-runtime/node_modules` so extensions like
//!    `nabla-subagents.ts` resolve `@earendil-works/pi-coding-agent` and `typebox`
//!    with zero external Node or `pi` installation on the user's machine.
//! 3. Otherwise (e.g. local `pnpm tauri dev` without a prepared bundle), fall back
//!    to `pi` on `PATH`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();
static AGENT_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Records Tauri's resolved `resource_dir()` once at app startup.
pub fn init_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

/// Nabla's isolated pi agent directory (`<data_dir>/pi-agent`), passed via
/// `PI_CODING_AGENT_DIR` so Nabla never inherits or mutates `~/.pi/agent/`.
pub fn default_agent_dir(data_dir: &Path) -> PathBuf {
    strip_windows_verbatim_prefix(&data_dir.join("pi-agent"))
}

/// Records Nabla's isolated `PI_CODING_AGENT_DIR` once at app startup.
pub fn init_agent_dir(dir: PathBuf) {
    let _ = AGENT_DIR.set(strip_windows_verbatim_prefix(&dir));
}

/// Returns Nabla's isolated `PI_CODING_AGENT_DIR` when initialized.
pub fn agent_dir() -> Option<&'static Path> {
    AGENT_DIR.get().map(PathBuf::as_path)
}

/// How to spawn `pi`: the executable, any leading arguments (e.g. `cli.js`), and
/// an optional `NODE_PATH` so runtime extensions can import pi's packages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPi {
    pub program: PathBuf,
    pub prefix_args: Vec<String>,
    pub node_path: Option<PathBuf>,
}

const PI_CLI_REL: &[&str] = &[
    "pi-runtime",
    "node_modules",
    "@earendil-works",
    "pi-coding-agent",
    "dist",
    "cli.js",
];

const PI_NODE_MODULES_REL: &[&str] = &["pi-runtime", "node_modules"];

const PI_CODING_AGENT_ENTRY_REL: &[&str] = &[
    "pi-runtime",
    "node_modules",
    "@earendil-works",
    "pi-coding-agent",
    "dist",
    "index.js",
];

fn bundled_node_name() -> &'static str {
    if cfg!(windows) {
        "node.exe"
    } else {
        "node"
    }
}

fn sidecar_node_name() -> &'static str {
    if cfg!(windows) {
        "nabla-node.exe"
    } else {
        "nabla-node"
    }
}

/// Strips Windows verbatim path prefixes (`\\?\` and `\\?\UNC\`) that Tauri's
/// `resource_dir()` / `canonicalize()` produce. Node.js 22's `realpathSync`
/// crashes with `EISDIR: illegal operation on a directory, lstat 'C:'` when
/// its main script path starts with `\\?\C:\...`.
fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

fn join_parts(base: &Path, parts: &[&str]) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in parts {
        out.push(part);
    }
    out
}

/// Pure resolution helper (injectable paths for unit tests).
pub fn resolve_pi_with_paths(
    configured_binary: &str,
    exe_dir: Option<&Path>,
    resource_dir: Option<&Path>,
) -> ResolvedPi {
    let trimmed = configured_binary.trim();
    if !trimmed.is_empty() && trimmed != "pi" {
        return ResolvedPi {
            program: PathBuf::from(trimmed),
            prefix_args: Vec::new(),
            node_path: None,
        };
    }

    let mut candidate_roots: Vec<PathBuf> = Vec::new();
    if let Some(res) = resource_dir {
        candidate_roots.push(res.join("resources"));
        candidate_roots.push(res.to_path_buf());
    }
    if let Some(exe) = exe_dir {
        candidate_roots.push(exe.join("resources"));
        candidate_roots.push(exe.to_path_buf());
        if let Some(parent) = exe.parent() {
            candidate_roots.push(parent.join("Resources").join("resources"));
            candidate_roots.push(parent.join("Resources"));
        }
    }

    let legacy_sidecar = exe_dir
        .map(|exe| exe.join(sidecar_node_name()))
        .filter(|p| p.is_file());

    for root in candidate_roots {
        let cli_js = join_parts(&root, PI_CLI_REL);
        if !cli_js.is_file() {
            continue;
        }
        let resource_node = root.join("pi-runtime").join("bin").join(bundled_node_name());
        let node_bin = if resource_node.is_file() {
            Some(resource_node)
        } else {
            legacy_sidecar.clone()
        };
        if let Some(program) = node_bin {
            let node_modules = join_parts(&root, PI_NODE_MODULES_REL);
            let clean_program = strip_windows_verbatim_prefix(&program);
            let clean_cli_js = strip_windows_verbatim_prefix(&cli_js);
            let clean_node_modules = node_modules
                .is_dir()
                .then(|| strip_windows_verbatim_prefix(&node_modules));
            return ResolvedPi {
                program: clean_program,
                prefix_args: vec![clean_cli_js.to_string_lossy().to_string()],
                node_path: clean_node_modules,
            };
        }
    }

    ResolvedPi {
        program: PathBuf::from("pi"),
        prefix_args: Vec::new(),
        node_path: None,
    }
}

/// Resolves the `pi` invocation for the current running Nabla process.
pub fn resolve_pi(configured_binary: &str) -> ResolvedPi {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let res_dir = RESOURCE_DIR.get().map(PathBuf::as_path);
    resolve_pi_with_paths(configured_binary, exe_dir.as_deref(), res_dir)
}

/// Resolves a Node.js executable for lightweight helper scripts (such as the
/// MCP stdio-to-HTTP bridge), preferring Nabla's bundled Node 22 binary before
/// searching `PATH`.
pub fn resolve_node_with_paths(
    exe_dir: Option<&Path>,
    resource_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidate_roots: Vec<PathBuf> = Vec::new();
    if let Some(res) = resource_dir {
        candidate_roots.push(res.join("resources"));
        candidate_roots.push(res.to_path_buf());
    }
    if let Some(exe) = exe_dir {
        candidate_roots.push(exe.join("resources"));
        candidate_roots.push(exe.to_path_buf());
        if let Some(parent) = exe.parent() {
            candidate_roots.push(parent.join("Resources").join("resources"));
            candidate_roots.push(parent.join("Resources"));
        }
    }

    for root in candidate_roots {
        let resource_node = root.join("pi-runtime").join("bin").join(bundled_node_name());
        if resource_node.is_file() {
            return Some(strip_windows_verbatim_prefix(&resource_node));
        }
    }

    if let Some(legacy_sidecar) = exe_dir
        .map(|exe| exe.join(sidecar_node_name()))
        .filter(|p| p.is_file())
    {
        return Some(strip_windows_verbatim_prefix(&legacy_sidecar));
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bundled_node_name());
        if candidate.is_file() {
            return Some(strip_windows_verbatim_prefix(&candidate));
        }
    }
    None
}

/// Resolves Node.js for the current running Nabla process.
pub fn resolve_node() -> Option<PathBuf> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let res_dir = RESOURCE_DIR.get().map(PathBuf::as_path);
    resolve_node_with_paths(exe_dir.as_deref(), res_dir)
}

/// Bundled Node + Pi SDK entry for lightweight one-shot helpers that must use
/// the same runtime and credentials as the sessions, without spawning `pi`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPiSdk {
    pub node: PathBuf,
    pub coding_agent_entry: PathBuf,
    pub node_modules: PathBuf,
}

/// Pure resolution helper for the bundled Pi SDK (injectable paths for tests).
pub fn resolve_pi_sdk_with_paths(
    exe_dir: Option<&Path>,
    resource_dir: Option<&Path>,
) -> Option<ResolvedPiSdk> {
    let mut candidate_roots: Vec<PathBuf> = Vec::new();
    if let Some(res) = resource_dir {
        candidate_roots.push(res.join("resources"));
        candidate_roots.push(res.to_path_buf());
    }
    if let Some(exe) = exe_dir {
        candidate_roots.push(exe.join("resources"));
        candidate_roots.push(exe.to_path_buf());
        if let Some(parent) = exe.parent() {
            candidate_roots.push(parent.join("Resources").join("resources"));
            candidate_roots.push(parent.join("Resources"));
        }
    }

    let legacy_sidecar = exe_dir
        .map(|exe| exe.join(sidecar_node_name()))
        .filter(|p| p.is_file());

    for root in candidate_roots {
        let entry = join_parts(&root, PI_CODING_AGENT_ENTRY_REL);
        if !entry.is_file() {
            continue;
        }
        let resource_node = root
            .join("pi-runtime")
            .join("bin")
            .join(bundled_node_name());
        let node = if resource_node.is_file() {
            resource_node
        } else if let Some(legacy) = legacy_sidecar.clone() {
            legacy
        } else {
            continue;
        };
        let node_modules = join_parts(&root, PI_NODE_MODULES_REL);
        return Some(ResolvedPiSdk {
            node: strip_windows_verbatim_prefix(&node),
            coding_agent_entry: strip_windows_verbatim_prefix(&entry),
            node_modules: strip_windows_verbatim_prefix(&node_modules),
        });
    }
    None
}

/// In an unbundled dev build the session CLI is normally an npm symlink.
/// Resolve its sibling SDK, never a package in the active workspace.
#[cfg(any(debug_assertions, test))]
fn development_sdk(cli: &Path, node: &Path) -> Option<ResolvedPiSdk> {
    let cli = cli.canonicalize().ok()?;
    if !cli.is_file() || !node.is_file() || cli.file_name()? != "cli.js" {
        return None;
    }
    let mut dist = cli.parent()?;
    if dist.ends_with("bundle") {
        dist = dist.parent()?;
    }
    if !dist.ends_with("@earendil-works/pi-coding-agent/dist") {
        return None;
    }
    let entry = dist.join("index.js");
    if !entry.is_file() {
        return None;
    }
    Some(ResolvedPiSdk {
        node: node.to_path_buf(),
        coding_agent_entry: strip_windows_verbatim_prefix(&entry),
        node_modules: strip_windows_verbatim_prefix(dist.parent()?.parent()?.parent()?),
    })
}

/// Release builds use only the packaged runtime. Debug builds can also use
/// the same installation as the Pi CLI already selected for dev sessions.
pub fn resolve_pi_sdk(_configured_binary: &str) -> Option<ResolvedPiSdk> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let res_dir = RESOURCE_DIR.get().map(PathBuf::as_path);
    let bundled = resolve_pi_sdk_with_paths(exe_dir.as_deref(), res_dir);
    #[cfg(debug_assertions)]
    if bundled.is_none() {
        let path = std::env::var_os("PATH")?;
        let find = |name: &str| {
            std::env::split_paths(&path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|file| file.is_file())
        };
        let cli = match _configured_binary.trim() {
            "" | "pi" => find("pi")?,
            custom if Path::new(custom).is_absolute() => PathBuf::from(custom),
            _ => return None,
        };
        return development_sdk(&cli, &find(bundled_node_name())?);
    }
    bundled
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nabla_pi_runtime_{}_{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn custom_binary_override_bypasses_bundled_runtime() {
        let dir = temp_dir("override");
        let resolved = resolve_pi_with_paths("/custom/bin/pi", Some(&dir), Some(&dir));
        assert_eq!(resolved.program, PathBuf::from("/custom/bin/pi"));
        assert!(resolved.prefix_args.is_empty());
        assert!(resolved.node_path.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_resource_node_preferred_over_legacy_sidecar() {
        let dir = temp_dir("resource_node");
        let exe_dir = dir.join("exe");
        let res_dir = dir.join("res");
        fs::create_dir_all(&exe_dir).unwrap();
        let legacy_node = exe_dir.join(sidecar_node_name());
        fs::write(&legacy_node, b"legacy").unwrap();

        let resource_node = res_dir
            .join("resources")
            .join("pi-runtime")
            .join("bin")
            .join(bundled_node_name());
        fs::create_dir_all(resource_node.parent().unwrap()).unwrap();
        fs::write(&resource_node, b"resource-node").unwrap();

        let cli_js = join_parts(&res_dir.join("resources"), PI_CLI_REL);
        fs::create_dir_all(cli_js.parent().unwrap()).unwrap();
        fs::write(&cli_js, b"// stub cli").unwrap();

        let resolved = resolve_pi_with_paths("pi", Some(&exe_dir), Some(&res_dir));
        assert_eq!(resolved.program, resource_node);
        assert_eq!(
            resolved.prefix_args,
            vec![cli_js.to_string_lossy().to_string()]
        );
        assert_eq!(
            resolved.node_path,
            Some(join_parts(&res_dir.join("resources"), PI_NODE_MODULES_REL))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_runtime_used_when_node_and_cli_exist() {
        let dir = temp_dir("bundled");
        let exe_dir = dir.join("exe");
        let res_dir = dir.join("res");
        fs::create_dir_all(&exe_dir).unwrap();
        let node_bin = exe_dir.join(sidecar_node_name());
        fs::write(&node_bin, b"stub-node").unwrap();

        let cli_js = join_parts(&res_dir.join("resources"), PI_CLI_REL);
        fs::create_dir_all(cli_js.parent().unwrap()).unwrap();
        fs::write(&cli_js, b"// stub cli").unwrap();

        let resolved = resolve_pi_with_paths("pi", Some(&exe_dir), Some(&res_dir));
        assert_eq!(resolved.program, node_bin);
        assert_eq!(resolved.prefix_args, vec![cli_js.to_string_lossy().to_string()]);
        assert_eq!(
            resolved.node_path,
            Some(join_parts(&res_dir.join("resources"), PI_NODE_MODULES_REL))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strips_windows_verbatim_prefixes_for_node() {
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\C:\Users\me\AppData\Local\Nabla\cli.js")),
            PathBuf::from(r"C:\Users\me\AppData\Local\Nabla\cli.js")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new(r"\\?\UNC\server\share\Nabla\cli.js")),
            PathBuf::from(r"\\server\share\Nabla\cli.js")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new("/Applications/Nabla.app/Contents/Resources")),
            PathBuf::from("/Applications/Nabla.app/Contents/Resources")
        );
    }

    #[test]
    fn falls_back_to_path_pi_when_bundle_absent() {
        let dir = temp_dir("fallback");
        let resolved = resolve_pi_with_paths("pi", Some(&dir), Some(&dir));
        assert_eq!(resolved.program, PathBuf::from("pi"));
        assert!(resolved.prefix_args.is_empty());
        assert!(resolved.node_path.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn development_helpers_follow_the_cli_to_its_own_sdk() {
        let dir = temp_dir("dev_sdk");
        let modules = dir.join("node_modules");
        let dist = modules.join("@earendil-works/pi-coding-agent/dist");
        fs::create_dir_all(dist.join("bundle")).unwrap();
        let cli = dist.join("bundle/cli.js");
        let node = dir.join("node");
        fs::write(&node, "").unwrap();
        fs::write(&cli, "").unwrap();
        assert!(development_sdk(&cli, &node).is_none());
        fs::write(dist.join("index.js"), "").unwrap();
        #[cfg(unix)]
        let cli = {
            let link = dir.join("pi");
            std::os::unix::fs::symlink(&cli, &link).unwrap();
            link
        };
        let sdk = development_sdk(&cli, &node).unwrap();
        assert_eq!(sdk.node_modules, strip_windows_verbatim_prefix(&modules.canonicalize().unwrap()));
        assert!(sdk.coding_agent_entry.ends_with("dist/index.js"));
        fs::write(dir.join("cli.js"), "").unwrap();
        assert!(development_sdk(&dir.join("cli.js"), &node).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resolves_bundled_pi_sdk_for_embedded_helpers() {
        let dir = temp_dir("sdk");
        let exe_dir = dir.join("exe");
        let res_dir = dir.join("res");
        fs::create_dir_all(&exe_dir).unwrap();
        let root = res_dir.join("resources");
        let node_bin = root.join("pi-runtime").join("bin").join(bundled_node_name());
        fs::create_dir_all(node_bin.parent().unwrap()).unwrap();
        fs::write(&node_bin, b"node").unwrap();
        let entry = join_parts(&root, PI_CODING_AGENT_ENTRY_REL);
        fs::create_dir_all(entry.parent().unwrap()).unwrap();
        fs::write(&entry, b"// sdk").unwrap();
        let modules = join_parts(&root, PI_NODE_MODULES_REL);
        fs::create_dir_all(&modules).unwrap();

        let resolved = resolve_pi_sdk_with_paths(Some(&exe_dir), Some(&res_dir))
            .expect("bundled sdk resolves");
        assert_eq!(resolved.node, node_bin);
        assert_eq!(resolved.coding_agent_entry, entry);
        assert_eq!(resolved.node_modules, modules);
        assert!(
            resolve_pi_sdk_with_paths(Some(&exe_dir), Some(&dir.join("missing"))).is_none(),
            "no runtime means no SDK resolution, never a global fallback"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
