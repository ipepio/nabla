use crate::workspace::{FsEntry, FsPreview, GitEntry};

// ── F1 of `tool-drawer-and-mcp.md`: Files and Changes ───────────────────────
//
// Every one of these is read-only and every path is confined to the workspace
// it names. The logic lives in `workspace.rs`; the commands only unfreeze the
// arguments, so what the tests cover is what the webview gets.

/// S2/S3: one directory of the workspace, for the Files tree to expand.
#[tauri::command]
pub fn fs_list_dir(workspace: String, rel_path: String) -> Result<Vec<FsEntry>, String> {
    crate::workspace::list_dir(&workspace, &rel_path)
}

/// S3: how to preview one file — decoded text, or a kind the UI renders some
/// other way. Reading here never follows a symlink out of the workspace.
#[tauri::command]
pub fn fs_read_preview(workspace: String, rel_path: String) -> Result<FsPreview, String> {
    crate::workspace::preview(&workspace, &rel_path)
}

/// S3: the bytes of one image, returned raw.
///
/// Raw bytes, not base64: `tauri::ipc::Response` carries a binary body, so the
/// webview turns it into a `Blob`/object URL without a 33 % inflation, a base64
/// dependency and a second decode. Base64 would only be simpler if the answer
/// had to travel inside JSON, and it does not.
#[tauri::command]
pub fn fs_read_image_bytes(
    workspace: String,
    rel_path: String,
) -> Result<tauri::ipc::Response, String> {
    let bytes = crate::workspace::image_bytes(&workspace, &rel_path)?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// Raw bytes for any binary media preview (image, PDF, audio, video).
#[tauri::command]
pub fn fs_read_preview_bytes(
    workspace: String,
    rel_path: String,
) -> Result<tauri::ipc::Response, String> {
    let bytes = crate::workspace::preview_bytes(&workspace, &rel_path)?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// S6 of `chat-artifact-previews.md`: puts one raster image of the workspace on
/// the OS clipboard, so the drawer's preview can be copied.
///
/// The frontend treats any error here as "use the webview fallback": the message
/// is for a human reading a log, never for a caller to parse.
#[tauri::command]
pub async fn fs_copy_image_to_clipboard(workspace: String, rel_path: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::workspace::copy_image_to_clipboard(&workspace, &rel_path)
    })
    .await
    .map_err(|err| format!("clipboard task failed: {err}"))?
}

/// Writes UTF-8 text to an existing workspace-contained file (inline editor in Files).
#[tauri::command]
pub fn fs_write_file(workspace: String, rel_path: String, content: String) -> Result<u64, String> {
    crate::workspace::write_text_file(&workspace, &rel_path, &content)
}

/// Resolves a candidate file or folder path against a workspace root.
#[tauri::command]
pub fn fs_resolve_entry(
    workspace: String,
    candidate: String,
) -> Result<crate::workspace::FsResolvedEntry, String> {
    crate::workspace::resolve_entry(&workspace, &candidate)
}

/// F1: the Changes tab's list, from `git status --porcelain=v1 -z`. A folder
/// that is not a repository answers an empty list.
#[tauri::command]
pub async fn git_status(workspace: String) -> Result<Vec<GitEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || crate::workspace::git_status(&workspace))
        .await
        .map_err(|err| format!("git status task failed: {err}"))?
}

/// F1: one file against `HEAD`, with untracked files shown as an added block and
/// the answer capped at 512 KiB.
#[tauri::command]
pub async fn git_diff(workspace: String, path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || crate::workspace::git_diff(&workspace, &path))
        .await
        .map_err(|err| format!("git diff task failed: {err}"))?
}
