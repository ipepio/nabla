//! Dynamic ACP v1 model and effort discovery + on-disk cache.
//!
//! Queries ACP agents using `initialize` -> `session/options` (falling back to
//! `session/new` + `session/close`) to learn the real models and
//! `category: "thought_level"` effort values each CLI currently exposes, and
//! persists them in `<data_dir>/acp-models-cache.json` so the model picker
//! stays instant on boot and never falls back to stale hardcoded aliases.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::catalog::{self, AcpLaunchSpec};
use super::protocol;

const CACHE_FILE_NAME: &str = "acp-models-cache.json";
const CACHE_VERSION: u32 = 1;
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Cached ACP catalogs older than 6 hours are eligible for a quiet background
/// refresh on boot; manual refresh always re-probes immediately.
pub const CACHE_STALE_SECS: u64 = 6 * 3600;

/// One model discovered from an ACP agent's `configOptions` or legacy
/// `models.availableModels`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAcpModel {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Discovered models and effort levels for one ACP agent id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredAcpCatalog {
    pub models: Vec<DiscoveredAcpModel>,
    /// `configId` of the ACP v1 `category: "thought_level"` option (e.g.
    /// `"effort"`, `"reasoning_effort"`, `"thought_level"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_config_id: Option<String>,
    /// Supported effort values reported by the adapter.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effort_levels: Vec<String>,
    /// Epoch seconds when this catalog was last discovered.
    pub updated_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcpCatalogCacheFile {
    #[serde(default = "cache_version")]
    version: u32,
    #[serde(default)]
    agents: HashMap<String, DiscoveredAcpCatalog>,
}

impl Default for AcpCatalogCacheFile {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            agents: HashMap::new(),
        }
    }
}

fn cache_version() -> u32 {
    CACHE_VERSION
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

static MEM_CACHE: OnceLock<Mutex<HashMap<PathBuf, AcpCatalogCacheFile>>> = OnceLock::new();
static IN_FLIGHT_PROBES: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CACHE_FILE_NAME)
}

