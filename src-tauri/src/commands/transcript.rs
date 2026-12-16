use super::session_index::session_row_by_id;

use super::AppState;

use crate::image_input;
use crate::image_input::PromptImage;
use crate::store::Store;
use std::collections::VecDeque;
use std::path::PathBuf;
use tauri::State;

// ── session lifecycle seam (S1, S3, S5) ────────────────────────────────────

/// Cap on messages returned by `session_transcript`: the newest are kept, so a
/// long session still opens quickly over the bridge (S3).
pub(in crate::commands) const TRANSCRIPT_MESSAGE_LIMIT: usize = 400;

/// Longest text kept for one transcript entry the parser could not map to a
/// plain message; the UI shows it as a short label, never a full dump.
const TRANSCRIPT_LABEL_LIMIT: usize = 160;

/// Token and cost usage attached to an assistant message in pi's JSONL file.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub reasoning_tokens: u64,
    pub total_tokens: u64,
    pub cost_usd: f64,
}

/// One normalized message of a pi session file, as the webview reads it back.
/// camelCase like every other payload crossing the bridge (S3); `role` is only
/// ever `"user"`, `"assistant"` or `"tool"`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptMessage {
    pub role: String,
    pub text: String,
    pub at: Option<String>,
    /// pi's own `ImageContent` blocks of a user turn, when it carried any. Absent
    /// for text-only messages and for every non-user role (tool images are not
    /// chat content). Bounded by [`bounded_user_images`] before crossing the seam.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<PromptImage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TranscriptUsage>,
}

/// S3: transcript of an existing session, read from the JSONL file pi owns.
/// The file is never copied into the index; a session pi has not written yet
/// answers with an empty transcript, not an error.
/// Roles the transcript contract exposes: the only three the webview renders.
pub(in crate::commands) const ROLE_USER: &str = "user";
const ROLE_ASSISTANT: &str = "assistant";
const ROLE_TOOL: &str = "tool";

/// Maps pi's role words onto the contract's three roles. Anything else is not a
/// message the UI can show, so it is skipped instead of guessed at.
pub(in crate::commands) fn transcript_role(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "user" => Some(ROLE_USER),
        "assistant" => Some(ROLE_ASSISTANT),
        // pi names tool turns per variant (toolResult, tool_use, toolCall...);
        // every one of them is a `tool` entry for the transcript.
        "tool" | "tooluse" | "tool_use" | "toolresult" | "tool_result" | "toolcall"
        | "tool_call" | "function" => Some(ROLE_TOOL),
        _ => None,
    }
}

/// Text of one `content` field: a plain string, or the joined texts of its
/// object parts. `None` when it yields no text at all.
fn content_text(content: &serde_json::Value) -> Option<String> {
    match content {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Array(parts) => {
            let pieces: Vec<&str> = parts.iter().filter_map(part_text).collect();
            if pieces.is_empty() {
                None
            } else {
                Some(pieces.join("\n"))
            }
        }
        _ => None,
    }
}

fn part_text(part: &serde_json::Value) -> Option<&str> {
    match part {
        serde_json::Value::String(text) => Some(text.as_str()),
        serde_json::Value::Object(object) => object.get("text").and_then(serde_json::Value::as_str),
        _ => None,
    }
}

/// First stamp the line carries, as the string the UI shows. Absent stamps stay
/// `None`; the transcript must never invent a time.
fn transcript_at(value: &serde_json::Value) -> Option<String> {
    for field in ["at", "timestamp", "ts", "time"] {
        match value.get(field) {
            Some(serde_json::Value::String(text)) => return Some(text.clone()),
            Some(serde_json::Value::Number(number)) => return Some(number.to_string()),
            _ => {}
        }
    }
    None
}

/// Bounded text so a single entry can never flood the bridge payload.
fn shortened(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

/// Label of a tool entry that carries no text: the tool's own name.
fn tool_label(message: &serde_json::Value, outer: &serde_json::Value) -> Option<String> {
    for source in [message, outer] {
        for field in ["name", "tool", "toolName", "tool_name"] {
            if let Some(text) = source.get(field).and_then(serde_json::Value::as_str) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(shortened(trimmed, TRANSCRIPT_LABEL_LIMIT));
                }
            }
        }
    }
    None
}

