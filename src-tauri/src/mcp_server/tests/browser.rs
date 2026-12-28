use super::*;

// S5: the tool reaches the view the human is looking at without the model
// having to name it, which is the common case (one pane, one view).
#[test]
fn navigate_reaches_the_only_open_view() {
    let driver = FakeDriver::one();
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "navigate", "arguments": { "url": "https://example.org/" } }),
        ),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        driver.navigated.lock().unwrap().as_slice(),
        [("embed-1".to_string(), "https://example.org/".to_string())]
    );
}

// S5: `eval` hands back what the platform serialized, untouched — the model,
// not this server, decides what the JSON means.
#[test]
fn eval_answers_the_script_result_verbatim() {
    let driver = FakeDriver::one();
    driver.answer_eval(Ok("{\"title\":\"Example Domain\"}".to_string()));
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "eval", "arguments": { "script": "document.title" } }),
        ),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        answer["result"]["content"][0]["text"],
        "{\"title\":\"Example Domain\"}"
    );
    assert_eq!(
        driver.evaluated.lock().unwrap().as_slice(),
        [("embed-1".to_string(), "document.title".to_string())]
    );
}

// The agent can recover from these by itself, so they are tool results with a
// message that names the next step — never a bare protocol error.
#[test]
fn a_missing_or_ambiguous_view_is_a_tool_error_that_says_what_to_do() {
    let empty = FakeDriver::with_views(Vec::new());
    let no_view = dispatch(
        &empty,
        &request(
            "tools/call",
            json!({ "name": "eval", "arguments": { "script": "1" } }),
        ),
    )
    .expect("answer");
    assert_eq!(no_view["result"]["isError"], true);
    assert!(
        no_view["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("open the browser pane"),
        "the message must tell the agent what the human has to do"
    );

    let two = FakeDriver::with_views(vec![
        LiveView {
            id: "embed-1".to_string(),
            url: "https://a.example/".to_string(),
        },
        LiveView {
            id: "embed-2".to_string(),
            url: "https://b.example/".to_string(),
        },
    ]);
    let ambiguous = dispatch(
        &two,
        &request(
            "tools/call",
            json!({ "name": "eval", "arguments": { "script": "1" } }),
        ),
    )
    .expect("answer");
    assert_eq!(ambiguous["result"]["isError"], true);
    let text = ambiguous["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("viewId"), "the fix is naming one: {text}");
    assert!(text.contains("embed-1") && text.contains("embed-2"));

    // Naming one is enough, and the driver receives that id.
    let named = dispatch(
        &two,
        &request(
            "tools/call",
            json!({ "name": "eval", "arguments": { "script": "1", "viewId": "embed-2" } }),
        ),
    )
    .expect("answer");
    assert_eq!(named["result"]["isError"], false);
    assert_eq!(two.evaluated.lock().unwrap()[0].0, "embed-2");
}

// A tool that ran and failed is not a broken request: the model must see the
// message and retry, so it travels as `isError`, with the protocol intact.
#[test]
fn a_failing_script_is_a_tool_error_not_a_protocol_error() {
    let driver = FakeDriver::one();
    driver.answer_eval(Err(DriverFailure::other(
        "ReferenceError: foo is not defined",
    )));
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "eval", "arguments": { "script": "foo()" } }),
        ),
    )
    .expect("answer");

    assert!(
        answer["error"].is_null(),
        "a failed tool keeps the protocol clean"
    );
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(
        answer["result"]["content"][0]["text"],
        "ReferenceError: foo is not defined"
    );
}

// Guessing costs a round trip: unknown names are refused with the JSON-RPC
// codes a client understands, and no tool runs.
#[test]
fn unknown_method_and_unknown_tool_are_protocol_errors() {
    let driver = FakeDriver::one();
    let method = dispatch(&driver, &request("resources/list", json!({}))).expect("answer");
    assert_eq!(method["error"]["code"], -32601);

    let tool = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "nonexistent_tool", "arguments": {} }),
        ),
    )
    .expect("answer");
    assert_eq!(tool["error"]["code"], -32602);
    assert!(driver.evaluated.lock().unwrap().is_empty());
}

