//! Native Pi v3 JSONL session transcript bridge for bidirectional session
//! continuity between Nabla's core engine and ACP agents (Antigravity,
//! Claude Code, Gemini CLI).
//!
//! - When an ACP agent handles a turn, messages are appended in Pi's exact v3
//!   tree format (`type: "session"` header + `type: "message"` linked via
//!   `parentId`), so returning to a core model reloads the full conversation.
//! - When switching from core (or another ACP agent) into an ACP agent, recent
//!   turns are extracted from the same JSONL file for handoff context, and the
//!   `session_context` MCP tool exposes the complete history on demand.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub(crate) mod fork;

/// One normalized conversation turn read from a Nabla session JSONL file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTurn {
    pub index: usize,
    pub role: String,
    pub text: String,
    pub timestamp: Option<String>,
}

fn now_epoch_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_iso_utc() -> String {
    // Simple RFC3339 UTC timestamp using epoch seconds (matches Pi's ISO format).
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date conversion (Howard Hinnant algorithm) — zero extra crate deps.
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.000Z")
}

fn random_hex(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    let _ = getrandom::fill(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::fill(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileIdentity {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
}

impl FileIdentity {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                len: metadata.len(),
                modified: metadata.modified().ok(),
                dev: metadata.dev(),
                ino: metadata.ino(),
                ctime: metadata.ctime(),
                ctime_nsec: metadata.ctime_nsec(),
                mtime: metadata.mtime(),
                mtime_nsec: metadata.mtime_nsec(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: metadata.len(),
                modified: metadata.modified().ok(),
            }
        }
    }
}

#[derive(Clone)]
struct ScannedTranscript {
    has_header: bool,
    leaf_id: Option<String>,
    ends_with_newline: bool,
}

/// Only the fields the writer needs. Unknown fields (including large image
/// payloads) are skipped without materializing them as a full `Value`.
#[derive(serde::Deserialize)]
struct LineProbe {
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    id: Option<String>,
}

/// Scans an existing JSONL file to find whether it has a v3 `session` header,
/// what the latest valid entry `id` is (for chaining `parentId`), and whether
/// the file ends on a line boundary. An incomplete final line is skipped and
/// never allowed to glue the next append onto it.
fn scan_header_and_leaf(file: &fs::File) -> std::io::Result<ScannedTranscript> {
    let mut reader = BufReader::new(file);
    let mut has_header = false;
    let mut leaf_id: Option<String> = None;
    let mut ends_with_newline = true;
    let mut saw_line = false;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        saw_line = true;
        ends_with_newline = buf.ends_with(b"\n");
        let Ok(text) = std::str::from_utf8(&buf) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(probe) = serde_json::from_str::<LineProbe>(trimmed) else {
            continue;
        };
        if probe.kind.as_deref() == Some("session") {
            has_header = true;
        } else if let Some(id) = probe.id.filter(|id| !id.is_empty()) {
            leaf_id = Some(id);
        }
    }
    if !saw_line {
        ends_with_newline = true;
    }
    Ok(ScannedTranscript {
        has_header,
        leaf_id,
        ends_with_newline,
    })
}

#[derive(serde::Serialize)]
struct PiHeader<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    version: u32,
    id: String,
    timestamp: &'a str,
    cwd: &'a str,
}

#[derive(serde::Serialize)]
struct PiEntry<'a, M: serde::Serialize> {
    #[serde(rename = "type")]
    kind: &'static str,
    id: &'a str,
    #[serde(rename = "parentId")]
    parent_id: Option<&'a str>,
    timestamp: &'a str,
    message: M,
}

#[derive(serde::Serialize)]
struct TextContent<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

#[derive(serde::Serialize)]
#[serde(tag = "type")]
enum UserContent<'a> {
    #[serde(rename = "text")]
    Text { text: &'a str },
    #[serde(rename = "image")]
    Image {
        data: &'a str,
        #[serde(rename = "mimeType")]
        mime_type: &'a str,
    },
}

#[derive(Default, serde::Serialize)]
struct PiCost {
    input: u64,
    output: u64,
    #[serde(rename = "cacheRead")]
    cache_read: u64,
    #[serde(rename = "cacheWrite")]
    cache_write: u64,
    total: u64,
}

