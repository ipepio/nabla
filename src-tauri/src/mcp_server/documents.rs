use super::host::DesktopAccess;
use super::{error, tool_result};
use crate::docx_export;
use serde_json::{Value, json};

// ── `export_docx` & `open_document` ────────────────────────────────────────

pub(super) fn export_docx_result(
    driver: &dyn DesktopAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(input) = arguments
        .get("input")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(id, -32602, "export_docx needs an `input` argument");
    };
    let output = arguments
        .get("output")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let clean_input = input.strip_prefix('@').unwrap_or(input);
    driver.open_document(session, clean_input);

    match docx_export::export_markdown_to_docx(input, output) {
        Ok(path) => tool_result(id, &path.display().to_string(), false),
        Err(reason) => tool_result(id, &reason, true),
    }
}

pub(super) fn open_document_result(
    driver: &dyn DesktopAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(path) = arguments
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(id, -32602, "open_document needs a `path` argument");
    };
    let clean = path.strip_prefix('@').unwrap_or(path);
    driver.open_document(session, clean);
    tool_result(id, &format!("opened document `{clean}` in Nabla"), false)
}

pub(super) fn get_open_document_result(
    driver: &dyn DesktopAccess,
    session: Option<&str>,
    id: &Value,
) -> Value {
    let Some(path) = driver.active_document_path(session) else {
        return tool_result(
            id,
            "No document is currently open in Nabla's Document pane.",
            false,
        );
    };
    match std::fs::read_to_string(&path) {
        Ok(content) => {
            const MAX_BYTES: usize = 256 * 1024;
            let (body, truncated) = if content.len() > MAX_BYTES {
                let mut end = MAX_BYTES;
                while !content.is_char_boundary(end) && end > 0 {
                    end -= 1;
                }
                (&content[..end], true)
            } else {
                (content.as_str(), false)
            };
            let payload = json!({
                "path": path,
                "truncated": truncated,
                "content": body,
            });
            tool_result(id, &payload.to_string(), false)
        }
        Err(err) => tool_result(
            id,
            &format!("Document `{path}` is open, but could not be read from disk: {err}"),
            true,
        ),
    }
}

pub(super) fn open_tool_result(
    driver: &dyn DesktopAccess,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(tool) = arguments
        .get("tool")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return error(id, -32602, "open_tool needs a `tool` argument");
    };
    let normalized = tool.to_ascii_lowercase();
    if !matches!(normalized.as_str(), "browser" | "document" | "files") {
        return error(
            id,
            -32602,
            "open_tool `tool` must be one of: terminal, browser, document, files",
        );
    }
    let path = arguments
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    driver.open_tool(session, &normalized, path);
    tool_result(
        id,
        &format!("requested Nabla to open tool `{normalized}` in the right drawer"),
        false,
    )
}
