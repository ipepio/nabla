use super::{AppState, lock};
use crate::file_revision::file_revision;
use tauri::State;

/// Records the Markdown document currently open in one Document pane so the
/// session that owns that pane can inspect and edit it via `get_open_document`.
/// The key is the Nabla session id; an absent id writes the shared fallback.
#[tauri::command]
pub fn doc_set_active(
    state: State<'_, AppState>,
    path: Option<String>,
    session_id: Option<String>,
) -> Result<(), String> {
    let clean = path.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let key = session_id.unwrap_or_default();
    let mut guard = lock(&state.active_document_path);
    match clean {
        Some(path) => {
            guard.insert(key, path);
        }
        None => {
            guard.remove(&key);
        }
    }
    Ok(())
}

/// A document snapshot. A missing revision disables the metadata fast path.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRead {
    pub(super) content: String,
    pub(super) revision: Option<String>,
}

/// On an unchanged poll, neither read the contents nor send them to the editor.
/// A write racing the read must not let us cache an inconsistent snapshot.
#[tauri::command]
pub fn doc_read(
    path: String,
    known_revision: Option<String>,
) -> Result<Option<DocumentRead>, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_string());
    }
    let error = |e| format!("failed to read {trimmed}: {e}");
    let metadata = std::fs::metadata(trimmed).map_err(error)?;
    let revision = file_revision(&metadata);
    if revision.is_some() && revision == known_revision {
        return Ok(None);
    }
    let content = std::fs::read_to_string(trimmed).map_err(error)?;
    let after = std::fs::metadata(trimmed).map_err(error)?;
    if file_revision(&after) != revision {
        return Err(format!("document changed while reading {trimmed}"));
    }
    Ok(Some(DocumentRead { content, revision }))
}

/// Saves a Markdown document to disk from the Document drawer tool.
#[tauri::command]
pub fn doc_write(path: String, content: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("path must not be empty".to_string());
    }
    let target = std::path::Path::new(trimmed);
    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    }
    std::fs::write(target, content.as_bytes())
        .map_err(|e| format!("failed to write {trimmed}: {e}"))
}

/// Inactivity TTL for temporary scratch Markdown documents in `<data_dir>/tmp/docs/` (24 hours).
pub const TEMP_DOC_TTL_SECS: u64 = 24 * 60 * 60;

/// Directory where Nabla stores transparent scratch Markdown drafts.
pub fn temp_docs_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("tmp").join("docs")
}

/// Removes temporary scratch documents whose last modification time is older than `max_age`.
pub fn cleanup_temp_docs(data_dir: &std::path::Path, max_age: std::time::Duration) -> usize {
    let dir = temp_docs_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(elapsed) = modified.elapsed() else {
            continue;
        };
        if elapsed >= max_age && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Creates a transparent scratch Markdown file inside Nabla's `<data_dir>/tmp/docs/`
/// folder so the user can write/preview/export without being forced to pick a save path.
#[tauri::command]
pub fn doc_create_temp(state: State<'_, AppState>) -> Result<String, String> {
    let _ = cleanup_temp_docs(
        &state.data_dir,
        std::time::Duration::from_secs(TEMP_DOC_TTL_SECS),
    );
    let dir = temp_docs_dir(&state.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "failed to create temp docs directory {}: {e}",
            dir.display()
        )
    })?;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = dir.join(format!("draft-{ts}.md"));
    std::fs::write(&path, b"# Untitled\n\n")
        .map_err(|e| format!("failed to create temp document {}: {e}", path.display()))?;
    Ok(path.display().to_string())
}

/// Exports a Markdown file to `.docx` (embedding local PNG/JPEG images).
#[tauri::command]
pub async fn export_docx_file(input: String, output: Option<String>) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err("input path must not be empty".to_string());
        }
        let out = crate::docx_export::export_markdown_to_docx(
            trimmed,
            output.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        )?;
        Ok(out.display().to_string())
    })
    .await
    .map_err(|err| format!("docx export task failed: {err}"))?
}