// A tool call without its required argument is refused before it can drive
// anything: an empty url would otherwise reach the webview as a no-op.
#[test]
fn a_tool_call_without_its_argument_is_refused() {
    let driver = FakeDriver::one();
    let answer = dispatch(
        &driver,
        &request("tools/call", json!({ "name": "navigate", "arguments": {} })),
    )
    .expect("answer");
    assert_eq!(answer["error"]["code"], -32602);
    assert!(driver.navigated.lock().unwrap().is_empty());

    // The DOM tools refuse the same way, before the page is touched.
    for (name, arguments) in [
        ("click", json!({})),
        ("type", json!({ "selector": "#email" })),
    ] {
        let answer = dispatch(
            &driver,
            &request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            ),
        )
        .expect("answer");
        assert_eq!(answer["error"]["code"], -32602, "{name}");
    }
    assert!(
        driver.evaluated.lock().unwrap().is_empty(),
        "no page was touched"
    );
}

// S1: a selector and a text are the model's strings, and they reach an
// evaluator. Embedded as a JSON string literal they cannot close the literal
// early — quotes and backslashes are escaped, so a selector that looks like
// the tail of a statement stays data.
#[test]
fn a_selector_and_a_text_are_embedded_as_json_string_literals() {
    let driver = FakeDriver::one();
    let selector = "li[data-note=\"a\"] .body\\x";
    let text = "say \"hi\" \\ bye";

    dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "click", "arguments": { "selector": selector } }),
        ),
    )
    .expect("answer");
    dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "type", "arguments": { "selector": selector, "text": text } }),
        ),
    )
    .expect("answer");

    let evaluated = driver.evaluated.lock().unwrap().clone();
    assert_eq!(evaluated.len(), 2);
    let (click_view, click_script) = &evaluated[0];
    let (type_view, type_script) = &evaluated[1];
    assert_eq!(click_view, "embed-1");
    assert_eq!(type_view, "embed-1");

    // The escaped form the evaluator receives, decoded again, is the string
    // the model sent — and the naive splice is not in the script.
    let escaped = serde_json::to_string(selector).expect("a JSON literal");
    for script in [click_script, type_script] {
        assert!(
            script.contains(&escaped),
            "escaped literal missing: {script}"
        );
        assert_eq!(literal_after(script, "selector = "), selector, "{script}");
    }
    assert_eq!(literal_after(type_script, "text = "), text, "{type_script}");
}

/// The string literal a script embeds after `marker`, decoded.
fn literal_after(script: &str, marker: &str) -> String {
    let tail = script
        .split_once(marker)
        .unwrap_or_else(|| panic!("no `{marker}` in {script}"))
        .1;
    let literal = tail
        .lines()
        .next()
        .expect("a line")
        .trim_end()
        .trim_end_matches(';');
    serde_json::from_str::<String>(literal)
        .unwrap_or_else(|error| panic!("`{literal}` is not one JSON string literal: {error}"))
}

// S1: click finds the element, brings it into view (a click on an offscreen
// element is what fails silently) and clicks it.
#[test]
fn click_scrolls_the_element_into_view_then_clicks_it() {
    let driver = FakeDriver::one();
    driver.answer_eval(Ok("{\"clicked\":true}".to_string()));
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "click", "arguments": { "selector": "#go" } }),
        ),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(answer["result"]["content"][0]["text"], "{\"clicked\":true}");
    let script = driver.evaluated.lock().unwrap()[0].1.clone();
    for step in [
        "document.querySelector(selector)",
        "scrollIntoView",
        "element.click()",
    ] {
        assert!(script.contains(step), "{step} missing: {script}");
    }
}

