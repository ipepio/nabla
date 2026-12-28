use super::{STDIO_BRIDGE_FLAG, STDIO_BRIDGE_TOKEN_ENV, STDIO_BRIDGE_URL_ENV, error};
use serde_json::Value;
use std::time::Duration;

/// Command + arguments used by ACP agents that speak stdio MCP to reach Nabla's
/// local HTTP MCP endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdioBridgeInvocation {
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
}

const MCP_STDIO_BRIDGE_MJS: &str = r#"import { createInterface } from "node:readline";

const url = process.env.NABLA_MCP_URL;
const token = process.env.NABLA_MCP_TOKEN;
if (!url || !token) {
  process.stderr.write("nabla mcp-stdio-bridge: missing NABLA_MCP_URL or NABLA_MCP_TOKEN\n");
  process.exit(1);
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });

async function forward(trimmed) {
  try {
    const resp = await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
        Authorization: `Bearer ${token}`,
        ...(process.env.NABLA_SESSION_ID ? { "X-Nabla-Session": process.env.NABLA_SESSION_ID } : {}),
      },
      body: trimmed,
      signal: AbortSignal.timeout(300_000),
    });
    const body = await resp.text();
    if (resp.status === 202 || body.trim() === "") return;
    let compact;
    try {
      compact = JSON.stringify(JSON.parse(body));
    } catch {
      compact = body.trim().replace(/\r?\n/g, " ");
    }
    process.stdout.write(`${compact}\n`);
  } catch (err) {
    try {
      const req = JSON.parse(trimmed);
      if (req && req.id !== undefined && req.id !== null) {
        const frame = JSON.stringify({
          jsonrpc: "2.0",
          id: req.id,
          error: {
            code: -32000,
            message: `nabla mcp bridge request failed: ${err instanceof Error ? err.message : String(err)}`,
          },
        });
        process.stdout.write(`${frame}\n`);
      }
    } catch {
      // Ignore malformed non-JSON lines.
    }
  }
}

let queue = Promise.resolve();
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  queue = queue.then(() => forward(trimmed));
});
rl.on("close", () => {
  queue.finally(() => process.exit(0));
});
"#;

fn materialize_node_stdio_bridge_script() -> Option<std::path::PathBuf> {
    let dir = crate::pi_runtime::agent_dir()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    let target = dir.join("nabla-mcp-stdio-bridge.mjs");
    if let Ok(existing) = std::fs::read_to_string(&target)
        && existing == MCP_STDIO_BRIDGE_MJS
    {
        return Some(target);
    }
    let tmp = dir.join(format!("nabla-mcp-stdio-bridge.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, MCP_STDIO_BRIDGE_MJS).is_err() {
        return None;
    }
    if std::fs::rename(&tmp, &target).is_err() {
        let _ = std::fs::remove_file(&tmp);
        // Another thread/process may have landed the file concurrently.
        if let Ok(existing) = std::fs::read_to_string(&target)
            && existing == MCP_STDIO_BRIDGE_MJS
        {
            return Some(target);
        }
        return None;
    }
    Some(target)
}

/// Resolves the lightest stdio MCP bridge command available: prefers a tiny
/// Node.js ESM bridge script (avoiding re-spawning the full desktop binary per
/// ACP session) and falls back to `current_exe --mcp-stdio-bridge`.
pub fn resolve_stdio_bridge_invocation() -> Option<StdioBridgeInvocation> {
    if let Some(node) = crate::pi_runtime::resolve_node()
        && let Some(script) = materialize_node_stdio_bridge_script()
    {
        return Some(StdioBridgeInvocation {
            program: node,
            args: vec![script.to_string_lossy().to_string()],
        });
    }
    std::env::current_exe()
        .ok()
        .map(|exe| StdioBridgeInvocation {
            program: exe,
            args: vec![STDIO_BRIDGE_FLAG.to_string()],
        })
}

/// Headless stdio-to-HTTP MCP bridge (`nabla --mcp-stdio-bridge`).
///
/// Reads newline-delimited JSON-RPC 2.0 frames from stdin, forwards each one
/// to the parent Nabla process's local `127.0.0.1` MCP HTTP endpoint using
/// `NABLA_MCP_URL` and `NABLA_MCP_TOKEN`, and writes non-empty responses back
/// to stdout. Allows ACP CLIs that only support stdio MCP servers to drive all
/// built-in `nabla-browser` tools with zero external dependencies.
pub fn run_stdio_bridge() -> i32 {
    use std::io::{BufRead, Write};

    let Ok(url) = std::env::var(STDIO_BRIDGE_URL_ENV) else {
        eprintln!("nabla mcp-stdio-bridge: missing {STDIO_BRIDGE_URL_ENV}");
        return 1;
    };
    let Ok(token) = std::env::var(STDIO_BRIDGE_TOKEN_ENV) else {
        eprintln!("nabla mcp-stdio-bridge: missing {STDIO_BRIDGE_TOKEN_ENV}");
        return 1;
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("nabla mcp-stdio-bridge: failed to initialize tokio runtime");
        return 1;
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
    else {
        eprintln!("nabla mcp-stdio-bridge: failed to build HTTP client");
        return 1;
    };

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let outcome = runtime.block_on(async {
            let mut request = client
                .post(&url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .header(
                    reqwest::header::ACCEPT,
                    "application/json, text/event-stream",
                )
                .header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
            if let Ok(origin) = std::env::var("NABLA_SESSION_ID") {
                request = request.header("X-Nabla-Session", origin);
            }
            request.body(trimmed.to_string())
                .send()
                .await
        });
        match outcome {
            Ok(resp) => {
                let status = resp.status();
                let body = runtime.block_on(resp.text()).unwrap_or_default();
                if status == reqwest::StatusCode::ACCEPTED || body.trim().is_empty() {
                    continue;
                }
                let compact = serde_json::from_str::<Value>(&body)
                    .and_then(|v| serde_json::to_string(&v))
                    .unwrap_or_else(|_| body.trim().replace('\n', " "));
                if writeln!(out, "{compact}").is_err() || out.flush().is_err() {
                    break;
                }
            }
            Err(err) => {
                if let Ok(req) = serde_json::from_str::<Value>(trimmed)
                    && let Some(id) = req.get("id").filter(|id| !id.is_null())
                {
                    let err_frame = error(
                        id,
                        -32000,
                        &format!("nabla mcp bridge request failed: {err}"),
                    );
                    if writeln!(out, "{err_frame}").is_err() || out.flush().is_err() {
                        break;
                    }
                }
            }
        }
    }
    0
}
