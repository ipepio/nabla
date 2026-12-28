use super::*;

#[test]
fn task_session_only_exposes_questions_even_with_normal_extensions_enabled() {
    let args = spawn_args(
        Path::new("/tmp/sessions/task-abcdef1234567890abcdef1234567890.jsonl"),
        SessionModel { provider: "example", model: "test", thinking: None },
        SpawnLayout {
            ask_extension: Some(Path::new("/ask.ts")),
            subagents_extension: Some(Path::new("/children.ts")),
            delegating: true,
            ..Default::default()
        },
    );
    for flag in ["--no-mcp", "--no-extensions", "--no-approve", "--no-context-files", "--no-skills"] {
        assert!(args.iter().any(|arg| arg == flag), "missing {flag}");
    }
    assert!(args.windows(2).any(|p| p == ["--tools", "ask_select,ask_input,ask_confirm"]));
    assert!(!args.iter().any(|s| s == "builtin:mcp" || s == "/children.ts"));
}

#[test]
fn reviewed_tasks_load_the_gate_and_only_the_explicit_tool_set() {
    use crate::tasks::access::{AccessMode, Approval, TaskAccess};
    let mut access = TaskAccess { mode: AccessMode::Write, approval: Approval::Ask, mcp_tools: vec![] };
    let args = |grant: &TaskAccess, gate| spawn_args(
        Path::new("/sessions/task-a.jsonl"),
        SessionModel { provider: "example", model: "test", thinking: None },
        SpawnLayout { task_access: Some(grant), permissions_extension: gate, ..Default::default() },
    );
    let gate = Some(Path::new("/trusted/nabla-task-permissions.ts"));
    let local = args(&access, gate);
    assert!(local.iter().any(|a| a == "--no-mcp"));
    assert!(local.windows(2).any(|p| p == ["--tools", "read,ls,find,grep,write,edit,bash"]));
    assert!(args(&access, None).iter().any(|a| a == "--no-tools"));
    access.mcp_tools.push("mcp__demo__list".into());
    let network = args(&access, gate);
    assert!(network.iter().any(|a| a == "builtin:mcp"));
    assert!(network.iter().any(|a| a.ends_with(",mcp__demo__list")));
    assert!(!network.iter().any(|a| a.contains("ask_confirm")));
}

// S2/S3/S7: the invocation shape. Provider and model are passed per spawn
// (S7), so pi can never fall back to the provider it would pick on its own.
// B1 of `agent-question-bridge.md`: the question extension is loaded with a
// second `-e`, next to the built-in MCP support, because `--no-extensions`
// leaves pi without any way to ask the human anything. M2 of
// `permission-modes.md`: the permission gate is the third `-e`, loaded right
// after it — a gate nobody loads is a gate that blocks nothing. H2 of
// `subagent-helpers.md`: the subagent helpers are the fourth, because a
// session that cannot be loaded with them cannot delegate at all — and S7 of
// `agent-profiles.md`: that fourth entry and the routing table only travel
// when the human opened the delegation gate.
#[test]
fn spawn_args_match_the_pi_rpc_invocation() {
    let args = spawn_args(
        Path::new("/tmp/sessions/1-1700000000.jsonl"),
        SessionModel {
            provider: "nan",
            model: "deepseek-v4-flash",
            thinking: Some("high"),
        },
        SpawnLayout {
            ask_extension: Some(Path::new("/tmp/nabla/extensions/nabla-ask.ts")),
            tool_image_context_extension: Some(Path::new(
                "/tmp/nabla/extensions/nabla-tool-image-context.ts",
            )),
            compaction_extension: Some(Path::new("/tmp/nabla/extensions/nabla-compaction.ts")),
            permissions_extension: Some(Path::new("/tmp/nabla/extensions/nabla-permissions.ts")),
            subagents_extension: Some(Path::new("/tmp/nabla/extensions/nabla-subagents.ts")),
            data_dir: Some(Path::new("/tmp/nabla")),
            session_id: None,
            task_access: None,
            delegating: true,
        },
    );
    assert_eq!(
        args,
        vec![
            "--mode".to_string(),
            "rpc".to_string(),
            "--session".to_string(),
            "/tmp/sessions/1-1700000000.jsonl".to_string(),
            "--provider".to_string(),
            "nan".to_string(),
            "--model".to_string(),
            "deepseek-v4-flash".to_string(),
            // S2 of `composer-inputs.md`: a NEW session starts at the
            // persisted effort, right after the model it applies to.
            "--thinking".to_string(),
            "high".to_string(),
            "--no-extensions".to_string(),
            "-e".to_string(),
            "builtin:mcp".to_string(),
            "-e".to_string(),
            "/tmp/nabla/extensions/nabla-tool-image-context.ts".to_string(),
            "-e".to_string(),
            "/tmp/nabla/extensions/nabla-compaction.ts".to_string(),
            "-e".to_string(),
            "/tmp/nabla/extensions/nabla-ask.ts".to_string(),
            "-e".to_string(),
            "/tmp/nabla/extensions/nabla-permissions.ts".to_string(),
            "-e".to_string(),
            "/tmp/nabla/extensions/nabla-subagents.ts".to_string(),
            "--append-system-prompt".to_string(),
            // S7 of `agent-profiles.md`: with the gate open the identity
            // carries the routing table.
            compose_system_prompt(true),
        ]
    );
    // The identity actually says who we are: it is not an empty placeholder.
    assert!(NABLA_SYSTEM_PROMPT.contains("Nabla"));
    // And it must never claim the terminal harness's identity.
    assert!(!NABLA_SYSTEM_PROMPT.contains("el Gentleman"));
}

