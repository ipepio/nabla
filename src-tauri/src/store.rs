// Store module: application-owned persistence (SQLite).
// Rules (see .docs/02-decisiones.md):
// - This module never stores conversation transcripts. pi owns session JSONL files;
//   nabla.db only indexes their metadata.
// - Workspaces and the session index live in SQLite; user-editable preferences
//   live in settings.json (T5).

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

mod forks;

// Payloads cross the Tauri bridge as camelCase JSON: the same convention
// settings.json uses (see L3). The TS contracts mirror these shapes (S4).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: i64,
    pub path: String,
    pub name: String,
    pub created_at: String,
    /// S8: `pinned` drives the "Pinned" filter and the default list order.
    pub pinned: bool,
    /// S8: ISO-8601 timestamp of the last time the workspace was used, `None`
    /// until the first touch. It is the recency source for the "Recientes"
    /// filter, never a derived value.
    pub last_used_at: Option<String>,
    /// v7: absolute slot in the default workspace list for pinned workspaces,
    /// `None` for unpinned rows. A pinned row keeps this slot when touched and
    /// can be reordered manually; unpinned rows fill the remaining slots by
    /// recency.
    pub pin_order: Option<i64>,
}

// Not a command payload (pi writes sessions; nabla only indexes them), but it is
// serialized anyway so the contract stays symmetric with SessionRow.
// Used by the upcoming pi-runtime feature: sessions are indexed when a pi
// session spawns (see .docs/03-referencias.md, per-session topology).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionNew {
    pub workspace_id: i64,
    /// Absolute path of the pi-owned session JSONL file. Unique. Content is never stored here.
    pub pi_session_path: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub started_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub id: i64,
    pub workspace_id: i64,
    pub pi_session_path: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub started_at: String,
    pub updated_at: String,
    /// v5 of `subagent-helpers.md` (H3): the chat that delegated to this session,
    /// or `None` for a session the human started. A child row is indexed under the
    /// workspace of its parent and dies with it (the FK cascade), which is what
    /// makes the nested sidebar a filter on this column instead of a second table.
    pub parent_session_id: Option<i64>,
}

impl SessionRow {
    pub(crate) fn is_task(&self) -> bool {
        crate::tasks::is_task_path(std::path::Path::new(&self.pi_session_path))
    }
}

/// v8: the model one session runs, persisted per `sessions.id`. This is session
/// metadata, never conversation: pi's JSONL remains the transcript, and this row
/// only remembers which provider/model to use when the session is paused and
/// reopened. A missing row is a legacy session whose model is resolved once from
/// pi's file (then stored here).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionModelPair {
    pub provider: String,
    pub model: String,
}

/// The fields of one subagent child the host just discovered in the manifest
/// (`subagent-helpers.md`, H3). Bundled so the store takes one value instead of
/// five positional arguments, and so the manifest shape stays in the command
/// layer: the store only ever sees a path, a title and two stamps.
pub struct ChildSessionNew<'a> {
    /// The parent session row the manifest named.
    pub parent: &'a SessionRow,
    /// Absolute path of the child's own pi JSONL file.
    pub pi_session_path: &'a str,
    /// The agent name the child runs — what the sidebar shows.
    pub title: &'a str,
    pub started_at: &'a str,
    pub updated_at: &'a str,
}

/// S5: one persisted account badge — what the last probe said about a provider
/// and when it said it. `credential` is presence only: the credential itself
/// stays in pi's `auth.json` and never reaches this database.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatusRow {
    pub provider: String,
    /// The account state as the contract spells it (`ready`, `not_ready`,
    /// `invalid`, `unknown`). Stored as text, so a state this build does not
    /// know about can still be read back instead of being dropped.
    pub state: String,
    pub credential: bool,
    pub checked_at: String,
}

/// A stored session preview plus the moment the app snapshotted it.
///
/// The timestamp travels *alongside* the JSON on purpose: freshness is a decision
/// for the command layer, which is the only place that knows about pi's file (see
/// `preview_is_stale` in `commands.rs`). The store never reads transcripts, so it
/// has nothing to compare against and must not pretend to judge.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPreviewRow {
    /// The serialized messages, exactly as the command layer wrote them.
    pub preview: String,
    /// ISO-8601 UTC stamp of the snapshot (`save_session_preview` writes it).
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchHit {
    pub session_id: i64,
    pub workspace_id: i64,
    pub workspace_name: String,
    pub session_title: Option<String>,
    pub snippet: String,
}

#[derive(Debug)]
pub enum StoreError {
    Sqlite(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Sqlite(msg) => write!(f, "store sqlite error: {msg}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e.to_string())
    }
}

pub type StoreResult<T> = Result<T, StoreError>;

/// Cheap to clone: every handle shares the one connection behind the `Arc`.
/// Commands that hand blocking work to a worker thread clone the store instead
/// of borrowing it, and the handle they move is the same database, not a second
/// one.
#[derive(Clone)]
pub struct Store {
    /// rusqlite's Connection is `Send` but not `Sync`; the store is shared by
    /// every Tauri command (which run on worker threads), so access is
    /// serialized through a mutex exactly like a single-threaded connection
    /// would be.
    conn: Arc<Mutex<rusqlite::Connection>>,
}

impl Store {
    /// Opens (creating if needed) the database and applies pending migrations.
    pub fn open(path: &Path) -> StoreResult<Store> {
        let conn = rusqlite::Connection::open(path)?;
        // Enforce FK cascade behavior on every connection, not just by default.
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        let store = Store {
            conn: Arc::new(Mutex::new(conn)),
        };
        store.migrate()?;
        Ok(store)
    }

    /// Locks the connection for the duration of one operation. Any panic while
    /// holding the guard poisons the mutex, so a corrupted connection surfaces
    /// as an error instead of being silently reused.
    fn conn(&self) -> StoreResult<MutexGuard<'_, rusqlite::Connection>> {
        self.conn
            .lock()
            .map_err(|_| StoreError::Sqlite("connection mutex poisoned".to_string()))
    }

