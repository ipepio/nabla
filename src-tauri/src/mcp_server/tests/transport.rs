use super::*;

#[test]
fn a_token_is_long_enough_to_not_be_guessable_and_differs_per_call() {
    let first = new_token();
    let second = new_token();
    assert_eq!(first.len(), 64, "32 bytes in hex");
    assert_ne!(first, second);
    assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
}

// S4: what Nabla hands to `pi mcp add`. The scope is global on purpose: the
// project scope writes `.pi/mcp.json` inside the human's repository, and this
// entry belongs to the app, not to the project.
//
// S6: the token travels in the `Authorization` header, so the url a leaked
// `mcp.json` or a `pi mcp list` shows carries no secret.
#[test]
fn the_registration_is_one_global_http_server_with_the_token_in_a_header() {
    let endpoint = Endpoint {
        url: "http://127.0.0.1:51234/mcp".to_string(),
        token: "0123456789abcdef0123456789abcdef".to_string(),
    };
    let draft = registration_draft(&endpoint);

    assert_eq!(draft.name, SERVER_NAME);
    assert_eq!(draft.scope, crate::mcp::McpScope::Global);
    assert_eq!(draft.transport, crate::mcp::McpTransport::Http);
    // The mode that actually declares the tools to the model.
    assert_eq!(draft.exposure.as_deref(), Some("direct"));

    let argv = crate::mcp::add_args(&draft).expect("a valid registration draft");
    assert_eq!(
        argv,
        [
            "mcp",
            "add",
            SERVER_NAME,
            "--exposure",
            "direct",
            "--url",
            "http://127.0.0.1:51234/mcp",
            "--header",
            "Authorization=Bearer 0123456789abcdef0123456789abcdef",
            "--header",
            "X-Nabla-Session=${NABLA_SESSION_ID}",
        ]
        .iter()
        .map(|arg| arg.to_string())
        .collect::<Vec<_>>()
    );

    // The url is the endpoint's own, and holds no secret.
    let url = &argv[argv.iter().position(|arg| arg == "--url").expect("--url") + 1];
    assert_eq!(url, &endpoint.url);
    assert!(
        !url.contains(&endpoint.token),
        "the url must carry no secret: {url}"
    );
}

// S6: the endpoint is useless without the token, binds a local port that the
// app can advertise, and refuses the methods it does not implement. Driven
// over a real socket on purpose: this is the layer pi talks to.
#[test]
fn the_endpoint_requires_its_token_and_answers_json_over_http() {
    let driver = Arc::new(FakeDriver::one());
    let token = new_token();
    let endpoint = start(driver, Arc::new(crate::websearch::NoSearch), token.clone())
        .expect("bind a local port");
    assert!(endpoint.url.starts_with("http://127.0.0.1:"));

    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string();

    // Without the token: refused, and nothing about the tools leaks.
    let unauthorized = post(&endpoint.url, &body, None);
    assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");

    // With the token in the header: the catalog comes back as JSON.
    let authorized = post(&endpoint.url, &body, Some(&token));
    assert!(authorized.starts_with("HTTP/1.1 200"), "{authorized}");
    assert!(authorized.contains("\"navigate\""), "{authorized}");

    // With the token in the query instead: same answer, for a URL-only
    // registration.
    let via_query = post(&format!("{}?token={token}", endpoint.url), &body, None);
    assert!(via_query.starts_with("HTTP/1.1 200"), "{via_query}");

    // GET has no stream to offer, and saying so beats hanging.
    let get = raw(&endpoint.url, "GET");
    assert!(get.starts_with("HTTP/1.1 405"), "{get}");

    // DELETE terminates an MCP streamable HTTP session cleanly (requires token).
    let del_unauth = raw(&endpoint.url, "DELETE");
    assert!(del_unauth.starts_with("HTTP/1.1 401"), "{del_unauth}");
    let del_auth = raw(&format!("{}?token={token}", endpoint.url), "DELETE");
    assert!(del_auth.starts_with("HTTP/1.1 204"), "{del_auth}");
}

/// Sends one POST over a real socket and returns the raw response.
fn post(url: &str, body: &str, token: Option<&str>) -> String {
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
             Accept: application/json, text/event-stream\r\n{}\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        path_of(url),
        token
            .map(|token| format!("Authorization: Bearer {token}\r\n"))
            .unwrap_or_default(),
        body.len()
    );
    send(url, &request)
}

