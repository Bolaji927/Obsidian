//! MCP over HTTP at `/api/mcp`, so Claude (or any MCP client) adds and edits work items on the
//! server's data, from any computer that reaches it:
//!
//! ```text
//! claude mcp add --transport http openboard https://openboard.<tailnet>.ts.net/api/mcp \
//!     --header "Authorization: Bearer <token>"
//! ```
//!
//! The same tools as `openboard mcp` (the core's `agent.rs`), with the same names people see
//! (`WEB-12`, lane names), answered as JSON (MCP's Streamable HTTP transport, no server-sent
//! stream). An app token (or the access token) guards it like the rest of the API. Every open page and desktop app
//! shows a change within a second.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::AppState;

/// The tools that only read; any other call may have changed something.
const READS: &[&str] = &[
    "list_projects",
    "list_tasks",
    "get_task",
    "search_tasks",
    "list_templates",
    "export_markdown",
    "export_calendar",
    "export_event",
    "get_today",
    "weekly_review",
    "get_calendar",
    "list_time",
    "export_timesheet",
];

fn writes(message: &Value) -> bool {
    message.get("method").and_then(Value::as_str) == Some("tools/call")
        && !READS.contains(&message.pointer("/params/name").and_then(Value::as_str).unwrap_or(""))
}

/// A web page on another site can't use the server through your browser (DNS rebinding): requests
/// that carry an Origin must come from the server's own address.
fn foreign_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return false };
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    origin.split_once("://").map(|(_, rest)| rest.trim_end_matches('/')) != Some(host)
}

pub async fn post(State(state): State<AppState>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if foreign_origin(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": "Requests from other sites aren't allowed." })))
            .into_response();
    }
    let messages = match &body {
        Value::Array(batch) => batch.clone(),
        single => vec![single.clone()],
    };
    let changed = messages.iter().any(writes);
    let store = state.store.clone();
    let replies = tokio::task::spawn_blocking(move || {
        messages.iter().filter_map(|message| openboard_core::agent::handle_mcp(&store, message)).collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    if changed {
        state.changed();
    }
    match (body.is_array(), replies.len()) {
        // Only notifications: nothing to answer.
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => Json(replies.into_iter().next().unwrap()).into_response(),
        (true, _) => Json(Value::Array(replies)).into_response(),
    }
}

/// No stream of messages from the server: every answer comes with its request.
pub async fn get() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tool_calls_that_write_count_as_changes() {
        let call = |name: &str| json!({ "method": "tools/call", "params": { "name": name } });
        assert!(writes(&call("create_task")));
        assert!(writes(&call("create_module")));
        assert!(!writes(&call("list_tasks")));
        assert!(!writes(&json!({ "method": "tools/list" })));
    }

    #[test]
    fn other_sites_are_turned_away() {
        let headers = |origin: Option<&str>| {
            let mut map = HeaderMap::new();
            map.insert(header::HOST, "openboard.tail1.ts.net".parse().unwrap());
            if let Some(origin) = origin {
                map.insert(header::ORIGIN, origin.parse().unwrap());
            }
            map
        };
        assert!(!foreign_origin(&headers(None)));
        assert!(!foreign_origin(&headers(Some("https://openboard.tail1.ts.net"))));
        assert!(foreign_origin(&headers(Some("https://evil.example"))));
    }
}