fn load_cache_file(data_dir: &Path) -> AcpCatalogCacheFile {
    let mem = MEM_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = mem.lock()
        && let Some(cached) = guard.get(data_dir)
    {
        return cached.clone();
    }
    let parsed = fs::read_to_string(cache_path(data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str::<AcpCatalogCacheFile>(&raw).ok())
        .filter(|file| file.version == CACHE_VERSION)
        .unwrap_or_default();
    if let Ok(mut guard) = mem.lock() {
        guard.insert(data_dir.to_path_buf(), parsed.clone());
    }
    parsed
}

fn write_cache_file(data_dir: &Path, file: &AcpCatalogCacheFile) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| format!("failed to create data dir: {e}"))?;
    let path = cache_path(data_dir);
    let tmp = data_dir.join(format!(
        "{CACHE_FILE_NAME}.{}.tmp",
        std::process::id()
    ));
    let body = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    fs::write(&tmp, body).map_err(|e| format!("failed to write ACP models cache: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| format!("failed to persist ACP models cache: {e}"))?;
    let mem = MEM_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = mem.lock() {
        guard.insert(data_dir.to_path_buf(), file.clone());
    }
    Ok(())
}

/// Fast, non-blocking read of one ACP agent's cached catalog (0 subprocesses).
pub fn cached_catalog(data_dir: &Path, agent_id: &str) -> Option<DiscoveredAcpCatalog> {
    load_cache_file(data_dir).agents.remove(agent_id)
}

/// Formats a clear UI label for an ACP model option. For `"default"` entries
/// whose short description names the resolved model (e.g. Claude Code's
/// `name: "Default (recommended)", description: "Opus 5.6"`), includes the
/// resolved model name directly so the human knows what Default runs.
fn format_model_label(value: &str, name: &str, description: Option<&str>) -> String {
    let trimmed_name = name.trim();
    if value == "default"
        && let Some(desc) = description.map(str::trim).filter(|d| !d.is_empty())
        && desc.len() <= 32
        && !desc.contains('\n')
        && !desc.ends_with('.')
        && !trimmed_name.contains(desc)
    {
        return format!("Default ({desc})");
    }
    if trimmed_name.is_empty() {
        value.to_string()
    } else {
        trimmed_name.to_string()
    }
}

/// Parses models and effort options from an ACP `session/options` or
/// `session/new` result payload.
pub fn parse_catalog_from_acp_response(result: &Value) -> Option<DiscoveredAcpCatalog> {
    let effort = protocol::effort_config_option(result);
    let effort_config_id = effort.as_ref().map(|e| e.id.clone());
    let effort_levels = effort.map(|e| e.values).unwrap_or_default();

    let mut models = Vec::new();
    let mut seen = HashSet::new();

    if let Some(config_options) = result.get("configOptions").and_then(Value::as_array)
        && let Some(model_opt) = config_options.iter().find(|opt| {
            opt.get("category").and_then(Value::as_str) == Some("model")
                || opt.get("id").and_then(Value::as_str) == Some("model")
        })
        && let Some(choices) = model_opt.get("options").and_then(Value::as_array)
    {
        for choice in choices {
            let Some(value) = choice
                .get("value")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            if !seen.insert(value.to_string()) {
                continue;
            }
            let raw_name = choice.get("name").and_then(Value::as_str).unwrap_or(value);
            let desc = choice
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            models.push(DiscoveredAcpModel {
                id: value.to_string(),
                name: format_model_label(value, raw_name, desc),
                description: desc.map(str::to_string),
            });
        }
    }

    // Fallback for legacy ACP v0 adapters that only return `models.availableModels`.
    if models.is_empty()
        && let Some(available) = result
            .get("models")
            .and_then(|m| m.get("availableModels"))
            .and_then(Value::as_array)
    {
        for entry in available {
            let Some(id) = entry
                .get("modelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                continue;
            };
            let raw_name = entry.get("name").and_then(Value::as_str).unwrap_or(id);
            let (base_id, clean_label, _) = catalog::split_effort_suffix(id, raw_name);
            if !seen.insert(base_id.clone()) {
                continue;
            }
            let desc = entry
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            models.push(DiscoveredAcpModel {
                id: base_id,
                name: clean_label,
                description: desc,
            });
        }
    }

    if models.is_empty() {
        return None;
    }

    Some(DiscoveredAcpCatalog {
        models,
        effort_config_id,
        effort_levels,
        updated_at: now_epoch_secs(),
    })
}

fn catalog_content_equal(a: &DiscoveredAcpCatalog, b: &DiscoveredAcpCatalog) -> bool {
    a.models == b.models
        && a.effort_config_id == b.effort_config_id
        && a.effort_levels == b.effort_levels
}

/// Persists a discovered catalog for `agent_id`. Returns `true` when the
/// models or effort list actually changed compared to what was cached.
pub fn store_catalog(
    data_dir: &Path,
    agent_id: &str,
    catalog: DiscoveredAcpCatalog,
) -> Result<bool, String> {
    let mut file = load_cache_file(data_dir);
    let changed = file
        .agents
        .get(agent_id)
        .is_none_or(|prev| !catalog_content_equal(prev, &catalog));
    file.agents.insert(agent_id.to_string(), catalog);
    write_cache_file(data_dir, &file)?;
    Ok(changed)
}

/// Opportunistically records models/efforts advertised by a live `session/new`
/// or `session/set_config_option` response without spawning an extra probe.
/// Returns `true` when the cached model/effort catalog changed.
pub fn record_from_session_response(
    data_dir: &Path,
    agent_id: &str,
    response: &Value,
) -> bool {
    // Antigravity keeps per-model effort lists via `agy models`; don't flatten
    // them with a single-model `session/new` response.
    if agent_id == "antigravity" {
        return false;
    }
    let Some(parsed) = parse_catalog_from_acp_response(response) else {
        return false;
    };
    store_catalog(data_dir, agent_id, parsed).unwrap_or(false)
}

fn kill_child_group(child: &mut Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::killpg(pgid, libc::SIGTERM);
            }
        }
    }
    let _ = child.kill();
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.wait();
}

