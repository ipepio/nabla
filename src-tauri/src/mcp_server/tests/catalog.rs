use super::*;

// S2: the handshake a client performs before anything else. Answering the
// client's own revision is what keeps pi's negotiation from downgrading.
#[test]
fn initialize_answers_the_handshake_with_tools() {
    let driver = FakeDriver::one();
    let answer = dispatch(
            &driver,
            &request(
                "initialize",
                json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "pi" } }),
            ),
        )
        .expect("initialize is a request, not a notification");

    assert_eq!(answer["id"], json!(7));
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answer["result"]["serverInfo"]["name"], SERVER_NAME);
    assert_eq!(
        answer["result"]["capabilities"]["tools"]["listChanged"],
        false
    );
}

// A notification never gets a body: `notifications/initialized` after the
// handshake is where a server that answers anyway breaks the client.
#[test]
fn a_notification_gets_no_answer() {
    let driver = FakeDriver::one();
    let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    assert_eq!(dispatch(&driver, &notification), None);
}

// S1: the model discovers everything it can drive, with a schema it can fill.
// Every tool declares `required`; it is empty exactly where the design gives
// the tool no mandatory argument (the registry and the view's own history are
// the whole input), and that emptiness is asserted, not skipped.
#[test]
fn tools_list_exposes_the_whole_catalog_with_schemas() {
    let driver = FakeDriver::one();
    let answer = dispatch(&driver, &request("tools/list", json!({}))).expect("answer");
    let tools = answer["result"]["tools"].as_array().expect("tools array");

    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(names, TOOL_NAMES.to_vec());
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{}", tool["name"]);
        assert!(
            tool["inputSchema"]["required"].as_array().is_some(),
            "{} must declare required, even when it is empty",
            tool["name"]
        );
    }

    let required = |name: &str| -> Value {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is not in the catalog"));
        tool["inputSchema"]["required"].clone()
    };
    assert_eq!(required("admin_action"), json!(["action"]));
    assert_eq!(required("admin_sudo"), json!(["program"]));
    assert_eq!(required("navigate"), json!(["url"]));
    assert_eq!(required("eval"), json!(["script"]));
    assert_eq!(required("click"), json!(["selector"]));
    assert_eq!(required("type"), json!(["selector", "text"]));

    // No mandatory argument, deliberately: `viewId` is the common case
    // omitted, and list_targets answers *with* the registry.
    for name in [
        "get_url",
        "get_title",
        "back",
        "forward",
        "reload",
        "list_targets",
    ] {
        assert_eq!(
            required(name),
            json!([]),
            "{name} takes no mandatory argument"
        );
    }

    // S3 of `web-search.md`: the search tool declares the one thing it cannot
    // run without, and its description says what it does NOT do — the model
    // must not read a snippet as the page.
    assert_eq!(required("web_search"), json!(["query"]));
    let search = tools
        .iter()
        .find(|tool| tool["name"] == "web_search")
        .expect("web_search is in the catalog");
    let description = search["description"].as_str().expect("a description");
    for claim in [
        "titles, urls and snippets",
        "does NOT open",
        "navigate",
        "eval",
    ] {
        assert!(
            description.contains(claim),
            "missing {claim:?}: {description}"
        );
    }
    assert_eq!(
        search["inputSchema"]["properties"]["limit"]["type"], "integer",
        "`limit` is a number, not a string"
    );
}

#[test]
fn admin_actions_validate_before_asking_and_fail_closed_without_native_ui() {
    let driver = FakeDriver::one();
    let call = |name, args| dispatch(&driver, &request("tools/call", json!({
        "name": name, "arguments": args,
    }))).unwrap();
    assert_eq!(call("admin_action", json!({"action":"flush_dns", "command":"ignored"}))["error"]["code"], -32602);
    assert_eq!(call("admin_action", json!({"action":"flush_dns"}))["result"]["isError"], true);
    assert_eq!(call("admin_sudo", json!({"program":"bash", "args":["-c","id"]}))["error"]["code"], -32602);
    assert_eq!(call("admin_sudo", json!({"program":"pacman", "password":"x"}))["error"]["code"], -32602);
    assert_eq!(call("admin_sudo", json!({"program":"pacman", "args":["-U","/tmp/a.pkg.tar.zst"]}))["result"]["isError"], true);
}

