//! A linked device gets a projection, never the editable draft, approval stamp or raw journal.
use super::access::AccessMode;
use super::host::{Host, belongs, now};
use super::model::{Mode, Run, Status};
use serde::Serialize;

const PAGE: usize = 40;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Board {
    definitions: Vec<Summary>,
    runs: Vec<RunSummary>,
    before: Option<String>,
    suspended: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    id: String,
    name: String,
    revision: u64,
    paused: bool,
    mode: Mode,
    access: Option<AccessMode>,
    mcp_count: usize,
    next_at: Option<i64>,
    due_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunSummary {
    id: String,
    task_id: String,
    name: String,
    mode: Mode,
    started_at: i64,
    ended_at: Option<i64>,
    status: Status,
    has_session: bool,
}

impl From<&Run> for RunSummary {
    fn from(run: &Run) -> Self {
        Self {
            id: run.id.clone(),
            task_id: run.task.id.clone(),
            name: run.task.draft.name.clone(),
            mode: run.task.draft.mode,
            started_at: run.started_at,
            ended_at: run.ended_at,
            status: run.status,
            has_session: run.session_id.is_some(),
        }
    }
}

impl Host {
    pub(crate) fn remote_board(
        &self,
        workspace_id: i64,
        before: Option<&str>,
    ) -> Result<Board, String> {
        let ws = self.workspace(workspace_id)?;
        let state = self.lock()?;
        state.ledger.verify_config()?;
        let timestamp = now();
        let mut definitions = Vec::new();
        for task in state
            .ledger
            .definitions()
            .iter()
            .filter(|d| belongs(d, &ws))
        {
            let next_at = match (&task.draft.schedule, task.paused) {
                (Some(schedule), false) => schedule.next(timestamp, 1)?.first().copied(),
                _ => None,
            };
            definitions.push(Summary {
                id: task.id.clone(),
                name: task.draft.name.clone(),
                revision: task.revision,
                paused: task.paused,
                mode: task.draft.mode,
                access: task.draft.access.as_ref().map(|a| a.mode),
                mcp_count: task.draft.access.as_ref().map_or(0, |a| a.mcp_tools.len()),
                next_at,
                due_at: if task.paused {
                    None
                } else {
                    state.queue.due(&task.id)
                },
            });
        }
        // A cursor is a run in this exact workspace, not a row offset in another device's DB.
        let mut matching = state
            .ledger
            .runs()
            .iter()
            .rev()
            .filter(|r| belongs(&r.task, &ws));
        if let Some(cursor) = before {
            matching
                .find(|r| r.id == cursor)
                .ok_or("Stale history cursor")?;
        }
        let runs: Vec<_> = matching.by_ref().take(PAGE).map(RunSummary::from).collect();
        let before = matching
            .next()
            .and_then(|_| runs.last().map(|r| r.id.clone()));
        Ok(Board {
            definitions,
            runs,
            before,
            suspended: state.queue.suspended(),
        })
    }
}