// S1: a controlled input (React, Vue) only updates when the value goes
// through the native setter and the events its framework listens for arrive.
// Assigning `element.value` updates the DOM and leaves the framework behind.
#[test]
fn type_sets_the_value_through_the_native_setter_and_fires_the_events() {
    let driver = FakeDriver::one();
    driver.answer_eval(Ok("{\"typed\":true}".to_string()));
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({
                "name": "type",
                "arguments": { "selector": "#email", "text": "a@b.example" }
            }),
        ),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(answer["result"]["content"][0]["text"], "{\"typed\":true}");
    let script = driver.evaluated.lock().unwrap()[0].1.clone();
    for step in [
        "Object.getOwnPropertyDescriptor",
        "setter.call(element, text)",
        "new Event(\"input\", { bubbles: true })",
        "new Event(\"change\", { bubbles: true })",
    ] {
        assert!(script.contains(step), "{step} missing: {script}");
    }
}

// A selector nobody matches is a normal outcome the model retries: the page
// answers it inside the script (an exception never reaches us — Tauri ignores
// it) and the tool reports a failure with the message intact.
#[test]
fn a_click_the_page_cannot_satisfy_is_a_tool_error_naming_the_selector() {
    let driver = FakeDriver::one();
    driver.answer_eval(Ok(
        "{\"error\":\"nothing matches the selector #nope\"}".to_string()
    ));
    let page = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "click", "arguments": { "selector": "#nope" } }),
        ),
    )
    .expect("answer");
    assert!(
        page["error"].is_null(),
        "a failed tool keeps the protocol clean"
    );
    assert_eq!(page["result"]["isError"], true);
    assert_eq!(
        page["result"]["content"][0]["text"],
        "nothing matches the selector #nope"
    );

    // A driver failure of its own is preserved verbatim.
    let broken = FakeDriver::one();
    broken.answer_eval(Err(DriverFailure::other(
        "embed-1 did not answer within 10s",
    )));
    let answer = dispatch(
        &broken,
        &request(
            "tools/call",
            json!({ "name": "click", "arguments": { "selector": "#go" } }),
        ),
    )
    .expect("answer");
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(
        answer["result"]["content"][0]["text"],
        "embed-1 did not answer within 10s"
    );
}

// S5: two tools read the registry itself. A url or the list of targets costs
// no round trip into the page — and must not run one.
#[test]
fn get_url_and_list_targets_answer_from_the_registry_without_a_script() {
    let driver = FakeDriver::with_views(vec![
        LiveView {
            id: "embed-1".to_string(),
            url: "https://a.example/".to_string(),
        },
        LiveView {
            id: "embed-2".to_string(),
            url: "https://b.example/page".to_string(),
        },
    ]);

    let url = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "get_url", "arguments": { "viewId": "embed-2" } }),
        ),
    )
    .expect("answer");
    assert_eq!(url["result"]["isError"], false);
    assert_eq!(
        url["result"]["content"][0]["text"],
        "https://b.example/page"
    );

    let targets = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "list_targets", "arguments": {} }),
        ),
    )
    .expect("answer");
    assert_eq!(targets["result"]["isError"], false);
    assert_eq!(
        targets["result"]["content"][0]["text"],
        "embed-1 (https://a.example/)\nembed-2 (https://b.example/page)"
    );

    assert!(
        driver.evaluated.lock().unwrap().is_empty(),
        "the registry answers, not the page"
    );
}

// No view is the human's step, not a bug: the message says whose move it is.
// And the server does not invent a view — only the UI knows where one goes,
// so the honest answer is the existing one.
#[test]
fn get_url_on_an_empty_registry_asks_the_human_to_open_the_pane() {
    let driver = FakeDriver::with_views(Vec::new());
    let answer = dispatch(
        &driver,
        &request("tools/call", json!({ "name": "get_url", "arguments": {} })),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], true);
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("open the browser pane"), "{text}");
    assert!(driver.evaluated.lock().unwrap().is_empty());

    // An empty list of targets is an answer, not a failure.
    let targets = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "list_targets", "arguments": {} }),
        ),
    )
    .expect("answer");
    assert_eq!(targets["result"]["isError"], false);
    assert!(
        targets["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("open the browser pane")
    );
}

