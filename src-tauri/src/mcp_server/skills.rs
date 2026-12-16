use super::argument;
use super::host::AgentPaths;
use super::{error, tool_result};
use serde_json::{Value, json};

pub(super) fn skill_list_result(driver: &dyn AgentPaths, id: &Value, arguments: &Value) -> Value {
    let config_dir = driver
        .config_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let ws_path = argument(arguments, "workspacePath").map(std::path::PathBuf::from);
    let skills = crate::skills::list_skills(&config_dir, ws_path.as_deref());
    let rows: Vec<Value> = skills
        .into_iter()
        .map(|s| {
            json!({
                "name": s.name,
                "description": s.description,
                "source": s.source,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".to_string());
    tool_result(id, &text, false)
}

pub(super) fn skill_get_result(driver: &dyn AgentPaths, id: &Value, arguments: &Value) -> Value {
    let Some(raw_name) = argument(arguments, "name") else {
        return error(id, -32602, "skill_get needs a `name` argument");
    };
    let needle = raw_name.trim().trim_start_matches('/').to_ascii_lowercase();
    if needle.is_empty() {
        return error(id, -32602, "skill_get needs a non-empty `name`");
    }
    let config_dir = driver
        .config_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let ws_path = argument(arguments, "workspacePath").map(std::path::PathBuf::from);
    let skills = crate::skills::list_skills(&config_dir, ws_path.as_deref());
    let Some(skill) = skills
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(&needle))
    else {
        return tool_result(id, &format!("unknown skill `{needle}`"), true);
    };
    let payload = json!({
        "name": skill.name,
        "description": skill.description,
        "source": skill.source,
        "prompt": skill.prompt,
    });
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    tool_result(id, &text, false)
}
