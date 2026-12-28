use super::recovery::answer_text;
use super::*;

// ── `web_search` (S3/S4 of `web-search.md`) ───────────────────────────────

fn search_request(arguments: Value) -> Value {
    request(
        "tools/call",
        json!({ "name": "web_search", "arguments": arguments }),
    )
}

fn two_hits() -> Vec<SearchHit> {
    vec![
        SearchHit {
            title: "Rust".to_string(),
            url: "https://rust-lang.org/".to_string(),
            snippet: "A language.".to_string(),
        },
        SearchHit {
            title: "Docs".to_string(),
            url: "https://doc.rust-lang.org/".to_string(),
            snippet: "The book.".to_string(),
        },
    ]
}

// S4: a tool that is off says so, and searches nothing. The setting is read
// through the gateway, so the answer follows the file, not a constant.
#[test]
fn web_search_off_answers_the_settings_error_and_searches_nothing() {
    let driver = FakeDriver::one();
    let search = FakeSearch::off().answering([Ok(two_hits())]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(
        answer_text(&answer),
        "Web search is off in Settings, so nothing was searched. Tell the human they can \
             enable it there."
    );
    assert!(
        search.asked().is_empty(),
        "nothing may be searched while the tool is off: {:?}",
        search.asked()
    );
    assert!(search.calls().is_empty(), "no instance was asked at all");
}

// S3: the instance the human configured is the one used, with the query and
// the limit it was asked for.
#[test]
fn web_search_uses_the_configured_instance_and_formats_its_hits() {
    let driver = FakeDriver::one();
    let search = FakeSearch::configured("https://searx.example").answering([Ok(two_hits())]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust lang", "limit": 7 })),
    )
    .expect("answer");

    assert_eq!(
        answer["result"]["isError"],
        false,
        "{}",
        answer_text(&answer)
    );
    assert_eq!(
        answer_text(&answer),
        "Rust\nhttps://rust-lang.org/\nA language.\n\nDocs\nhttps://doc.rust-lang.org/\nThe book."
    );
    assert_eq!(search.asked(), vec!["https://searx.example".to_string()]);
    assert_eq!(search.calls(), vec![("rust lang".to_string(), 7)]);
}

// S3: a configured instance that fails is answered, never replaced with
// another one: the human chose it, and silently searching elsewhere would
// hide a broken setting.
#[test]
fn a_failing_configured_instance_is_surfaced_without_fallback() {
    let driver = FakeDriver::one();
    let search = FakeSearch::configured("https://searx.example").answering([Err(
        "HTTP 429: the instance is rate-limiting requests".to_string(),
    )]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], true);
    let text = answer_text(&answer);
    assert!(
        text.contains("https://searx.example"),
        "names the instance: {text}"
    );
    assert!(text.contains("HTTP 429"), "keeps the reason: {text}");
    assert!(text.contains("Settings"), "says where the fix is: {text}");
    assert_eq!(
        search.asked(),
        vec!["https://searx.example".to_string()],
        "exactly one attempt, on the chosen instance"
    );
}

// S3: with no instance configured, the public list is walked IN ORDER and the
// first answer wins — the second candidate here.
#[test]
fn an_empty_instance_walks_the_public_list_in_order() {
    let driver = FakeDriver::one();
    let search = FakeSearch::any_public().answering([
        Err("HTTP 403: the instance refuses the JSON API".to_string()),
        Ok(two_hits()),
    ]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");

    assert_eq!(
        answer["result"]["isError"],
        false,
        "{}",
        answer_text(&answer)
    );
    let public = crate::websearch::public_instances();
    assert_eq!(
        search.asked(),
        public[..2].to_vec(),
        "the first candidate, then the second, in list order"
    );
    assert_eq!(
        search.calls().len(),
        2,
        "one attempt per candidate, no more"
    );
}

// S3/S4: when every public instance fails, the answer says what the fix is
// (a configured instance) instead of leaving the model to retry a list.
#[test]
fn every_public_instance_failing_names_the_configured_instance_as_the_fix() {
    let driver = FakeDriver::one();
    let search = FakeSearch::any_public().answering([Err(
        "HTTP 429: the instance is rate-limiting requests".to_string(),
    )]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], true);
    let text = answer_text(&answer);
    assert_eq!(
        search.asked().len(),
        crate::websearch::public_instances().len(),
        "every candidate was tried exactly once"
    );
    assert!(text.contains("public SearXNG instance"), "{text}");
    assert!(
        text.contains("configured instance"),
        "names the fix: {text}"
    );
    assert!(text.contains("Settings"), "says where: {text}");
    assert!(text.contains("HTTP 429"), "keeps the reasons: {text}");
}