// S1: the title is the page's own, read where the page is.
#[test]
fn get_title_reads_the_pages_own_title() {
    let driver = FakeDriver::one();
    driver.answer_eval(Ok("\"Example Domain\"".to_string()));
    let answer = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "get_title", "arguments": {} }),
        ),
    )
    .expect("answer");

    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(answer["result"]["content"][0]["text"], "\"Example Domain\"");
    assert_eq!(
        driver.evaluated.lock().unwrap().as_slice(),
        [("embed-1".to_string(), "document.title".to_string())]
    );
}

// S1: moving through the view's own history runs in the view the human is
// looking at, and answers a confirmation flat enough to read.
#[test]
fn the_history_moves_and_reload_reach_the_only_open_view() {
    let driver = FakeDriver::one();
    for (name, message) in [
        ("back", "went back one history entry"),
        ("forward", "went forward one history entry"),
        ("reload", "reloaded the page"),
    ] {
        let answer = dispatch(
            &driver,
            &request("tools/call", json!({ "name": name, "arguments": {} })),
        )
        .expect("answer");
        assert_eq!(answer["result"]["isError"], false, "{name}");
        assert_eq!(answer["result"]["content"][0]["text"], message, "{name}");
    }

    assert_eq!(
        driver.evaluated.lock().unwrap().as_slice(),
        [
            ("embed-1".to_string(), "history.back()".to_string()),
            ("embed-1".to_string(), "history.forward()".to_string()),
            ("embed-1".to_string(), "location.reload()".to_string()),
        ]
    );
}

// ── opening the pane a tool needs (`auto-open-pane.md`) ─────────────────

/// The nine tools that act on a view, with the least arguments they accept.
pub(super) const VIEW_TOOLS: [&str; 9] = [
    "navigate",
    "eval",
    "get_url",
    "get_title",
    "click",
    "type",
    "back",
    "forward",
    "reload",
];

// Attribution: a tool call from a chat session passes that session to the
// driver on every lookup and on the pane request, so its own drawer is used.
#[test]
fn attributed_calls_carry_their_session_to_the_driver() {
    let driver = FakeDriver::one();
    let answer = dispatch_for_session(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "navigate", "arguments": { "url": "https://example.org/" } }),
        ),
        Some("42"),
    )
    .expect("answer");
    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        driver.view_sessions.lock().unwrap().last().cloned(),
        Some(Some("42".to_string()))
    );

    let opening = FakeDriver::opening(vec![LiveView {
        id: "embed-9".to_string(),
        url: "https://example.org/".to_string(),
    }]);
    let answer = dispatch_for_session(
        &opening,
        &request(
            "tools/call",
            json!({ "name": "navigate", "arguments": { "url": "https://example.org/" } }),
        ),
        Some("42"),
    )
    .expect("answer");
    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        *opening.ensured.lock().unwrap(),
        vec![(Some("42".to_string()), VIEW_WAIT)]
    );
}

#[test]
fn open_document_and_open_tool_name_the_calling_session() {
    let driver = FakeDriver::one();
    let answer = dispatch_for_session(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "open_document", "arguments": { "path": "/tmp/report.md" } }),
        ),
        Some("42"),
    )
    .expect("answer");
    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        driver.opened_documents.lock().unwrap().as_slice(),
        [(Some("42".to_string()), "/tmp/report.md".to_string())]
    );

    let answer = dispatch_for_session(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "open_tool", "arguments": { "tool": "files", "path": "/tmp" } }),
        ),
        Some("42"),
    )
    .expect("answer");
    assert_eq!(answer["result"]["isError"], false);
    assert_eq!(
        driver.opened_tools.lock().unwrap().as_slice(),
        [(
            Some("42".to_string()),
            "files".to_string(),
            Some("/tmp".to_string())
        )]
    );
}