#[derive(Default, serde::Serialize)]
pub(super) struct PiUsage {
    input: u64,
    output: u64,
    #[serde(rename = "cacheRead")]
    cache_read: u64,
    #[serde(rename = "cacheWrite")]
    cache_write: u64,
    reasoning: u64,
    #[serde(rename = "totalTokens")]
    total_tokens: u64,
    cost: PiCost,
}

impl PiUsage {
    /// Only session/prompt reports per-turn usage. The usage_update notification
    /// is context occupancy and cumulative cost, not a second billable turn.
    pub(super) fn from_prompt_result(result: &Value) -> Option<Self> {
        let usage = result.get("usage")?.as_object()?;
        let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or_default();
        let input = count("inputTokens");
        let output = count("outputTokens");
        let total_tokens = usage
            .get("totalTokens")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| input.saturating_add(output));
        // Unlike the Pi JSONL schema the live event may omit usage entirely.
        (total_tokens > 0).then(|| Self {
            input,
            output,
            cache_read: count("cachedReadTokens"),
            cache_write: count("cachedWriteTokens"),
            reasoning: count("thoughtTokens"),
            // Some agents include cache and thought tokens in input/output.
            total_tokens,
            cost: PiCost::default(),
        })
    }
}

pub(super) struct AssistantTurn<'a> {
    pub text: &'a str,
    pub provider: &'a str,
    pub model: &'a str,
    pub stop_reason: &'a str,
    pub usage: &'a PiUsage,
}

#[derive(serde::Serialize)]
struct AssistantMessage<'a> {
    role: &'static str,
    content: [TextContent<'a>; 1],
    api: &'static str,
    provider: &'a str,
    model: &'a str,
    usage: &'a PiUsage,
    #[serde(rename = "stopReason")]
    stop_reason: &'a str,
    timestamp: u64,
}

#[derive(serde::Serialize)]
struct UserMessage<'a> {
    role: &'static str,
    content: Vec<UserContent<'a>>,
    timestamp: u64,
}

struct CachedTranscript {
    path: PathBuf,
    identity: FileIdentity,
    scanned: ScannedTranscript,
}

struct WriterState {
    cached: Option<CachedTranscript>,
    #[cfg(test)]
    scans: u64,
}

impl WriterState {
    fn new() -> Self {
        Self {
            cached: None,
            #[cfg(test)]
            scans: 0,
        }
    }

    fn invalidate(&mut self) {
        self.cached = None;
    }
}

/// Serialized writer for one ACP session's JSONL transcript. It caches the
/// header/leaf scan against the opened file's metadata identity, so own appends
/// do not reread earlier lines, and drops the cache whenever the file was
/// truncated, replaced, externally modified, or a write failed.
pub struct TranscriptWriter {
    state: Mutex<WriterState>,
}

