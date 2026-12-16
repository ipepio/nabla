use super::*;

// ── MCP configuration (F0 of `tool-drawer-and-mcp.md`) ─────────────────

/// One finished `pi mcp list --json` call, as the bridge would report it.
fn cli_result(stdout: &str, exit_code: Option<i32>, timed_out: bool) -> PiCliResult {
    PiCliResult {
        stdout: stdout.to_string(),
        stderr: String::new(),
        exit_code,
        timed_out,
        truncated: false,
    }
}

const MCP_LIST_PAYLOAD: &str = r#"{
  "servers": [
    { "name": "engram", "scope": "global", "enabled": true,
      "transport": "/opt/homebrew/bin/engram mcp --tools=agent",
      "state": "connected", "tools": ["mem_save"] }
  ],
  "errors": []
}"#;

// S1: `pi mcp list` exits 1 whenever a server is unhealthy, and that answer is
// exactly what the pane must paint: the exit code never discards the JSON.
#[test]
fn mcp_list_from_reads_the_json_even_when_the_call_exits_non_zero() {
    for exit_code in [Some(0), Some(1), None] {
        let servers = mcp_list_from(&cli_result(MCP_LIST_PAYLOAD, exit_code, false))
            .expect("the JSON is the answer, whatever the exit code");
        assert_eq!(servers.len(), 1, "exit: {exit_code:?}");
        assert_eq!(servers[0].name, "engram");
        assert_eq!(servers[0].state, mcp::McpState::Ready);
    }
}

// S1: a listing that timed out has nothing to parse, so it is reported as an
// error instead of an empty list that would read as "no MCP servers".
#[test]
fn mcp_list_from_reports_a_timeout_as_an_error() {
    let err = mcp_list_from(&cli_result("", None, true)).expect_err("a timeout is an error");
    assert!(err.contains("did not finish"), "got: {err}");
}

// S1: garbage in the payload is "no servers", never a panic and never a
// failed call.
#[test]
fn mcp_list_from_answers_an_empty_list_for_garbage() {
    assert!(
        mcp_list_from(&cli_result("not json", Some(1), false))
            .expect("garbage is not a failure")
            .is_empty()
    );
}

// S1: a mutating call reports pi's own diagnostic, not a bare failure.
#[test]
fn check_mcp_mutation_reports_the_exit_code_and_stderr() {
    let ok = cli_result("added\n", Some(0), false);
    assert_eq!(check_mcp_mutation(&ok, "add"), Ok(()));

    let mut failed = cli_result("", Some(1), false);
    failed.stderr = "No global MCP server named \"x\".\n".to_string();
    let err = check_mcp_mutation(&failed, "remove").expect_err("a non-zero exit fails");
    assert!(err.contains("exit 1"), "got: {err}");
    assert!(err.contains("No global MCP server named"), "got: {err}");

    // A child terminated by a signal has no code: still a failure, and never
    // an empty diagnostic.
    let killed = cli_result("", None, false);
    let err = check_mcp_mutation(&killed, "logout").expect_err("no code is not success");
    assert!(err.contains("no diagnostic"), "got: {err}");
}

// S4 of `webview-control.md`: an entry that is not there is exactly the state
// the app wants, so a `remove` that finds nothing must not be reported as a
// failure — it is the normal answer of a run that never registered.
#[test]
fn nothing_to_remove_reads_pi_refusing_an_absent_entry() {
    let mut absent = cli_result("", Some(1), false);
    absent.stderr =
        "No global MCP server named \"nabla-browser\" in /home/somebody/.pi/agent/mcp.json.\n"
            .to_string();
    assert!(nothing_to_remove(&absent));

    // A real failure — pi could not rewrite the file — is not that answer.
    let mut unreadable = cli_result("", Some(1), false);
    unreadable.stderr = "Could not update /home/somebody/.pi/agent/mcp.json: EACCES\n".to_string();
    assert!(!nothing_to_remove(&unreadable));

    // A successful remove is not "nothing to remove" either.
    assert!(!nothing_to_remove(&cli_result(
        "Removed global MCP server \"nabla-browser\"\n",
        Some(0),
        false
    )));
}

#[test]
fn mcp_json_has_server_detects_existing_entry() {
    let dir = std::env::temp_dir().join(format!("nabla-mcp-has-server-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    assert!(!mcp_json_has_server(&dir, "nabla-browser"));
    std::fs::write(dir.join("mcp.json"), r#"{"mcpServers":{}}"#).unwrap();
    assert!(!mcp_json_has_server(&dir, "nabla-browser"));
    std::fs::write(
        dir.join("mcp.json"),
        r#"{"mcpServers":{"nabla-browser":{"url":"http://127.0.0.1:1/mcp"}}}"#,
    )
    .unwrap();
    assert!(mcp_json_has_server(&dir, "nabla-browser"));

    let _ = std::fs::remove_dir_all(&dir);
}

// S1: the file path is absolute and names pi's own file for each scope.
#[test]
fn mcp_file_path_names_the_global_and_project_files() {
    let home = Path::new("/home/somebody");
    let project = Path::new("/work/project");

    let global = mcp_file_path_for(home, project, McpScope::Global).expect("absolute home");
    assert!(Path::new(&global).is_absolute(), "got: {global}");
    assert!(global.ends_with(".pi/agent/mcp.json"), "got: {global}");

    let local = mcp_file_path_for(home, project, McpScope::Project).expect("absolute project");
    assert_eq!(local, "/work/project/.pi/mcp.json");

    // A relative root would display a path the app cannot open.
    assert!(mcp_file_path_for(Path::new("home"), project, McpScope::Global).is_err());
}
