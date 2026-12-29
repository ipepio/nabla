//! Embedded Node helper for opt-in AI next-prompt suggestions.
//!
//! The helper is a one-shot child owned by the suggest command: it receives the
//! bound last turn over stdin, resolves the exact session model through Pi's
//! SDK, asks for a tiny completion with no tools and no session manager, and
//! exits. It never writes a Pi session file and never touches the composer
//! draft. The process, context and output are all bounded here, in Rust.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Upper bound of the previous user turn sent to the helper.
pub const MAX_USER_CHARS: usize = 4_000;
/// Upper bound of the previous assistant turn sent to the helper.
pub const MAX_ASSISTANT_CHARS: usize = 6_000;
/// Upper bound of the suggestion returned to the webview.
pub const MAX_OUTPUT_CHARS: usize = 400;
/// Output token ceiling the helper asks the chosen model for.
pub const MAX_OUTPUT_TOKENS: u32 = 96;
/// Request-level deadline passed to Pi's provider call.
pub const REQUEST_TIMEOUT_MS: u64 = 10_000;
/// Process-level deadline enforced by Rust, slightly above the request deadline.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(12);
/// Grace between the polite terminate signal and the force kill.
const KILL_GRACE: Duration = Duration::from_millis(500);
/// Hard cap on helper stdout/stderr captured into memory.
const STREAM_CAP: usize = 64 * 1024;
/// File name of the materialized helper inside Nabla's isolated agent dir.
pub const HELPER_FILE_NAME: &str = "nabla-suggest-next-prompt.mjs";

const HELPER_SOURCE: &str = include_str!("../../resources/nabla-suggest-next-prompt.mjs");

/// The bounded last turn handed to the helper. No draft, images or transcript
/// ever enters this structure: the command only passes the two turn excerpts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundedContext {
    pub user_text: String,
    pub assistant_text: String,
}

/// Payload crossing stdin to the helper. camelCase on purpose, matching the
/// helper's plain JavaScript property names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HelperRequest {
    pub provider: String,
    pub model_id: String,
    pub user_text: String,
    pub assistant_text: String,
    pub auth_path: String,
    pub models_path: String,
    pub max_tokens: u32,
    pub timeout_ms: u64,
}

/// Everything the child needs to run the embedded helper with the bundled SDK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRuntime {
    pub program: PathBuf,
    pub helper_script: PathBuf,
    pub coding_agent_entry: PathBuf,
    pub agent_dir: PathBuf,
}

/// Truncates to `max` Unicode scalar values, never splitting a code point.
fn truncate_chars(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

/// Trims and bounds both turn excerpts. `None` means there is nothing worth
/// asking a model about, so the command answers `null` without spawning.
pub fn bound_context(user_text: &str, assistant_text: &str) -> Option<BoundedContext> {
    let user = truncate_chars(user_text, MAX_USER_CHARS);
    let assistant = truncate_chars(assistant_text, MAX_ASSISTANT_CHARS);
    if user.is_empty() && assistant.is_empty() {
        return None;
    }
    Some(BoundedContext {
        user_text: user,
        assistant_text: assistant,
    })
}

/// Writes the embedded helper into `dir` idempotently, atomically replacing any
/// older copy. The source lives in the binary, like the other embedded helpers.
pub fn materialize_helper(dir: &Path) -> std::io::Result<PathBuf> {
    materialize_sdk_helper(dir, HELPER_FILE_NAME, HELPER_SOURCE)
}

/// Shared by the two isolated SDK clients, never resolved from the active workspace.
pub(crate) fn materialize_sdk_helper(
    dir: &Path,
    name: &str,
    source: &str,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    write_resource(
        dir,
        "nabla-pi-helper.mjs",
        include_str!("../../resources/nabla-pi-helper.mjs"),
    )?;
    write_resource(dir, name, source)
}

fn write_resource(dir: &Path, name: &str, source: &str) -> std::io::Result<PathBuf> {
    let target = dir.join(name);
    if std::fs::read_to_string(&target).ok().as_deref() == Some(source) {
        return Ok(target);
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&tmp, source)?;
    if let Err(err) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        // Another thread or process may have landed the identical file.
        if std::fs::read_to_string(&target).ok().as_deref() == Some(source) {
            return Ok(target);
        }
        return Err(err);
    }
    Ok(target)
}

