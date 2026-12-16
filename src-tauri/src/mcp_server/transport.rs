use super::host::ToolHost;
use super::{Endpoint, dispatch};
use crate::websearch::SearchGateway;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::Arc;

// ── the HTTP binding ───────────────────────────────────────────────────────

/// A token for this run: 32 random bytes, hex. `/dev/urandom`-grade entropy
/// through `getrandom`, with a clock fallback so a broken platform never leaves
/// the endpoint open without one.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        bytes[..16].copy_from_slice(&nanos.to_le_bytes());
        bytes[16..24].copy_from_slice(&(std::process::id() as u128).to_le_bytes()[..8]);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The HTTP side needs `axum`/`tokio`; the pieces above are pure. Kept in one
/// file because the binding is thin and splitting it would hide that.
pub fn start(
    driver: Arc<dyn ToolHost>,
    search: Arc<dyn SearchGateway>,
    token: String,
) -> Result<Endpoint, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|error| error.to_string())?;
    let port = listener
        .local_addr()
        .map_err(|error| error.to_string())?
        .port();
    let endpoint = Endpoint {
        url: format!("http://127.0.0.1:{port}/mcp"),
        token,
    };
    serve(listener, driver, search, endpoint.token.clone())?;
    Ok(endpoint)
}

/// What one request needs to be answered: the driver, the search gateway, this
/// run's token, and the session id MCP clients expect to see echoed after the
/// handshake.
struct ServerState {
    driver: Arc<dyn ToolHost>,
    search: Arc<dyn SearchGateway>,
    token: String,
    session_id: String,
}

/// Binds the endpoint and serves it on its own thread.
///
/// A dedicated runtime instead of Tauri's: the server must not borrow the runtime
/// that spawns pi, so a slow request can never hold up the IPC thread, and the
/// endpoint's life is the process's.
fn serve(
    listener: TcpListener,
    driver: Arc<dyn ToolHost>,
    search: Arc<dyn SearchGateway>,
    token: String,
) -> Result<(), String> {
    listener
        .set_nonblocking(true)
        .map_err(|error| error.to_string())?;
    let session_id = format!("nabla-{}", &token[..16.min(token.len())]);
    let state = Arc::new(ServerState {
        driver,
        search,
        token,
        session_id,
    });

    std::thread::Builder::new()
        .name("nabla-mcp".to_string())
        .spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                    return;
                };
                // Only `/mcp`: anything else on this port is not a protocol we
                // speak, and the router answers 404 without a handler.
                let router = Router::new()
                    .route("/mcp", post(handle_post).delete(handle_delete))
                    .with_state(state);
                let _ = axum::serve(listener, router).await;
            });
        })
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// One JSON-RPC message in, one answer out. Notifications answer `202` with no
/// body, which is what the spec asks for and what a client waits on.
async fn handle_post(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    body: String,
) -> Response {
    if !authorized(&headers, &query, &state.token) {
        return json_response(
            StatusCode::UNAUTHORIZED,
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32001, "message": "missing or wrong token" },
            }),
            &state,
        );
    }

    let Ok(parsed) = serde_json::from_str::<Value>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": "body is not JSON" },
            }),
            &state,
        );
    };

    let state_for_blocking = Arc::clone(&state);
    let dispatched = tokio::task::spawn_blocking(move || match &parsed {
        // A batch answers with the batch of its non-notification messages, and
        // with nothing at all when every one of them was a notification.
        Value::Array(messages) => {
            let answers: Vec<Value> = messages
                .iter()
                .filter_map(|message| {
                    dispatch(
                        state_for_blocking.driver.as_ref(),
                        state_for_blocking.search.as_ref(),
                        message,
                    )
                })
                .collect();
            if answers.is_empty() {
                None
            } else {
                Some(Value::Array(answers))
            }
        }
        message => dispatch(
            state_for_blocking.driver.as_ref(),
            state_for_blocking.search.as_ref(),
            message,
        ),
    })
    .await;

    match dispatched {
        Ok(Some(answer)) => json_response(StatusCode::OK, &answer, &state),
        Ok(None) => accepted(&state),
        Err(err) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32603, "message": format!("dispatch task failed: {err}") },
            }),
            &state,
        ),
    }
}

#[derive(serde::Deserialize)]
struct TokenQuery {
    token: Option<String>,
}

/// The token, from the header a client would normally send or from the query a
/// url-only registration can carry. Compared without an early exit so the answer
/// time says nothing about how much of the token was right.
fn authorized(headers: &HeaderMap, query: &TokenQuery, token: &str) -> bool {
    if let Some(given) = query.token.as_deref()
        && same(given.as_bytes(), token.as_bytes())
    {
        return true;
    }
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|given| same(given.trim().as_bytes(), token.as_bytes()))
}

fn same(given: &[u8], expected: &[u8]) -> bool {
    if given.len() != expected.len() {
        return false;
    }
    given
        .iter()
        .zip(expected)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

fn json_response(status: StatusCode, body: &Value, state: &ServerState) -> Response {
    let mut response = (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        body.to_string(),
    )
        .into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&state.session_id) {
        response
            .headers_mut()
            .insert(header::HeaderName::from_static("mcp-session-id"), value);
    }
    response
}

fn accepted(state: &ServerState) -> Response {
    let mut response = StatusCode::ACCEPTED.into_response();
    if let Ok(value) = axum::http::HeaderValue::from_str(&state.session_id) {
        response
            .headers_mut()
            .insert(header::HeaderName::from_static("mcp-session-id"), value);
    }
    response
}

/// MCP Streamable HTTP session termination (`DELETE /mcp`).
async fn handle_delete(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !authorized(&headers, &query, &state.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}