impl TranscriptWriter {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(WriterState::new()),
        }
    }

    pub(super) fn append_assistant(
        &self,
        path: &Path,
        cwd: &Path,
        turn: AssistantTurn<'_>,
    ) -> Result<(), String> {
        if turn.text.trim().is_empty() {
            return Ok(());
        }
        self.append(
            path,
            cwd,
            AssistantMessage {
                role: "assistant",
                content: [TextContent {
                    kind: "text",
                    text: turn.text,
                }],
                api: "acp",
                provider: turn.provider,
                model: turn.model,
                usage: turn.usage,
                stop_reason: turn.stop_reason,
                timestamp: now_epoch_millis(),
            },
        )
    }

    /// Serialize image blocks by reference; do not clone base64 into a JSON tree.
    pub fn append_user(
        &self,
        path: &Path,
        cwd: &Path,
        text: &str,
        images: &[(String, String)],
    ) -> Result<(), String> {
        if text.trim().is_empty() && images.is_empty() {
            return Ok(());
        }
        let mut content = Vec::with_capacity(images.len() + 1);
        if !text.is_empty() {
            content.push(UserContent::Text { text });
        }
        for (data, mime_type) in images {
            content.push(UserContent::Image { data, mime_type });
        }
        self.append(path, cwd, UserMessage { role: "user", content, timestamp: now_epoch_millis() })
    }

    fn append(&self, path: &Path, cwd: &Path, message: impl serde::Serialize) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(e) = fs::create_dir_all(parent)
        {
            if let Ok(mut state) = self.state.lock() {
                state.invalidate();
            }
            return Err(format!("failed to create session dir: {e}"));
        }

        let mut state = self
            .state
            .lock()
            .map_err(|_| "ACP transcript lock poisoned".to_string())?;
        let mut file = match OpenOptions::new()
            .read(true)
            .create(true)
            .append(true)
            .open(path)
        {
            Ok(file) => file,
            Err(e) => {
                state.invalidate();
                return Err(format!(
                    "failed to open session file {}: {e}",
                    path.display()
                ));
            }
        };
        let identity = match file.metadata() {
            Ok(metadata) => FileIdentity::from_metadata(&metadata),
            Err(e) => {
                state.invalidate();
                return Err(format!(
                    "failed to read session file metadata {}: {e}",
                    path.display()
                ));
            }
        };
        let scanned = match state.cached.as_ref() {
            Some(cached) if cached.path == path && cached.identity == identity => {
                cached.scanned.clone()
            }
            _ => {
                #[cfg(test)]
                {
                    state.scans += 1;
                }
                match scan_header_and_leaf(&file) {
                    Ok(scanned) => scanned,
                    Err(e) => {
                        state.invalidate();
                        return Err(format!(
                            "failed to scan session file {}: {e}",
                            path.display()
                        ));
                    }
                }
            }
        };

        let iso = now_iso_utc();
        let entry_id = random_hex(4);
        let cwd_lossy = cwd.to_string_lossy();
        let write_result = (|| -> Result<(), String> {
            let mut writer = BufWriter::new(&mut file);
            if !scanned.ends_with_newline {
                writer.write_all(b"\n").map_err(|e| e.to_string())?;
            }
            if !scanned.has_header {
                let header = PiHeader {
                    kind: "session",
                    version: 3,
                    id: random_uuid_v4(),
                    timestamp: &iso,
                    cwd: cwd_lossy.as_ref(),
                };
                serde_json::to_writer(&mut writer, &header).map_err(|e| e.to_string())?;
                writer.write_all(b"\n").map_err(|e| e.to_string())?;
            }

            let entry = PiEntry {
                kind: "message",
                id: &entry_id,
                parent_id: scanned.leaf_id.as_deref(),
                timestamp: &iso,
                message,
            };
            serde_json::to_writer(&mut writer, &entry).map_err(|e| e.to_string())?;
            writer.write_all(b"\n").map_err(|e| e.to_string())?;
            writer.flush().map_err(|e| e.to_string())?;
            Ok(())
        })();
        if let Err(err) = write_result {
            state.invalidate();
            return Err(err);
        }

        // A different writer can append between our flush and metadata lookup.
        // Its bytes extend the file, but do not move our descriptor's position.
        // Never cache our entry as the leaf of somebody else's longer snapshot.
        let written_end = file.stream_position().ok();
        let identity_after = file
            .metadata()
            .ok()
            .filter(|metadata| Some(metadata.len()) == written_end)
            .map(|metadata| FileIdentity::from_metadata(&metadata));
        match identity_after {
            Some(identity) => {
                state.cached = Some(CachedTranscript {
                    path: path.to_path_buf(),
                    identity,
                    scanned: ScannedTranscript {
                        has_header: true,
                        leaf_id: Some(entry_id),
                        ends_with_newline: true,
                    },
                });
            }
            None => state.invalidate(),
        }
        Ok(())
    }

    #[cfg(test)]
    fn scan_count(&self) -> u64 {
        self.state.lock().map(|state| state.scans).unwrap_or(0)
    }
}

fn extract_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => {
            let mut out = Vec::new();
            for part in parts {
                if let Some(s) = part.as_str() {
                    out.push(s.to_string());
                } else if let Some(obj) = part.as_object()
                    && obj.get("type").and_then(Value::as_str).unwrap_or("text") == "text"
                    && let Some(t) = obj.get("text").and_then(Value::as_str)
                {
                    out.push(t.to_string());
                }
            }
            out.join("\n")
        }
        _ => String::new(),
    }
}