// Without a materialized extension the session still has to start: the agent
// simply has no ask tools, no gate and no delegation, and the flag list must
// not carry a dangling `-e`.
#[test]
fn spawn_args_omit_the_extra_flag_when_no_extension_was_materialized() {
    let args = spawn_args(
        Path::new("/tmp/1.jsonl"),
        SessionModel {
            provider: "nan",
            model: "m",
            thinking: None,
        },
        SpawnLayout::default(),
    );
    // Only the built-in MCP support is loaded back: one `-e` pair, no second.
    assert_eq!(
        args.iter().filter(|arg| *arg == "-e").count(),
        1,
        "a missing extension must not leave a dangling flag: {args:?}"
    );
    assert_eq!(
        args.iter().filter(|arg| *arg == "builtin:mcp").count(),
        1,
        "the MCP flag rides with its own -e: {args:?}"
    );
    // The identity is the last flag pair either way.
    assert_eq!(args.last(), Some(&compose_system_prompt(false)));
    // S2 of `composer-inputs.md`: no level chosen means no flag at all, so pi
    // keeps its own `defaultThinkingLevel` instead of receiving a word this
    // build could not validate.
    assert!(
        !args.iter().any(|arg| arg == "--thinking"),
        "a session with no level must not carry --thinking: {args:?}"
    );
}

// S8 of `agent-profiles.md`: with the gate closed the invocation is today's,
// exactly — the helpers exist on disk and are simply not loaded, and the
// prompt is the identity with no routing table.
#[test]
fn spawn_args_with_the_gate_closed_are_the_invocation_without_delegation() {
    let args = spawn_args(
        Path::new("/tmp/1.jsonl"),
        SessionModel {
            provider: "nan",
            model: "m",
            thinking: None,
        },
        SpawnLayout {
            ask_extension: Some(Path::new("/d/nabla-ask.ts")),
            tool_image_context_extension: None,
            compaction_extension: None,
            permissions_extension: Some(Path::new("/d/nabla-permissions.ts")),
            // The helpers were materialized; this spawn decided not to load
            // them, which is the whole point of the gate.
            subagents_extension: None,
            data_dir: Some(Path::new("/d")),
            session_id: None,
            task_access: None,
            delegating: false,
        },
    );
    assert_eq!(
        args,
        vec![
            "--mode".to_string(),
            "rpc".to_string(),
            "--session".to_string(),
            "/tmp/1.jsonl".to_string(),
            "--provider".to_string(),
            "nan".to_string(),
            "--model".to_string(),
            "m".to_string(),
            "--no-extensions".to_string(),
            "-e".to_string(),
            "builtin:mcp".to_string(),
            "-e".to_string(),
            "/d/nabla-ask.ts".to_string(),
            "-e".to_string(),
            "/d/nabla-permissions.ts".to_string(),
            "--append-system-prompt".to_string(),
            compose_system_prompt(false),
        ]
    );
}

