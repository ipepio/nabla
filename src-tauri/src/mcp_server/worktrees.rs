use super::argument;
use super::host::WorkspaceAccess;
use super::{error, tool_result};
use serde_json::Value;

pub(super) fn worktree_list_result(id: &Value, arguments: &Value) -> Value {
    let Some(path) = argument(arguments, "path") else {
        return error(id, -32602, "worktree_list needs a `path` argument");
    };
    match crate::worktrees::list_worktrees(std::path::Path::new(path)) {
        Ok(res) => {
            let text = serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string());
            tool_result(id, &text, false)
        }
        Err(err) => tool_result(id, &err, true),
    }
}

pub(super) fn worktree_create_result(
    driver: &dyn WorkspaceAccess,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(path) = argument(arguments, "path") else {
        return error(id, -32602, "worktree_create needs a `path` argument");
    };
    let Some(branch) = argument(arguments, "branch") else {
        return error(id, -32602, "worktree_create needs a `branch` argument");
    };
    let base_ref = argument(arguments, "baseRef");
    let repo = std::path::Path::new(path);
    match crate::worktrees::create_worktree(repo, branch, base_ref) {
        Ok(wt) => {
            let repo_name = crate::worktrees::list_worktrees(repo)
                .ok()
                .and_then(|l| l.repo_name)
                .unwrap_or_else(|| "repo".to_string());
            let branch_label = wt.branch.as_deref().unwrap_or(branch);
            let display = format!("{repo_name} · {branch_label}");
            driver.register_workspace(&wt.path, Some(&display));
            let text = serde_json::to_string_pretty(&wt).unwrap_or_else(|_| "{}".to_string());
            tool_result(id, &text, false)
        }
        Err(err) => tool_result(id, &err, true),
    }
}

pub(super) fn worktree_remove_result(
    driver: &dyn WorkspaceAccess,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(path) = argument(arguments, "path") else {
        return error(id, -32602, "worktree_remove needs a `path` argument");
    };
    let Some(wt_path) = argument(arguments, "worktreePath") else {
        return error(
            id,
            -32602,
            "worktree_remove needs a `worktreePath` argument",
        );
    };
    let stop_docker = arguments
        .get("stopDocker")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let force = arguments
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    match crate::worktrees::remove_worktree(
        std::path::Path::new(path),
        std::path::Path::new(wt_path),
        stop_docker,
        force,
    ) {
        Ok(outcome) => {
            driver.unregister_workspace_by_path(&outcome.removed_path);
            let text = serde_json::to_string_pretty(&outcome).unwrap_or_else(|_| "{}".to_string());
            tool_result(id, &text, false)
        }
        Err(err) => tool_result(id, &err, true),
    }
}