/// Normalizes the final suggestion: trim, reject empty, cap at the output bound.
pub fn normalize_suggestion(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bounded: String = trimmed.chars().take(MAX_OUTPUT_CHARS).collect();
    let bounded = bounded.trim();
    if bounded.is_empty() {
        None
    } else {
        Some(bounded.to_string())
    }
}

/// Parses the helper's stdout. The documented shape is one JSON object
/// `{"suggestion": string|null}`; a plain non-JSON line is accepted as a
/// suggestion for forward/backward compatibility with a tiny helper.
pub fn parse_helper_output(stdout: &str) -> Option<String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return match value {
            serde_json::Value::Null => None,
            serde_json::Value::String(text) => normalize_suggestion(&text),
            serde_json::Value::Object(map) => map
                .get("suggestion")
                .and_then(|value| value.as_str())
                .and_then(normalize_suggestion),
            _ => None,
        };
    }
    let last_line = trimmed.lines().rev().find(|line| !line.trim().is_empty())?;
    normalize_suggestion(last_line)
}

fn read_capped(mut pipe: impl Read) -> String {
    let mut captured = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let room = STREAM_CAP.saturating_sub(captured.len());
                if room > 0 {
                    captured.extend_from_slice(&buf[..n.min(room)]);
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&captured).into_owned()
}

fn join_reader(handle: Option<std::thread::JoinHandle<String>>) -> String {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

fn terminate(pid: u32, exit: &mpsc::Receiver<Option<i32>>) -> Option<i32> {
    crate::process::signal_terminate(pid);
    match exit.recv_timeout(KILL_GRACE) {
        Ok(code) => code,
        Err(_) => {
            crate::process::signal_kill(pid);
            exit.recv_timeout(KILL_GRACE).unwrap_or(None)
        }
    }
}

/// Runs the helper with the bound request and process timeout.
///
/// `Err` is reserved for a call that could not run or did not finish in time;
/// the command turns every such failure into `None`, because a suggestion is an
/// optional capability that must never break the chat.
pub fn run_helper(
    runtime: &HelperRuntime,
    request: &HelperRequest,
    timeout: Duration,
) -> Result<Option<String>, String> {
    run_sdk_helper(runtime, request, timeout, None).map(|output| parse_helper_output(&output))
}

/// Shared bounded process owner. Cancellation never touches a conversation child.
pub(crate) fn run_sdk_helper(
    runtime: &HelperRuntime,
    request: &impl serde::Serialize,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<String, String> {
    let cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Acquire));
    if cancelled() {
        return Err("Cancelled".into());
    }
    let payload = serde_json::to_vec(request).map_err(|err| format!("helper request: {err}"))?;
    let timeout = timeout.max(Duration::from_millis(1));

    let mut command = Command::new(&runtime.program);
    command.arg(&runtime.helper_script);
    command.stdin(Stdio::piped());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    command.env_clear();
    for (name, value) in crate::process::forwarded_env(std::env::vars()) {
        command.env(name, value);
    }
    command.env("PI_CODING_AGENT_DIR", &runtime.agent_dir);
    command.env("PI_OFFLINE", "1");
    // The helper is not a chat session; keeps the MCP registration's session
    // header resolvable if the helper ever loads the profile's mcp.json.
    command.env("NABLA_SESSION_ID", "cli");
    command.env(
        "NABLA_PI_CODING_AGENT_ENTRY",
        runtime.coding_agent_entry.to_string_lossy().to_string(),
    );
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // SAFETY: a documented creation flag, no memory or pointer effects.
        unsafe {
            command.creation_flags(crate::process::CREATE_NO_WINDOW);
        }
    }

    let mut child = command
        .spawn()
        .map_err(|err| format!("failed to spawn suggest helper: {err}"))?;
    let pid = child.id();

    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&payload);
            let _ = stdin.flush();
        });
    }
    let stdout_reader = child.stdout.take().map(|pipe| {
        std::thread::spawn(move || read_capped(pipe))
    });
    let stderr_reader = child.stderr.take().map(|pipe| {
        std::thread::spawn(move || read_capped(pipe))
    });

    let (exit_tx, exit_rx) = mpsc::channel::<Option<i32>>();
    let waiter = std::thread::spawn(move || {
        let code = child.wait().ok().and_then(|status| status.code());
        let _ = exit_tx.send(code);
    });

    let (timed_out, exit_code) = wait_for_helper(pid, &exit_rx, timeout, cancel);
    let _ = waiter.join();

    let stdout = join_reader(stdout_reader);
    let stderr = join_reader(stderr_reader);
    if cancelled() {
        return Err("Cancelled".into());
    }
    if timed_out {
        return Err("Pi SDK helper timed out".to_string());
    }
    if exit_code != Some(0) {
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("suggest helper exited with {exit_code:?}")
        } else {
            format!("suggest helper exited with {exit_code:?}: {detail}")
        });
    }
    Ok(stdout)
}

