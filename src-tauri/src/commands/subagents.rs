use super::session_index::now_iso;
use super::session_index::unknown_session;
use super::{AppState, display_err, lock};
use crate::store::{SessionRow, Store};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::State;

// ── subagent sessions (H3 of `subagent-helpers.md`) ─────────────────────────

/// Serialize manifest snapshot + indexing against dismissal + row deletion.
/// Never hold this while waiting for a runtime to stop or a file to be archived.
pub(super) static SUBAGENT_INDEX: Mutex<()> = Mutex::new(());

/// One child as the extension's manifest describes it.
///
/// Every field is optional on purpose: the manifest is written by an extension
/// this file does not compile against, so a newer or older copy of it must be
/// readable rather than fatal. A line that cannot name a session file is skipped
/// by the sync below instead of failing a whole listing.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct SubagentManifestEntry {
    /// The name of this run (`review`, `review-2`), which the parent's tools use.
    pub(super) name: String,
    /// The agent definition the child runs.
    pub(super) agent: String,
    /// Absolute path of the child's own pi JSONL file.
    pub(super) session_path: String,
    /// `queued`, `running`, `done` or `failed`.
    pub(super) status: String,
    started_at: Option<String>,
    pub(super) ended_at: Option<String>,
    /// The parent's own pi session file — the join key back to `sessions`.
    pub(super) parent_session_path: Option<String>,
}

/// One child as the command answers it: the indexed row plus the live status the
/// manifest holds. `status` is never stored in the database, so it cannot go
/// stale between two reads of the same manifest.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSession {
    pub session_id: i64,
    pub name: String,
    pub agent: String,
    pub session_path: String,
    pub status: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
}

/// Directory the extension publishes its manifests in, under the app data dir.
const DISMISSED_SUBAGENTS_FILE: &str = "dismissed.json";

fn manifests_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("subagents")
}

fn dismissed_subagents_path(data_dir: &Path) -> PathBuf {
    manifests_dir(data_dir).join(DISMISSED_SUBAGENTS_FILE)
}

fn read_dismissed_subagents(data_dir: &Path) -> std::collections::HashSet<String> {
    let Ok(body) = std::fs::read_to_string(dismissed_subagents_path(data_dir)) else {
        return std::collections::HashSet::new();
    };
    serde_json::from_str::<Vec<String>>(&body)
        .unwrap_or_default()
        .into_iter()
        .collect()
}

/// Records a deleted subagent's `sessionPath` as permanently dismissed and prunes
/// it from existing manifest files so a later poll (or a live parent rewriting
/// its manifest from memory) never resurrects a deleted subagent as an empty row.
pub(super) fn dismiss_subagent_path(data_dir: &Path, session_path: &str) {
    let trimmed = session_path.trim();
    if trimmed.is_empty() {
        return;
    }
    let dir = manifests_dir(data_dir);
    let _ = std::fs::create_dir_all(&dir);

    let mut dismissed = read_dismissed_subagents(data_dir);
    if dismissed.insert(trimmed.to_string()) {
        let mut sorted: Vec<String> = dismissed.into_iter().collect();
        sorted.sort();
        if let Ok(json) = serde_json::to_string_pretty(&sorted) {
            let _ = std::fs::write(dismissed_subagents_path(data_dir), json);
        }
    }

    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some(DISMISSED_SUBAGENTS_FILE) {
            continue;
        }
        if !path.extension().is_some_and(|ext| ext == "json") {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&body)
        else {
            continue;
        };
        let before = items.len();
        let kept: Vec<serde_json::Value> = items
            .into_iter()
            .filter(|item| {
                item.get("sessionPath")
                    .and_then(|v| v.as_str())
                    .map(|p| p != trimmed)
                    .unwrap_or(true)
            })
            .collect();
        if kept.len() != before
            && let Ok(updated) = serde_json::to_string_pretty(&kept)
        {
            let _ = std::fs::write(&path, updated);
        }
    }
}

