use super::argument;
use super::host::MemoryAccess;
use super::{error, tool_result};
use serde_json::Value;

// ── persistent agent memory (`memory_save` / `memory_search` / `memory_forget`) ──

pub(super) fn memory_save_result(
    driver: &dyn MemoryAccess,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(store) = driver.memory_store() else {
        return tool_result(id, "persistent memory store is unavailable", true);
    };
    let Some(title) = argument(arguments, "title") else {
        return error(id, -32602, "memory_save needs a `title` argument");
    };
    let Some(content) = argument(arguments, "content") else {
        return error(id, -32602, "memory_save needs a `content` argument");
    };
    let kind = argument(arguments, "kind");
    let tags = argument(arguments, "tags");
    let scope = argument(arguments, "scope");
    match store.save(title, content, kind, tags, scope) {
        Ok(entry) => {
            let text = serde_json::to_string_pretty(&entry).unwrap_or(entry.title);
            tool_result(id, &text, false)
        }
        Err(reason) => tool_result(id, &reason, true),
    }
}

pub(super) fn memory_search_result(
    driver: &dyn MemoryAccess,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(store) = driver.memory_store() else {
        return tool_result(id, "persistent memory store is unavailable", true);
    };
    let query = argument(arguments, "query");
    let scope = argument(arguments, "scope");
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(10);
    match store.search(query, scope, limit) {
        Ok(entries) => {
            let text = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
            tool_result(id, &text, false)
        }
        Err(reason) => tool_result(id, &reason, true),
    }
}

pub(super) fn memory_forget_result(
    driver: &dyn MemoryAccess,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(store) = driver.memory_store() else {
        return tool_result(id, "persistent memory store is unavailable", true);
    };
    let Some(memory_id) = arguments.get("id").and_then(Value::as_i64) else {
        return error(id, -32602, "memory_forget needs a numeric `id` argument");
    };
    match store.delete(memory_id) {
        Ok(true) => tool_result(id, &format!("deleted memory #{memory_id}"), false),
        Ok(false) => tool_result(id, &format!("no memory found with id {memory_id}"), true),
        Err(reason) => tool_result(id, &reason, true),
    }
}