#[test]
fn tools_list_hides_subagent_tools_when_delegation_is_disabled() {
    struct DataDirDriver(std::path::PathBuf);
    impl WebviewDriver for DataDirDriver {
        fn views(&self, _session: Option<&str>) -> Vec<LiveView> {
            Vec::new()
        }
        fn ensure_view(&self, _session: Option<&str>, _timeout: Duration) -> bool {
            false
        }
        fn navigate(
            &self,
            _session: Option<&str>,
            _label: &str,
            _url: &str,
        ) -> Result<(), DriverFailure> {
            Ok(())
        }
        fn eval(
            &self,
            _session: Option<&str>,
            _label: &str,
            _script: &str,
        ) -> Result<String, DriverFailure> {
            Ok(String::new())
        }
    }
    impl DesktopAccess for DataDirDriver {}
    impl TerminalAccess for DataDirDriver {}
    impl MemoryAccess for DataDirDriver {}
    impl WorkspaceAccess for DataDirDriver {}
    impl ToolHost for DataDirDriver {}
    impl AgentPaths for DataDirDriver {
        fn delegation_path(&self, session: &str) -> Option<std::path::PathBuf> {
            matches!(session, "41" | "42").then(|| self.0.join(format!("{session}.jsonl")))
        }
        fn data_dir(&self) -> Option<std::path::PathBuf> {
            Some(self.0.clone())
        }
    }

    let dir = std::env::temp_dir().join("nabla-mcp-subagent-gate-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // No agents.json -> delegation disabled -> subagent tools omitted.
    let driver = DataDirDriver(dir.clone());
    let answer = dispatch(&driver, &request("tools/list", json!({}))).expect("answer");
    let names: Vec<&str> = answer["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!names.contains(&"subagent_list"));
    assert!(!names.contains(&"subagent_run"));

    // Enable delegation with one enabled profile -> subagent tools exposed.
    let mut cfg = crate::agents::AgentsConfig::default();
    cfg.enabled = true;
    if let Some(first) = cfg.profiles.first_mut() {
        first.enabled = true;
    }
    crate::agents::save(&crate::agents::config_path(&dir), &cfg).unwrap();

    let list = request("tools/list", json!({}));
    let answer_on = dispatch_for_session(&driver, &list, Some("42")).expect("answer");
    let names_on: Vec<&str> = answer_on["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names_on.contains(&"subagent_list"));
    assert!(names_on.contains(&"subagent_run"));
    let off = crate::agents::session::Overrides {disabled:true, ..Default::default()};
    crate::agents::session::write(&dir, &dir.join("41.jsonl"), &off).unwrap();
    let attributed = crate::privilege::origin::issue("41");
    for id in [Some(attributed.as_str()), Some("unknown"), None] {
        let tools = dispatch_for_session(&driver, &list, id).unwrap();
        assert!(!tools["result"]["tools"].as_array().unwrap().iter().any(|t|t["name"]=="subagent_run"));
        let run = request("tools/call", json!({"name":"subagent_run","arguments":{"agent":"not-a-profile","task":"inert"}}));
        let result=dispatch_for_session(&driver,&run,id).unwrap();
        assert_eq!(result["result"]["isError"],true);
        assert!(!result.to_string().contains("Enabled profiles:"));
    }
    let profiles=request("tools/call",json!({"name":"subagent_list","arguments":{}}));
    assert!(!dispatch_for_session(&driver,&profiles,Some("41")).unwrap().to_string().contains("explorer"));
    assert!(dispatch_for_session(&driver,&profiles,Some("42")).unwrap().to_string().contains("explorer"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn skill_list_and_skill_get_expose_builtin_worktree_docker_skill() {
    let driver = FakeDriver::one();
    let list_ans = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "skill_list", "arguments": {} }),
        ),
    )
    .expect("list answer");
    let list_text = list_ans["result"]["content"][0]["text"].as_str().unwrap();
    assert!(list_text.contains("worktree-docker"));

    let get_ans = dispatch(
        &driver,
        &request(
            "tools/call",
            json!({ "name": "skill_get", "arguments": { "name": "/worktree-docker" } }),
        ),
    )
    .expect("get answer");
    assert_eq!(get_ans["result"]["isError"], json!(false));
    let get_text = get_ans["result"]["content"][0]["text"].as_str().unwrap();
    assert!(get_text.contains("COMPOSE_PROJECT_NAME"));
    assert!(get_text.contains("docker-compose.nabla.override.yml"));
}