/// Parses one manifest body: a JSON array of children. Anything else — a file a
/// crash left half-written, an object where an array belongs — contributes no
/// children and is not an error.
pub(super) fn manifest_entries(body: &str) -> Vec<SubagentManifestEntry> {
    let parsed = serde_json::from_str::<serde_json::Value>(body);
    match parsed {
        Ok(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    }
}

// How many times this thread has scanned the manifest directory.
//
// Test-only, and per thread on purpose: "one scan per query" is the property
// under test, and a process-wide counter would race with every other test that
// reads a manifest in parallel.
#[cfg(test)]
thread_local! {
    static MANIFEST_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The scan counter of this thread; see `read_manifests`.
#[cfg(test)]
pub(super) fn manifest_scan_count() -> usize {
    MANIFEST_SCANS.with(|scans| scans.get())
}

/// Every child every manifest in `<data_dir>/subagents/` declares, in file order.
///
/// Read fresh on every call (H3.3): the manifest is the only place a child's live
/// status exists, and caching it here would make an open sidebar show a finished
/// child as running. It is read once per query and passed down, so one listing
/// costs one scan of the extension's directory (`subagent_sessions_for`).
fn read_manifests(data_dir: &Path) -> Vec<SubagentManifestEntry> {
    #[cfg(test)]
    MANIFEST_SCANS.with(|scans| scans.set(scans.get() + 1));
    let dir = manifests_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        // No directory yet: no session has delegated, which is an empty answer.
        return Vec::new();
    };
    let dismissed = read_dismissed_subagents(data_dir);
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "json")
                && path.file_name().and_then(|n| n.to_str()) != Some(DISMISSED_SUBAGENTS_FILE)
        })
        .collect();
    files.sort();
    let mut children = Vec::new();
    for file in files {
        if let Ok(body) = std::fs::read_to_string(&file) {
            children.extend(
                manifest_entries(&body)
                    .into_iter()
                    .filter(|entry| !dismissed.contains(&entry.session_path)),
            );
        }
    }
    children
}

/// The status word the contract allows. A word this build does not know reads as
/// `unknown` — never as `done` (a run wrongly reported as finished is worse than
/// one the UI shows without a state) and never as `running` (which would look
/// live forever).
fn manifest_status(raw: &str) -> String {
    match raw.trim() {
        "queued" | "running" | "done" | "failed" => raw.trim().to_string(),
        _ => "unknown".to_string(),
    }
}

/// H3: indexes every child the manifests attribute to `parent`.
///
/// The link is the parent's own pi session file, which is the only handle the
/// extension can know about its session — a manifest that names a path no row has
/// links nothing and is skipped, because guessing the parent from "the workspace's
/// active chat" would attach a child to the wrong conversation.
///
/// `manifests` is the scan the query already did: the extension's directory is
/// read once per listing and the same snapshot decides both the rows inserted here
/// and the live status the answer carries. Reading it again in here walked every
/// manifest twice per query (`subagent_sessions_for`).
fn sync_subagent_children(
    store: &Store,
    manifests: &[&SubagentManifestEntry],
    parent: &SessionRow,
) -> Result<Vec<SessionRow>, String> {
    for entry in manifests {
        if entry.parent_session_path.as_deref() != Some(parent.pi_session_path.as_str()) {
            continue;
        }
        if entry.session_path.trim().is_empty() {
            continue;
        }
        // The agent definition is what the sidebar calls the child; the run name
        // is what the parent's tools address. Without an agent, the run name is
        // all there is.
        let title = if entry.agent.trim().is_empty() {
            entry.name.clone()
        } else {
            entry.agent.clone()
        };
        let started_at = entry.started_at.clone().unwrap_or_else(now_iso);
        let updated_at = entry.ended_at.clone().unwrap_or_else(|| started_at.clone());
        store
            .ensure_child_session(&crate::store::ChildSessionNew {
                parent,
                pi_session_path: &entry.session_path,
                title: &title,
                started_at: &started_at,
                updated_at: &updated_at,
            })
            .map_err(display_err)?;
    }
    store.child_sessions(parent.id).map_err(display_err)
}