/// Spawns one short-lived ACP adapter process, runs `initialize` ->
/// `session/options` (falling back to `session/new` + `session/close`), parses
/// its advertised models/efforts, and terminates the child process group.
pub fn probe_agent_catalog(
    spec: &AcpLaunchSpec,
    cwd: &Path,
) -> Result<DiscoveredAcpCatalog, String> {
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(cmd_dir) = Path::new(&spec.command)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        && !path_dirs.iter().any(|d| d == cmd_dir)
    {
        path_dirs.push(cmd_dir.to_path_buf());
    }
    for dir in catalog::extra_path_dirs() {
        if !path_dirs.iter().any(|d| d == &dir) {
            path_dirs.push(dir);
        }
    }
    if let Ok(joined) = std::env::join_paths(path_dirs) {
        cmd.env("PATH", joined);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn {} for model discovery: {e}", spec.name))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "ACP probe stdin unavailable".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ACP probe stdout unavailable".to_string())?;

    let (tx, rx) = mpsc::channel::<Value>();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(msg) = serde_json::from_str::<Value>(trimmed)
                && tx.send(msg).is_err()
            {
                break;
            }
        }
    });

    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    let send_and_wait = |stdin: &mut std::process::ChildStdin,
                         req_id: u64,
                         payload: &Value|
     -> Result<Value, String> {
        let mut frame = serde_json::to_string(payload)
            .map_err(|e| format!("failed to encode ACP probe frame: {e}"))?;
        frame.push('\n');
        stdin
            .write_all(frame.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|e| format!("failed to write ACP probe frame: {e}"))?;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "ACP model discovery timed out for {} after {}s",
                    spec.name,
                    PROBE_TIMEOUT.as_secs()
                ));
            }
            let msg = rx.recv_timeout(remaining).map_err(|_| {
                format!("ACP agent {} exited before answering discovery", spec.name)
            })?;
            if msg.get("method").is_none() && msg.get("id").and_then(Value::as_u64) == Some(req_id)
            {
                if let Some(err) = msg.get("error") {
                    let message = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("ACP JSON-RPC error");
                    return Err(message.to_string());
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    };

    let cwd_str = cwd.to_string_lossy().to_string();
    let probe_result = (|| -> Result<DiscoveredAcpCatalog, String> {
        let init_req = protocol::build_initialize_request(1);
        let init_result = send_and_wait(&mut stdin, 1, &init_req)?;

        let mut next_id = 2u64;
        if protocol::agent_supports_session_options(&init_result) {
            let opts_req = protocol::build_session_options_request(next_id, &cwd_str);
            let opts_id = next_id;
            next_id += 1;
            if let Ok(opts_res) = send_and_wait(&mut stdin, opts_id, &opts_req)
                && let Some(parsed) = parse_catalog_from_acp_response(&opts_res)
            {
                return Ok(parsed);
            }
        }

        let new_req = protocol::build_session_new_request_with_transport(
            next_id,
            &cwd_str,
            None,
            protocol::AcpMcpTransport::None,
            None,
            None,
        );
        let new_id = next_id;
        next_id += 1;
        let new_res = send_and_wait(&mut stdin, new_id, &new_req)?;

        if protocol::agent_supports_session_close(&init_result)
            && let Some(sid) = new_res.get("sessionId").and_then(Value::as_str)
        {
            let close_req = protocol::build_session_close_request(next_id, sid);
            let _ = send_and_wait(&mut stdin, next_id, &close_req);
        }

        parse_catalog_from_acp_response(&new_res).ok_or_else(|| {
            format!("{} did not report any selectable models", spec.name)
        })
    })();

    drop(stdin);
    kill_child_group(&mut child);
    probe_result
}

struct ProbeGuard {
    key: (PathBuf, String),
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let Some(lock) = IN_FLIGHT_PROBES.get()
            && let Ok(mut set) = lock.lock()
        {
            set.remove(&self.key);
        }
    }
}

fn try_acquire_probe(data_dir: &Path, agent_id: &str) -> Option<ProbeGuard> {
    let lock = IN_FLIGHT_PROBES.get_or_init(|| Mutex::new(HashSet::new()));
    let key = (data_dir.to_path_buf(), agent_id.to_string());
    let mut set = lock.lock().ok()?;
    if !set.insert(key.clone()) {
        return None;
    }
    Some(ProbeGuard { key })
}

/// Probes one ACP agent and updates `<data_dir>/acp-models-cache.json`.
/// Returns `Ok(true)` if the catalog changed, `Ok(false)` if unchanged or
/// skipped because a probe for this agent is already in flight.
pub fn refresh_agent_catalog(data_dir: &Path, agent_id: &str) -> Result<bool, String> {
    if agent_id == "antigravity" {
        catalog::clear_antigravity_models_cache();
        return Ok(true);
    }
    let Some(_guard) = try_acquire_probe(data_dir, agent_id) else {
        return Ok(false);
    };
    let spec = catalog::resolve_launch(data_dir, agent_id)?;
    let cwd = std::env::temp_dir();
    let discovered = probe_agent_catalog(&spec, &cwd)?;
    store_catalog(data_dir, agent_id, discovered)
}