// S3: `limit` is clamped into 1..=10 before it reaches the searcher, and a
// missing one takes the documented default.
#[test]
fn the_limit_is_clamped_before_the_instance_is_asked() {
    let driver = FakeDriver::one();
    for (asked, expected) in [
        (json!(0), 1),
        (json!(1), 1),
        (json!(10), 10),
        (json!(99), 10),
    ] {
        let search = FakeSearch::configured("https://searx.example").answering([Ok(two_hits())]);
        crate::mcp_server::dispatch(
            &driver,
            &search,
            &search_request(json!({ "query": "rust", "limit": asked })),
        )
        .expect("answer");
        assert_eq!(
            search.calls(),
            vec![("rust".to_string(), expected)],
            "limit {asked} clamps to {expected}"
        );
    }

    let search = FakeSearch::configured("https://searx.example").answering([Ok(two_hits())]);
    crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");
    assert_eq!(
        search.calls(),
        vec![("rust".to_string(), crate::websearch::DEFAULT_LIMIT)]
    );
}

// S3: the argument shapes are refused the way the other tools refuse theirs —
// as a protocol error, before an instance is contacted.
#[test]
fn web_search_refuses_a_missing_query_and_a_bad_limit() {
    let driver = FakeDriver::one();
    for arguments in [
        json!({}),
        json!({ "query": "" }),
        json!({ "query": "   " }),
        json!({ "query": 7 }),
        json!({ "query": "rust", "limit": "many" }),
        json!({ "query": "rust", "limit": 2.5 }),
        json!({ "query": "rust", "limit": -3 }),
    ] {
        let search = FakeSearch::configured("https://searx.example").answering([Ok(two_hits())]);
        let answer =
            crate::mcp_server::dispatch(&driver, &search, &search_request(arguments.clone()))
                .expect("answer");
        assert_eq!(answer["error"]["code"], -32602, "{arguments}");
        assert!(
            search.asked().is_empty(),
            "a refused call contacts no instance: {arguments}"
        );
    }
}

// S4: `web_search` is not a browser tool. It needs no view, so it never asks
// the app to open a pane, and nothing about it touches the driver.
#[test]
fn web_search_never_asks_for_a_browser_view() {
    let driver = FakeDriver::opening(vec![LiveView {
        id: "embed-7".to_string(),
        url: "about:blank".to_string(),
    }]);
    let search = FakeSearch::configured("https://searx.example").answering([Ok(two_hits())]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "rust" })),
    )
    .expect("answer");

    assert_eq!(
        answer["result"]["isError"],
        false,
        "{}",
        answer_text(&answer)
    );
    assert_eq!(driver.asks(), 0, "search opens no pane");
    assert!(driver.views(None).is_empty(), "and creates no view");
    assert!(driver.navigated.lock().unwrap().is_empty());
    assert!(driver.evaluated.lock().unwrap().is_empty());
}

// S5: no hits is a successful answer with the honest no-results line, not an
// error the model would retry differently.
#[test]
fn web_search_answers_an_empty_result_list_as_a_normal_result() {
    let driver = FakeDriver::one();
    let search = FakeSearch::configured("https://searx.example").answering([Ok(Vec::new())]);

    let answer = crate::mcp_server::dispatch(
        &driver,
        &search,
        &search_request(json!({ "query": "ñandú zzz" })),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    let text = answer_text(&answer);
    assert!(text.contains("no results"), "{text}");
    assert!(text.contains("ñandú zzz"), "names the query: {text}");
}
