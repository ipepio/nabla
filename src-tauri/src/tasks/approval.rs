//! A hand-edited definition is not a grant. The profile keeps the exact reviewed
//! revision, directory identity and engine separately from editable configuration.
use super::model::Definition;
use crate::settings;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Approval<'a> {
    definition: &'a Definition,
    workspace: PathBuf,
    #[cfg(unix)]
    identity: (u64, u64),
    pi_binary: String,
    program: PathBuf,
    prefix_args: Vec<String>,
    predecessor_revision: Option<u64>,
}

fn evidence(
    config: &Path,
    task: &Definition,
    definitions: &[Definition],
) -> Result<String, String> {
    let workspace = Path::new(&task.workspace_path)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !workspace.is_dir() {
        return Err("Workspace is not a directory".into());
    }
    let settings =
        settings::load(&crate::commands::settings_file(config)).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        let meta = workspace.metadata().map_err(|e| e.to_string())?;
        (meta.dev(), meta.ino())
    };
    let resolved = crate::pi_runtime::resolve_pi(&settings.pi_binary);
    let predecessor = task
        .draft
        .automation
        .as_ref()
        .and_then(|a| a.after_task_id.as_ref());
    let predecessor_revision = predecessor
        .map(|id| {
            definitions
                .iter()
                .find(|p| {
                    p.id == *id
                        && p.workspace_id == task.workspace_id
                        && p.workspace_path == task.workspace_path
                })
                .map(|p| p.revision)
                .ok_or("The predecessor is no longer available")
        })
        .transpose()?;
    let record = Approval {
        definition: task,
        workspace,
        pi_binary: settings.pi_binary,
        program: resolved.program,
        prefix_args: resolved.prefix_args,
        predecessor_revision,
        #[cfg(unix)]
        identity,
    };
    serde_json::to_string(&record).map_err(|e| e.to_string())
}

fn path(data: &Path, task: &Definition) -> PathBuf {
    data.join("task-approvals")
        .join(format!("{}.json", task.id))
}

pub(super) fn approved(
    config: &Path,
    data: &Path,
    task: &Definition,
    definitions: &[Definition],
) -> bool {
    (task.draft.automatic || task.draft.access.is_some())
        && evidence(config, task, definitions).is_ok_and(|expected| {
            std::fs::read_to_string(path(data, task)).is_ok_and(|record| record == expected)
        })
}

pub(super) fn revoke(data: &Path, task: &Definition) -> Result<(), String> {
    match std::fs::remove_file(path(data, task)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn review(
    config: &Path,
    data: &Path,
    task: &Definition,
    definitions: &[Definition],
) -> Result<(), String> {
    if !task.draft.automatic && task.draft.access.is_none() {
        return revoke(data, task);
    }
    settings::write_atomic(&path(data, task), &evidence(config, task, definitions)?)
        .map_err(|e| e.to_string())
}