/// Probes all installed & enabled ACP agents in parallel. When
/// `only_missing_or_stale` is true (boot warmup), skips agents whose cache is
/// younger than `CACHE_STALE_SECS`. Returns `true` if any catalog changed.
pub fn refresh_enabled_catalogs(data_dir: &Path, only_missing_or_stale: bool) -> bool {
    let agents = catalog::list_agents(data_dir);
    let now = now_epoch_secs();
    let mut handles = Vec::new();
    let mut any_changed = false;

    for agent in agents.into_iter().filter(|a| a.installed && a.enabled) {
        if agent.id == "antigravity" {
            if !only_missing_or_stale {
                catalog::clear_antigravity_models_cache();
                any_changed = true;
            }
            continue;
        }
        if only_missing_or_stale
            && let Some(cached) = cached_catalog(data_dir, &agent.id)
            && now.saturating_sub(cached.updated_at) < CACHE_STALE_SECS
        {
            continue;
        }
        let dir = data_dir.to_path_buf();
        let id = agent.id;
        handles.push(thread::spawn(move || {
            match refresh_agent_catalog(&dir, &id) {
                Ok(changed) => changed,
                Err(err) => {
                    eprintln!("nabla: ACP model discovery skipped for {id}: {err}");
                    false
                }
            }
        }));
    }

    for h in handles {
        if h.join().unwrap_or(false) {
            any_changed = true;
        }
    }
    any_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_claude_agent_acp_v1_config_options() {
        let payload = json!({
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "currentValue": "opus",
                    "options": [
                        { "value": "default", "name": "Default (recommended)", "description": "Opus 5.6" },
                        { "value": "opus", "name": "Opus 5.6", "description": "For complex work and everyday tasks" },
                        { "value": "sonnet", "name": "Sonnet 5.6", "description": "Most efficient for simpler tasks" },
                        { "value": "fable", "name": "Fable 5.2", "description": "For your toughest challenges" },
                        { "value": "haiku", "name": "Haiku 5.5", "description": "Fastest for quick answers" }
                    ]
                },
                {
                    "id": "effort",
                    "category": "thought_level",
                    "currentValue": "default",
                    "options": [
                        { "value": "default", "name": "Default" },
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                        { "value": "xhigh", "name": "Xhigh" },
                        { "value": "max", "name": "Max" }
                    ]
                }
            ]
        });

        let parsed = parse_catalog_from_acp_response(&payload).expect("parsed claude catalog");
        assert_eq!(parsed.models.len(), 5);
        assert_eq!(parsed.models[0].id, "default");
        assert_eq!(parsed.models[0].name, "Default (Opus 5.6)");
        assert_eq!(parsed.models[1].id, "opus");
        assert_eq!(parsed.models[1].name, "Opus 5.6");
        assert_eq!(parsed.models[3].id, "fable");
        assert_eq!(parsed.models[3].name, "Fable 5.2");
        assert_eq!(parsed.effort_config_id.as_deref(), Some("effort"));
        assert_eq!(
            parsed.effort_levels,
            vec!["default", "low", "medium", "high", "xhigh", "max"]
        );
    }

    #[test]
    fn parses_codex_acp_v1_config_options_and_v0_fallback() {
        let codex = json!({
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "currentValue": "gpt-6.3-astra",
                    "options": [
                        { "value": "gpt-6.3-astra", "name": "6.3 Astra", "description": "Our most capable model." },
                        { "value": "gpt-6.2-sol", "name": "6.2 Sol", "description": "Fast model." }
                    ]
                },
                {
                    "id": "reasoning_effort",
                    "category": "thought_level",
                    "currentValue": "medium",
                    "options": [
                        { "value": "low", "name": "Low" },
                        { "value": "medium", "name": "Medium" },
                        { "value": "high", "name": "High" },
                        { "value": "ultra", "name": "Ultra" }
                    ]
                }
            ]
        });
        let parsed = parse_catalog_from_acp_response(&codex).expect("parsed codex catalog");
        assert_eq!(parsed.models.len(), 2);
        assert_eq!(parsed.models[0].id, "gpt-6.3-astra");
        assert_eq!(parsed.models[0].name, "6.3 Astra");
        assert_eq!(parsed.effort_config_id.as_deref(), Some("reasoning_effort"));
        assert_eq!(parsed.effort_levels, vec!["low", "medium", "high", "ultra"]);

        let legacy_v0 = json!({
            "models": {
                "availableModels": [
                    { "modelId": "alpha-low", "name": "Alpha (Low)" },
                    { "modelId": "alpha-high", "name": "Alpha (High)" },
                    { "modelId": "beta", "name": "Beta" }
                ]
            }
        });
        let parsed_v0 = parse_catalog_from_acp_response(&legacy_v0).expect("parsed v0");
        assert_eq!(parsed_v0.models.len(), 2);
        assert_eq!(parsed_v0.models[0].id, "alpha");
        assert_eq!(parsed_v0.models[0].name, "Alpha");
        assert_eq!(parsed_v0.models[1].id, "beta");
        assert_eq!(parsed_v0.effort_config_id, None);
    }

    #[test]
    fn cache_round_trips_and_detects_unchanged_updates() {
        let dir = std::env::temp_dir().join(format!(
            "nabla-acp-discovery-cache-{}-{}",
            std::process::id(),
            now_epoch_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        assert!(cached_catalog(&dir, "claude-code").is_none());

        let payload = json!({
            "configOptions": [
                {
                    "id": "model",
                    "category": "model",
                    "options": [{ "value": "opus", "name": "Opus 5.6" }]
                },
                {
                    "id": "effort",
                    "category": "thought_level",
                    "options": [{ "value": "low" }, { "value": "high" }]
                }
            ]
        });
        assert!(record_from_session_response(&dir, "claude-code", &payload));
        assert!(!record_from_session_response(&dir, "claude-code", &payload));

        let loaded = cached_catalog(&dir, "claude-code").expect("cached entry");
        assert_eq!(loaded.models[0].name, "Opus 5.6");
        assert_eq!(loaded.effort_levels, vec!["low", "high"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn probe_prefers_session_options_and_falls_back_to_session_new() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "nabla-acp-probe-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let make_script = |name: &str, body: &str| {
            let p = dir.join(name);
            fs::write(&p, body).unwrap();
            let mut perms = fs::metadata(&p).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&p, perms).unwrap();
            p
        };

        // 1. Adapter advertising `sessionCapabilities.options`.
        let fast_script = make_script(
            "fake-options.sh",
            r#"#!/bin/sh
while IFS= read -r line; do
  id=`printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'`
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"agentCapabilities":{"sessionCapabilities":{"options":{}}}}}\n' "$id" ;;
    *'"method":"session/options"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"configOptions":[{"id":"model","category":"model","options":[{"value":"opus","name":"Opus 5.6"}]},{"id":"effort","category":"thought_level","options":[{"value":"low"},{"value":"max"}]}]}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"should not call session/new"}}\n' "$id" ;;
  esac
done
"#,
        );
        let fast_cat = probe_agent_catalog(
            &AcpLaunchSpec {
                id: "fake-fast".into(),
                name: "Fake Fast".into(),
                command: fast_script.to_string_lossy().into(),
                args: Vec::new(),
            },
            &dir,
        )
        .expect("probe via session/options");
        assert_eq!(fast_cat.models[0].name, "Opus 5.6");
        assert_eq!(fast_cat.effort_levels, vec!["low", "max"]);

        // 2. Adapter without `session/options` -> falls back to `session/new` + `session/close`.
        let closed_marker = dir.join("closed.marker");
        let fallback_script = make_script(
            "fake-fallback.sh",
            &format!(
                r#"#!/bin/sh
while IFS= read -r line; do
  id=`printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'`
  case "$line" in
    *'"method":"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"agentCapabilities":{{"sessionCapabilities":{{"close":{{}}}}}}}}}}\n' "$id" ;;
    *'"method":"session/new"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"tmp-1","configOptions":[{{"id":"model","category":"model","options":[{{"value":"m1","name":"Model 1"}}]}}]}}}}\n' "$id" ;;
    *'"method":"session/close"'*) touch "{}" ; printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id" ;;
  esac
done
"#,
                closed_marker.display()
            ),
        );
        let fallback_cat = probe_agent_catalog(
            &AcpLaunchSpec {
                id: "fake-fallback".into(),
                name: "Fake Fallback".into(),
                command: fallback_script.to_string_lossy().into(),
                args: Vec::new(),
            },
            &dir,
        )
        .expect("probe via session/new fallback");
        assert_eq!(fallback_cat.models[0].id, "m1");
        assert!(closed_marker.exists(), "temporary session must be closed");

        let _ = fs::remove_dir_all(&dir);
    }
}