/// Reads user & assistant messages from a Nabla/Pi session JSONL file.
pub fn read_session_messages(path: &Path) -> Vec<SessionTurn> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    let mut reference = fork::Reference::default();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };

        reference.observe(&val);

        // Pi v3 entry: `{ type: "message", timestamp, message: { role, content } }`
        let (msg_obj, ts) = if val.get("type").and_then(Value::as_str) == Some("message") {
            let Some(m) = val.get("message") else {
                continue;
            };
            let ts = val
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_string);
            (m, ts)
        } else if val.get("role").is_some() {
            let ts = val
                .get("timestamp")
                .and_then(Value::as_str)
                .map(str::to_string);
            (&val, ts)
        } else {
            continue;
        };

        let role = match msg_obj
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "user" => "user",
            "assistant" => "assistant",
            _ => continue,
        };
        let text = msg_obj
            .get("content")
            .map(extract_text)
            .unwrap_or_default()
            .trim()
            .to_string();
        if text.is_empty() {
            continue;
        }
        turns.push(SessionTurn {
            index: turns.len() + 1,
            role: role.to_string(),
            text,
            timestamp: ts,
        });
    }
    reference.prepend(&mut turns);
    turns
}

/// One branch entry, reduced to what model resolution needs. The whole line is
/// never retained: a transcript can be large, and only the tree links and the
/// two model signals matter here.
struct ModelBranchEntry {
    id: Option<String>,
    parent_id: Option<String>,
    signal: Option<(String, String)>,
}

/// The provider/model signal of one line, if it is one.
///
/// `model_change` is pi's own selection record. An assistant message written by
/// ACP also names the provider/model it answered with, which is the only signal
/// an ACP turn leaves in the JSONL. An `error`/`aborted` assistant message is
/// never treated as a successful selection: it says the turn failed, not which
/// model the session should keep.
fn model_signal_of(value: &Value) -> Option<(String, String)> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind == "model_change" {
        let provider = value.get("provider")?.as_str()?.trim();
        let model = value.get("modelId")?.as_str()?.trim();
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        return Some((provider.to_string(), model.to_string()));
    }

    let message = if kind == "message" {
        value.get("message")?
    } else if value.get("role").is_some() {
        value
    } else {
        return None;
    };
    if message
        .get("role")
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
        != Some("assistant")
    {
        return None;
    }
    let provider = message.get("provider")?.as_str()?.trim();
    let model = message.get("model")?.as_str()?.trim();
    // Only ACP metadata is a fallback here: a core assistant message always has
    // its `model_change`, and accepting arbitrary messages would make a stale
    // turn look like a later selection.
    if !provider.starts_with(crate::acp::catalog::ACP_RUNTIME_PREFIX)
        || provider.len() == crate::acp::catalog::ACP_RUNTIME_PREFIX.len()
        || model.is_empty()
    {
        return None;
    }
    if let Some(stop) = message.get("stopReason").and_then(Value::as_str) {
        let stop = stop.trim().to_ascii_lowercase();
        if matches!(
            stop.as_str(),
            "error" | "aborted" | "abort" | "cancelled" | "canceled"
        ) {
            return None;
        }
    }
    Some((provider.to_string(), model.to_string()))
}

/// The provider/model a legacy session last selected on its ACTIVE branch.
///
/// Pi sessions are a tree; the last entry written is the current leaf, and the
/// branch that ends there is the history the next request uses. Walking that
/// branch backwards (leaf -> root) and taking the first signal avoids adopting
/// an abandoned branch. Both signals are considered and the latest one wins, so
/// an ACP turn made after a core `model_change` is not replaced by the older
/// selection. `None` means the file has no signal at all; the caller decides the
/// fallback and never invents a pair here.
pub fn latest_model_signal(path: &Path) -> Option<(String, String)> {
    let file = fs::File::open(path).ok()?;
    let mut entries = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let parent_id = value
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
        let index = entries.len();
        if let Some(ref id) = id {
            by_id.insert(id.clone(), index);
        }
        entries.push(ModelBranchEntry {
            id,
            parent_id,
            signal: model_signal_of(&value),
        });
    }

    // The current entry is the last one carrying an id. Its ancestors are the
    // active branch; a missing parent means the file is partial, so the walk
    // stops instead of guessing.
    let mut current = entries
        .iter()
        .rposition(|entry| entry.id.is_some())?;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(current) {
            break;
        }
        if let Some(signal) = &entries[current].signal {
            return Some(signal.clone());
        }
        let Some(parent_id) = entries[current].parent_id.as_ref() else {
            break;
        };
        let Some(parent) = by_id.get(parent_id) else {
            break;
        };
        current = *parent;
    }
    None
}