/// H3: resolves one requested chat inside a workspace.
///
/// The workspace check is part of the key, not an afterthought: the sidebar asks
/// for ids it just read from the same workspace, so a mismatch means a stale id,
/// and answering it would nest another workspace's children under this one.
fn subagent_parent(
    store: &Store,
    workspace_id: i64,
    parent_session_id: i64,
) -> Result<SessionRow, String> {
    let parent = store
        .session_by_id(parent_session_id)
        .map_err(display_err)?
        .ok_or_else(|| unknown_session(&parent_session_id.to_string()))?;
    if parent.workspace_id != workspace_id {
        return Err(format!(
            "session {parent_session_id} is not indexed in workspace {workspace_id}"
        ));
    }
    Ok(parent)
}

/// H3: the children of one chat, with the status the manifest holds right now.
///
/// The database contributes identity (the row, its file) and the manifest
/// contributes state, so the answer is live without a write per call: the sync
/// above only inserts a child it has never seen.
///
/// `manifests` is the snapshot its caller already read: one listing costs one scan
/// and this function only filters it, so the single-chat and the batch query share
/// the same interpretation of a manifest.
fn subagent_children_for(
    store: &Store,
    manifests: &[&SubagentManifestEntry],
    by_path: &HashMap<&str, &SubagentManifestEntry>,
    parent: &SessionRow,
) -> Result<Vec<SubagentSession>, String> {
    let rows = sync_subagent_children(store, manifests, parent)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let live = by_path.get(row.pi_session_path.as_str()).copied();
            SubagentSession {
                session_id: row.id,
                name: live
                    .map(|entry| entry.name.clone())
                    .filter(|name| !name.trim().is_empty())
                    .or_else(|| row.title.clone())
                    .unwrap_or_else(|| format!("subagent-{}", row.id)),
                agent: live
                    .map(|entry| entry.agent.clone())
                    .filter(|agent| !agent.trim().is_empty())
                    .or_else(|| row.title.clone())
                    .unwrap_or_default(),
                status: live.map_or_else(
                    || "unknown".to_string(),
                    |entry| manifest_status(&entry.status),
                ),
                session_path: row.pi_session_path,
                started_at: live
                    .and_then(|entry| entry.started_at.clone())
                    .or(Some(row.started_at)),
                ended_at: live.and_then(|entry| entry.ended_at.clone()),
            }
        })
        .collect())
}

/// H3: the children of one chat from one manifest snapshot.
pub(super) fn subagent_sessions_for(
    store: &Store,
    data_dir: &Path,
    workspace_id: i64,
    parent_session_id: i64,
) -> Result<Vec<SubagentSession>, String> {
    let group = subagent_sessions_batch_for(store, data_dir, workspace_id, &[parent_session_id])
        .pop()
        .ok_or_else(|| unknown_session(&parent_session_id.to_string()))?;
    match group.error {
        Some(error) => Err(error),
        None => Ok(group.children),
    }
}

/// One chat's children in a batch answer.
///
/// `error` is per parent on purpose: the sidebar lists many chats in one IPC, so a
/// parent deleted in the meantime, indexed in another workspace or failed by the
/// store must not blank every other row. `None` means the children below are the
/// answer.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentParentGroup {
    pub parent_session_id: i64,
    pub children: Vec<SubagentSession>,
    pub error: Option<String>,
}

