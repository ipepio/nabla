//! Runtime keys, session rows and the scope checks shared by every session adapter.

use super::display_err;
use crate::rpc::{AgentEvent, RuntimeStatus};
use crate::store::{SessionRow, Store};

// ── pi runtime seam (R3) ─────────────────────────────────────────────────────

/// Directory (under the app data dir) that holds the pi-owned session files.
pub(super) const SESSIONS_DIR: &str = "sessions";

/// Envelope of every event forwarded to the webview (S6). camelCase, like every
/// other payload that crosses the bridge; `sessionId` is the index row id in
/// decimal form, the same key the runtime registers the process under.
/// The TS contract (R4) mirrors this shape: `{ sessionId: string, event }`.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentEventEnvelope<'a> {
    pub session_id: &'a str,
    pub event: &'a AgentEvent,
}

/// What `start_session` returns: the registered session, the pi session file it
/// owns, and the live process.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDto {
    pub session_id: String,
    pub workspace_id: i64,
    pub pi_session_path: String,
    pub pid: u32,
    pub status: RuntimeStatus,
}

/// What `session_status` returns. A session that is not running reports
/// `stopped` with no pid, so a poll can tell "stopped" from "no such session"
/// (the latter is an `Err`).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatusDto {
    pub session_id: String,
    pub status: RuntimeStatus,
    pub pid: Option<u32>,
    pub error: Option<String>,
}

/// Reserved prefix of the runtime key a probe runs under.
///
/// Every session's runtime key is its index row id in decimal form
/// (`session_id.to_string()`, S1 of `pi-runtime.md`), so a key that starts with
/// this prefix can never belong to a session: the two spaces are disjoint by
/// construction, not by luck. The prefix is also what tells the event sink in
/// `lib.rs` that the child is not a session, so its `process_status` frames never
/// reach the webview as an unknown session id.
pub(super) const PROBE_KEY_PREFIX: &str = "probe:";

/// The runtime key one workspace's probe runs under.
pub(super) fn probe_key(workspace_id: i64) -> String {
    format!("{PROBE_KEY_PREFIX}{workspace_id}")
}

/// Whether a runtime key names a probe instead of a session.
pub fn is_probe_key(key: &str) -> bool {
    key.starts_with(PROBE_KEY_PREFIX)
}

/// Message for an id that is not (or no longer) indexed, shared by every
/// session command that takes one so the wording never drifts.
pub(super) fn unknown_session(session_id: &str) -> String {
    format!("unknown session: {session_id}")
}

/// Looks the session index row up by the runtime key (`sessions.id`). A
/// non-numeric id or an absent row is an error: nothing is ever spawned for a
/// row that does not exist.
pub(super) fn session_row_by_id(store: &Store, session_id: &str) -> Result<SessionRow, String> {
    let id = session_id
        .parse::<i64>()
        .map_err(|_| format!("session id is not a number: {session_id}"))?;
    store
        .session_by_id(id)
        .map_err(display_err)?
        .ok_or_else(|| unknown_session(session_id))
}

/// ISO-8601 UTC timestamp for the session index row.
/// `store.rs` has the same helper, but it is private and this is its only other
/// caller, so the formatting is repeated here instead of widening another
/// module's API for one string.
pub(super) fn now_iso() -> String {
    iso_from_system_time(std::time::SystemTime::now())
}

/// The store's `YYYY-MM-DDTHH:MM:SSZ` shape for any instant. Fixed width on
/// purpose: two of these compare correctly as plain strings, which is how the
/// preview's freshness is decided (see `preview_is_stale`).
pub(super) fn iso_from_system_time(time: std::time::SystemTime) -> String {
    let secs = time
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let days_since_epoch = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days_since_epoch);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Days-since-epoch to civil date (Howard Hinnant's algorithm), the conversion
/// `store.rs` uses for its timestamps.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Guards that a session the caller names is indexed in the workspace it names.
/// Every session command is scoped this way: the runtime key is the row id, and
/// a row from another workspace must never reach it.
///
/// The lookup is the primary-key read, not a workspace listing: the id is the
/// runtime key, so one indexed row is the whole question. The row comes back so
/// the caller does not read it again, but it is still resolved here from the id —
/// no supplied row ever crosses the bridge. A child is rejected exactly like an
/// unknown id: `list_sessions` hid children under their parent, and this guard
/// keeps that rule (only a chat the human started is a session of its own).
pub(super) fn ensure_session_in_workspace(
    store: &Store,
    workspace_id: i64,
    session_id: i64,
) -> Result<SessionRow, String> {
    store
        .session_by_id(session_id)
        .map_err(display_err)?
        .filter(|row| row.workspace_id == workspace_id && row.parent_session_id.is_none())
        .ok_or_else(|| format!("session {session_id} is not indexed in workspace {workspace_id}"))
}