fn transcript_usage(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Option<TranscriptUsage> {
    let usage = object.get("usage").and_then(serde_json::Value::as_object)?;
    let input_tokens = usage
        .get("input")
        .or_else(|| usage.get("inputTokens"))
        .or_else(|| usage.get("input_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let output_tokens = usage
        .get("output")
        .or_else(|| usage.get("outputTokens"))
        .or_else(|| usage.get("output_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cache_read_tokens = usage
        .get("cacheRead")
        .or_else(|| usage.get("cache_read_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = usage
        .get("reasoning")
        .or_else(|| usage.get("reasoningTokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let total_tokens = usage
        .get("totalTokens")
        .or_else(|| usage.get("total_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(input_tokens + output_tokens + cache_read_tokens);
    let cost_usd = usage
        .get("cost")
        .and_then(|c| c.get("total"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    if total_tokens == 0 && input_tokens == 0 && output_tokens == 0 && cost_usd == 0.0 {
        return None;
    }
    Some(TranscriptUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        reasoning_tokens,
        total_tokens,
        cost_usd,
    })
}

/// Validates one attachment before allocating its owned copy for the webview:
/// `None` when the payload is not one of pi's four inline formats or is too
/// large to render. An invalid image never copies its base64 payload.
fn bounded_image_parts(mime_type: &str, data: &str) -> Option<PromptImage> {
    let mime_type = image_input::normalize_mime_type(mime_type)?;
    let data = data.trim();
    let bytes = image_input::decoded_base64_len(data).ok()?;
    if bytes == 0 || bytes > image_input::MAX_IMAGE_BYTES {
        return None;
    }
    Some(PromptImage {
        mime_type: mime_type.to_string(),
        data: data.to_string(),
    })
}

/// One user attachment, normalized and bounded for the webview. `None` when the
/// payload is not one of pi's four inline formats or is too large to render.
#[cfg(test)]
fn bounded_prompt_image(image: &PromptImage) -> Option<PromptImage> {
    bounded_image_parts(&image.mime_type, &image.data)
}

/// A list of user attachments, keeping only renderable images and never more
/// than one prompt can carry.
#[cfg(test)]
pub(in crate::commands) fn bounded_image_list(images: &[PromptImage]) -> Vec<PromptImage> {
    let mut bounded = Vec::with_capacity(images.len().min(image_input::MAX_PROMPT_IMAGES));
    for image in images {
        if bounded.len() == image_input::MAX_PROMPT_IMAGES {
            break;
        }
        if let Some(image) = bounded_prompt_image(image) {
            bounded.push(image);
        }
    }
    bounded
}

/// The user images of one `content` field, already bounded for the webview.
///
/// pi stores a user attachment as `{ "type": "image", "data", "mimeType" }`, the
/// same `ImageContent` the composer sends. Only formats and sizes this app can
/// render are kept; a malformed block is silently skipped, exactly like the
/// parser skips any other line it cannot map.
pub(in crate::commands) fn bounded_user_images(
    content: Option<&serde_json::Value>,
) -> Vec<PromptImage> {
    let Some(serde_json::Value::Array(parts)) = content else {
        return Vec::new();
    };
    let mut images = Vec::new();
    for part in parts {
        if images.len() == image_input::MAX_PROMPT_IMAGES {
            break;
        }
        let Some(object) = part.as_object() else {
            continue;
        };
        if object.get("type").and_then(serde_json::Value::as_str) != Some("image") {
            continue;
        }
        let Some(mime_type) = object.get("mimeType").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(data) = object.get("data").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if let Some(image) = bounded_image_parts(mime_type, data) {
            images.push(image);
        }
    }
    images
}

/// One JSONL line as a transcript message, or `None` when the line is not a
/// message this contract exposes. Deliberately tolerant: pi owns the format, so
/// only `role` + `content` of the `message` object are depended on.
pub(in crate::commands) fn transcript_message(
    value: &serde_json::Value,
) -> Option<TranscriptMessage> {
    let outer = value.as_object()?;
    let kind = outer
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    // Streamed partials are not stored messages: reading them would repeat the
    // same assistant text once per delta.
    if kind == "message_update" || kind == "message_delta" {
        return None;
    }
    // pi wraps a stored message as `{"type":"message","message":{..}}`; a bare
    // message object is accepted too, so an older or degraded file still reads.
    let message = match outer.get("message") {
        Some(inner) if inner.is_object() => inner,
        _ => value,
    };
    let object = message.as_object()?;
    let role = object
        .get("role")
        .and_then(serde_json::Value::as_str)
        .or_else(|| outer.get("role").and_then(serde_json::Value::as_str))
        .and_then(transcript_role)
        .or_else(|| kind.starts_with("tool").then_some(ROLE_TOOL))?;
    let mut text = object
        .get("content")
        .and_then(content_text)
        .unwrap_or_default();
    if text.trim().is_empty() && role == ROLE_TOOL {
        text = tool_label(message, value).unwrap_or_default();
    }
    // User attachments are chat content, not tool noise: pi stores them in the
    // same message as the text, and an image-only turn has no text at all.
    let images = if role == ROLE_USER {
        bounded_user_images(object.get("content"))
    } else {
        Vec::new()
    };
    if text.trim().is_empty() && images.is_empty() {
        return None;
    }
    let text = if role == ROLE_TOOL {
        shortened(&text, TRANSCRIPT_LABEL_LIMIT)
    } else {
        text
    };
    let usage = if role == "assistant" {
        transcript_usage(object)
    } else {
        None
    };
    Some(TranscriptMessage {
        role: role.to_string(),
        text,
        at: transcript_at(message).or_else(|| transcript_at(value)),
        images,
        usage,
    })
}

/// Accumulates the newest `limit` normalized messages from a stream, dropping
/// older entries as they roll off. Shared by full reads and the child tail.
pub(in crate::commands) struct LatestMessages {
    messages: VecDeque<TranscriptMessage>,
    limit: usize,
}

impl LatestMessages {
    pub(in crate::commands) fn new(limit: usize) -> Self {
        Self {
            messages: VecDeque::new(),
            limit,
        }
    }

    pub(in crate::commands) fn push(&mut self, message: TranscriptMessage) {
        if self.limit == 0 {
            return;
        }
        if self.messages.len() == self.limit {
            self.messages.pop_front();
        }
        self.messages.push_back(message);
    }

    pub(in crate::commands) fn into_vec(self) -> Vec<TranscriptMessage> {
        self.messages.into()
    }
}

/// Normalizes a pi JSONL stream one buffered line at a time: malformed lines
/// and unrecognized entries are dropped silently (no panic on any input), and
/// only the newest `limit` messages are kept, oldest first. An invalid UTF-8
/// stream remains an error, like `read_to_string` was.
fn read_transcript_messages<R: std::io::BufRead>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<Vec<TranscriptMessage>> {
    let mut messages = LatestMessages::new(limit);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let value = match serde_json::from_str::<serde_json::Value>(trimmed) {
            Ok(value) => value,
            Err(_) => continue,
        };
        if let Some(message) = transcript_message(&value) {
            messages.push(message);
        }
    }
    Ok(messages.into_vec())
}

#[cfg(test)]
pub(in crate::commands) fn transcript_messages(raw: &str, limit: usize) -> Vec<TranscriptMessage> {
    let mut reader = raw.as_bytes();
    read_transcript_messages(&mut reader, limit).expect("in-memory transcript is valid UTF-8")
}

pub(in crate::commands) fn session_transcript_for(
    store: &Store,
    session_id: &str,
) -> Result<Vec<TranscriptMessage>, String> {
    let row = session_row_by_id(store, session_id)?;
    let path = PathBuf::from(&row.pi_session_path);
    // pi owns the file: it is read here, never copied into the index (S1).
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,
        // A session pi has not written yet has no transcript, not an error.
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "cannot read pi session file {}: {err}",
                path.display()
            ));
        }
    };
    let mut reader = std::io::BufReader::new(file);
    read_transcript_messages(&mut reader, TRANSCRIPT_MESSAGE_LIMIT)
        .map_err(|err| format!("cannot read pi session file {}: {err}", path.display()))
}

#[tauri::command]
pub async fn session_transcript(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Vec<TranscriptMessage>, String> {
    let store = state.store.clone();
    tauri::async_runtime::spawn_blocking(move || session_transcript_for(&store, &session_id))
        .await
        .map_err(|err| format!("transcript task failed: {err}"))?
}