    /// Versioned migrations tracked by SQLite's PRAGMA user_version.
    /// Each migration is idempotent by definition: it runs only when its
    /// version equals the current user_version.
    fn migrate(&self) -> StoreResult<()> {
        let conn = self.conn()?;
        let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if current < 1 {
            // S1 schema: application-owned index only. No transcript/content
            // columns exist anywhere: pi owns the session files.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_sessions_workspace_updated
                   ON sessions(workspace_id, updated_at DESC);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        if current < 2 {
            // v2 (S8): pin and recency support for the spaces sidebar. Both
            // columns are additive, so v1 rows keep their data and take the
            // defaults (unpinned, never used).
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE workspaces ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE workspaces ADD COLUMN last_used_at TEXT;
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if current < 3 {
            // v3 (S5): the last known account state of each provider, so the
            // panel paints its badges from the database instead of spending
            // ~1.15 s per provider booting the CLI before it can show anything.
            // Additive: no existing table is altered.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS provider_status (
                   provider TEXT PRIMARY KEY,
                   state TEXT NOT NULL,
                   credential INTEGER NOT NULL,
                   checked_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 3;
                 COMMIT;",
            )?;
        }
        if current < 4 {
            // v4: the per-session preview — the newest turns of a conversation
            // exactly as the app last streamed them, reasoning included, so the
            // chat paints before pi boots.
            //
            // This is the one place conversation *text* is mirrored, and it is a
            // bounded, disposable copy: pi's JSONL file remains the transcript,
            // the table is derived from it, and losing every row costs one instant
            // paint and nothing else (AGENTS.md rule 2/3). The cascade keeps the
            // mirror from outliving the session it belongs to.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS session_preview (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   preview TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 PRAGMA user_version = 4;
                 COMMIT;",
            )?;
        }
        if current < 5 {
            // v5 (H3 of `subagent-helpers.md`): the link that makes a session row
            // a *child* of the chat that delegated to it. Additive and nullable,
            // so every existing row keeps its data and reads as "no parent". The
            // cascade is what a subagent row owes its parent: a child that
            // outlived the chat that started it would be an orphan in the sidebar
            // with no turn to open it from.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE sessions ADD COLUMN parent_session_id INTEGER
                   REFERENCES sessions(id) ON DELETE CASCADE;
                 CREATE INDEX IF NOT EXISTS idx_sessions_parent
                   ON sessions(parent_session_id);
                 PRAGMA user_version = 5;
                 COMMIT;",
            )?;
        }
        if current < 6 {
            // v6: rebuildable FTS5 index over pi's JSONL transcripts for full-text
            // search in ⌘K. Pi's files stay the sole source of truth; dropping
            // nabla.db simply rebuilds this index on the next search.
            conn.execute_batch(
                "BEGIN;
                 CREATE VIRTUAL TABLE IF NOT EXISTS session_search_fts USING fts5(
                   session_id UNINDEXED,
                   workspace_id UNINDEXED,
                   content
                 );
                 CREATE TABLE IF NOT EXISTS session_search_meta (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   mtime_secs INTEGER NOT NULL
                 );
                 PRAGMA user_version = 6;
                 COMMIT;",
            )?;
        }
        if current < 7 {
            // v7: explicit manual order for pinned workspaces. Pinned rows stay
            // in their pinned position when clicked/used instead of jumping by
            // `last_used_at`, and can be reordered. Existing pinned rows inherit
            // their prior v6 display order so upgrading changes nothing until
            // the user reorders or pins again.
            conn.execute_batch(
                "BEGIN;
                 ALTER TABLE workspaces ADD COLUMN pin_order INTEGER;
                 WITH ordered AS (
                   SELECT id,
                          ROW_NUMBER() OVER (
                            ORDER BY last_used_at DESC NULLS LAST, created_at, id
                          ) - 1 AS pos
                   FROM workspaces
                   WHERE pinned != 0
                 )
                 UPDATE workspaces
                 SET pin_order = (SELECT pos FROM ordered WHERE ordered.id = workspaces.id)
                 WHERE pinned != 0;
                 PRAGMA user_version = 7;
                 COMMIT;",
            )?;
        }
        if current < 8 {
            // v8: the provider/model of each session, so a session paused under
            // one model comes back with that model instead of the global default.
            // Additive and metadata-only: the FK cascade follows the session row,
            // and a missing row marks a legacy session whose first resolution is
            // written here once.
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS session_models (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   provider TEXT NOT NULL,
                   model TEXT NOT NULL
                 );
                 PRAGMA user_version = 8;
                 COMMIT;",
            )?;
        }
        Ok(())
    }

    /// S5: records what a probe just answered for one provider, replacing the
    /// previous badge of that same provider and leaving every other row alone.
    /// One statement, so the row is inserted or rewritten without a second read.
    pub fn upsert_provider_status(
        &self,
        provider: &str,
        state: &str,
        credential: bool,
        checked_at: &str,
    ) -> StoreResult<()> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO provider_status (provider, state, credential, checked_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(provider) DO UPDATE SET
               state = excluded.state,
               credential = excluded.credential,
               checked_at = excluded.checked_at",
            rusqlite::params![provider, state, credential as i64, checked_at],
        )?;
        Ok(())
    }

    /// S5: every persisted badge, ordered by provider id. The UI maps badges by
    /// provider, so the order is a stable contract and not whatever the planner
    /// picks.
    pub fn list_provider_status(&self) -> StoreResult<Vec<ProviderStatusRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT provider, state, credential, checked_at FROM provider_status
             ORDER BY provider",
        )?;
        let rows = stmt
            .query_map([], provider_status_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn add_workspace(&self, path: &str, name: Option<&str>) -> StoreResult<Workspace> {
        let name = match name {
            Some(n) if !n.trim().is_empty() => n.trim().to_string(),
            _ => default_name_from_path(path),
        };
        let created_at = now_iso();
        let conn = self.conn()?;
        // S8: a new workspace starts unpinned and never used, so the default
        // order falls back to created_at for it.
        conn.execute(
            "INSERT INTO workspaces (path, name, created_at, pinned, last_used_at, pin_order)
             VALUES (?1, ?2, ?3, 0, NULL, NULL)",
            rusqlite::params![path, name, created_at],
        )?;
        let id = conn.last_insert_rowid();
        Ok(Workspace {
            id,
            path: path.to_string(),
            name,
            created_at,
            pinned: false,
            last_used_at: None,
            pin_order: None,
        })
    }

    pub fn list_workspaces(&self) -> StoreResult<Vec<Workspace>> {
        let conn = self.conn()?;
        Ok(order_workspaces(workspace_rows(&conn)?))
    }

    /// S8/v7: pins or unpins one workspace. Pinning freezes the workspace at the
    /// slot it already occupies instead of moving it above earlier pins; unpinned
    /// rows fill the remaining slots by recency. Unpinning clears `pin_order`.
    /// Returns whether a row changed.
    pub fn set_workspace_pinned(&self, id: i64, pinned: bool) -> StoreResult<bool> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let ordered = order_workspaces(workspace_rows(&tx)?);
        let Some(current_index) = ordered.iter().position(|workspace| workspace.id == id) else {
            return Ok(false);
        };

        // Write back the slots the pinned rows occupy right now, so the stored
        // order stays valid even after a removal shrank the list. Unpinned rows
        // keep `pin_order = NULL`.
        {
            let mut update =
                tx.prepare("UPDATE workspaces SET pin_order = ?1 WHERE id = ?2 AND pinned != 0")?;
            for (index, workspace) in ordered.iter().enumerate() {
                if workspace.pinned {
                    update.execute(rusqlite::params![index as i64, workspace.id])?;
                }
            }
        }

        let affected = if pinned {
            tx.execute(
                "UPDATE workspaces SET pinned = 1, pin_order = ?2 WHERE id = ?1",
                rusqlite::params![id, current_index as i64],
            )?
        } else {
            tx.execute(
                "UPDATE workspaces SET pinned = 0, pin_order = NULL WHERE id = ?1",
                rusqlite::params![id],
            )?
        };
        tx.commit()?;
        Ok(affected > 0)
    }

    /// v7: persists an explicit order for pinned workspaces. Only currently
    /// pinned rows are updated; any pinned rows omitted from `ordered_ids` stay
    /// appended in their existing relative order, and unpinned or unknown IDs
    /// are ignored. The target slots are the ones the pinned rows already
    /// occupy, so reordering them never moves an unpinned row.
    pub fn reorder_pinned_workspaces(&self, ordered_ids: &[i64]) -> StoreResult<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let ordered = order_workspaces(workspace_rows(&tx)?);
        let pinned: Vec<(i64, i64)> = ordered
            .iter()
            .enumerate()
            .filter(|(_, workspace)| workspace.pinned)
            .map(|(index, workspace)| (workspace.id, index as i64))
            .collect();
        let pinned_ids: Vec<i64> = pinned.iter().map(|(id, _)| *id).collect();
        let slots: Vec<i64> = pinned.iter().map(|(_, slot)| *slot).collect();

        let pinned_set: std::collections::HashSet<i64> = pinned_ids.iter().copied().collect();
        let mut seen = std::collections::HashSet::with_capacity(pinned_ids.len());
        let mut final_order = Vec::with_capacity(pinned_ids.len());

        for &id in ordered_ids {
            if pinned_set.contains(&id) && seen.insert(id) {
                final_order.push(id);
            }
        }
        for id in pinned_ids {
            if seen.insert(id) {
                final_order.push(id);
            }
        }

        {
            let mut update = tx.prepare(
                "UPDATE workspaces SET pin_order = ?1 WHERE id = ?2 AND pinned != 0",
            )?;
            for (id, slot) in final_order.into_iter().zip(slots) {
                update.execute(rusqlite::params![slot, id])?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// S8: records that the workspace was just used. Returns whether a row
    /// changed, so the command layer can tell an unknown id from a real touch.
    pub fn touch_workspace(&self, id: i64) -> StoreResult<bool> {
        let conn = self.conn()?;
        let affected = conn.execute(
            "UPDATE workspaces SET last_used_at = ?2 WHERE id = ?1",
            rusqlite::params![id, now_iso()],
        )?;
        Ok(affected > 0)
    }

    pub fn rename_workspace(&self, id: i64, name: &str) -> StoreResult<Option<Workspace>> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let conn = self.conn()?;
        let affected = conn.execute(
            "UPDATE workspaces SET name = ?1 WHERE id = ?2",
            rusqlite::params![trimmed, id],
        )?;
        if affected == 0 {
            return Ok(None);
        }
        let row = conn.query_row(
            "SELECT id, path, name, created_at, pinned, last_used_at, pin_order FROM workspaces WHERE id = ?1",
            [id],
            workspace_from_row,
        )?;
        Ok(Some(row))
    }

    pub fn remove_workspace(&self, id: i64) -> StoreResult<bool> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        // FTS5 virtual tables do not support foreign-key cascades, so clean up
        // orphaned search index entries explicitly when a workspace is removed.
        let _ = tx.execute("DELETE FROM session_search_fts WHERE workspace_id = ?1", [id]);
        let affected = tx.execute("DELETE FROM workspaces WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(affected > 0)
    }

    /// Returns every top-level session across all workspaces (used to lazily
    /// refresh the rebuildable FTS5 search index against pi's JSONL files).
    pub fn list_all_top_sessions(&self) -> StoreResult<Vec<SessionRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id
             FROM sessions
             WHERE parent_session_id IS NULL
               AND replace(pi_session_path, char(92), '/') NOT GLOB '*/task-*.jsonl'
             ORDER BY updated_at DESC, id DESC",
        )?;
        let rows = stmt
            .query_map([], session_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn session_search_mtime(&self, session_id: i64) -> StoreResult<Option<i64>> {
        let conn = self.conn()?;
        let mut stmt =
            conn.prepare("SELECT mtime_secs FROM session_search_meta WHERE session_id = ?1")?;
        let mut rows = stmt.query([session_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn upsert_session_search(
        &self,
        session_id: i64,
        workspace_id: i64,
        mtime_secs: i64,
        content: &str,
    ) -> StoreResult<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM session_search_fts WHERE session_id = ?1",
            [session_id],
        )?;
        tx.execute(
            "INSERT INTO session_search_fts (session_id, workspace_id, content) VALUES (?1, ?2, ?3)",
            rusqlite::params![session_id, workspace_id, content],
        )?;
        tx.execute(
            "INSERT INTO session_search_meta (session_id, mtime_secs)
             VALUES (?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET mtime_secs = excluded.mtime_secs",
            rusqlite::params![session_id, mtime_secs],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn search_sessions(&self, query: &str, limit: usize) -> StoreResult<Vec<SessionSearchHit>> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .filter_map(|word| {
                let cleaned: String = word
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                    .collect();
                if cleaned.is_empty() {
                    None
                } else {
                    Some(format!("\"{cleaned}\"*"))
                }
            })
            .collect();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let match_expr = tokens.join(" AND ");
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT s.id, s.workspace_id, w.name, s.title,
                    snippet(session_search_fts, 2, '', '', '…', 14)
             FROM session_search_fts f
             JOIN sessions s ON s.id = f.session_id
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE session_search_fts MATCH ?1
             ORDER BY bm25(session_search_fts)
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![match_expr, limit as i64], |row| {
                Ok(SessionSearchHit {
                    session_id: row.get(0)?,
                    workspace_id: row.get(1)?,
                    workspace_name: row.get(2)?,
                    session_title: row.get(3)?,
                    snippet: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // Used by the upcoming pi-runtime feature (see SessionNew note above).
    #[allow(dead_code)]
    pub fn upsert_session(&self, session: &SessionNew) -> StoreResult<SessionRow> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO sessions (workspace_id, pi_session_path, title, model, started_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(pi_session_path) DO UPDATE SET
               workspace_id = excluded.workspace_id,
               title = excluded.title,
               model = excluded.model,
               updated_at = excluded.updated_at",
            rusqlite::params![
                session.workspace_id,
                session.pi_session_path,
                session.title,
                session.model,
                session.started_at,
                session.updated_at,
            ],
        )?;
        let row = conn.query_row(
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,\n                    parent_session_id\n             FROM sessions WHERE pi_session_path = ?1",
            [&session.pi_session_path],
            session_from_row,
        )?;
        Ok(row)
    }

    /// Sets the human-readable alias of an indexed session (what the drawer
    /// shows). Returns whether a row changed. Only metadata: the transcript
    /// stays in pi's file.
    pub fn set_session_title(&self, id: i64, title: &str) -> StoreResult<bool> {
        let conn = self.conn()?;
        let affected = conn.execute(
            "UPDATE sessions SET title = ?1 WHERE id = ?2",
            rusqlite::params![title, id],
        )?;
        Ok(affected > 0)
    }

    /// Marks a session as used now, which is what the drawer sorts by
    /// (`updated_at DESC`). Metadata only: the transcript stays in pi's file.
    pub fn touch_session(&self, id: i64) -> StoreResult<bool> {
        let conn = self.conn()?;
        let affected = conn.execute(
            "UPDATE sessions SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now_iso(), id],
        )?;
        Ok(affected > 0)
    }

    /// Looks one indexed session up by its row id, the runtime key of the pi
    /// process (S1). `None` means the id is not (or no longer) indexed: the
    /// command layer reports that instead of spawning anything for it.
    pub fn session_by_id(&self, id: i64) -> StoreResult<Option<SessionRow>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,\n                        parent_session_id\n                 FROM sessions WHERE id = ?1",
                [id],
                session_from_row,
            )
            .optional()?;
        Ok(row)
    }

    /// v8: the persisted provider/model of one session, or `None` when this is a
    /// legacy row that has never been resolved. Answers by the session id alone,
    /// so a stopped or spawning session has an exact answer without touching a
    /// process or the global settings.
    pub fn session_model(&self, session_id: i64) -> StoreResult<Option<SessionModelPair>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT provider, model FROM session_models WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(SessionModelPair {
                        provider: row.get(0)?,
                        model: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// v8: writes one session's provider/model, replacing a previous choice for
    /// that same id and touching no other session. Returns whether the session is
    /// indexed, so an unknown id is never reported as a successful switch.
    pub fn set_session_model(
        &self,
        session_id: i64,
        provider: &str,
        model: &str,
    ) -> StoreResult<bool> {
        let conn = self.conn()?;
        // Insert only when the session exists, then update that same row. Two
        // statements instead of an upsert with `SELECT`: the foreign key can
        // never create a pair for an unindexed id, and the caller learns whether
        // the session was there.
        conn.execute(
            "INSERT OR IGNORE INTO session_models (session_id, provider, model)
             SELECT ?1, ?2, ?3 FROM sessions WHERE id = ?1",
            rusqlite::params![session_id, provider, model],
        )?;
        let affected = conn.execute(
            "UPDATE session_models SET provider = ?2, model = ?3 WHERE session_id = ?1",
            rusqlite::params![session_id, provider, model],
        )?;
        Ok(affected > 0)
    }

    /// v8: fixes a legacy session's model once. An existing row always wins, so
    /// a concurrent explicit choice is never overwritten by an older JSONL or by
    /// the settings fallback. Returns the row that is stored afterwards.
    pub fn ensure_session_model(
        &self,
        session_id: i64,
        provider: &str,
        model: &str,
    ) -> StoreResult<Option<SessionModelPair>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO session_models (session_id, provider, model)
             SELECT ?1, ?2, ?3 FROM sessions WHERE id = ?1",
            rusqlite::params![session_id, provider, model],
        )?;
        let row = conn
            .query_row(
                "SELECT provider, model FROM session_models WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(SessionModelPair {
                        provider: row.get(0)?,
                        model: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Removes one session from the index. Metadata only: the transcript file
    /// belongs to pi, and the command layer archives it before calling this, so
    /// no file operation happens here. Returns whether a row changed, so an id
    /// that is not indexed is reported instead of passing as a silent success.
    pub fn delete_session(&self, id: i64) -> StoreResult<bool> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let _ = tx.execute("DELETE FROM session_search_fts WHERE session_id = ?1", [id]);
        let affected = tx.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(affected > 0)
    }

    /// v4: writes the preview of one session, replacing the previous one for that
    /// same session and touching no other row.
    ///
    /// The `INSERT … SELECT` only produces a row when the session is really
    /// indexed, so an id that does not exist stores nothing instead of failing on
    /// the foreign key — a preview is best-effort, and its caller carries on either
    /// way. Returns whether a preview row was written.
    pub fn upsert_session_preview(
        &self,
        session_id: i64,
        preview: &str,
        updated_at: &str,
    ) -> StoreResult<bool> {
        let conn = self.conn()?;
        let affected = conn.execute(
            "INSERT INTO session_preview (session_id, preview, updated_at)
             SELECT ?1, ?2, ?3 FROM sessions WHERE id = ?1
             ON CONFLICT(session_id) DO UPDATE SET
               preview = excluded.preview,
               updated_at = excluded.updated_at",
            rusqlite::params![session_id, preview, updated_at],
        )?;
        Ok(affected > 0)
    }

    /// v4: the stored preview of one session with the moment it was snapshotted,
    /// or `None` when the session has none. The JSON is handed back unparsed (and
    /// the stamp alongside it) because only the command layer decides whether the
    /// snapshot is still worth painting.
    pub fn session_preview(&self, session_id: i64) -> StoreResult<Option<SessionPreviewRow>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn()?;
        let row = conn
            .query_row(
                "SELECT preview, updated_at FROM session_preview WHERE session_id = ?1",
                [session_id],
                |row| {
                    Ok(SessionPreviewRow {
                        preview: row.get(0)?,
                        updated_at: row.get(1)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_sessions(&self, workspace_id: i64) -> StoreResult<Vec<SessionRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            // Children of a chat are not sessions of their own in this list: they
            // belong nested under the chat that delegated them (H4 of
            // `subagent-helpers.md`). Listing them here painted every subagent
            // twice — once as a top-level row, once indented under its parent.
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id
             FROM sessions WHERE workspace_id = ?1 AND parent_session_id IS NULL
               AND replace(pi_session_path, char(92), '/') NOT GLOB '*/task-*.jsonl'
             ORDER BY updated_at DESC, id DESC",
        )?;
        let rows = stmt
            .query_map([workspace_id], session_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// v5 (H3): indexes one child discovered in the manifest, under the parent the
    /// manifest named, inheriting that parent's workspace.
    ///
    /// Idempotent and quiet on purpose: refreshing a listing re-reads the manifest
    /// every time, and a child that is already indexed with the same parent, title
    /// and stamp must cost one statement and no write. The `WHERE` on the upsert is
    /// what makes that true — SQLite skips the row entirely when nothing changed.
    /// A child always keeps its own `started_at`: that is when its run began, not
    /// when this database first heard about it.
    pub fn ensure_child_session(&self, child: &ChildSessionNew<'_>) -> StoreResult<SessionRow> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO sessions
               (workspace_id, pi_session_path, title, model, started_at, updated_at,
                parent_session_id)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6)
             ON CONFLICT(pi_session_path) DO UPDATE SET
               parent_session_id = excluded.parent_session_id,
               title = excluded.title,
               updated_at = excluded.updated_at
             WHERE sessions.parent_session_id IS NOT excluded.parent_session_id
                OR sessions.title IS NOT excluded.title
                OR sessions.updated_at <> excluded.updated_at",
            rusqlite::params![
                child.parent.workspace_id,
                child.pi_session_path,
                child.title,
                child.started_at,
                child.updated_at,
                child.parent.id,
            ],
        )?;
        conn.query_row(
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id
             FROM sessions WHERE pi_session_path = ?1",
            [child.pi_session_path],
            session_from_row,
        )
        .map_err(StoreError::from)
    }

    /// v5 (H3): the children indexed under one parent, in the order they started.
    /// The status is not stored — it lives in the manifest and is read fresh on
    /// every listing, so a child's state can never be stale in the database.
    pub fn child_sessions(&self, parent_session_id: i64) -> StoreResult<Vec<SessionRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id
             FROM sessions WHERE parent_session_id = ?1
             ORDER BY started_at, id",
        )?;
        let rows = stmt
            .query_map([parent_session_id], session_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// Maps one `sessions` row into its payload. Every session SELECT shares this,
/// so the column order lives in exactly one place — adding v5's
/// `parent_session_id` had to touch one line, not four queries.
fn session_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        pi_session_path: row.get(2)?,
        title: row.get(3)?,
        model: row.get(4)?,
        started_at: row.get(5)?,
        updated_at: row.get(6)?,
        parent_session_id: row.get(7)?,
    })
}

/// v7: pinned rows keep their stored slot while unpinned rows fill the gaps by
/// recency. The manual order is deliberately not a "pinned first" group:
/// pinning a row must not change where it already sits in the list.
fn workspace_rows(conn: &rusqlite::Connection) -> StoreResult<Vec<Workspace>> {
    let mut stmt = conn.prepare(
        "SELECT id, path, name, created_at, pinned, last_used_at, pin_order FROM workspaces",
    )?;
    let rows = stmt
        .query_map([], workspace_from_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn order_workspaces(rows: Vec<Workspace>) -> Vec<Workspace> {
    let mut pinned: Vec<Workspace> = Vec::new();
    let mut unpinned: Vec<Workspace> = Vec::new();
    for row in rows {
        if row.pinned {
            pinned.push(row);
        } else {
            unpinned.push(row);
        }
    }

    pinned.sort_by(|a, b| {
        a.pin_order
            .unwrap_or(i64::MAX)
            .cmp(&b.pin_order.unwrap_or(i64::MAX))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    unpinned.sort_by(|a, b| {
        b.last_used_at
            .cmp(&a.last_used_at)
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let total = pinned.len() + unpinned.len();
    let pinned_len = pinned.len();
    let mut ordered: Vec<Option<Workspace>> = vec![None; total];
    let mut next_min = 0usize;
    for (index, mut workspace) in pinned.into_iter().enumerate() {
        // Every pinned row still needs one slot after this one, so its own slot
        // cannot pass `total - remaining_pinned`; `next_min` keeps the stored
        // order stable when two rows claim the same or an out-of-range slot.
        let max_slot = total - pinned_len + index;
        let desired = workspace.pin_order.unwrap_or(max_slot as i64).max(0) as usize;
        let slot = desired.clamp(next_min, max_slot);
        workspace.pin_order = Some(slot as i64);
        ordered[slot] = Some(workspace);
        next_min = slot + 1;
    }

    let mut unpinned = unpinned.into_iter();
    for slot in &mut ordered {
        if slot.is_none() {
            if let Some(workspace) = unpinned.next() {
                *slot = Some(workspace);
            }
        }
    }

    ordered.into_iter().flatten().collect()
}

/// Maps one `workspaces` row into its payload. Every workspace SELECT shares
/// this, so the column order lives in exactly one place.
fn workspace_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        id: row.get(0)?,
        path: row.get(1)?,
        name: row.get(2)?,
        created_at: row.get(3)?,
        pinned: row.get::<_, i64>(4)? != 0,
        last_used_at: row.get(5)?,
        pin_order: row.get(6)?,
    })
}

/// Maps one `provider_status` row into its payload. SQLite stores no bool, so
/// the integer credential flag becomes a bool here, in one place.
fn provider_status_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderStatusRow> {
    Ok(ProviderStatusRow {
        provider: row.get(0)?,
        state: row.get(1)?,
        credential: row.get::<_, i64>(2)? != 0,
        checked_at: row.get(3)?,
    })
}

/// Derives a workspace name from its path: the last non-empty segment.
fn default_name_from_path(path: &str) -> String {
    path.trim_end_matches('/')
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// ISO-8601 UTC timestamp for row metadata.
fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Minimal UTC formatting without pulling an extra date crate: YYYY-MM-DDTHH:MM:SSZ.
    let days_since_epoch = secs / 86_400;
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (y, mo, d) = civil_from_days(days_since_epoch as i64);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Days-since-epoch to civil date (Howard Hinnant's algorithm).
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

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDb(std::path::PathBuf);
    impl TempDb {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!(
                "nabla_test_{}_{}_{tag}.db",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            TempDb(p)
        }
    }
    impl Drop for TempDb {
        fn drop(&mut self) {
            // WAL leaves `-wal`/`-shm` siblings behind once a connection has
            // written; removing all three keeps the system temp dir clean.
            let _ = std::fs::remove_file(&self.0);
            for suffix in ["-wal", "-shm"] {
                let mut sidecar = self.0.clone().into_os_string();
                sidecar.push(suffix);
                let _ = std::fs::remove_file(std::path::PathBuf::from(sidecar));
            }
        }
    }

    fn ws_new(store: &Store, path: &str) -> Workspace {
        store.add_workspace(path, None).expect("add workspace")
    }

    /// The schema version the connection carries right now.
    fn user_version(store: &Store) -> i64 {
        store
            .conn()
            .expect("conn")
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version")
    }

    fn session_new(ws_id: i64, pi_path: &str) -> SessionNew {
        SessionNew {
            workspace_id: ws_id,
            pi_session_path: pi_path.to_string(),
            title: Some("first title".into()),
            model: Some("gpt-6.1-sol".into()),
            started_at: "2026-11-14T10:00:00Z".into(),
            updated_at: "2026-11-14T10:05:00Z".into(),
        }
    }

    #[test]
    fn open_applies_migrations_and_is_reusable() {
        let db = TempDb::new("migrations");
        let store = Store::open(&db.0).expect("open");
        // S1: workspaces are entities sessions reference.
        let ws = ws_new(&store, "/tmp/proj-a");
        assert!(ws.id > 0);
        assert_eq!(ws.path, "/tmp/proj-a");
        // Default name derived from path.
        assert_eq!(ws.name, "proj-a");
        // S8: a new workspace starts unpinned and never used.
        assert!(!ws.pinned);
        assert_eq!(ws.last_used_at, None);
        // Durability: close and reopen, data survives.
        drop(store);
        let reopened = Store::open(&db.0).expect("reopen");
        let all = reopened.list_workspaces().expect("list");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, "/tmp/proj-a");
        assert!(!all[0].pinned);
        assert_eq!(all[0].last_used_at, None);
    }

    // S8: the v2 migration adds pinned/last_used_at to an existing v1 database
    // without losing rows, and it is not re-run once the version is 2.
    #[test]
    fn open_upgrades_a_v1_database_in_place() {
        let db = TempDb::new("migrate_v1");
        {
            // Faithful v1 schema: this is exactly what shipped before v2.
            let conn = rusqlite::Connection::open(&db.0).expect("create v1 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 INSERT INTO workspaces (path, name, created_at)
                   VALUES ('/tmp/v1-proj', 'v1-proj', '2026-01-01T00:00:00Z');
                 PRAGMA user_version = 1;",
            )
            .expect("seed v1 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v1 -> v2");
        let all = store.list_workspaces().expect("list");
        assert_eq!(all.len(), 1, "the v1 row must survive the migration");
        assert_eq!(all[0].name, "v1-proj");
        assert!(!all[0].pinned, "v1 rows default to unpinned");
        assert_eq!(all[0].last_used_at, None, "v1 rows have no last use");
        // The upgraded schema is fully usable, not just readable.
        let session = store
            .upsert_session(&session_new(all[0].id, "/sessions/v1.jsonl"))
            .expect("sessions still work after the upgrade");
        assert!(session.id > 0);
        // The migration chain runs to its head, so a v1 file leaves at v8 (the
        // session model table joined in v8) and every earlier table is present
        // along the way.
        assert_eq!(user_version(&store), 8);
        assert!(
            store
                .list_provider_status()
                .expect("list status")
                .is_empty()
        );
        // A second open must not re-run the ALTER statements.
        drop(store);
        Store::open(&db.0).expect("reopen an already-migrated database");
    }

    // S5: the v3 migration adds the provider-status cache to an existing v2
    // database and nothing else. Workspaces, sessions and their data must arrive
    // on the other side untouched.
    #[test]
    fn open_upgrades_a_v2_database_to_v3_keeping_workspaces_and_sessions() {
        let db = TempDb::new("migrate_v2");
        {
            // Faithful v2 schema: the v1 tables plus the pin/recency columns.
            let conn = rusqlite::Connection::open(&db.0).expect("create v2 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   pinned INTEGER NOT NULL DEFAULT 0,
                   last_used_at TEXT
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_sessions_workspace_updated
                   ON sessions(workspace_id, updated_at DESC);
                 INSERT INTO workspaces (path, name, created_at, pinned, last_used_at)
                   VALUES ('/tmp/v2-proj', 'v2-proj', '2026-02-02T00:00:00Z', 1, '2026-02-03T00:00:00Z');
                 INSERT INTO sessions
                   (workspace_id, pi_session_path, title, model, started_at, updated_at)
                   VALUES (1, '/sessions/v2.jsonl', 'kept', 'gpt-6.1-sol',
                           '2026-02-02T00:00:00Z', '2026-02-02T00:10:00Z');
                 PRAGMA user_version = 2;",
            )
            .expect("seed v2 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v2 -> v3");

        let workspaces = store.list_workspaces().expect("list workspaces");
        assert_eq!(workspaces.len(), 1, "the v2 workspace must survive");
        assert!(workspaces[0].pinned, "v2 pin data must survive");
        assert_eq!(
            workspaces[0].last_used_at.as_deref(),
            Some("2026-02-03T00:00:00Z"),
            "v2 recency data must survive"
        );
        let sessions = store
            .list_sessions(workspaces[0].id)
            .expect("list sessions");
        assert_eq!(sessions.len(), 1, "the indexed v2 session must survive");
        assert_eq!(sessions[0].pi_session_path, "/sessions/v2.jsonl");

        // The new table starts empty, which is what paints "never checked".
        assert!(
            store
                .list_provider_status()
                .expect("list status")
                .is_empty(),
            "the upgraded cache has no rows until the first probe"
        );
        // Usable straight after the upgrade, not merely readable.
        store
            .upsert_provider_status("openai", "ready", true, "2026-02-03T00:00:00Z")
            .expect("the cache accepts a row after the upgrade");
        assert_eq!(store.list_provider_status().expect("list").len(), 1);

        assert_eq!(user_version(&store), 8, "v8 is the migration contract");
    }

    // H4 of `subagent-helpers.md`: a child is not a top-level session. Listing the
    // workspace must not paint every subagent twice — once as its own row, once
    // nested under the chat that delegated it.
    #[test]
    fn list_sessions_hides_children_of_a_chat() {
        let db = TempDb::new("children_hidden");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-children");
        let parent = store
            .upsert_session(&session_new(ws.id, "/sessions/parent.jsonl"))
            .expect("insert parent");
        store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/child.jsonl",
                title: "research",
                started_at: "2026-11-20T10:00:00Z",
                updated_at: "2026-11-20T10:00:00Z",
            })
            .expect("index the child");

        let listed = store.list_sessions(ws.id).expect("list");
        assert_eq!(
            listed.len(),
            1,
            "only the chat that delegated is listed: {listed:#?}"
        );
        assert_eq!(listed[0].id, parent.id);
    }

    // v4: the preview table is additive. Workspaces, sessions and the provider
    // cache must arrive on the other side of the migration exactly as they were,
    // and the new table must be usable straight away.
    #[test]
    fn open_upgrades_a_v3_database_to_v4_keeping_every_row() {
        let db = TempDb::new("migrate_v3");
        {
            // Faithful v3 schema: v1 + the pin/recency columns + the cache.
            let conn = rusqlite::Connection::open(&db.0).expect("create v3 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   pinned INTEGER NOT NULL DEFAULT 0,
                   last_used_at TEXT
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_sessions_workspace_updated
                   ON sessions(workspace_id, updated_at DESC);
                 CREATE TABLE provider_status (
                   provider TEXT PRIMARY KEY,
                   state TEXT NOT NULL,
                   credential INTEGER NOT NULL,
                   checked_at TEXT NOT NULL
                 );
                 INSERT INTO workspaces (path, name, created_at, pinned, last_used_at)
                   VALUES ('/tmp/v3-proj', 'v3-proj', '2026-03-01T00:00:00Z', 1,
                           '2026-03-02T00:00:00Z');
                 INSERT INTO sessions
                   (workspace_id, pi_session_path, title, model, started_at, updated_at)
                   VALUES (1, '/sessions/v3.jsonl', 'kept', 'gpt-6.1-sol',
                           '2026-03-01T00:00:00Z', '2026-03-01T00:10:00Z');
                 INSERT INTO provider_status (provider, state, credential, checked_at)
                   VALUES ('openai', 'ready', 1, '2026-03-01T00:00:00Z');
                 PRAGMA user_version = 3;",
            )
            .expect("seed v3 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v3 -> v4");

        assert_eq!(user_version(&store), 8);
        let workspaces = store.list_workspaces().expect("list workspaces");
        assert_eq!(workspaces.len(), 1, "the v3 workspace must survive");
        assert!(workspaces[0].pinned);
        assert_eq!(
            workspaces[0].last_used_at.as_deref(),
            Some("2026-03-02T00:00:00Z")
        );
        let sessions = store.list_sessions(workspaces[0].id).expect("list");
        assert_eq!(sessions.len(), 1, "the indexed v3 session must survive");
        assert_eq!(sessions[0].title.as_deref(), Some("kept"));
        assert_eq!(
            store.list_provider_status().expect("list status"),
            vec![ProviderStatusRow {
                provider: "openai".to_string(),
                state: "ready".to_string(),
                credential: true,
                checked_at: "2026-03-01T00:00:00Z".to_string(),
            }],
            "the v3 cache must survive the upgrade"
        );

        // The new table starts empty and accepts a row for an indexed session.
        assert_eq!(
            store.session_preview(sessions[0].id).expect("preview"),
            None,
            "an upgraded database has no previews until one is written"
        );
        assert!(
            store
                .upsert_session_preview(sessions[0].id, "[]", "2026-03-03T00:00:00Z")
                .expect("write a preview after the upgrade")
        );

        // Reopening an already-migrated database re-runs nothing.
        drop(store);
        let reopened = Store::open(&db.0).expect("reopen");
        assert_eq!(user_version(&reopened), 8);
        assert!(
            reopened
                .session_preview(sessions[0].id)
                .expect("preview")
                .is_some(),
            "the preview written after the upgrade is durable"
        );
    }

    // v4: one preview per session, replaced in place by the next snapshot. The
    // stamp moves with it, because it is what the command layer reads to decide
    // whether the snapshot is still worth painting.
    #[test]
    fn upsert_session_preview_replaces_the_row_of_that_session_only() {
        let db = TempDb::new("preview_upsert");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-preview");
        let first = store
            .upsert_session(&session_new(ws.id, "/sessions/p1.jsonl"))
            .expect("insert");
        let second = store
            .upsert_session(&session_new(ws.id, "/sessions/p2.jsonl"))
            .expect("insert");

        assert!(
            store
                .upsert_session_preview(first.id, r#"[{"role":"user"}]"#, "2026-04-01T10:00:00Z")
                .expect("insert preview")
        );
        assert!(
            store
                .upsert_session_preview(second.id, "[]", "2026-04-01T10:00:01Z")
                .expect("insert second preview")
        );
        assert!(
            store
                .upsert_session_preview(first.id, "[]", "2026-04-01T10:05:00Z")
                .expect("update preview")
        );

        assert_eq!(
            store.session_preview(first.id).expect("preview"),
            Some(SessionPreviewRow {
                preview: "[]".to_string(),
                updated_at: "2026-04-01T10:05:00Z".to_string(),
            }),
            "the same session reuses its row with the newest snapshot"
        );
        assert_eq!(
            store
                .session_preview(second.id)
                .expect("preview")
                .map(|row| row.updated_at),
            Some("2026-04-01T10:00:01Z".to_string()),
            "a sibling session's preview is untouched"
        );
        // An id that is not indexed has nothing to attach a preview to.
        assert!(
            !store
                .upsert_session_preview(9_999, "[]", "2026-04-01T10:00:00Z")
                .expect("unknown session"),
            "an unindexed id stores no preview and is not an error"
        );
        assert_eq!(store.session_preview(9_999).expect("preview"), None);
    }

    // v4: deleting a session takes its preview with it, so a mirror can never
    // outlive the row it describes.
    #[test]
    fn deleting_a_session_cascades_its_preview() {
        let db = TempDb::new("preview_cascade");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-cascade");
        let doomed = store
            .upsert_session(&session_new(ws.id, "/sessions/doomed.jsonl"))
            .expect("insert");
        let kept = store
            .upsert_session(&session_new(ws.id, "/sessions/kept.jsonl"))
            .expect("insert");
        for row in [&doomed, &kept] {
            store
                .upsert_session_preview(row.id, "[]", "2026-04-02T10:00:00Z")
                .expect("write preview");
        }

        assert!(store.delete_session(doomed.id).expect("delete"));
        assert_eq!(
            store.session_preview(doomed.id).expect("preview"),
            None,
            "the deleted session's preview is gone"
        );
        assert!(
            store.session_preview(kept.id).expect("preview").is_some(),
            "a sibling session keeps its preview"
        );
    }

    // v4: the preview goes with the workspace too, one level further up the
    // cascade: a workspace delete removes its sessions, and their previews follow.
    #[test]
    fn removing_a_workspace_cascades_the_previews_of_its_sessions() {
        let db = TempDb::new("preview_ws_cascade");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-ws-cascade");
        let row = store
            .upsert_session(&session_new(ws.id, "/sessions/w.jsonl"))
            .expect("insert");
        store
            .upsert_session_preview(row.id, "[]", "2026-04-03T10:00:00Z")
            .expect("write preview");

        assert!(store.remove_workspace(ws.id).expect("remove"));
        assert_eq!(
            store.session_preview(row.id).expect("preview"),
            None,
            "the preview of a removed workspace's session is gone"
        );
    }

    // S5: reopening an already-migrated database runs no migration again, so the
    // cache is a cache and not a table that is quietly rebuilt on every launch.
    #[test]
    fn provider_status_cache_is_untouched_when_the_database_is_reopened() {
        let db = TempDb::new("migrate_v3_idempotent");
        let store = Store::open(&db.0).expect("open");
        store
            .upsert_provider_status("anthropic", "not_ready", false, "2026-03-01T10:00:00Z")
            .expect("insert");
        drop(store);

        let reopened = Store::open(&db.0).expect("reopen a v8 database");
        assert_eq!(
            user_version(&reopened),
            8,
            "reopening must not change the schema version"
        );
        let rows = reopened.list_provider_status().expect("list");
        assert_eq!(
            rows,
            vec![ProviderStatusRow {
                provider: "anthropic".to_string(),
                state: "not_ready".to_string(),
                credential: false,
                checked_at: "2026-03-01T10:00:00Z".to_string(),
            }],
            "the persisted rows must be exactly what was written, once"
        );
    }

    // S5: one row per provider, rewritten in place by the next probe.
    #[test]
    fn upsert_provider_status_inserts_then_updates_without_duplicating() {
        let db = TempDb::new("status_upsert");
        let store = Store::open(&db.0).expect("open");

        store
            .upsert_provider_status("openai", "ready", true, "2026-03-01T10:00:00Z")
            .expect("insert");
        store
            .upsert_provider_status("openai", "invalid", false, "2026-03-01T11:00:00Z")
            .expect("update");

        let rows = store.list_provider_status().expect("list");
        assert_eq!(rows.len(), 1, "the same provider must reuse its row");
        assert_eq!(rows[0].state, "invalid");
        assert!(!rows[0].credential);
        assert_eq!(rows[0].checked_at, "2026-03-01T11:00:00Z");
    }

    // S5: the UI maps badges by provider id, so the list order is stable.
    #[test]
    fn list_provider_status_orders_by_provider_id() {
        let db = TempDb::new("status_order");
        let store = Store::open(&db.0).expect("open");
        for provider in ["openai-codex", "anthropic", "google", "openai"] {
            store
                .upsert_provider_status(provider, "ready", true, "2026-03-01T10:00:00Z")
                .expect("insert");
        }

        let providers: Vec<String> = store
            .list_provider_status()
            .expect("list")
            .into_iter()
            .map(|row| row.provider)
            .collect();
        assert_eq!(
            providers,
            vec!["anthropic", "google", "openai", "openai-codex"]
        );
    }

    // S5: SQLite has no bool, so the credential flag is a stored integer that
    // must come back as a bool in both directions.
    #[test]
    fn provider_status_round_trips_credential_as_bool() {
        let db = TempDb::new("status_credential");
        let store = Store::open(&db.0).expect("open");

        store
            .upsert_provider_status("openai", "ready", true, "2026-03-01T10:00:00Z")
            .expect("insert present");
        store
            .upsert_provider_status("google", "not_ready", false, "2026-03-01T10:00:00Z")
            .expect("insert absent");

        let rows = store.list_provider_status().expect("list");
        let read = |provider: &str| {
            rows.iter()
                .find(|row| row.provider == provider)
                .map(|row| row.credential)
                .expect("row for provider")
        };
        assert!(!read("google"), "an absent credential reads back as false");
        assert!(read("openai"), "a present credential reads back as true");

        store
            .upsert_provider_status("google", "ready", true, "2026-03-01T11:00:00Z")
            .expect("flip to present");
        store
            .upsert_provider_status("openai", "invalid", false, "2026-03-01T11:00:00Z")
            .expect("flip to absent");
        let rows = store.list_provider_status().expect("list");
        let read = |provider: &str| {
            rows.iter()
                .find(|row| row.provider == provider)
                .map(|row| row.credential)
                .expect("row for provider")
        };
        assert!(!read("openai"), "an absent credential reads back as false");
        assert!(read("google"));
    }

    // S5: a probe of one provider never rewrites the badge of another.
    #[test]
    fn upsert_provider_status_leaves_other_providers_untouched() {
        let db = TempDb::new("status_isolation");
        let store = Store::open(&db.0).expect("open");
        store
            .upsert_provider_status("openai", "ready", true, "2026-03-01T10:00:00Z")
            .expect("insert openai");

        store
            .upsert_provider_status("anthropic", "not_ready", false, "2026-03-01T12:00:00Z")
            .expect("insert anthropic");
        store
            .upsert_provider_status("anthropic", "unknown", false, "2026-03-01T13:00:00Z")
            .expect("update anthropic");

        let rows = store.list_provider_status().expect("list");
        assert_eq!(rows.len(), 2, "one row per provider");
        assert_eq!(
            rows[0],
            ProviderStatusRow {
                provider: "anthropic".to_string(),
                state: "unknown".to_string(),
                credential: false,
                checked_at: "2026-03-01T13:00:00Z".to_string(),
            }
        );
        assert_eq!(
            rows[1],
            ProviderStatusRow {
                provider: "openai".to_string(),
                state: "ready".to_string(),
                credential: true,
                checked_at: "2026-03-01T10:00:00Z".to_string(),
            },
            "the untouched provider keeps every field"
        );
    }

    // S8: pinning is a persisted flag, toggled in both directions.
    #[test]
    fn set_workspace_pinned_toggles_and_persists() {
        let db = TempDb::new("ws_pinned");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");

        assert!(
            store.set_workspace_pinned(ws.id, true).expect("pin"),
            "pinning an existing row reports a change"
        );
        assert!(store.list_workspaces().expect("list")[0].pinned);

        // Persistence is a reopen, not a reload.
        drop(store);
        let reopened = Store::open(&db.0).expect("reopen");
        assert!(reopened.list_workspaces().expect("list")[0].pinned);

        assert!(
            reopened.set_workspace_pinned(ws.id, false).expect("unpin"),
            "unpinning an existing row reports a change"
        );
        assert!(!reopened.list_workspaces().expect("list")[0].pinned);
        assert!(
            !reopened
                .set_workspace_pinned(9999, true)
                .expect("unknown id"),
            "an unknown id changes no row"
        );
    }

    // S8: touching records the moment of last use, once.
    #[test]
    fn touch_workspace_records_last_used_at() {
        let db = TempDb::new("ws_touch");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        assert_eq!(store.list_workspaces().expect("list")[0].last_used_at, None);

        assert!(
            store.touch_workspace(ws.id).expect("touch"),
            "touching an existing row reports a change"
        );
        let touched = store.list_workspaces().expect("list")[0]
            .last_used_at
            .clone()
            .expect("a touched workspace has a last use");
        assert!(
            !touched.is_empty(),
            "last_used_at must be a real timestamp, got {touched:?}"
        );
        assert!(
            touched.contains('T') && touched.ends_with('Z'),
            "last_used_at is the store's ISO-8601 shape, got {touched:?}"
        );

        assert!(
            !store.touch_workspace(9999).expect("unknown id"),
            "an unknown id changes no row"
        );
    }

    // S8/v7: pinning freezes a row at the slot it already occupies; unpinned
    // rows fill the remaining slots by recency, with never-used rows last and
    // created_at/id as the stable tie-break.
    #[test]
    fn list_workspaces_keeps_pins_in_their_current_slot_then_most_recently_used() {
        let db = TempDb::new("ws_order");
        let store = Store::open(&db.0).expect("open");
        let never_pinned = ws_new(&store, "/tmp/w-never-pinned");
        let used_pinned = ws_new(&store, "/tmp/w-used-pinned");
        // Never used at all: only its creation order decides where it lands.
        ws_new(&store, "/tmp/w-never-pinned-old");
        let never_pinned_old_used = ws_new(&store, "/tmp/w-never-pinned-old-used");
        let never_used_pinned = ws_new(&store, "/tmp/w-never-used-pinned");

        // Distinct use timestamps need more resolution than one wall clock
        // second, so the fixture sets them directly; everything is asserted
        // through the public list API afterwards.
        {
            let conn = store.conn().expect("conn");
            let set_used = |id: i64, at: &str| {
                conn.execute(
                    "UPDATE workspaces SET last_used_at = ?1 WHERE id = ?2",
                    rusqlite::params![at, id],
                )
                .expect("set last_used_at");
            };
            set_used(never_pinned_old_used.id, "2026-11-14T09:00:00Z");
            set_used(never_pinned.id, "2026-11-14T12:00:00Z");
            set_used(used_pinned.id, "2026-11-14T08:00:00Z");
        }
        store
            .set_workspace_pinned(used_pinned.id, true)
            .expect("pin used");
        store
            .set_workspace_pinned(never_used_pinned.id, true)
            .expect("pin never used");

        let listed = store.list_workspaces().expect("list");
        let order: Vec<String> = listed.iter().map(|workspace| workspace.path.clone()).collect();
        assert_eq!(
            order,
            vec![
                // Pinning `used_pinned` and then `never_used_pinned` left both
                // exactly where they were; unpinned rows keep recency order.
                "/tmp/w-never-pinned".to_string(),
                "/tmp/w-never-pinned-old-used".to_string(),
                "/tmp/w-used-pinned".to_string(),
                "/tmp/w-never-pinned-old".to_string(),
                "/tmp/w-never-used-pinned".to_string(),
            ]
        );
        let slots: Vec<(&str, Option<i64>)> = listed
            .iter()
            .map(|workspace| (workspace.path.as_str(), workspace.pin_order))
            .collect();
        assert_eq!(
            slots,
            vec![
                ("/tmp/w-never-pinned", None),
                ("/tmp/w-never-pinned-old-used", None),
                ("/tmp/w-used-pinned", Some(2)),
                ("/tmp/w-never-pinned-old", None),
                ("/tmp/w-never-used-pinned", Some(4)),
            ],
            "a pinned row reports the slot it occupies and unpinned rows report none"
        );
    }

    // v7: the literal complaint — a workspace pinned below an unpinned row must
    // not jump above it, and later touches of other rows must not displace it.
    #[test]
    fn pinning_below_an_unpinned_workspace_keeps_the_visible_slot() {
        let db = TempDb::new("ws_pin_slot");
        let store = Store::open(&db.0).expect("open");
        let a = ws_new(&store, "/tmp/ws-a");
        let b = ws_new(&store, "/tmp/ws-b");
        let c = ws_new(&store, "/tmp/ws-c");

        {
            let conn = store.conn().expect("conn");
            let set_used = |id: i64, at: &str| {
                conn.execute(
                    "UPDATE workspaces SET last_used_at = ?1 WHERE id = ?2",
                    rusqlite::params![at, id],
                )
                .expect("set last_used_at");
            };
            set_used(a.id, "2026-11-14T12:00:00Z");
            set_used(b.id, "2026-11-14T11:00:00Z");
            set_used(c.id, "2026-11-14T10:00:00Z");
        }

        let before: Vec<String> = store
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|workspace| workspace.path)
            .collect();
        assert_eq!(before, vec!["/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"]);

        store.set_workspace_pinned(b.id, true).expect("pin b");
        let after_pin = store.list_workspaces().expect("list");
        assert_eq!(
            after_pin
                .iter()
                .map(|workspace| workspace.path.as_str())
                .collect::<Vec<_>>(),
            vec!["/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"],
            "pinning b must keep it below the unpinned a"
        );
        assert_eq!(
            after_pin
                .iter()
                .find(|workspace| workspace.id == b.id)
                .and_then(|workspace| workspace.pin_order),
            Some(1)
        );

        // A newer unpinned row may move ahead of the other unpinned rows, but
        // the pinned b stays at index 1.
        {
            let conn = store.conn().expect("conn");
            conn.execute(
                "UPDATE workspaces SET last_used_at = '2026-11-14T13:00:00Z' WHERE id = ?1",
                [c.id],
            )
            .expect("bump c");
        }
        let after_touch: Vec<String> = store
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|workspace| workspace.path)
            .collect();
        assert_eq!(after_touch, vec!["/tmp/ws-c", "/tmp/ws-b", "/tmp/ws-a"]);
    }

    #[test]
    fn workspace_path_is_unique() {
        let db = TempDb::new("ws_unique");
        let store = Store::open(&db.0).expect("open");
        ws_new(&store, "/tmp/proj-a");
        assert!(store.add_workspace("/tmp/proj-a", Some("dup")).is_err());
    }

    #[test]
    fn workspace_name_defaults_from_path_and_accepts_override() {
        let db = TempDb::new("ws_name");
        let store = Store::open(&db.0).expect("open");
        let ws = store
            .add_workspace("/tmp/deep/nested-dir", Some("Custom"))
            .expect("add");
        assert_eq!(ws.name, "Custom");
        let ws2 = ws_new(&store, "/tmp/deep/nested-dir-2");
        assert_eq!(ws2.name, "nested-dir-2");
    }

    #[test]
    fn session_upsert_inserts_then_updates_without_duplicating() {
        let db = TempDb::new("session_upsert");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");

        let first = store
            .upsert_session(&session_new(ws.id, "/sessions/a.jsonl"))
            .expect("insert");
        assert!(first.id > 0);
        assert_eq!(first.title.as_deref(), Some("first title"));

        let mut update = session_new(ws.id, "/sessions/a.jsonl");
        update.title = Some("second title".into());
        update.updated_at = "2026-11-14T11:00:00Z".into();
        let second = store.upsert_session(&update).expect("upsert");
        assert_eq!(second.id, first.id, "same pi path must reuse the row");
        assert_eq!(second.title.as_deref(), Some("second title"));
        assert_eq!(second.updated_at, "2026-11-14T11:00:00Z");

        let listed = store.list_sessions(ws.id).expect("list");
        assert_eq!(listed.len(), 1, "upsert must not duplicate");
        assert_eq!(listed[0].title.as_deref(), Some("second title"));
    }

    #[test]
    fn sessions_are_scoped_to_their_workspace() {
        let db = TempDb::new("session_scope");
        let store = Store::open(&db.0).expect("open");
        let a = ws_new(&store, "/tmp/proj-a");
        let b = ws_new(&store, "/tmp/proj-b");
        store
            .upsert_session(&session_new(a.id, "/sessions/a1.jsonl"))
            .expect("insert a1");
        store
            .upsert_session(&session_new(b.id, "/sessions/b1.jsonl"))
            .expect("insert b1");

        let in_a = store.list_sessions(a.id).expect("list a");
        assert_eq!(in_a.len(), 1);
        assert_eq!(in_a[0].pi_session_path, "/sessions/a1.jsonl");
        let in_b = store.list_sessions(b.id).expect("list b");
        assert_eq!(in_b.len(), 1);
    }

    #[test]
    fn removing_workspace_cascades_its_session_index_rows() {
        let db = TempDb::new("ws_cascade");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        store
            .upsert_session(&session_new(ws.id, "/sessions/a1.jsonl"))
            .expect("insert");
        assert!(store.remove_workspace(ws.id).expect("remove"));
        assert!(store.list_workspaces().expect("list").is_empty());
        assert!(store.list_sessions(ws.id).expect("list").is_empty());
        assert!(!store.remove_workspace(ws.id).expect("remove again"));
    }

    // S1/S3: the runtime key is the session row id, so opening a session needs
    // a lookup by that id alone — no workspace in scope, and no row means no
    // process. The answer is metadata only, like every session read.
    #[test]
    fn touch_session_moves_it_to_the_top_of_the_list() {
        let db = TempDb::new("session_touch");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-touch");
        let mut older = session_new(ws.id, "/sessions/older.jsonl");
        older.updated_at = "2026-11-14T09:00:00Z".into();
        let mut newer = session_new(ws.id, "/sessions/newer.jsonl");
        newer.updated_at = "2026-11-14T12:00:00Z".into();
        let old_row = store.upsert_session(&older).expect("insert old");
        store.upsert_session(&newer).expect("insert new");
        // Baseline: the later timestamp wins.
        assert_eq!(
            store.list_sessions(ws.id).expect("list")[0].pi_session_path,
            "/sessions/newer.jsonl"
        );
        // Touching the old one makes it the most recent activity, which is what
        // the drawer must show first even when the session predates the others.
        assert!(store.touch_session(old_row.id).expect("touch"));
        assert_eq!(
            store.list_sessions(ws.id).expect("list")[0].pi_session_path,
            "/sessions/older.jsonl"
        );
        assert!(!store.touch_session(9_999).expect("unknown is a no-op"));
    }

    #[test]
    fn set_session_title_persists_the_alias() {
        let db = TempDb::new("session_title");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-title");
        let row = store
            .upsert_session(&session_new(ws.id, "/sessions/titled.jsonl"))
            .expect("insert");
        assert!(
            store
                .set_session_title(row.id, "Fix the drawer spacing")
                .expect("set")
        );
        let fetched = store
            .session_by_id(row.id)
            .expect("lookup")
            .expect("indexed row");
        assert_eq!(fetched.title.as_deref(), Some("Fix the drawer spacing"));
        // Unknown id: no row changed, and the caller learns it.
        assert!(!store.set_session_title(9_999, "ghost").expect("no-op"));
    }

    #[test]
    fn session_by_id_returns_the_indexed_row_and_none_for_an_unknown_id() {
        let db = TempDb::new("session_by_id");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        let row = store
            .upsert_session(&session_new(ws.id, "/sessions/a.jsonl"))
            .expect("insert");

        let found = store
            .session_by_id(row.id)
            .expect("lookup")
            .expect("the indexed row is found by its id");
        assert_eq!(found, row, "the lookup answers the whole index row");
        assert_eq!(found.pi_session_path, "/sessions/a.jsonl");

        assert_eq!(store.session_by_id(row.id + 1).expect("lookup"), None);
        assert_eq!(store.session_by_id(0).expect("lookup"), None);
    }

    // v8: the model is metadata of one session, not a global preference. Two
    // sessions keep two different pairs, and an explicit write moves only its own.
    #[test]
    fn session_model_round_trips_per_session() {
        let db = TempDb::new("session_model_rows");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-models");
        let first = store
            .upsert_session(&session_new(ws.id, "/sessions/m1.jsonl"))
            .expect("insert first");
        let second = store
            .upsert_session(&session_new(ws.id, "/sessions/m2.jsonl"))
            .expect("insert second");

        assert_eq!(store.session_model(first.id).expect("read"), None);
        assert!(
            store
                .set_session_model(first.id, "openai", "gpt-6.1-sol")
                .expect("set first")
        );
        assert!(
            store
                .set_session_model(second.id, "nan", "glm5.3")
                .expect("set second")
        );
        assert_eq!(
            store.session_model(first.id).expect("read first"),
            Some(SessionModelPair {
                provider: "openai".to_string(),
                model: "gpt-6.1-sol".to_string(),
            })
        );
        assert_eq!(
            store.session_model(second.id).expect("read second"),
            Some(SessionModelPair {
                provider: "nan".to_string(),
                model: "glm5.3".to_string(),
            })
        );

        // Replacing one choice leaves the sibling untouched.
        store
            .set_session_model(first.id, "anthropic", "claude-sonnet-4-5")
            .expect("replace first");
        assert_eq!(
            store.session_model(first.id).expect("read first").unwrap().model,
            "claude-sonnet-4-5"
        );
        assert_eq!(
            store.session_model(second.id).expect("read second").unwrap().model,
            "glm5.3"
        );

        assert!(
            !store
                .set_session_model(9_999, "openai", "ghost")
                .expect("unknown id"),
            "an unindexed session changes no row"
        );
    }

    // v8: resolving a legacy session fixes its model once. A later explicit pick
    // must win over an older resolution, and deleting either row cascades.
    #[test]
    fn ensure_session_model_is_write_once_and_cascades() {
        let db = TempDb::new("session_model_ensure");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-ensure");
        let row = store
            .upsert_session(&session_new(ws.id, "/sessions/legacy.jsonl"))
            .expect("insert");

        let resolved = store
            .ensure_session_model(row.id, "openai", "gpt-6.1-sol")
            .expect("resolve")
            .expect("indexed session");
        assert_eq!(resolved.provider, "openai");
        // A later legacy resolution does not overwrite the fixed choice.
        let again = store
            .ensure_session_model(row.id, "nan", "glm5.3")
            .expect("resolve again")
            .expect("indexed session");
        assert_eq!(again, resolved);

        // An explicit switch still replaces it.
        store
            .set_session_model(row.id, "anthropic", "claude-opus-4-1")
            .expect("explicit switch");
        assert_eq!(
            store.session_model(row.id).expect("read").unwrap(),
            SessionModelPair {
                provider: "anthropic".to_string(),
                model: "claude-opus-4-1".to_string(),
            }
        );

        assert!(
            store.delete_session(row.id).expect("delete session"),
            "the session row is removed"
        );
        assert_eq!(
            store.session_model(row.id).expect("read after delete"),
            None,
            "the session model must not outlive its session"
        );
    }

    // v8: a v7 database upgrades in place, keeping every indexed session and
    // adding the metadata table without inventing a model for legacy rows.
    #[test]
    fn open_upgrades_a_v7_database_to_v8_keeping_sessions() {
        let db = TempDb::new("migrate_v7_v8");
        {
            let conn = rusqlite::Connection::open(&db.0).expect("create v7 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   pinned INTEGER NOT NULL DEFAULT 0,
                   last_used_at TEXT,
                   pin_order INTEGER
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL,
                   parent_session_id INTEGER REFERENCES sessions(id) ON DELETE CASCADE
                 );
                 INSERT INTO workspaces
                   (path, name, created_at, pinned, last_used_at, pin_order)
                   VALUES ('/tmp/v7-proj', 'v7-proj', '2026-01-01T00:00:00Z', 0, NULL, NULL);
                 INSERT INTO sessions
                   (workspace_id, pi_session_path, title, model, started_at, updated_at)
                   VALUES (1, '/sessions/v7.jsonl', 'kept', NULL,
                           '2026-01-01T00:00:00Z', '2026-01-01T00:05:00Z');
                 PRAGMA user_version = 7;",
            )
            .expect("seed v7 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v7 -> v8");
        assert_eq!(user_version(&store), 8);
        let row = store.session_by_id(1).expect("by id").expect("row");
        assert_eq!(row.pi_session_path, "/sessions/v7.jsonl");
        assert_eq!(
            store.session_model(row.id).expect("read model"),
            None,
            "a legacy row is resolved later, never invented by the migration"
        );
        assert!(
            store
                .set_session_model(row.id, "openai", "gpt-6.1-sol")
                .expect("usable after upgrade")
        );
    }

    #[test]
    fn sessions_order_by_updated_at_desc() {
        let db = TempDb::new("session_order");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        let mut older = session_new(ws.id, "/sessions/old.jsonl");
        older.updated_at = "2026-11-14T09:00:00Z".into();
        let mut newer = session_new(ws.id, "/sessions/new.jsonl");
        newer.updated_at = "2026-11-14T12:00:00Z".into();
        store.upsert_session(&older).expect("insert old");
        store.upsert_session(&newer).expect("insert new");
        let listed = store.list_sessions(ws.id).expect("list");
        assert_eq!(listed[0].pi_session_path, "/sessions/new.jsonl");
        assert_eq!(listed[1].pi_session_path, "/sessions/old.jsonl");
    }

    // S1/S3: deleting a session removes its index row and nothing else. The row
    // is metadata only, so the transcript file pi owns is untouched here; the
    // command layer archives it before calling this.
    #[test]
    fn delete_session_removes_its_index_row_only() {
        let db = TempDb::new("session_delete");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        let doomed = store
            .upsert_session(&session_new(ws.id, "/sessions/doomed.jsonl"))
            .expect("insert doomed");
        let kept = store
            .upsert_session(&session_new(ws.id, "/sessions/kept.jsonl"))
            .expect("insert kept");

        assert!(
            store.delete_session(doomed.id).expect("delete"),
            "deleting an indexed session reports the row it removed"
        );
        assert_eq!(
            store.session_by_id(doomed.id).expect("lookup"),
            None,
            "the deleted row is gone from the index"
        );
        let remaining = store.list_sessions(ws.id).expect("list");
        assert_eq!(remaining.len(), 1, "sibling sessions survive the delete");
        assert_eq!(remaining[0].id, kept.id);

        // Deleting again changes no row, and the caller learns it.
        assert!(!store.delete_session(doomed.id).expect("delete again"));
        assert!(!store.delete_session(9_999).expect("unknown id"));
    }

    // S1 negative guard: the session index holds metadata only. The schema has no
    // transcript column, so this is enforced by design; this test pins the API
    // shape that makes storing content impossible via SessionNew/SessionRow.
    #[test]
    fn session_rows_carry_metadata_only() {
        let db = TempDb::new("metadata_only");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-a");
        let row = store
            .upsert_session(&session_new(ws.id, "/sessions/a.jsonl"))
            .expect("insert");
        // Compiled-in proof: SessionRow fields are exactly these.
        let SessionRow {
            id: _,
            workspace_id: _,
            pi_session_path,
            title,
            model,
            started_at: _,
            updated_at: _,
            // v5: a session the human started has no parent.
            parent_session_id,
        } = &row;
        assert!(pi_session_path.ends_with(".jsonl"));
        assert!(title.is_some() && model.is_some());
        assert_eq!(parent_session_id, &None);
    }

    // v5 (H3 of `subagent-helpers.md`): the parent link is additive. A database
    // that shipped before it arrives on the other side with every row intact, and
    // every session it holds reads as "the human started it".
    #[test]
    fn open_upgrades_a_v4_database_to_v5_keeping_every_row() {
        let db = TempDb::new("migrate_v4");
        {
            // Faithful v4 schema: everything above, with no parent link yet.
            let conn = rusqlite::Connection::open(&db.0).expect("create v4 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   pinned INTEGER NOT NULL DEFAULT 0,
                   last_used_at TEXT
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE INDEX idx_sessions_workspace_updated
                   ON sessions(workspace_id, updated_at DESC);
                 CREATE TABLE provider_status (
                   provider TEXT PRIMARY KEY,
                   state TEXT NOT NULL,
                   credential INTEGER NOT NULL,
                   checked_at TEXT NOT NULL
                 );
                 CREATE TABLE session_preview (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   preview TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 INSERT INTO workspaces (path, name, created_at, pinned, last_used_at)
                   VALUES ('/tmp/v4-proj', 'v4-proj', '2026-04-01T00:00:00Z', 0, NULL);
                 INSERT INTO sessions
                   (workspace_id, pi_session_path, title, model, started_at, updated_at)
                   VALUES (1, '/sessions/v4.jsonl', 'kept', 'gpt-6.1-sol',
                           '2026-04-01T00:00:00Z', '2026-04-01T00:10:00Z');
                 INSERT INTO session_preview (session_id, preview, updated_at)
                   VALUES (1, '[]', '2026-04-01T00:11:00Z');
                 PRAGMA user_version = 4;",
            )
            .expect("seed v4 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v4 -> v5");

        assert_eq!(user_version(&store), 8, "the chain reaches v8");
        let sessions = store.list_sessions(1).expect("list");
        assert_eq!(sessions.len(), 1, "the v4 session must survive");
        assert_eq!(sessions[0].pi_session_path, "/sessions/v4.jsonl");
        assert_eq!(
            sessions[0].parent_session_id, None,
            "a session that predates the link has no parent"
        );
        assert!(
            store.session_preview(1).expect("preview").is_some(),
            "the v4 preview must survive"
        );

        // The new column is usable straight away: a child links to that row.
        let parent = store.session_by_id(1).expect("by id").expect("the row");
        let child = store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/v4-child.jsonl",
                title: "review",
                started_at: "2026-04-02T00:00:00Z",
                updated_at: "2026-04-02T00:01:00Z",
            })
            .expect("index a child after the upgrade");
        assert_eq!(child.parent_session_id, Some(parent.id));

        // Reopening an already-migrated database re-runs nothing.
        drop(store);
        let reopened = Store::open(&db.0).expect("reopen");
        assert_eq!(user_version(&reopened), 8);
    }

    // v5: a child dies with the chat that started it. An orphan row would be a
    // subagent the sidebar can never open from the turn that launched it.
    #[test]
    fn deleting_a_parent_session_cascades_its_child_rows() {
        let db = TempDb::new("parent_cascade");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-parent");
        let parent = store
            .upsert_session(&session_new(ws.id, "/sessions/parent.jsonl"))
            .expect("insert parent");
        let child = store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/child.jsonl",
                title: "review",
                started_at: "2026-05-01T10:00:00Z",
                updated_at: "2026-05-01T10:05:00Z",
            })
            .expect("insert child");
        let unrelated = store
            .upsert_session(&session_new(ws.id, "/sessions/other.jsonl"))
            .expect("insert unrelated");

        assert!(store.delete_session(parent.id).expect("delete parent"));

        assert_eq!(
            store.session_by_id(child.id).expect("child lookup"),
            None,
            "the child row must not outlive its parent"
        );
        assert!(
            store
                .session_by_id(unrelated.id)
                .expect("unrelated lookup")
                .is_some(),
            "a session with no parent link is untouched"
        );
    }

    // v5: indexing a child is what a listing does on every call, so it has to be
    // idempotent — the same row, the same id, never a duplicate — while still
    // repairing a title that drifted.
    #[test]
    fn ensure_child_session_links_the_child_and_is_idempotent() {
        let db = TempDb::new("child_upsert");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-child");
        let parent = store
            .upsert_session(&session_new(ws.id, "/sessions/p.jsonl"))
            .expect("insert parent");

        let first = store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/c.jsonl",
                title: "review",
                started_at: "2026-05-02T10:00:00Z",
                updated_at: "2026-05-02T10:05:00Z",
            })
            .expect("insert");
        assert_eq!(
            first.workspace_id, ws.id,
            "the child inherits the workspace"
        );
        assert_eq!(first.parent_session_id, Some(parent.id));
        assert_eq!(first.title.as_deref(), Some("review"));
        assert_eq!(first.started_at, "2026-05-02T10:00:00Z");

        let again = store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/c.jsonl",
                title: "review",
                started_at: "2026-05-02T10:00:00Z",
                updated_at: "2026-05-02T10:05:00Z",
            })
            .expect("re-ensure");
        assert_eq!(again.id, first.id, "the same file reuses its row");
        // The workspace list holds the chat that delegated, and only it: a child
        // lives nested under its parent, never as a top-level session. The
        // no-duplicate guarantee this test is about now reads from the parent's
        // own children.
        assert_eq!(
            store.list_sessions(ws.id).expect("list").len(),
            1,
            "only the delegating chat is a session of the workspace"
        );
        assert_eq!(
            store.child_sessions(parent.id).expect("children").len(),
            1,
            "the child is indexed once, under its parent"
        );

        // A manifest that renamed the run repairs the title in place.
        let renamed = store
            .ensure_child_session(&ChildSessionNew {
                parent: &parent,
                pi_session_path: "/sessions/c.jsonl",
                title: "review-2",
                started_at: "2026-05-02T10:00:00Z",
                updated_at: "2026-05-02T10:09:00Z",
            })
            .expect("repair");
        assert_eq!(renamed.id, first.id);
        assert_eq!(renamed.title.as_deref(), Some("review-2"));
        assert_eq!(renamed.started_at, first.started_at, "the start is history");
    }

    // v5: the nested sidebar asks one parent for its children, so the query must
    // be scoped to that parent and ordered by when each child started.
    #[test]
    fn child_sessions_lists_only_that_parents_children_in_start_order() {
        let db = TempDb::new("child_list");
        let store = Store::open(&db.0).expect("open");
        let ws = ws_new(&store, "/tmp/proj-children");
        let parent = store
            .upsert_session(&session_new(ws.id, "/sessions/p.jsonl"))
            .expect("insert parent");
        let other = store
            .upsert_session(&session_new(ws.id, "/sessions/other.jsonl"))
            .expect("insert other parent");

        for (path, at, owner) in [
            ("/sessions/late.jsonl", "2026-06-01T12:00:00Z", &parent),
            ("/sessions/early.jsonl", "2026-06-01T09:00:00Z", &parent),
            ("/sessions/stranger.jsonl", "2026-06-01T10:00:00Z", &other),
        ] {
            store
                .ensure_child_session(&ChildSessionNew {
                    parent: owner,
                    pi_session_path: path,
                    title: "review",
                    started_at: at,
                    updated_at: at,
                })
                .expect("index child");
        }

        let children = store.child_sessions(parent.id).expect("list children");
        let paths: Vec<&str> = children
            .iter()
            .map(|row| row.pi_session_path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec!["/sessions/early.jsonl", "/sessions/late.jsonl"],
            "only this parent's children, in the order they started"
        );
        assert!(
            store.child_sessions(other.id).expect("list").len() == 1,
            "a sibling chat keeps its own child"
        );
    }

    // v7/v8: upgrading a v6 database preserves the previous display order of
    // already-pinned workspaces as explicit `pin_order` values, then reaches the
    // v8 head.
    #[test]
    fn open_upgrades_a_v6_database_to_v7_preserving_pinned_order() {
        let db = TempDb::new("migrate_v6_v7");
        {
            let conn = rusqlite::Connection::open(&db.0).expect("create v6 db");
            conn.execute_batch(
                "CREATE TABLE workspaces (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   path TEXT NOT NULL UNIQUE,
                   name TEXT NOT NULL,
                   created_at TEXT NOT NULL,
                   pinned INTEGER NOT NULL DEFAULT 0,
                   last_used_at TEXT
                 );
                 CREATE TABLE sessions (
                   id INTEGER PRIMARY KEY AUTOINCREMENT,
                   workspace_id INTEGER NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                   pi_session_path TEXT NOT NULL UNIQUE,
                   title TEXT,
                   model TEXT,
                   started_at TEXT NOT NULL,
                   updated_at TEXT NOT NULL,
                   parent_session_id INTEGER REFERENCES sessions(id) ON DELETE CASCADE
                 );
                 CREATE TABLE provider_status (
                   provider TEXT PRIMARY KEY,
                   state TEXT NOT NULL,
                   credential INTEGER NOT NULL,
                   checked_at TEXT NOT NULL
                 );
                 CREATE TABLE session_preview (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   preview TEXT NOT NULL,
                   updated_at TEXT NOT NULL
                 );
                 CREATE VIRTUAL TABLE session_search_fts USING fts5(
                   session_id UNINDEXED,
                   workspace_id UNINDEXED,
                   content
                 );
                 CREATE TABLE session_search_meta (
                   session_id INTEGER PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                   mtime_secs INTEGER NOT NULL
                 );
                 INSERT INTO workspaces (path, name, created_at, pinned, last_used_at)
                   VALUES
                     ('/tmp/p-old', 'p-old', '2026-01-01T00:00:00Z', 1, '2026-01-02T00:00:00Z'),
                     ('/tmp/p-new', 'p-new', '2026-01-01T00:01:00Z', 1, '2026-01-05T00:00:00Z'),
                     ('/tmp/p-never', 'p-never', '2026-01-01T00:02:00Z', 1, NULL),
                     ('/tmp/unpinned', 'unpinned', '2026-01-01T00:03:00Z', 0, '2026-01-10T00:00:00Z');
                 PRAGMA user_version = 6;",
            )
            .expect("seed v6 schema");
        }

        let store = Store::open(&db.0).expect("upgrade v6 -> v8");
        assert_eq!(user_version(&store), 8);
        let list = store.list_workspaces().expect("list");
        let summary: Vec<(&str, bool, Option<i64>)> = list
            .iter()
            .map(|w| (w.path.as_str(), w.pinned, w.pin_order))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("/tmp/p-new", true, Some(0)),
                ("/tmp/p-old", true, Some(1)),
                ("/tmp/p-never", true, Some(2)),
                ("/tmp/unpinned", false, None),
            ],
            "v6 pinned workspaces inherit their prior display order as 0..N"
        );
    }

    // v7: touching/selecting a pinned workspace does not move it, and pinning
    // a new workspace keeps the slot it already occupied instead of jumping
    // ahead of earlier pins by recency.
    #[test]
    fn pinned_workspaces_stay_in_place_when_touched_and_new_pins_keep_their_slot() {
        let db = TempDb::new("ws_pin_stable");
        let store = Store::open(&db.0).expect("open");
        let a = ws_new(&store, "/tmp/ws-a");
        let b = ws_new(&store, "/tmp/ws-b");
        let c = ws_new(&store, "/tmp/ws-c");

        store.set_workspace_pinned(a.id, true).expect("pin a");
        store.set_workspace_pinned(b.id, true).expect("pin b");

        // Touching `b` gives it a newer `last_used_at` than `a`, yet `a` must
        // stay first and `b` second.
        store.touch_workspace(b.id).expect("touch b");
        let list_after_touch = store.list_workspaces().expect("list");
        let paths_after_touch: Vec<&str> = list_after_touch.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths_after_touch, vec!["/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"]);

        // Touching `c` (so it is the most recent workspace overall) and then
        // pinning it keeps `c` at its slot below `b` rather than jumping above `a`.
        store.touch_workspace(c.id).expect("touch c");
        store.set_workspace_pinned(c.id, true).expect("pin c");
        let list_after_pin_c = store.list_workspaces().expect("list");
        let paths_after_pin_c: Vec<&str> = list_after_pin_c.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths_after_pin_c, vec!["/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"]);

        // Re-pinning an already pinned workspace preserves its slot.
        store.set_workspace_pinned(a.id, true).expect("re-pin a");
        let list_after_repin = store.list_workspaces().expect("list");
        let paths_after_repin: Vec<&str> = list_after_repin.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(paths_after_repin, vec!["/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"]);
    }

    // v7: pinned workspaces can be reordered manually, the order survives
    // restarts and touches, and unpinning/repinning resets the slot cleanly.
    #[test]
    fn reorder_pinned_workspaces_persists_and_ignores_unpinned() {
        let db = TempDb::new("ws_pin_reorder");
        let store = Store::open(&db.0).expect("open");
        let a = ws_new(&store, "/tmp/ws-a");
        let b = ws_new(&store, "/tmp/ws-b");
        let c = ws_new(&store, "/tmp/ws-c");
        let u = ws_new(&store, "/tmp/ws-unpinned");

        store.set_workspace_pinned(a.id, true).expect("pin a");
        store.set_workspace_pinned(b.id, true).expect("pin b");
        store.set_workspace_pinned(c.id, true).expect("pin c");

        // Pass an unpinned id and a duplicate too: both are safely ignored.
        store
            .reorder_pinned_workspaces(&[c.id, u.id, a.id, c.id, 99999])
            .expect("reorder");

        let ordered: Vec<(String, Option<i64>)> = store
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|w| (w.path, w.pin_order))
            .collect();
        assert_eq!(
            ordered,
            vec![
                ("/tmp/ws-c".to_string(), Some(0)),
                ("/tmp/ws-a".to_string(), Some(1)),
                ("/tmp/ws-b".to_string(), Some(2)),
                ("/tmp/ws-unpinned".to_string(), None),
            ]
        );

        // Persists across reopen and resists touching.
        drop(store);
        let reopened = Store::open(&db.0).expect("reopen");
        reopened.touch_workspace(b.id).expect("touch b");
        let after_reopen: Vec<String> = reopened
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|w| w.path)
            .collect();
        assert_eq!(
            after_reopen,
            vec!["/tmp/ws-c", "/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-unpinned"]
        );

        // Unpinning `c` clears its `pin_order`; re-pinning freezes the slot it
        // occupies at that moment.
        reopened.set_workspace_pinned(c.id, false).expect("unpin c");
        let unpinned_c = reopened
            .list_workspaces()
            .expect("list")
            .into_iter()
            .find(|w| w.id == c.id)
            .expect("c exists");
        assert!(!unpinned_c.pinned);
        assert_eq!(unpinned_c.pin_order, None);

        reopened.set_workspace_pinned(c.id, true).expect("re-pin c");
        let final_paths: Vec<String> = reopened
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|w| w.path)
            .collect();
        assert_eq!(
            final_paths,
            vec!["/tmp/ws-c", "/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-unpinned"],
            "re-pinning c keeps the slot it occupies when it is pinned again"
        );
    }

    // v7: swapping two pinned rows keeps every unpinned row in its slot.
    #[test]
    fn reorder_pinned_workspaces_does_not_move_unpinned_rows() {
        let db = TempDb::new("ws_pin_reorder_unpinned");
        let store = Store::open(&db.0).expect("open");
        let u = ws_new(&store, "/tmp/ws-u");
        let a = ws_new(&store, "/tmp/ws-a");
        let b = ws_new(&store, "/tmp/ws-b");
        let c = ws_new(&store, "/tmp/ws-c");

        // u is the most recently used unpinned row, so it starts above a/b/c.
        store.touch_workspace(u.id).expect("touch u");
        for workspace in [&a, &b, &c] {
            store
                .set_workspace_pinned(workspace.id, true)
                .expect("pin");
        }
        let before: Vec<String> = store
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|workspace| workspace.path)
            .collect();
        assert_eq!(
            before,
            vec!["/tmp/ws-u", "/tmp/ws-a", "/tmp/ws-b", "/tmp/ws-c"]
        );

        store
            .reorder_pinned_workspaces(&[c.id, a.id, b.id])
            .expect("reorder");
        let after: Vec<String> = store
            .list_workspaces()
            .expect("list")
            .into_iter()
            .map(|workspace| workspace.path)
            .collect();
        assert_eq!(
            after,
            vec!["/tmp/ws-u", "/tmp/ws-c", "/tmp/ws-a", "/tmp/ws-b"],
            "only the pinned slots change; u stays at index 0"
        );
    }
}
