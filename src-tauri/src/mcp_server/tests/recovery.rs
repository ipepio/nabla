use super::browser::VIEW_TOOLS;
use super::*;

fn view_tool_arguments(name: &str) -> Value {
    match name {
        "navigate" => json!({ "url": "https://example.org/" }),
        "eval" => json!({ "script": "1" }),
        "click" => json!({ "selector": "#go" }),
        "type" => json!({ "selector": "#email", "text": "a@b.example" }),
        _ => json!({}),
    }
}

fn call(driver: &dyn ToolHost, name: &str) -> Value {
    dispatch(
        driver,
        &request(
            "tools/call",
            json!({ "name": name, "arguments": view_tool_arguments(name) }),
        ),
    )
    .expect("answer")
}

/// The same call, with the view NAMED — the case that must never open a pane.
fn call_named(driver: &dyn ToolHost, name: &str, view_id: &str) -> Value {
    let mut arguments = view_tool_arguments(name);
    arguments["viewId"] = json!(view_id);
    dispatch(
        driver,
        &request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        ),
    )
    .expect("answer")
}

pub(super) fn answer_text(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"]
        .as_str()
        .expect("a text result")
}

// S1/S3: no view open, so the tool asks the app for a pane and, once the UI
// has created one with its real rect, drives THAT view. The geometry stays on
// the UI side; here only the id comes back.
#[test]
fn a_tool_asks_the_app_for_a_pane_and_uses_the_view_it_opens() {
    let driver = FakeDriver::opening(vec![LiveView {
        id: "embed-7".to_string(),
        url: "about:blank".to_string(),
    }]);

    let answer = call(&driver, "navigate");

    assert_eq!(
        answer["result"]["isError"],
        false,
        "{}",
        answer_text(&answer)
    );
    assert_eq!(
        *driver.ensured.lock().unwrap(),
        vec![(None, VIEW_WAIT)],
        "the tool waits with the shared bound"
    );
    assert_eq!(
        VIEW_WAIT,
        Duration::from_secs(10),
        "≈10s, like REGISTRATION_WAIT"
    );
    assert_eq!(
        driver.navigated.lock().unwrap().as_slice(),
        [("embed-7".to_string(), "https://example.org/".to_string())],
        "the tool acts on the view the app just opened"
    );
}

// S4: no view appeared. The two causes are invisible from where the agent
// runs, so the message names both and says whose move it is.
#[test]
fn a_tool_answers_an_honest_error_when_no_view_appears() {
    let driver = FakeDriver::opening(Vec::new());

    let answer = call(&driver, "eval");

    assert_eq!(answer["result"]["isError"], true);
    let text = answer_text(&answer);
    assert!(
        text.contains("browser pane"),
        "names the pane cause: {text}"
    );
    assert!(text.contains("closed"), "names the closed pane: {text}");
    assert!(
        text.contains("disabled") && text.contains("Settings"),
        "names the switch that can turn the tool off: {text}"
    );
    assert!(
        text.contains("ask the human"),
        "says whose move it is: {text}"
    );
    assert_eq!(driver.asks(), 1, "it asked once, then answered");
    assert!(
        driver.evaluated.lock().unwrap().is_empty(),
        "no page was touched"
    );
    assert!(driver.navigated.lock().unwrap().is_empty());
}

// S1/S6: every view-needing tool asks, and only when the registry is empty.
#[test]
fn the_nine_view_tools_ask_for_a_pane_only_when_none_is_open() {
    for name in VIEW_TOOLS {
        let empty = FakeDriver::opening(Vec::new());
        let answer = call(&empty, name);
        assert_eq!(empty.asks(), 1, "{name} asks when no view is open");
        assert_eq!(
            answer["result"]["isError"], true,
            "{name}: no view, no work"
        );

        let open = FakeDriver::one();
        let answer = call(&open, name);
        assert_eq!(open.asks(), 0, "{name} does not ask when a view is open");
        assert_eq!(
            answer["result"]["isError"],
            false,
            "{name}: {}",
            answer_text(&answer)
        );
    }
}

// S6: `list_targets` is the tool whose ANSWER is the registry. An empty list
// stays a valid answer, so it never waits for a pane to appear.
#[test]
fn list_targets_never_asks_for_a_pane() {
    let driver = FakeDriver::opening(Vec::new());

    let answer = call(&driver, "list_targets");

    assert_eq!(
        answer["result"]["isError"], false,
        "an empty list is an answer"
    );
    assert!(answer_text(&answer).contains("open the browser pane"));
    assert_eq!(driver.asks(), 0, "the registry answers; nothing waits");
}

