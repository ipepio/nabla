//! Atomic metadata-only admission. A fork is not a subagent: deleting the
//! source must never cascade into the independent session.
use super::{SessionModelPair, SessionNew, SessionRow, Store, StoreResult, session_from_row};
use rusqlite::{OptionalExtension, params};

impl Store {
    pub(crate) fn insert_fork(
        &self,
        source: &SessionRow,
        new: &SessionNew,
        pair: &SessionModelPair,
    ) -> StoreResult<SessionRow> {
        let mut connection = self.conn()?;
        let tx = connection.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO sessions (workspace_id,pi_session_path,title,model,started_at,updated_at)
             SELECT workspace_id,?1,?2,?3,?4,?5 FROM sessions
             WHERE id=?6 AND workspace_id=?7 AND pi_session_path=?8 AND parent_session_id IS NULL",
            params![
                new.pi_session_path,
                new.title,
                new.model,
                new.started_at,
                new.updated_at,
                source.id,
                new.workspace_id,
                source.pi_session_path
            ],
        )?;
        if inserted != 1 {
            return Err(rusqlite::Error::QueryReturnedNoRows.into());
        }
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO session_models (session_id,provider,model) VALUES (?1,?2,?3)",
            params![id, pair.provider, pair.model],
        )?;
        let row = tx.query_row(
            "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id FROM sessions WHERE id = ?1",
            [id],
            session_from_row,
        )?;
        tx.commit()?;
        Ok(row)
    }

    pub(crate) fn fork_source(
        &self,
        workspace_id: i64,
        path: &str,
    ) -> StoreResult<Option<SessionRow>> {
        let row = self
            .conn()?
            .query_row(
                "SELECT id, workspace_id, pi_session_path, title, model, started_at, updated_at,
                    parent_session_id FROM sessions
             WHERE workspace_id = ?1 AND pi_session_path = ?2 AND parent_session_id IS NULL",
                params![workspace_id, path],
                session_from_row,
            )
            .optional()?;
        Ok(row)
    }
}