// S3/S7: opening the gate adds exactly one `-e` pair and one prompt section,
// at the same positions every other extension and the identity already have.
#[test]
fn opening_the_gate_adds_only_the_helpers_and_the_routing_table() {
    let layout = |subagents: Option<&'static Path>, delegating: bool| SpawnLayout {
        ask_extension: Some(Path::new("/d/nabla-ask.ts")),
        tool_image_context_extension: None,
        compaction_extension: None,
        permissions_extension: Some(Path::new("/d/nabla-permissions.ts")),
        subagents_extension: subagents,
        data_dir: Some(Path::new("/d")),
        session_id: None,
        task_access: None,
        delegating,
    };
    let model = SessionModel {
        provider: "nan",
        model: "m",
        thinking: None,
    };
    let closed = spawn_args(Path::new("/tmp/1.jsonl"), model, layout(None, false));
    let open = spawn_args(
        Path::new("/tmp/1.jsonl"),
        model,
        layout(Some(Path::new("/d/nabla-subagents.ts")), true),
    );

    assert_eq!(
        open.len(),
        closed.len() + 2,
        "one flag and one path, and nothing else: {open:?} vs {closed:?}"
    );
    assert_eq!(open[open.len() - 4], "-e");
    assert_eq!(open[open.len() - 3], "/d/nabla-subagents.ts");
    assert_eq!(open.last(), Some(&compose_system_prompt(true)));
    // The flags before that pair are the same ones the closed spawn used.
    assert_eq!(
        open[..open.len() - 4],
        closed[..closed.len() - 2],
        "only the helpers flag is new: {open:?} vs {closed:?}"
    );
}

// S7/S8: the composition itself, both ways. Closed is the identity byte for
// byte — the file before the marker, which is what every session received
// before delegation existed — and open is that same text plus one section.
#[test]
fn compose_system_prompt_is_gated_by_the_master_switch() {
    let (identity, _) = NABLA_SYSTEM_PROMPT
        .split_once(DELEGATING_OPEN)
        .expect("the routing table lives behind its marker");
    let closed = compose_system_prompt(false);
    assert_eq!(
        closed, identity,
        "S8: closed, the prompt is the bytes before the marker"
    );
    assert!(
        closed.ends_with("Be direct and concise.\n"),
        "S8: no trailing drift either: {closed:?}"
    );
    assert!(!closed.contains("## Delegating"));
    assert!(!closed.contains("nabla:delegating"));

    let open = compose_system_prompt(true);
    assert!(
        open.starts_with(&closed),
        "open is the same identity plus a section"
    );
    assert!(open.contains("## Delegating"));
    // Phrase checks run on the whitespace-flattened text, so re-wrapping the
    // markdown can never break them.
    let flat = open.split_whitespace().collect::<Vec<_>>().join(" ");
    // S7: the four questions, one line each.
    for role in ["explorer", "researcher", "worker", "judge"] {
        assert!(flat.contains(role), "S7 routes through `{role}`: {flat}");
    }
    // S7: avoid serial delegation for local lookups; keep independent review.
    assert!(!flat.contains("more than one read batch"));
    assert!(flat.contains("not a reason to delegate"));
    assert!(flat.contains("disjoint ownership"));
    assert!(flat.contains("small testable step"));
    assert!(flat.contains("do not skip safety checks"));
    assert!(flat.contains("different model families"));
    // S7: the honest limits.
    assert!(flat.contains("cannot ask the person anything"));
    assert!(flat.contains("cannot delegate further"));
    assert!(flat.contains("at most 4 children"));
    // The markers are for the split, never for the model.
    assert!(!open.contains("<!--"), "{open}");
}

