use super::AppState;
use super::session_index::{iso_from_system_time, now_iso};
use super::transcript::{ROLE_USER, transcript_role};
use crate::store::Store;
use tauri::State;

// ── session preview: the instant first paint ────────────────────────────────

/// How many messages a preview keeps. Matches the tail `session-store.ts` sends,
/// and is enforced here too so a longer payload can never grow the database. It is
/// the newest messages that are kept: those are the ones a human opening a
/// conversation is looking at.
pub(super) const PREVIEW_MESSAGE_LIMIT: usize = 30;

/// One message of a session preview: what the webview hands over after a turn and
/// reads back when the session is opened again.
///
/// `role` is only ever one of the three the transcript renders (any other word is
/// dropped on the way in), and `reasoning` is what the app streamed for that turn —
/// exactly the part pi's JSONL file does not store, which is why this preview exists
/// at all. camelCase like every other payload crossing the bridge.
///
/// `hasImages` is a marker, never a payload: an image-bearing turn's base64 stays
/// in pi's JSONL file, and the webview hydrates it from there when the snapshot is
/// reopened. The marker is absent for a text-only turn, so the old preview path
/// keeps costing exactly what it did before.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewMessage {
    pub role: String,
    pub text: String,
    pub reasoning: Option<String>,
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub has_images: bool,
}

/// `false` is the common case and is omitted from the row, so adding the marker
/// costs nothing for a text-only conversation.
fn is_false(value: &bool) -> bool {
    !*value
}

/// Freshness rule of the stored preview, and the reason the store hands
/// `updated_at` back alongside the JSON instead of judging it itself.
///
/// A snapshot is **stale** only when pi's transcript file was written at least a
/// full second *after* it. Anything else goes to the preview, and ties go to the
/// preview deliberately: the app snapshots at turn end from the same events pi used
/// to write its file, and the preview is the only of the two that carries the turn's
/// reasoning. A session with no file has nothing newer than the snapshot, and an
/// unindexed session has no file at all — neither is stale.
///
/// The timestamps are the store's fixed-width ISO shape, so they compare as strings.
pub(super) fn preview_is_stale(store: &Store, session_id: i64, snapshotted_at: &str) -> bool {
    let Ok(Some(row)) = store.session_by_id(session_id) else {
        return false;
    };
    let Ok(modified) = std::fs::metadata(&row.pi_session_path).and_then(|meta| meta.modified())
    else {
        return false;
    };
    iso_from_system_time(modified).as_str() > snapshotted_at
}

/// Stores the tail of a conversation as that session's preview.
///
/// `false` means nothing was written — the session is not indexed, or the store
/// failed — and the caller carries on, because a preview is only a head start on
/// painting. Messages whose role the transcript cannot render are dropped: they
/// would cost an open instead of speeding it up.
pub(super) fn save_session_preview_for(
    store: &Store,
    session_id: i64,
    messages: &[PreviewMessage],
) -> bool {
    let mut kept: Vec<PreviewMessage> = messages
        .iter()
        .filter_map(|message| {
            transcript_role(&message.role).map(|role| PreviewMessage {
                role: role.to_string(),
                text: message.text.clone(),
                reasoning: message.reasoning.clone(),
                at: message.at.clone(),
                // Only a user turn can bear attachments, and only the marker
                // crosses into the database: the bytes stay in pi's JSONL.
                has_images: message.has_images && role == ROLE_USER,
            })
        })
        .collect();
    if kept.len() > PREVIEW_MESSAGE_LIMIT {
        kept.drain(..kept.len() - PREVIEW_MESSAGE_LIMIT);
    }
    let Ok(preview) = serde_json::to_string(&kept) else {
        return false;
    };
    store
        .upsert_session_preview(session_id, &preview, &now_iso())
        .unwrap_or(false)
}

/// The stored preview of a session, or `None` when there is nothing worth
/// painting: no snapshot, one that no longer parses, or one pi's file has outgrown.
///
/// A malformed row is deliberately not an error. `None` makes the caller read pi's
/// JSONL file, exactly as it did before this preview existed, so a corrupt snapshot
/// can never keep a session from opening.
pub(super) fn load_session_preview_for(
    store: &Store,
    session_id: i64,
) -> Option<Vec<PreviewMessage>> {
    let stored = store.session_preview(session_id).ok().flatten()?;
    if preview_is_stale(store, session_id, &stored.updated_at) {
        return None;
    }
    // A row written before the marker has no `hasImages` key (`default` makes it
    // false); a row written by the short-lived image-carrying build still parses
    // because its unknown `images` field is ignored. Either way the payload is not
    // read into the preview contract: the webview hydrates from pi's file.
    serde_json::from_str::<Vec<PreviewMessage>>(&stored.preview).ok()
}

/// Saves the newest turns of a session so the next open paints them before pi
/// boots (`mostrar los últimos mensajes y por detrás, abrir la sesión`).
///
/// Best-effort by contract: `false` means nothing was stored and the caller carries
/// on. pi's JSONL file is the transcript; this is a bounded copy of its tail with
/// the reasoning the file never had, so a failed save must never break the turn
/// that produced it.
#[tauri::command]
pub fn save_session_preview(
    state: State<'_, AppState>,
    session_id: i64,
    messages: Vec<PreviewMessage>,
) -> bool {
    save_session_preview_for(&state.store, session_id, &messages)
}

/// The preview of a session — its newest turns with their reasoning — or `None`
/// when the caller should read pi's file instead (see `load_session_preview_for`).
#[tauri::command]
pub fn load_session_preview(
    state: State<'_, AppState>,
    session_id: i64,
) -> Option<Vec<PreviewMessage>> {
    load_session_preview_for(&state.store, session_id)
}
