use super::argument;
use super::host::AgentPaths;
use super::{error, tool_result};
use serde_json::{Value, json};

// ── active session context (`session_context`) ─────────────────────────────

pub(super) fn session_context_result(
    driver: &dyn AgentPaths,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(path) = driver.active_session_path(session) else {
        return tool_result(id, "no active Nabla session transcript is available", false);
    };
    let mut turns = crate::acp::transcript::read_session_messages(&path);
    let total = turns.len();
    if let Some(q) = argument(arguments, "query") {
        let needle = q.to_ascii_lowercase();
        turns.retain(|t| t.text.to_ascii_lowercase().contains(&needle));
    }
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n.clamp(1, 100) as usize)
        .unwrap_or(20);
    let from_start = arguments
        .get("fromStart")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let slice: Vec<_> = if turns.len() <= limit {
        turns
    } else if from_start {
        turns.into_iter().take(limit).collect()
    } else {
        let skip = turns.len() - limit;
        turns.into_iter().skip(skip).collect()
    };
    let payload = json!({
        "totalTurns": total,
        "returned": slice.len(),
        "turns": slice,
    });
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    tool_result(id, &text, false)
}

// ── subagent delegation over MCP (`subagent_list` / `subagent_run`) ────────

pub(super) fn delegation_config(
    driver: &dyn AgentPaths,
    session: Option<&str>,
) -> Result<crate::agents::AgentsConfig, String> {
    let dir = driver.data_dir().ok_or("Missing subagent configuration")?;
    let path = session
        .and_then(|id| driver.delegation_path(id))
        .ok_or("Subagent delegation requires an indexed parent chat")?;
    crate::agents::session::effective(&dir, &path)
}

pub(super) fn subagent_list_result(
    driver: &dyn AgentPaths,
    session: Option<&str>,
    id: &Value,
) -> Value {
    let config = match delegation_config(driver, session) {
        Ok(cfg) => cfg,
        Err(err) => return tool_result(id, &format!("failed to load agents config: {err}"), true),
    };
    if !config.delegation_active() {
        return tool_result(id, "Subagent delegation is disabled for this chat.", false);
    }
    let rows: Vec<Value> = config
        .enabled_profiles()
        .map(|p| {
            json!({
                "name": p.name,
                "description": p.description,
                "model": p.model,
                "effort": p.effort,
                "tools": p.tools,
            })
        })
        .collect();
    let text = serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".to_string());
    tool_result(id, &text, false)
}