// The browser pane became drivable when the MCP server landed, and this
// prompt went on claiming the opposite for long enough that the agent
// answered "no puedo ver esa pestaña" while ten `nabla-browser` tools were
// connected in the same session. The prompt is the only place that can draw
// the line between "the drawer is the human's" and "this one tab is yours".
#[test]
fn the_identity_tells_the_agent_it_can_drive_the_browser_pane() {
    assert!(
        NABLA_SYSTEM_PROMPT.contains("nabla-browser"),
        "without the server name the agent cannot find its browser tools"
    );
    for tool in ["navigate", "eval", "click", "list_targets"] {
        assert!(
            NABLA_SYSTEM_PROMPT.contains(tool),
            "the identity must name `{tool}`"
        );
    }
    // The sentence that caused the denial. The drawer is still the human's,
    // but stating it as "not yours" also denies the browser tools.
    assert!(
        !NABLA_SYSTEM_PROMPT.contains("not yours"),
        "a blanket claim over the drawer also denies the browser tools"
    );
    // The honest limits stay stated: no screenshot, no other tabs.
    assert!(NABLA_SYSTEM_PROMPT.contains("screenshots"));
    // And what to do when there is nothing to drive. Asserted on a fragment
    // that cannot be split by re-wrapping the file.
    assert!(NABLA_SYSTEM_PROMPT.contains("no view is open"));
}

// L4: the child learns WHERE the projection is (`NABLA_DATA_DIR`), never WHAT
// the mode is — an environment is fixed at spawn time, so a mode in it could
// not change without restarting the session (S2).
#[test]
fn build_command_forwards_the_data_dir_and_never_the_mode() {
    let command = build_command(
        "pi",
        Path::new("/tmp/1.jsonl"),
        SessionModel {
            provider: "nan",
            model: "m",
            thinking: None,
        },
        Path::new("/tmp"),
        SpawnLayout {
            ask_extension: None,
            tool_image_context_extension: None,
            compaction_extension: None,
            permissions_extension: Some(Path::new("/data/extensions/nabla-permissions.ts")),
            subagents_extension: None,
            data_dir: Some(Path::new("/data")),
            session_id: None,
            task_access: None,
            delegating: false,
        },
    );
    let envs: Vec<(String, String)> = command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().to_string(),
                value
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_default(),
            )
        })
        .collect();
    let data_dir = envs
        .iter()
        .find(|(name, _)| name == "NABLA_DATA_DIR")
        .expect("the child must learn where the projection lives");
    assert_eq!(data_dir.1, "/data");
    assert!(
        !envs
            .iter()
            .any(|(name, _)| name.to_uppercase().contains("PERMISSION")),
        "the mode itself must never travel in the environment: {envs:?}"
    );
}

// S7: the configured provider and model reach the child process, in the
// exact flag order pi expects. Asserted on the child's own argv, not on the
// builder, so a broken pipe of the setting would show up here.
#[cfg(unix)]
#[test]
fn spawn_forwards_the_configured_provider_and_model() {
    let scratch = Scratch::new("provider_args");
    let attempts = scratch.path("attempts");
    let marker = scratch.path("marker");
    let script = write_script(&scratch, "fake-pi.sh", &attempts, &marker, FAKE_PI);
    let collected = Arc::new(Collected::default());
    let manager = ProcessManager::with_timeouts(collected.sink(), test_timeouts());

    let report = manager
        .spawn(
            "s1",
            script.to_str().unwrap(),
            &scratch.path("s1.jsonl"),
            SessionModel {
                provider: "nan",
                model: "glm5.3",
                thinking: Some("high"),
            },
            &scratch.dir,
        )
        .expect("spawn");
    assert_eq!(
        report.outcome,
        StartupOutcome::Ready,
        "stderr: {:?}",
        report.stderr_tail
    );

    let args = recorded_args(&scratch, "fake-pi.sh");
    let provider_at = args.iter().position(|arg| arg == "--provider");
    let model_at = args.iter().position(|arg| arg == "--model");
    assert_eq!(
        provider_at
            .and_then(|at| args.get(at + 1))
            .map(String::as_str),
        Some("nan"),
        "the child must receive --provider nan, got {args:?}"
    );
    assert_eq!(
        model_at.and_then(|at| args.get(at + 1)).map(String::as_str),
        Some("glm5.3"),
        "the child must receive --model glm5.3, got {args:?}"
    );
    let session_at = args
        .iter()
        .position(|arg| arg == "--session")
        .expect("--session");
    assert!(
        session_at < provider_at.unwrap_or(0) && provider_at.unwrap() < model_at.unwrap(),
        "flags follow --session in provider-then-model order: {args:?}"
    );
    // S2 of `composer-inputs.md`: the persisted effort rides along, so a NEW
    // session starts where the effort selector was left.
    let thinking_at = args.iter().position(|arg| arg == "--thinking");
    assert_eq!(
        thinking_at
            .and_then(|at| args.get(at + 1))
            .map(String::as_str),
        Some("high"),
        "the child must receive --thinking high, got {args:?}"
    );
    manager.stop_all();
}