/// Builds a compact `<conversation_history>` handoff block from the tail of a
/// session's transcript so an ACP agent joining mid-conversation has immediate
/// continuity (and knows it can call `session_context` for older turns).
pub fn format_handoff_context(turns: &[SessionTurn], max_turns: usize, max_chars: usize) -> Option<String> {
    if turns.is_empty() {
        return None;
    }
    let total = turns.len();
    let start = total.saturating_sub(max_turns);
    let mut lines = Vec::new();
    let mut used = 0usize;

    for turn in turns[start..].iter().rev() {
        let label = match turn.role.as_str() {
            "user" => "User",
            "context" => "Reference",
            _ => "Assistant",
        };
        let entry = format!("[#{}] {}: {}", turn.index, label, turn.text);
        let entry_len = entry.len() + 1;
        if used + entry_len > max_chars && !lines.is_empty() {
            break;
        }
        used += entry_len;
        lines.push(entry);
    }
    lines.reverse();

    let omitted = total.saturating_sub(lines.len());
    let mut header = String::from(
        "This Nabla conversation already has prior turns (from another model in the same session). Continue seamlessly from this context.",
    );
    if omitted > 0 {
        header.push_str(&format!(
            " ({omitted} earlier message(s) omitted; call the `session_context` MCP tool if you need them.)"
        ));
    }
    Some(format!(
        "<conversation_history>\n{header}\n\n{}\n</conversation_history>",
        lines.join("\n\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn writes_and_chains_pi_v3_session_entries() {
        let dir = std::env::temp_dir().join(format!("nabla-acp-transcript-{}", random_hex(4)));
        let path = dir.join("session.jsonl");
        let writer = TranscriptWriter::new();

        append(&writer, &path, "user", "Hola mundo").unwrap();
        append(&writer, &path, "assistant", "Hola, ¿en qué te ayudo?").unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let lines: Vec<Value> = raw
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["type"], "session");
        assert_eq!(lines[0]["version"], 3);
        assert_eq!(lines[1]["type"], "message");
        assert!(lines[1]["parentId"].is_null());
        assert_eq!(lines[2]["type"], "message");
        assert_eq!(lines[2]["parentId"], lines[1]["id"]);
        assert_eq!(lines[2]["message"]["role"], "assistant");

        let turns = read_session_messages(&path);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].role, "user");
        assert_eq!(turns[0].text, "Hola mundo");
        assert_eq!(turns[1].role, "assistant");
        assert_eq!(turns[1].text, "Hola, ¿en qué te ayudo?");

        let handoff = format_handoff_context(&turns, 10, 4000).unwrap();
        assert!(handoff.contains("Hola mundo"));
        assert!(handoff.contains("Hola, ¿en qué te ayudo?"));
        writer
            .append_assistant(
                &path,
                Path::new(CWD),
                AssistantTurn {
                    text: "partial",
                    provider: PROVIDER,
                    model: MODEL,
                    stop_reason: "aborted",
                    usage: &PiUsage::default(),
                },
            )
            .unwrap();
        assert_eq!(parsed_lines(&path)[3]["message"]["stopReason"], "aborted");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn acp_turn_reports_usage_once_without_counting_context_or_metadata() {
        let dir = std::env::temp_dir().join(format!("nabla-acp-usage-{}", random_hex(4)));
        let path = dir.join("session.jsonl");
        let result = json!({
            "usage": {"inputTokens": 20, "outputTokens": 10, "cachedReadTokens": 12,
                      "cachedWriteTokens": 2, "thoughtTokens": 3, "totalTokens": 30},
            "_meta": {"sensitive": true}
        });
        let usage = PiUsage::from_prompt_result(&result).unwrap();
        let writer = TranscriptWriter::new();
        writer
            .append_assistant(
                &path,
                Path::new(CWD),
                AssistantTurn {
                    text: "answer",
                    provider: "acp:claude-code",
                    model: MODEL,
                    stop_reason: "stop",
                    usage: &usage,
                },
            )
            .unwrap();
        let entry = &parsed_lines(&path)[1]["message"];
        assert_eq!(entry["usage"]["input"], 20);
        assert_eq!(entry["usage"]["cacheRead"], 12);
        assert_eq!(entry["usage"]["cacheWrite"], 2);
        assert_eq!(entry["usage"]["reasoning"], 3);
        assert!(entry.get("_meta").is_none());
        let rows = crate::usage::aggregate_local_usage(
            std::slice::from_ref(&dir),
            now_epoch_millis() / 1000,
        );
        assert_eq!(rows[0].provider, "acp:claude-code");
        assert_eq!(rows[0].today_tokens, 30);
        assert!(PiUsage::from_prompt_result(&json!({"used": 9000, "size": 20000})).is_none());
        assert!(PiUsage::from_prompt_result(&json!({"usage":null})).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_acp_user_images_in_the_same_shape_as_a_core_turn() {
        let dir = std::env::temp_dir().join(format!(
            "nabla-acp-transcript-images-{}",
            random_hex(4)
        ));
        let path = dir.join("session.jsonl");
        let images = vec![("AAAA".to_string(), "image/png".to_string())];
        let writer = TranscriptWriter::new();

        writer
            .append_user(&path, Path::new(CWD), "mira esto", &images)
            .unwrap();
        // An image-only prompt is still a user turn: text may be empty.
        writer
            .append_user(&path, Path::new(CWD), "", &images)
            .unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let lines: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3, "header plus the two user turns");
        assert_eq!(
            lines[1]["message"]["content"],
            json!([
                { "type": "text", "text": "mira esto" },
                { "type": "image", "data": "AAAA", "mimeType": "image/png" },
            ])
        );
        assert_eq!(
            lines[2]["message"]["content"],
            json!([{ "type": "image", "data": "AAAA", "mimeType": "image/png" }]),
            "an image-only turn does not gain an empty text block"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn write_jsonl(dir: &Path, lines: &[Value]) -> std::path::PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("session.jsonl");
        let mut body = String::new();
        for line in lines {
            body.push_str(&serde_json::to_string(line).unwrap());
            body.push('\n');
        }
        fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn latest_model_signal_follows_the_active_branch_and_latest_selection() {
        let dir = std::env::temp_dir().join(format!("nabla-model-signal-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"model_change","id":"a","parentId":null,"provider":"openai","modelId":"gpt-a"}),
                // A sibling branch abandoned below `a`: it must not win.
                json!({"type":"model_change","id":"abandoned","parentId":"a","provider":"openai","modelId":"gpt-abandoned"}),
                json!({"type":"model_change","id":"b","parentId":"a","provider":"openai","modelId":"gpt-b"}),
                // The active leaf's ancestry is a -> b -> user -> assistant.
                json!({"type":"message","id":"u","parentId":"b","message":{"role":"user","content":"hi"}}),
                json!({"type":"message","id":"acp","parentId":"u","message":{"role":"assistant","content":[{"type":"text","text":"ok"}],"provider":"acp:claude-code","model":"sonnet","stopReason":"stop"}}),
                // A later failed turn is not a successful selection.
                json!({"type":"message","id":"failed","parentId":"acp","message":{"role":"assistant","content":[],"provider":"acp:claude-code","model":"broken","stopReason":"error"}}),
            ],
        );

        assert_eq!(
            latest_model_signal(&path),
            Some(("acp:claude-code".to_string(), "sonnet".to_string())),
            "the latest valid signal on the active branch wins, not the abandoned branch or a failed turn"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_model_signal_prefers_a_later_model_change_over_an_older_acp_turn() {
        let dir = std::env::temp_dir().join(format!("nabla-model-signal-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"m","parentId":null,"message":{"role":"assistant","content":"old","provider":"acp:gemini-cli","model":"gemini","stopReason":"stop"}}),
                json!({"type":"model_change","id":"c","parentId":"m","provider":"nan","modelId":"glm5.3"}),
            ],
        );

        assert_eq!(
            latest_model_signal(&path),
            Some(("nan".to_string(), "glm5.3".to_string())),
            "a later explicit model change is not replaced by an older ACP turn"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_model_signal_is_absent_without_a_real_signal() {
        let dir = std::env::temp_dir().join(format!("nabla-model-signal-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":"hi"}}),
                json!({"type":"message","id":"e","parentId":"u","message":{"role":"assistant","content":[],"provider":"acp:antigravity","model":"m","stopReason":"aborted"}}),
            ],
        );
        assert_eq!(latest_model_signal(&path), None);
        let _ = fs::remove_dir_all(&dir);
    }

    const CWD: &str = "/tmp/ws";
    const PROVIDER: &str = "acp:antigravity";
    const MODEL: &str = "gemini-4";

    fn append(
        writer: &TranscriptWriter,
        path: &Path,
        role: &str,
        text: &str,
    ) -> Result<(), String> {
        if role == "assistant" {
            writer.append_assistant(
                path,
                Path::new(CWD),
                AssistantTurn {
                    text,
                    provider: PROVIDER,
                    model: MODEL,
                    stop_reason: "stop",
                    usage: &PiUsage::default(),
                },
            )
        } else {
            writer.append_user(path, Path::new(CWD), text, &[])
        }
    }

    fn parsed_lines(path: &Path) -> Vec<Value> {
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
            .collect()
    }

    #[test]
    fn writer_reuses_cached_header_and_leaf_and_keeps_images() {
        let dir = std::env::temp_dir().join(format!("nabla-writer-cache-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"existing"}),
                json!({"type":"message","id":"seed","parentId":null,"timestamp":"t0","message":{"role":"user","content":[{"type":"text","text":"old"}]}}),
            ],
        );
        let writer = TranscriptWriter::new();
        let image_data = "A".repeat(256 * 1024);
        let images = vec![(image_data.clone(), "image/png".to_string())];

        writer
            .append_user(&path, Path::new(CWD), "con imagen", &images)
            .unwrap();
        assert_eq!(writer.scan_count(), 1, "the first append scans once");
        append(&writer, &path, "assistant", "respuesta").unwrap();
        writer
            .append_user(&path, Path::new(CWD), "", &images)
            .unwrap();
        assert_eq!(writer.scan_count(), 1, "own appends reuse cached state");

        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.ends_with('\n'));
        let lines = parsed_lines(&path);
        assert_eq!(lines.len(), 5);
        assert_eq!(
            lines.iter().filter(|line| line["type"] == "session").count(),
            1,
            "an existing header is never duplicated"
        );
        assert_eq!(lines[0]["id"], "existing");
        assert_eq!(lines[2]["parentId"], "seed");
        assert_eq!(lines[3]["parentId"], lines[2]["id"]);
        assert_eq!(lines[4]["parentId"], lines[3]["id"]);
        assert_eq!(
            lines[2]["message"]["content"],
            json!([
                {"type":"text","text":"con imagen"},
                {"type":"image","data":image_data,"mimeType":"image/png"},
            ])
        );
        assert_eq!(
            lines[4]["message"]["content"],
            json!([{"type":"image","data":image_data,"mimeType":"image/png"}]),
            "an image-only turn does not gain an empty text block"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_invalidates_cache_on_external_changes() {
        let dir = std::env::temp_dir().join(format!("nabla-writer-external-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"a"}}),
            ],
        );
        let writer = TranscriptWriter::new();

        append(&writer, &path, "user", "b").unwrap();
        assert_eq!(writer.scan_count(), 1);
        let b_id = parsed_lines(&path).last().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"message","id":"external","parentId":b_id,"message":{"role":"user","content":"ext"}})
        )
        .unwrap();
        drop(file);
        append(&writer, &path, "user", "c").unwrap();
        assert_eq!(writer.scan_count(), 2, "an external append rescan");
        assert_eq!(parsed_lines(&path).last().unwrap()["parentId"], "external");

        fs::write(
            &path,
            format!(
                "{}\n{}\n",
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"a"}})
            ),
        )
        .unwrap();
        append(&writer, &path, "user", "d").unwrap();
        assert_eq!(writer.scan_count(), 3, "truncation rescans");
        assert_eq!(parsed_lines(&path).last().unwrap()["parentId"], "a");

        let replacement = dir.join("replacement.jsonl");
        fs::write(
            &replacement,
            format!(
                "{}\n{}\n",
                json!({"type":"session","version":3,"id":"s2"}),
                json!({"type":"message","id":"replaced","parentId":null,"message":{"role":"user","content":"r"}})
            ),
        )
        .unwrap();
        fs::remove_file(&path).unwrap();
        fs::rename(&replacement, &path).unwrap();
        append(&writer, &path, "user", "e").unwrap();
        assert_eq!(writer.scan_count(), 4, "replacement rescans");
        let lines = parsed_lines(&path);
        assert_eq!(lines.iter().filter(|line| line["type"] == "session").count(), 1);
        assert_eq!(lines.last().unwrap()["parentId"], "replaced");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_keeps_working_after_an_incomplete_final_line() {
        let dir = std::env::temp_dir().join(format!("nabla-writer-partial-{}", random_hex(4)));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.jsonl");
        let body = format!(
            "{}\n{}\n{{\"type\":\"message\",\"id\":\"partial\"",
            json!({"type":"session","version":3,"id":"s"}),
            json!({"type":"message","id":"valid","parentId":null,"message":{"role":"user","content":"ok"}})
        );
        fs::write(&path, body).unwrap();
        let writer = TranscriptWriter::new();

        append(&writer, &path, "user", "after partial").unwrap();
        assert_eq!(writer.scan_count(), 1);
        let raw = fs::read_to_string(&path).unwrap();
        assert!(
            raw.contains("partial\"\n{"),
            "the new entry starts on a fresh line instead of joining the partial one"
        );
        let lines = parsed_lines(&path);
        let user_entry = lines.last().unwrap();
        assert_eq!(user_entry["message"]["role"], "user");
        assert_eq!(user_entry["parentId"], "valid");
        let user_id = user_entry["id"].as_str().unwrap().to_string();

        append(&writer, &path, "assistant", "reply").unwrap();
        assert_eq!(writer.scan_count(), 1);
        let lines = parsed_lines(&path);
        assert_eq!(lines.last().unwrap()["parentId"], user_id.as_str());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_invalidates_cache_after_a_write_failure() {
        let dir = std::env::temp_dir().join(format!("nabla-writer-failure-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"a"}}),
            ],
        );
        let writer = TranscriptWriter::new();
        append(&writer, &path, "user", "b").unwrap();
        assert_eq!(writer.scan_count(), 1);
        let b_id = parsed_lines(&path).last().unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let backup = dir.join("backup.jsonl");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(
            append(&writer, &path, "user", "fail").is_err(),
            "a directory at the transcript path must reject the append"
        );
        assert!(
            writer.state.lock().unwrap().cached.is_none(),
            "a write failure drops the cached state"
        );

        fs::remove_dir(&path).unwrap();
        fs::rename(&backup, &path).unwrap();
        let scans_before = writer.scan_count();
        append(&writer, &path, "user", "c").unwrap();
        assert_eq!(
            writer.scan_count(),
            scans_before + 1,
            "the append after a failure rescans instead of trusting the dropped cache"
        );
        assert_eq!(
            parsed_lines(&path).last().unwrap()["parentId"],
            b_id.as_str()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_serializes_concurrent_appends_into_one_parent_chain() {
        let dir = std::env::temp_dir().join(format!("nabla-writer-threads-{}", random_hex(4)));
        let path = write_jsonl(
            &dir,
            &[
                json!({"type":"session","version":3,"id":"s"}),
                json!({"type":"message","id":"seed","parentId":null,"message":{"role":"user","content":"seed"}}),
            ],
        );
        let writer = std::sync::Arc::new(TranscriptWriter::new());
        let mut handles = Vec::new();
        for thread in 0..4 {
            let writer = writer.clone();
            let path = path.clone();
            handles.push(std::thread::spawn(move || {
                for turn in 0..5 {
                    append(&writer, &path, "user", &format!("t{thread}-{turn}")).unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(
            writer.scan_count(),
            1,
            "concurrent own appends still scan the existing file only once"
        );
        let lines = parsed_lines(&path);
        assert_eq!(lines.len(), 2 + 4 * 5);
        let mut previous = "seed".to_string();
        for line in &lines[2..] {
            assert_eq!(line["type"], "message");
            assert_eq!(line["parentId"], previous);
            previous = line["id"].as_str().unwrap().to_string();
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