// A caller that NAMED a view is not asking for one. The defect this pins:
// `get_url` with an explicit `viewId` on an empty registry ran the auto-open
// and waited the full `VIEW_WAIT`, so a diagnostic call moved the human's
// drawer (and hung the caller). Naming an id answers that id's own honest
// error, and the app is never asked to open anything.
#[test]
fn a_named_view_is_never_a_request_to_open_a_pane() {
    for name in VIEW_TOOLS {
        // The pane COULD be opened — the fake would register `embed-7` — which
        // is why the zero asks matter: nothing opens behind the caller's back.
        let driver = FakeDriver::opening(vec![LiveView {
            id: "embed-7".to_string(),
            url: "about:blank".to_string(),
        }]);

        let answer = call_named(&driver, name, "embed-1");

        assert_eq!(answer["result"]["isError"], true, "{name}");
        assert_eq!(driver.asks(), 0, "{name} must not ask for a pane");
        assert_eq!(
            answer_text(&answer),
            "no view with id `embed-1`; open now: none",
            "{name}: the named-missing answer, not the no-view one"
        );
        assert!(
            driver.views(None).is_empty(),
            "{name}: nothing was opened behind the caller: {:?}",
            driver.views(None)
        );
        assert!(driver.navigated.lock().unwrap().is_empty(), "{name}");
        assert!(driver.evaluated.lock().unwrap().is_empty(), "{name}");
    }
}

// The same rule inside one call: a NAMED view that disappeared under it is
// answered with its own name, not with a pane the caller never asked for.
#[test]
fn a_named_view_that_disappeared_is_answered_by_name_not_by_a_new_pane() {
    let driver = FakeDriver::one().with_pane(vec![LiveView {
        id: "embed-7".to_string(),
        url: "about:blank".to_string(),
    }]);
    driver.answer_navigate([Err(DriverFailure::ViewGone)]);

    let answer = call_named(&driver, "navigate", "embed-1");

    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(driver.asks(), 0, "no pane is opened for a named id");
    assert_eq!(
        answer_text(&answer),
        "no view with id `embed-1`; open now: none"
    );
    assert_eq!(
        driver.navigated.lock().unwrap().len(),
        1,
        "the one attempt on the named view, then the answer"
    );
}

// ── a view that disappears under a tool call ─────────────────────────────
//
// The defect: `list_targets` reported `embed-1` open, `navigate` answered the
// platform's own words — "embed: no embedded browser embed-1 is open" — and the
// model read a broken app instead of a closed pane. The driver now types that
// failure, evicts the dead entry, and the dispatcher makes exactly one attempt
// to get a view back.

#[test]
fn a_view_that_disappeared_is_retried_once_after_the_pane_reopens() {
    let driver = FakeDriver::one().with_pane(vec![LiveView {
        id: "embed-7".to_string(),
        url: "about:blank".to_string(),
    }]);
    driver.answer_navigate([Err(DriverFailure::ViewGone), Ok(())]);

    let answer = call(&driver, "navigate");

    assert_eq!(
        answer["result"]["isError"],
        false,
        "{}",
        answer_text(&answer)
    );
    assert_eq!(
        answer_text(&answer),
        "navigated `embed-7` to https://example.org/"
    );
    assert_eq!(
        driver.asks(),
        1,
        "the tool asked the app for a pane exactly once"
    );
    assert_eq!(
        driver.navigated.lock().unwrap().as_slice(),
        [
            ("embed-1".to_string(), "https://example.org/".to_string()),
            ("embed-7".to_string(), "https://example.org/".to_string()),
        ],
        "the dead view once, then the view the app opened"
    );
    // The dead entry left the registry: a second look no longer lists it, so
    // nothing can be resolved onto it again.
    assert!(
        driver.registered().is_empty(),
        "the driver evicted it: {:?}",
        driver.registered()
    );
    assert_eq!(
        driver
            .views(None)
            .iter()
            .map(|view| view.id.as_str())
            .collect::<Vec<_>>(),
        ["embed-7"]
    );
}