// S1/S5: the child never inherits the host environment wholesale.
#[test]
fn env_allowlist_forwards_only_engine_variables() {
    let vars: Vec<(String, String)> = vec![
        ("PATH", "/usr/bin:/bin"),
        ("HOME", "/home/user"),
        ("NODE_PATH", "/node/modules"),
        ("PI_CODING_AGENT_DIR", "/home/user/.omp/agent"),
        ("PI_SESSION_FILE", "must-not-leak"),
        ("ANTHROPIC_API_KEY", "anthropic-token"),
        ("GOOGLE_CLOUD_PROJECT", "project"),
        ("OPENAI_API_KEY", "openai-token"),
        ("AWS_SECRET_ACCESS_KEY", "must-not-leak"),
        ("SECRET_TOKEN", "must-not-leak"),
        ("RANDOM_THING", "must-not-leak"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();

    let kept = forwarded_env(vars);
    let names: Vec<&str> = kept.iter().map(|(k, _)| k.as_str()).collect();
    assert!(names.contains(&"PATH"));
    assert!(names.contains(&"HOME"));
    assert!(names.contains(&"NODE_PATH"));
    // The user's agent dir must travel with the child, or it reads another
    // pi's configuration (the MCP list came back empty without it).
    assert!(names.contains(&"PI_CODING_AGENT_DIR"));
    // But never our own session identity: the child must not inherit it.
    assert!(!names.contains(&"PI_SESSION_FILE"));
    assert!(names.contains(&"ANTHROPIC_API_KEY"));
    assert!(names.contains(&"GOOGLE_CLOUD_PROJECT"));
    assert!(names.contains(&"OPENAI_API_KEY"));
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with("AWS_") || n.contains("SECRET") || n.starts_with("RANDOM_")),
        "allowlist leaked a non-engine variable: {names:?}"
    );
    // Values are forwarded untouched.
    let path = kept.iter().find(|(k, _)| k == "PATH").expect("PATH");
    assert_eq!(path.1, "/usr/bin:/bin");
}

// S5: the Windows kill targets the whole tree, not just the child (the
// defect the Stark reference has, and the opposite of libc's Unix-only kill).
#[test]
fn windows_kill_command_targets_the_process_tree() {
    assert_eq!(
        kill_tree_args(4242, false),
        vec!["/T".to_string(), "/PID".to_string(), "4242".to_string()]
    );
    assert_eq!(
        kill_tree_args(4242, true),
        vec![
            "/T".to_string(),
            "/F".to_string(),
            "/PID".to_string(),
            "4242".to_string()
        ]
    );
}

// Attribution: the pi child names its Nabla session in the environment so the
// MCP registration header (`X-Nabla-Session: ${NABLA_SESSION_ID}`) resolves to it.
#[test]
fn build_command_names_the_session_for_mcp_attribution() {
    let command = build_command(
        "pi",
        Path::new("/tmp/1.jsonl"),
        SessionModel {
            provider: "nan",
            model: "m",
            thinking: None,
        },
        Path::new("/tmp"),
        SpawnLayout {
            session_id: Some("42"),
            ..SpawnLayout::default()
        },
    );
    let envs: Vec<(String, String)> = command
        .get_envs()
        .map(|(name, value)| {
            (
                name.to_string_lossy().to_string(),
                value
                    .map(|value| value.to_string_lossy().to_string())
                    .unwrap_or_default(),
            )
        })
        .collect();
    let session = envs
        .iter()
        .find(|(name, _)| name == "NABLA_SESSION_ID")
        .expect("the child must carry its session id");
    assert_eq!(session.1, "42");
}
