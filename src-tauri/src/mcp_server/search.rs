use super::{error, tool_result};
use crate::websearch::{self, SearchGateway, SearchHit};
use serde_json::Value;

// ── `web_search` (S3/S4 of `web-search.md`) ────────────────────────────────

/// S4: the answer when the human has not enabled the tool. It says what happened,
/// that nothing was searched, and whose move it is — the same honesty the no-view
/// error carries for the browser tools.
const WEB_SEARCH_OFF: &str = "Web search is off in Settings, so nothing was searched. Tell the \
     human they can enable it there.";

/// S4: the dispatcher's half of `web_search`. No view, no driver, no pane: the
/// search needs nothing from the browser, so it is answered before anything looks
/// at the registry.
///
/// The order of the decisions is the order of the requirements: is it on at all;
/// are the arguments usable; which instance (the human's, or the public list); and
/// the failure of each path says who can fix it.
pub(super) fn web_search_result(
    search: &dyn SearchGateway,
    id: &Value,
    arguments: &Value,
) -> Value {
    // S4: read through the gateway, never a constant — the switch in the dialog is
    // the only thing that decides, and it applies to the very next call.
    if !search.enabled() {
        return tool_result(id, WEB_SEARCH_OFF, true);
    }
    let Some(query) = arguments
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|query| !query.is_empty())
    else {
        return error(id, -32602, "web_search needs a `query` argument");
    };
    // An absent `limit` takes the default; anything present but not a whole number
    // is a broken request, not a search with a guess behind it.
    let limit = match arguments.get("limit") {
        None | Some(Value::Null) => websearch::DEFAULT_LIMIT,
        Some(value) => match value.as_u64() {
            Some(number) => websearch::clamp_limit(number as usize),
            None => return error(id, -32602, "web_search `limit` must be a whole number"),
        },
    };

    match run_search(search, query, limit) {
        Ok(hits) => tool_result(id, &websearch::format_hits(query, &hits), false),
        Err(reason) => tool_result(id, &reason, true),
    }
}

/// S4: one search, with the instance policy in one place.
///
/// A configured instance is used and nothing else: the human chose it, so a silent
/// fallback would hide a broken setting behind results from somewhere they never
/// named. With no instance configured the public list is walked in order and the
/// first answer wins; if none answers, the error says that a configured instance
/// is the fix, which is the truth rather than "try again".
fn run_search(
    search: &dyn SearchGateway,
    query: &str,
    limit: usize,
) -> Result<Vec<SearchHit>, String> {
    let instance = search.instance();
    if !instance.is_empty() {
        return search
            .searcher(&instance)
            .search(query, limit)
            .map_err(|reason| configured_instance_failure(&instance, &reason));
    }

    let mut failures: Vec<String> = Vec::new();
    for candidate in websearch::public_instances() {
        match search.searcher(candidate).search(query, limit) {
            Ok(hits) => return Ok(hits),
            Err(reason) => failures.push(format!("{candidate}: {reason}")),
        }
    }
    Err(public_instances_failure(&failures))
}

/// S4: the failure of the instance the human chose. No alternative was tried, and
/// the message says so — otherwise the model reads "search failed" and retries
/// the same broken url.
fn configured_instance_failure(instance: &str, reason: &str) -> String {
    format!(
        "web search failed at the instance configured in Settings ({instance}): {reason}. \
         No other instance was tried, because the human chose that one; tell them the \
         instance did not answer the JSON search, and that they can point Settings > Web \
         search at another one."
    )
}

/// S4: every public candidate failed. Public instances are unreliable by nature —
/// they rate-limit or block the JSON API — so the answer names the fix instead of
/// inviting a retry of the same list.
fn public_instances_failure(failures: &[String]) -> String {
    format!(
        "no public SearXNG instance answered the search ({}). Public instances \
         rate-limit or block the JSON API, so the fix is a configured instance: tell \
         the human to put the url of their own SearXNG in Settings > Web search. \
         Nothing was found, so cite no result.",
        failures.join("; ")
    )
}
