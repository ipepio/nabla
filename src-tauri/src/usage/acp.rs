use super::parsers::{claude_windows, parse_antigravity_quota_response};
use super::{ACP_USAGE_TIMEOUT, ProviderQuotaSnapshot, unavailable};
use serde_json::Value;
use std::time::Duration;

// Control message only, never a user prompt. Claude owns authentication and
// refresh. skip_behaviors avoids scanning the user's unrelated CLI history.
const CLAUDE_USAGE: &str = r#"{"type":"control_request","request_id":"nabla-usage","request":{"subtype":"get_usage","skip_behaviors":true}}
"#;

pub(super) fn parse_claude_control(stdout: &str) -> Option<ProviderQuotaSnapshot> {
    let data = stdout.lines().find_map(|line| {
        let mut frame: Value = serde_json::from_str(line).ok()?;
        let reply = &frame["response"];
        (frame["type"] == "control_response"
            && reply["request_id"] == "nabla-usage"
            && reply["subtype"] == "success")
            .then(|| frame["response"]["response"].take())
    })?;
    let mut snap = unavailable(
        "acp:claude-code",
        "Claude Code",
        "Claude Code did not report plan limits. Check your ACP sign-in and subscription.",
    );
    snap.plan = data["subscription_type"].as_str().map(str::to_owned);
    if data["rate_limits_available"] == true {
        snap.windows = claude_windows(&data["rate_limits"]);
        if !snap.windows.is_empty() {
            snap.status = "ok".into();
            snap.error = None;
        }
    }
    Some(snap)
}

/// Resolve both probes through the built-in ACP catalog. Never forward custom
/// agent arguments or run an arbitrary adapter as a quota command.
pub(super) async fn acp_quota(
    agent: Option<&crate::acp::catalog::AcpAgentStatus>,
) -> Option<ProviderQuotaSnapshot> {
    let agent = agent.filter(|a| a.enabled && a.installed && !a.custom)?;
    let claude = match agent.id.as_str() {
        "claude-code" => true,
        "antigravity" => false,
        _ => return None,
    };
    let mut cmd = std::process::Command::new(&agent.login_command);
    if claude {
        cmd.args([
            "-p",
            "--safe-mode",
            "--no-session-persistence",
            "--strict-mcp-config",
            "--tools",
            "",
            "--verbose",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
        ])
        .stdin(std::process::Stdio::piped());
    } else {
        cmd.args(["usage", "--json"])
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
            .stdin(std::process::Stdio::null());
    }
    let stdout_opt = tokio::task::spawn_blocking(move || -> Option<String> {
        use std::io::Write;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW during background polling.
        }
        cmd.current_dir(std::env::temp_dir())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().ok()?;
        if let Some(mut stdin) = child.stdin.take()
            && stdin.write_all(CLAUDE_USAGE.as_bytes()).is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let stdout = child.stdout.take();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::Read;
            let mut buf = Vec::new();
            if let Some(pipe) = stdout
                && pipe.take(256 * 1024).read_to_end(&mut buf).is_ok()
            {
                let _ = tx.send(buf);
            }
        });
        let deadline = std::time::Instant::now() + ACP_USAGE_TIMEOUT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return None,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(40));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        // A subprocess may have inherited the pipe. It cannot stall the snapshot.
        let bytes = rx
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .ok()?;
        String::from_utf8(bytes).ok()
    })
    .await
    .ok()
    .flatten();

    let parsed = stdout_opt.as_deref().and_then(if claude {
        parse_claude_control
    } else {
        parse_antigravity_quota_response
    });
    Some(parsed.unwrap_or_else(|| unavailable(&agent.runtime, &agent.name, if claude {
        "Could not read Claude Code usage. Check your ACP login and update Claude Code for get_usage support."
    } else {
        "Could not read `agy usage --json`. Check the Antigravity ACP login and CLI version."
    })))
}