fn wait_for_helper(
    pid: u32,
    exit: &mpsc::Receiver<Option<i32>>,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> (bool, Option<i32>) {
    let started = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        let wait = if cancel.is_some() {
            remaining.min(Duration::from_millis(100))
        } else {
            remaining
        };
        match exit.recv_timeout(wait) {
            Ok(code) => return (false, code),
            Err(mpsc::RecvTimeoutError::Timeout)
                if started.elapsed() < timeout && !cancel.is_some_and(|c| c.load(Ordering::Acquire)) => {}
            Err(_) => return (true, terminate(pid, exit)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nabla_suggest_{}_{}_{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write script");
        let mut perms = std::fs::metadata(&path).expect("stat script").permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).expect("chmod script");
        path
    }

    #[test]
    fn bound_context_limits_both_turns_and_rejects_blank_context() {
        let long_user = format!("  {}  ", "u".repeat(MAX_USER_CHARS + 50));
        let long_assistant = format!("  {}  ", "a".repeat(MAX_ASSISTANT_CHARS + 50));
        let context = bound_context(&long_user, &long_assistant).expect("bounded");
        assert_eq!(context.user_text.chars().count(), MAX_USER_CHARS);
        assert_eq!(
            context.assistant_text.chars().count(),
            MAX_ASSISTANT_CHARS
        );
        assert!(bound_context("  \n\t", "   ").is_none());
        let only_user = bound_context("hello", "").expect("user-only context");
        assert_eq!(only_user.user_text, "hello");
        assert_eq!(only_user.assistant_text, "");
    }

    #[test]
    fn bound_context_keeps_unicode_code_points_whole() {
        let text = "😀".repeat(MAX_USER_CHARS + 10);
        let context = bound_context(&text, "").expect("bounded");
        assert_eq!(context.user_text.chars().count(), MAX_USER_CHARS);
        assert!(context.user_text.chars().all(|ch| ch == '😀'));
    }

    #[test]
    fn helper_request_carries_only_the_last_turn_and_exact_model() {
        let request = HelperRequest {
            provider: "nan".to_string(),
            model_id: "session-model".to_string(),
            user_text: "hi".to_string(),
            assistant_text: "hello".to_string(),
            auth_path: "/agent/auth.json".to_string(),
            models_path: "/agent/models.json".to_string(),
            max_tokens: MAX_OUTPUT_TOKENS,
            timeout_ms: REQUEST_TIMEOUT_MS,
        };
        let json = serde_json::to_value(&request).expect("serialize");
        assert_eq!(json["provider"], "nan");
        assert_eq!(json["modelId"], "session-model");
        assert_eq!(json["userText"], "hi");
        assert_eq!(json["assistantText"], "hello");
        assert_eq!(json["maxTokens"], MAX_OUTPUT_TOKENS);
        assert!(json.get("draft").is_none(), "no composer draft crosses stdin");
    }

    #[test]
    fn parse_helper_output_reads_json_and_bounds_the_answer() {
        assert_eq!(
            parse_helper_output("{\"suggestion\":\"next step\"}\n"),
            Some("next step".to_string())
        );
        assert_eq!(parse_helper_output("{\"suggestion\":null}\n"), None);
        assert_eq!(parse_helper_output("{\"suggestion\":\"   \"}\n"), None);
        assert_eq!(parse_helper_output("next step\n"), Some("next step".to_string()));
        assert_eq!(parse_helper_output(""), None);
        let long = format!("{{\"suggestion\":\"{}\"}}", "x".repeat(MAX_OUTPUT_CHARS + 100));
        assert_eq!(
            parse_helper_output(&long).expect("bounded").chars().count(),
            MAX_OUTPUT_CHARS
        );
    }

    #[test]
    fn materialize_helper_is_idempotent_and_embedded() {
        let dir = temp_dir("materialize");
        let path = materialize_helper(&dir).expect("materialize");
        assert_eq!(
            std::fs::read_to_string(&path).expect("read helper"),
            HELPER_SOURCE
        );
        assert!(HELPER_SOURCE.contains("completeSimple"));
        assert!(!HELPER_SOURCE.contains("createAgentSession"));
        assert!(!HELPER_SOURCE.contains("SessionManager"));
        let again = materialize_helper(&dir).expect("materialize again");
        assert_eq!(again, path);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn run_helper_passes_bound_context_and_parses_suggestion() {
        let dir = temp_dir("run");
        let capture = dir.join("input.json");
        let script = write_script(
            &dir,
            "fake-node.sh",
            &format!(
                "#!/bin/sh\ncat > '{}'\nprintf '%s\\n' '{{\"suggestion\":\"next prompt\"}}'\n",
                capture.display()
            ),
        );
        let helper = write_script(&dir, "helper.mjs", "// unused\n");
        let runtime = HelperRuntime {
            program: script,
            helper_script: helper,
            coding_agent_entry: dir.join("index.js"),
            agent_dir: dir.clone(),
        };
        let request = HelperRequest {
            provider: "nan".to_string(),
            model_id: "session-model".to_string(),
            user_text: "question".to_string(),
            assistant_text: "answer".to_string(),
            auth_path: dir.join("auth.json").to_string_lossy().to_string(),
            models_path: dir.join("models.json").to_string_lossy().to_string(),
            max_tokens: MAX_OUTPUT_TOKENS,
            timeout_ms: REQUEST_TIMEOUT_MS,
        };
        let result = run_helper(&runtime, &request, Duration::from_secs(5)).expect("run");
        assert_eq!(result, Some("next prompt".to_string()));
        let captured: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&capture).expect("captured")).expect("json");
        assert_eq!(captured["provider"], "nan");
        assert_eq!(captured["modelId"], "session-model");
        assert_eq!(captured["userText"], "question");
        assert_eq!(captured["assistantText"], "answer");
        assert!(captured.get("draft").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn run_helper_times_out_and_kills_the_child() {
        let dir = temp_dir("timeout");
        let script = write_script(&dir, "slow-node.sh", "#!/bin/sh\nsleep 5\n");
        let helper = write_script(&dir, "helper.mjs", "// unused\n");
        let runtime = HelperRuntime {
            program: script,
            helper_script: helper,
            coding_agent_entry: dir.join("index.js"),
            agent_dir: dir.clone(),
        };
        let request = HelperRequest {
            provider: "nan".to_string(),
            model_id: "m".to_string(),
            user_text: "u".to_string(),
            assistant_text: "a".to_string(),
            auth_path: String::new(),
            models_path: String::new(),
            max_tokens: MAX_OUTPUT_TOKENS,
            timeout_ms: 50,
        };
        let started = std::time::Instant::now();
        let err = run_helper(&runtime, &request, Duration::from_millis(100))
            .expect_err("timeout must fail");
        assert!(err.contains("timed out"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "timeout took {:?}",
            started.elapsed()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