// Exactly one retry, never a loop: two `ViewGone` answers cost one ask and one
// second attempt, and the model gets the honest no-view message — not the
// platform's string.
#[test]
fn a_view_that_disappears_twice_gets_one_retry_then_the_honest_answer() {
    let driver = FakeDriver::one().with_pane(vec![LiveView {
        id: "embed-7".to_string(),
        url: "about:blank".to_string(),
    }]);
    driver.answer_navigate([Err(DriverFailure::ViewGone), Err(DriverFailure::ViewGone)]);

    let answer = call(&driver, "navigate");

    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(
        answer_text(&answer),
        NO_VIEW_ERROR,
        "the honest answer, verbatim"
    );
    assert_eq!(driver.asks(), 1, "one re-open ask, not one per attempt");
    assert_eq!(
        driver.navigated.lock().unwrap().len(),
        2,
        "the first attempt plus exactly one retry"
    );
    for leak in ["embed-", "no embedded browser", "could not navigate"] {
        assert!(
            !answer_text(&answer).contains(leak),
            "the platform's words must not reach the model: {leak}"
        );
    }
}

// A page failure is an answer: the script ran, the page said no, and asking the
// human for a pane would be noise.
#[test]
fn a_script_error_is_an_answer_not_a_retry() {
    let driver = FakeDriver::one();
    driver.answer_eval(Err(DriverFailure::other(
        "ReferenceError: foo is not defined",
    )));

    let answer = call(&driver, "eval");

    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(answer_text(&answer), "ReferenceError: foo is not defined");
    assert_eq!(driver.asks(), 0, "nothing was asked for a pane");
    assert_eq!(
        driver.evaluated.lock().unwrap().len(),
        1,
        "the script ran once"
    );
}

// `get_url` answers from the registry, so it is the one tool that can report a
// url for a view the registry has already dropped. It re-reads the registry
// instead of trusting the snapshot, and a stale entry is `ViewGone` — which the
// dispatcher turns into the honest no-view answer, never a stale url.
#[test]
fn get_url_never_answers_the_url_of_an_evicted_view() {
    let driver = FakeDriver::with_views(Vec::new());
    let stale = LiveView {
        id: "embed-1".to_string(),
        url: "https://example.com/".to_string(),
    };

    assert_eq!(
        Action::GetUrl.run(&driver, None, &stale),
        Err(DriverFailure::ViewGone),
        "a snapshot the registry no longer holds is not an answer"
    );
    // And a live entry still answers with its own url, without a script.
    let live = FakeDriver::one();
    assert_eq!(
        Action::GetUrl.run(&live, None, &stale),
        Ok("https://example.com/".to_string())
    );
    assert!(
        live.evaluated.lock().unwrap().is_empty(),
        "the page was not asked"
    );
}

// `list_targets` is the tool whose answer IS the registry, and an eviction
// leaves it empty: an empty list is an answer, not a failure.
#[test]
fn list_targets_still_answers_an_empty_registry_after_an_eviction() {
    let driver = FakeDriver::one();
    driver.answer_navigate([Err(DriverFailure::ViewGone)]);

    let failed = call(&driver, "navigate");
    assert_eq!(failed["result"]["isError"], true);
    assert_eq!(answer_text(&failed), NO_VIEW_ERROR);
    let asks_before = driver.asks();

    let targets = call(&driver, "list_targets");
    assert_eq!(targets["result"]["isError"], false);
    assert!(answer_text(&targets).contains("no browser view is open"));
    assert_eq!(
        driver.asks(),
        asks_before,
        "the registry answers; list_targets never asks for a pane"
    );
}

// The registry check is the primary signal; the platform's own words are the
// narrow second one, and a page-level failure stays an answer.
#[test]
fn only_a_missing_webview_is_a_view_gone() {
    assert!(missing_webview(&EmbedError::UnknownView("embed-1".into())));
    // `tauri::Error::WebviewNotFound`'s `Display`, inside the failure that
    // wraps it.
    assert!(missing_webview(&EmbedError::Navigate(
        "webview not found".into()
    )));
    assert!(missing_webview(&EmbedError::Eval(
        "webview not found".into()
    )));

    for answer in [
        EmbedError::Eval("ReferenceError: foo is not defined".into()),
        EmbedError::Eval("embed-1 did not answer within 5s".into()),
        EmbedError::Navigate("could not resolve the url".into()),
        EmbedError::InvalidUrl("file:///etc/passwd".into()),
        EmbedError::Create("no window labelled main".into()),
    ] {
        assert!(
            !missing_webview(&answer),
            "{answer} is an answer, not a retry"
        );
    }
}