/// H4 (batching): the children of many chats of one workspace in a single scan.
///
/// The sidebar knows the whole visible list at once, so asking per parent cost one
/// command and one directory walk per row. Here the manifests are read once and
/// grouped by the parent path they name, and each requested chat answers from its
/// own group. Request order is kept (the sidebar maps rows by id, not position)
/// and duplicate ids are answered once.
pub(super) fn subagent_sessions_batch_for(
    store: &Store,
    data_dir: &Path,
    workspace_id: i64,
    parent_session_ids: &[i64],
) -> Vec<SubagentParentGroup> {
    if parent_session_ids.is_empty() {
        return Vec::new();
    }
    let _index = lock(&SUBAGENT_INDEX);
    let manifests = read_manifests(data_dir);
    let mut by_parent: HashMap<&str, Vec<&SubagentManifestEntry>> = HashMap::new();
    let mut by_path = HashMap::new();
    for entry in &manifests {
        // Older manifests may omit the parent but still describe a known child.
        by_path.entry(entry.session_path.as_str()).or_insert(entry);
        if let Some(parent_path) = entry.parent_session_path.as_deref() {
            by_parent.entry(parent_path).or_default().push(entry);
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut groups = Vec::new();
    for parent_session_id in parent_session_ids {
        if !seen.insert(*parent_session_id) {
            continue;
        }
        let answer = subagent_parent(store, workspace_id, *parent_session_id).and_then(|parent| {
            let entries = by_parent
                .get(parent.pi_session_path.as_str())
                .map_or(&[][..], Vec::as_slice);
            subagent_children_for(store, entries, &by_path, &parent)
        });
        groups.push(match answer {
            Ok(children) => SubagentParentGroup {
                parent_session_id: *parent_session_id,
                children,
                error: None,
            },
            Err(error) => SubagentParentGroup {
                parent_session_id: *parent_session_id,
                children: Vec::new(),
                error: Some(error),
            },
        });
    }
    groups
}

/// H3.3: the children the chat at `parent_session_id` started, so the sidebar can
/// nest them under it and each one can open its own transcript (a child's JSONL is
/// a normal pi session file — `session_transcript` reads it as-is).
///
/// The individual read stays: a card opening or a row expanded asks for exactly one
/// chat and must not wait for the workspace-wide batch.
#[tauri::command]
pub async fn subagent_sessions(
    state: State<'_, AppState>,
    workspace_id: i64,
    parent_session_id: i64,
) -> Result<Vec<SubagentSession>, String> {
    let store = state.store.clone();
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subagent_sessions_for(&store, &data_dir, workspace_id, parent_session_id)
    })
    .await
    .map_err(display_err)?
}

/// H4 (batching): every requested chat's children for one workspace, in one IPC
/// and one manifest scan.
///
/// The answer carries an entry for every requested id, so the sidebar replaces its
/// cache per chat instead of guessing what a missing entry meant. Per-parent
/// failures ride `error`. Scan and index off the UI thread.
#[tauri::command]
pub async fn subagent_sessions_batch(
    state: State<'_, AppState>,
    workspace_id: i64,
    parent_session_ids: Vec<i64>,
) -> Result<Vec<SubagentParentGroup>, String> {
    let store = state.store.clone();
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        subagent_sessions_batch_for(&store, &data_dir, workspace_id, &parent_session_ids)
    })
    .await
    .map_err(display_err)
}

/// Resolves `<data_dir>/subagents/cancel/<sanitized-stem>.cancel` for a child session.
pub fn subagent_cancel_path(data_dir: &Path, session_path: &str) -> Result<PathBuf, String> {
    let stem = Path::new(session_path.trim())
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let safe: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if safe.is_empty() {
        return Err("invalid subagent session path".to_string());
    }
    Ok(data_dir
        .join("subagents")
        .join("cancel")
        .join(format!("{safe}.cancel")))
}

/// Signals `nabla-subagents.ts` to abort one specific running/queued subagent
/// without stopping the parent session or sibling subagents.
#[tauri::command]
pub fn cancel_subagent(state: State<'_, AppState>, session_path: String) -> Result<(), String> {
    let path = subagent_cancel_path(&state.data_dir, &session_path)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create subagent cancel dir: {e}"))?;
    }
    std::fs::write(&path, b"cancel").map_err(|e| format!("failed to write cancel signal: {e}"))
}