fn raw(url: &str, method: &str) -> String {
    let request = format!(
        "{method} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        path_of(url)
    );
    send(url, &request)
}

fn path_of(url: &str) -> &str {
    let after_host = url
        .split_once("127.0.0.1:")
        .map(|(_, rest)| rest)
        .unwrap_or("/");
    match after_host.find('/') {
        Some(index) => &after_host[index..],
        None => "/",
    }
}

fn send(url: &str, request: &str) -> String {
    let port: u16 = url
        .splitn(3, ':')
        .nth(2)
        .and_then(|rest| rest.split('/').next())
        .and_then(|port| port.parse().ok())
        .expect("port of the endpoint url");
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .write_all(request.as_bytes())
        .expect("write the request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .expect("read the answer");
    response
}

// ── the registration gate (S4 of `webview-control.md`, defect L8) ───────

// A completed gate is a value a session start reads, not a wait: the
// registration already reported, so nothing may pause here.
#[test]
fn the_gate_answers_a_completed_outcome_without_waiting() {
    let gate = RegistrationGate::new();
    gate.complete(RegistrationOutcome::Registered);

    let started = Instant::now();
    let outcome = gate.wait(Duration::from_secs(30));

    assert_eq!(outcome, RegistrationOutcome::Registered);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a completed gate never waits, took {:?}",
        started.elapsed()
    );
}

// The defect itself (L8): a session created while the registration is still
// running must wait for it and get its real answer, not the timeout.
#[test]
fn the_gate_opens_when_the_registration_completes_while_a_session_waits() {
    let gate = Arc::new(RegistrationGate::new());
    let completing = Arc::clone(&gate);
    let registration = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(80));
        completing.complete(RegistrationOutcome::Registered);
    });

    let started = Instant::now();
    let outcome = gate.wait(Duration::from_secs(10));
    let waited = started.elapsed();
    registration.join().expect("the completing thread panicked");

    assert_eq!(
        outcome,
        RegistrationOutcome::Registered,
        "the gate hands over what the registration reported"
    );
    assert!(
        waited >= Duration::from_millis(50),
        "it must have waited for the completion, returned after {waited:?}"
    );
}

// A registration that never reports must not hang a session: the wait is
// bounded, and says what the silence costs instead of pretending success.
#[test]
fn the_gate_answers_a_timeout_when_the_registration_never_reports() {
    let gate = RegistrationGate::new();

    let started = Instant::now();
    let outcome = gate.wait(Duration::from_millis(80));
    let waited = started.elapsed();

    assert_eq!(
        outcome,
        RegistrationOutcome::Failed("the registration did not finish in time".to_string())
    );
    assert!(
        waited >= Duration::from_millis(80),
        "the wait is the timeout it was given, returned after {waited:?}"
    );
    assert!(
        waited < Duration::from_secs(5),
        "and no longer than that, took {waited:?}"
    );
}

// The first report is the one sessions may already have acted on, so a
// second completion cannot rewrite it.
#[test]
fn completing_the_gate_twice_keeps_the_first_outcome() {
    let gate = RegistrationGate::new();
    gate.complete(RegistrationOutcome::Skipped);
    gate.complete(RegistrationOutcome::Failed("a late failure".to_string()));

    assert_eq!(
        gate.wait(Duration::from_secs(30)),
        RegistrationOutcome::Skipped
    );
}

// The failure is announced once and names its cost: every session start asks
// the same gate, and one line is the honest amount of noise.
#[test]
fn a_failed_registration_is_announced_once_with_its_consequence() {
    let gate = RegistrationGate::new();
    let failed = RegistrationOutcome::Failed("pi is not installed".to_string());

    let notice = gate.announce(&failed).expect("the first failure is logged");
    assert!(notice.contains("pi is not installed"), "got {notice:?}");
    assert!(
        notice.contains("will not have the browser tools"),
        "the line names the consequence, got {notice:?}"
    );
    assert_eq!(gate.announce(&failed), None, "the failure is logged once");

    // A success has nothing to say, before or after a failure.
    let quiet = RegistrationGate::new();
    assert_eq!(quiet.announce(&RegistrationOutcome::Registered), None);
    assert_eq!(quiet.announce(&RegistrationOutcome::Skipped), None);
}