/// The MCP route launches a print-mode Pi rather than an in-process SDK child.
/// Validate concrete tool names, not CLI modifiers or recursively loaded MCPs.
fn child_options(
    cmd: &mut std::process::Command,
    profile: &crate::agents::AgentProfile,
    mode: &str,
) -> Result<(), &'static str> {
    let tools: Vec<_> = profile
        .tools
        .iter()
        .map(|name| name.trim())
        .filter(|name| match *name {
            "read" | "grep" | "find" | "ls" | "web_search" => true,
            "write" | "edit" => matches!(mode, "write" | "yolo"),
            // Print-mode children cannot obtain the confirmation write mode needs.
            "bash" | "powershell" => mode == "yolo",
            _ => false,
        })
        .collect();
    if tools.is_empty() {
        return Err("No subagent tools permitted for this profile.");
    }
    cmd.args([
        "--print",
        "--no-session",
        "--no-extensions",
        "--no-mcp",
        "--no-approve",
        "--tools",
    ])
    .arg(tools.join(","));
    if let Some(effort) = profile.effort.as_deref() {
        let level =
            crate::settings::parse_thinking_level(effort).ok_or("Invalid subagent effort")?;
        cmd.args(["--thinking", level]);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn print_child_uses_profile_effort_and_only_noninteractive_tools_for_the_current_mode() {
    let profile = crate::agents::AgentProfile {
        effort: Some("high".into()),
        tools: ["read", "edit", "bash", "run_agent", "mcp__test__tool"]
            .map(str::to_owned)
            .to_vec(),
        ..Default::default()
    };
    for (mode, expected) in [
        ("read", "read"),
        ("write", "read,edit"),
        ("yolo", "read,edit,bash"),
    ] {
        let mut cmd = std::process::Command::new("inert");
        child_options(&mut cmd, &profile, mode).unwrap();
        let args = cmd
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        assert!(args.windows(2).any(|a| a == ["--tools", expected]));
        assert!(args.windows(2).any(|a| a == ["--thinking", "high"]));
        assert!(args.contains(&"--no-mcp"));
    }
}

pub(super) fn subagent_run_result(
    driver: &dyn AgentPaths,
    session: Option<&str>,
    id: &Value,
    arguments: &Value,
) -> Value {
    let Some(data_dir) = driver.data_dir() else {
        return tool_result(id, "subagent configuration is unavailable", true);
    };
    let Some(agent_name) = argument(arguments, "agent") else {
        return error(id, -32602, "subagent_run needs an `agent` argument");
    };
    let Some(task) = argument(arguments, "task") else {
        return error(id, -32602, "subagent_run needs a `task` argument");
    };
    let config = match delegation_config(driver, session) {
        Ok(cfg) => cfg,
        Err(err) => return tool_result(id, &format!("failed to load agents config: {err}"), true),
    };
    if !config.delegation_active() {
        return tool_result(id, "Subagent delegation is disabled for this chat.", true);
    }
    let Some(profile) = config
        .enabled_profiles()
        .find(|p| p.name.trim().to_lowercase() == agent_name.trim().to_lowercase())
        .cloned()
    else {
        let names: Vec<String> = config.enabled_profiles().map(|p| p.name.clone()).collect();
        return tool_result(
            id,
            &format!(
                "unknown or disabled subagent `{agent_name}`. Enabled profiles: {}",
                names.join(", ")
            ),
            true,
        );
    };

    let resolved = crate::pi_runtime::resolve_pi("pi");
    let mut cmd = std::process::Command::new(&resolved.program);
    cmd.args(&resolved.prefix_args);
    if let Some(ref node_path) = resolved.node_path {
        cmd.env("NODE_PATH", node_path);
    }
    if let Some(agent_dir) = crate::pi_runtime::agent_dir() {
        cmd.env("PI_CODING_AGENT_DIR", agent_dir);
    }
    let mode = driver
        .config_dir()
        .and_then(|root| crate::commands::effective_permission_mode(&root, &data_dir).ok());
    let Some(mode) = mode else {
        return tool_result(id, "Cannot confirm the current permission mode.", true);
    };
    if let Err(reason) = child_options(&mut cmd, &profile, &mode) {
        return tool_result(id, reason, true);
    }
    if !profile.instructions.trim().is_empty() {
        cmd.arg("--system-prompt").arg(&profile.instructions);
    }
    if let Some(model) = profile
        .model
        .as_deref()
        .or(config.model_default.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        cmd.arg("--model").arg(model);
    }
    if let Some(cwd) = argument(arguments, "cwd") {
        let path = std::path::Path::new(cwd);
        if path.is_dir() {
            cmd.current_dir(path);
        }
    }
    cmd.arg("--").arg(task);
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    const SUBAGENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);
    const SUBAGENT_MAX_BYTES: usize = 512 * 1024;
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) => {
            return tool_result(
                id,
                &format!("failed to spawn subagent `{}`: {err}", profile.name),
                true,
            );
        }
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe {
            let _ = p.take(SUBAGENT_MAX_BYTES as u64).read_to_end(&mut buf);
        }
        buf
    });
    let stderr_reader = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe {
            let _ = p.take(SUBAGENT_MAX_BYTES as u64).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = std::time::Instant::now() + SUBAGENT_TIMEOUT;
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    #[cfg(unix)]
                    {
                        let pgid = child.id() as libc::pid_t;
                        if pgid > 0 {
                            unsafe {
                                libc::killpg(pgid, libc::SIGKILL);
                            }
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(format!(
                        "subagent `{}` timed out after {}s",
                        profile.name,
                        SUBAGENT_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(format!("subagent `{}` wait failed: {err}", profile.name));
            }
        }
    };

    let out_bytes = stdout_reader.join().unwrap_or_default();
    let err_bytes = stderr_reader.join().unwrap_or_default();
    match exit_status {
        Ok(status) => {
            let stdout = String::from_utf8_lossy(&out_bytes).trim().to_string();
            let stderr = String::from_utf8_lossy(&err_bytes).trim().to_string();
            if status.success() {
                let body = if stdout.is_empty() {
                    "(subagent completed with empty output)".to_string()
                } else {
                    stdout
                };
                tool_result(id, &body, false)
            } else {
                let msg = if stderr.is_empty() { stdout } else { stderr };
                tool_result(
                    id,
                    &format!(
                        "subagent `{}` failed (exit {:?}): {msg}",
                        profile.name,
                        status.code()
                    ),
                    true,
                )
            }
        }
        Err(msg) => tool_result(id, &msg, true),
    }
}
