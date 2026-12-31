use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use zql_core::codec::{CursorDirection, TableCursorCodec, TableCursorPayload};
use zql_core::{
    CellRowSource, CellValue, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode,
    ExecutionGuard, McpAccessLevel, PASSWORD_MASK, SchemaObjectKind, ScriptEofAction,
    ScriptTransactionMode, SshAuthMode, SshTunnelConfig, StatementKind, TableFilterRule,
    TableQuery, TableSortRule, ZqlError, ZqlResult,
};
use zql_dialects::{SqlClassifier, SqlSplitter};
use zql_engine::{
    QueryExportRequest, SqlExecuteRequest, SqlPageRequest, TableDataRequest, TestConnectionRequest,
};
use zql_store::{McpAgentRecord, McpSettings, NewAuditEvent, SqlFileExecutionRecord};

use crate::api::{
    BackgroundScriptSpec, ensure_connection_idle_for_change, parse_export_format,
    spawn_background_script,
};
use crate::auth::{InflightMcpCall, ServerState, extract_bearer_token};
use crate::i18n::mcp::{
    McpMsg, format_agent_conn_level_insufficient, format_agent_conn_mgmt_denied,
    format_agent_conn_unauthorized, format_agent_prod_denied, format_agent_script_cancel_denied,
    format_agent_script_query_denied, format_create_prod_confirm_required,
    format_delete_confirm_mismatch, format_export_size_exceeded, format_invalid_browse_filters,
    format_invalid_browse_sorts, format_invalid_environment, format_invalid_eof_action,
    format_invalid_object_key, format_invalid_transaction_mode, format_mcp_unsupported_method,
    format_missing_required_int, format_missing_required_str, format_origin_not_allowed,
    format_sql_too_long, format_truncation_cells_and_max_cells,
    format_truncation_cells_and_max_text_chars, format_truncation_max_cell_chars,
    format_truncation_max_cells, format_truncation_max_text_chars,
    format_truncation_row_exceeds_max_cells, format_truncation_row_exceeds_max_text_chars,
    format_unknown_tool, format_unsupported_db_type, format_unsupported_driver_mode,
    format_unsupported_object_kind, format_update_prod_confirm_required,
};
use crate::lifecycle::SERVER_VERSION;
use crate::security::append_audit_with_context;

pub const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const MCP_SESSION_HEADER: &str = "mcp-session-id";
const MCP_EXPORT_MAX_ROWS: usize = 100_000;

pub fn mcp_router() -> Router<ServerState> {
    Router::new().route(
        "/mcp",
        post(handle_mcp_post)
            .get(handle_mcp_get)
            .delete(handle_mcp_delete),
    )
}

struct ParsedJsonRpcRequest {
    id: Option<Value>,
    method: String,
    params: Value,
}

fn parse_jsonrpc_request(body: &[u8]) -> Result<ParsedJsonRpcRequest, Response> {
    let raw: Value = serde_json::from_slice(body).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            Json(jsonrpc_error(
                Value::Null,
                -32700,
                McpMsg::JsonRpcParseError.text(),
            )),
        )
            .into_response()
    })?;
    let Some(obj) = raw.as_object() else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(jsonrpc_error(
                Value::Null,
                -32600,
                McpMsg::JsonRpcInvalidRequest.text(),
            )),
        )
            .into_response());
    };
    let id_for_err = obj
        .get("id")
        .filter(|v| matches!(v, Value::Null | Value::String(_) | Value::Number(_)))
        .cloned()
        .unwrap_or(Value::Null);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(jsonrpc_error(
                id_for_err,
                -32600,
                McpMsg::JsonRpcInvalidVersion.text(),
            )),
        )
            .into_response());
    }
    let id = match obj.get("id") {
        None => None,
        Some(v @ (Value::Null | Value::String(_) | Value::Number(_))) => Some(v.clone()),
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(jsonrpc_error(
                    Value::Null,
                    -32600,
                    McpMsg::JsonRpcInvalidRequest.text(),
                )),
            )
                .into_response());
        }
    };
    let Some(method) = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(jsonrpc_error(
                id.unwrap_or(Value::Null),
                -32600,
                McpMsg::JsonRpcInvalidRequest.text(),
            )),
        )
            .into_response());
    };
    let params = match obj.get("params") {
        None | Some(Value::Null) => Value::Null,
        Some(v @ (Value::Object(_) | Value::Array(_))) => v.clone(),
        Some(_) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(jsonrpc_error(
                    id.unwrap_or(Value::Null),
                    -32600,
                    McpMsg::JsonRpcInvalidRequest.text(),
                )),
            )
                .into_response());
        }
    };
    Ok(ParsedJsonRpcRequest {
        id,
        method: method.to_string(),
        params,
    })
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

#[derive(Serialize)]
struct JsonRpcOkRef<'a, T: Serialize> {
    jsonrpc: &'static str,
    id: &'a Value,
    result: T,
}

#[derive(Serialize)]
struct McpTextContentRef<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct McpToolCallSuccessRef<'a> {
    content: [McpTextContentRef<'a>; 1],
    structured_content: &'a RawValue,
    is_error: bool,
}

static MCP_TOOLS_LIST_RESULT_CACHE: OnceLock<Box<RawValue>> = OnceLock::new();

fn cached_mcp_tools_list_result() -> &'static RawValue {
    MCP_TOOLS_LIST_RESULT_CACHE
        .get_or_init(|| {
            let payload = serde_json::to_string(&json!({ "tools": mcp_tool_definitions() }))
                .expect("MCP tool definitions must serialize cleanly");
            RawValue::from_string(payload).expect("serialized MCP tools list must be valid JSON")
        })
        .as_ref()
}

fn serialize_mcp_tool_success(rpc_id: &Value, structured: &Value) -> Response {
    let raw_json = serde_json::to_string(structured).unwrap_or_else(|_| "{}".into());
    let raw_value = RawValue::from_string(raw_json).unwrap_or_else(|_| {
        RawValue::from_string("{}".into()).expect("empty JSON object is valid")
    });
    let payload = McpToolCallSuccessRef {
        content: [McpTextContentRef {
            kind: "text",
            text: raw_value.get(),
        }],
        structured_content: raw_value.as_ref(),
        is_error: false,
    };
    (
        StatusCode::OK,
        Json(JsonRpcOkRef {
            jsonrpc: "2.0",
            id: rpc_id,
            result: payload,
        }),
    )
        .into_response()
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        },
    })
}

fn mcp_http_error(err: ZqlError) -> Response {
    let status = StatusCode::from_u16(err.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = json!({
        "code": err.code,
        "message": err.to_mcp_message(),
    });
    (status, Json(body)).into_response()
}

fn authenticate_mcp(
    state: &ServerState,
    headers: &HeaderMap,
) -> Result<(McpAgentRecord, McpSettings), ZqlError> {
    let (settings, allowed_origins) = state.get_mcp_config_cached()?;
    if !settings.enabled {
        return Err(ZqlError::new(
            503,
            ErrorCode::AccessDenied,
            McpMsg::ServiceDisabled.text(),
        ));
    }

    // Validate Origin header against cached mcp_allowed_origin when Origin is present
    if let Some(origin_raw) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        let origin = origin_raw.trim();
        if !allowed_origins
            .iter()
            .any(|a| a.eq_ignore_ascii_case(origin))
        {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                format_origin_not_allowed(origin),
            ));
        }
    }

    let api_key = extract_bearer_token(headers)
        .ok_or_else(|| ZqlError::new(401, ErrorCode::AuthRequired, McpMsg::MissingApiKey.text()))?;

    let agent = state
        .services
        .store
        .verify_mcp_agent_key(api_key)?
        .ok_or_else(|| {
            ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                McpMsg::InvalidApiKeyOrDisabled.text(),
            )
        })?;

    Ok((agent, settings))
}

/// Scope in-flight JSON-RPC cancellation keys to the authenticated MCP agent
/// and session. JSON-RPC request IDs are only unique within a client session,
/// so using the raw ID would let one agent cancel another agent's request.
fn inflight_key(agent_id: &str, session_id: Option<&str>, request_id: &Value) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        agent_id,
        session_id.unwrap_or("-").trim(),
        rpc_id_key(request_id)
    )
}

fn require_mcp_session<'a>(
    state: &ServerState,
    agent: &McpAgentRecord,
    settings: &McpSettings,
    session_hdr: &'a Option<String>,
) -> Result<&'a str, ZqlError> {
    let Some(sid) = session_hdr.as_deref() else {
        return Err(ZqlError::new(
            404,
            ErrorCode::SessionRequired,
            McpMsg::MissingSessionHeader.text(),
        ));
    };
    state
        .mcp_sessions
        .touch(sid, &agent.agent_id, settings.session_ttl_minutes)?;
    Ok(sid)
}

async fn handle_mcp_get(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let (agent, settings) = match authenticate_mcp(&state, &headers) {
        Ok(pair) => pair,
        Err(err) => return mcp_http_error(err),
    };
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !accept.to_ascii_lowercase().contains("text/event-stream") {
        let mut resp = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({
                "code": "METHOD_NOT_ALLOWED",
                "message": McpMsg::GetOnlySse.text(),
                "protocolVersion": MCP_PROTOCOL_VERSION,
            })),
        )
            .into_response();
        resp.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, POST, DELETE"));
        return resp;
    }

    let session_hdr = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
        return mcp_http_error(err);
    }

    let permit = match state.sse_permits.clone().try_acquire_owned() {
        Ok(p) => p,
        Err(_) => {
            return mcp_http_error(ZqlError::new(
                429,
                ErrorCode::AccessDenied,
                McpMsg::McpSseTooManyConnections.text(),
            ));
        }
    };

    let shutdown = state.shutdown_token.clone();
    let deadline = tokio::time::Instant::now() + state.sse_max_duration;
    let init_data = json!({
        "protocolVersion": MCP_PROTOCOL_VERSION,
        "agentId": agent.agent_id,
        "sessionId": session_hdr,
    })
    .to_string();

    let first = futures::stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("ready").data(init_data))
    });
    let rest = futures::stream::unfold(
        (shutdown, deadline, false, permit),
        |(shutdown, deadline, done, permit)| async move {
            if done {
                drop(permit);
                return None;
            }
            tokio::select! {
                _ = shutdown.cancelled() => {
                    drop(permit);
                    None
                }
                _ = tokio::time::sleep_until(deadline) => {
                    let ev = Event::default().event("timeout").data(
                        json!({"reason":"stream_timeout","reconnect":true}).to_string()
                    );
                    Some((Ok::<Event, Infallible>(ev), (shutdown, deadline, true, permit)))
                }
            }
        },
    );
    let stream = futures::StreamExt::chain(first, rest);
    Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keep-alive"),
        )
        .into_response()
}

async fn handle_mcp_delete(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let (agent, settings) = match authenticate_mcp(&state, &headers) {
        Ok(pair) => pair,
        Err(err) => return mcp_http_error(err),
    };
    let session_hdr = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let sid = match require_mcp_session(&state, &agent, &settings, &session_hdr) {
        Ok(sid) => sid,
        Err(err) => return mcp_http_error(err),
    };
    state.mcp_sessions.remove(sid);
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_mcp_post(
    State(state): State<ServerState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let (agent, settings) = match authenticate_mcp(&state, &headers) {
        Ok(pair) => pair,
        Err(err) => return mcp_http_error(err),
    };

    let req = match parse_jsonrpc_request(&body) {
        Ok(parsed) => parsed,
        Err(resp) => return resp,
    };

    let session_hdr = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    // Handle notifications (no `id` field per JSON-RPC 2.0 / MCP Streamable HTTP).
    if req.method == "notifications/initialized" {
        if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
            return mcp_http_error(err);
        }
        return StatusCode::ACCEPTED.into_response();
    }
    if req.method == "notifications/cancelled" {
        let sid = match require_mcp_session(&state, &agent, &settings, &session_hdr) {
            Ok(sid) => sid,
            Err(err) => return mcp_http_error(err),
        };
        if let Some(rid) = req.params.get("requestId") {
            let key = inflight_key(&agent.agent_id, Some(sid), rid);
            let entries = state
                .mcp_inflight
                .lock()
                .await
                .get(&key)
                .cloned()
                .unwrap_or_default();
            for entry in entries {
                entry.cancel.cancel();
                let _ = state
                    .services
                    .engine
                    .executions
                    .cancel(&entry.exec_id)
                    .await;
            }
        }
        return StatusCode::ACCEPTED.into_response();
    }

    // Any unknown notification (request without `id`) must be silently accepted (202, empty body)
    // instead of returning a JSON-RPC error response.
    if req.id.is_none() && req.method != "initialize" {
        if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
            return mcp_http_error(err);
        }
        return StatusCode::ACCEPTED.into_response();
    }

    let rpc_id = req.id.clone().unwrap_or(Value::Null);

    match req.method.as_str() {
        "initialize" => {
            let session = state
                .mcp_sessions
                .create_with_ttl(&agent.agent_id, settings.session_ttl_minutes);
            let result = json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {
                        "listChanged": false
                    }
                },
                "serverInfo": {
                    "name": "ZQL",
                    "version": SERVER_VERSION
                }
            });
            let mut resp = (StatusCode::OK, Json(jsonrpc_ok(rpc_id, result))).into_response();
            if let Ok(hv) = HeaderValue::from_str(&session.id) {
                resp.headers_mut().insert(MCP_SESSION_HEADER, hv);
            }
            resp
        }
        "ping" => {
            if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
                return mcp_http_error(err);
            }
            (StatusCode::OK, Json(jsonrpc_ok(rpc_id, json!({})))).into_response()
        }
        "tools/list" => {
            if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
                return mcp_http_error(err);
            }
            (
                StatusCode::OK,
                Json(JsonRpcOkRef {
                    jsonrpc: "2.0",
                    id: &rpc_id,
                    result: cached_mcp_tools_list_result(),
                }),
            )
                .into_response()
        }
        "tools/call" => {
            let sid = match require_mcp_session(&state, &agent, &settings, &session_hdr) {
                Ok(sid) => sid,
                Err(err) => return mcp_http_error(err),
            };

            let tool_name = req
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let req_key = inflight_key(&agent.agent_id, Some(sid), &rpc_id);
            let call_token = uuid::Uuid::new_v4();
            let exec_id = format!("{req_key}\u{1f}{call_token}");
            let cancel = CancellationToken::new();
            {
                let mut map = state.mcp_inflight.lock().await;
                map.entry(req_key.clone())
                    .or_default()
                    .push(InflightMcpCall {
                        token: call_token,
                        cancel: cancel.clone(),
                        exec_id: exec_id.clone(),
                    });
            }

            let started = Instant::now();
            let outcome = dispatch_mcp_tool(
                &state, &agent, &settings, tool_name, &args, &exec_id, cancel,
            )
            .await;

            // Remove only THIS call's unique token entry so concurrent duplicate `rpc_id`s
            // never overwrite or prematurely drop each other's cancellation tokens.
            {
                let mut map = state.mcp_inflight.lock().await;
                if let Some(entries) = map.get_mut(&req_key) {
                    entries.retain(|e| e.token != call_token);
                    if entries.is_empty() {
                        map.remove(&req_key);
                    }
                }
            }

            let elapsed_ms = started.elapsed().as_millis();
            let audit_conn_id = args
                .get("connectionId")
                .and_then(Value::as_i64)
                .or_else(|| {
                    outcome
                        .as_ref()
                        .ok()
                        .and_then(|v| v.get("connectionId"))
                        .and_then(Value::as_i64)
                });
            let detail = match &outcome {
                Ok(_) => format!("tool={tool_name}, status=OK, elapsedMs={elapsed_ms}"),
                Err(err) => format!(
                    "tool={tool_name}, status=ERROR, code={}, elapsedMs={elapsed_ms}",
                    err.code.as_str()
                ),
            };
            let _ = append_audit_with_context(
                &state.services.store,
                NewAuditEvent {
                    actor: format!("mcp:{}", agent.agent_id),
                    action: "MCP_TOOL_CALL".into(),
                    connection_id: audit_conn_id,
                    target: Some(format!("mcp:{tool_name}")),
                    detail: Some(detail),
                    ..Default::default()
                },
            );

            match outcome {
                Ok(structured) => serialize_mcp_tool_success(&rpc_id, &structured),
                Err(err) => {
                    let tool_result = json!({
                        "content": [{ "type": "text", "text": err.to_mcp_message() }],
                        "isError": true,
                    });
                    (StatusCode::OK, Json(jsonrpc_ok(rpc_id, tool_result))).into_response()
                }
            }
        }
        other => {
            if let Err(err) = require_mcp_session(&state, &agent, &settings, &session_hdr) {
                return mcp_http_error(err);
            }
            (
                StatusCode::OK,
                Json(jsonrpc_error(
                    rpc_id,
                    -32601,
                    format_mcp_unsupported_method(other),
                )),
            )
                .into_response()
        }
    }
}

fn rpc_id_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => uuid::Uuid::new_v4().to_string(),
    }
}

// ---------------------------------------------------------------------------
// Access Control & Resource Limit Helpers
// ---------------------------------------------------------------------------

fn agent_access_level(agent: &McpAgentRecord, connection_id: i64) -> ZqlResult<McpAccessLevel> {
    agent
        .connections
        .iter()
        .find(|g| g.connection_id == connection_id)
        .map(|g| g.access_level)
        .ok_or_else(|| {
            ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format_agent_conn_unauthorized(&agent.agent_id, connection_id),
            )
        })
}

fn require_connection_level(
    state: &ServerState,
    agent: &McpAgentRecord,
    connection_id: i64,
    required: McpAccessLevel,
) -> ZqlResult<zql_core::ConnectionProfile> {
    let granted = agent_access_level(agent, connection_id)?;
    if granted < required {
        return Err(ZqlError::forbidden(
            ErrorCode::ConnectionAccessDenied,
            format_agent_conn_level_insufficient(&agent.agent_id, connection_id, granted, required),
        ));
    }
    let profile = state.services.engine.get_connection(connection_id)?;
    if profile.environment == Environment::Prod && !agent.allow_production {
        return Err(ZqlError::forbidden(
            ErrorCode::ProductionAccessDenied,
            format_agent_prod_denied(&agent.agent_id, &profile.name),
        ));
    }
    Ok(profile)
}

fn require_connection_management(agent: &McpAgentRecord) -> ZqlResult<()> {
    if !agent.allow_connection_management {
        return Err(ZqlError::forbidden(
            ErrorCode::ConnectionManagementDenied,
            format_agent_conn_mgmt_denied(&agent.agent_id),
        ));
    }
    Ok(())
}

fn percent_decode_path(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn lexically_normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// Resolve absolute, relative, symlinked, or non-existent paths by canonicalizing the
/// nearest existing ancestor directory and re-appending remaining lexical components.
fn normalize_and_resolve_path(candidate: &Path) -> PathBuf {
    let abs = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(candidate)
    } else {
        candidate.to_path_buf()
    };
    if let Ok(canon) = std::fs::canonicalize(&abs) {
        return canon;
    }
    let normalized = lexically_normalize_path(&abs);
    if let Ok(canon) = std::fs::canonicalize(&normalized) {
        return canon;
    }
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut resolved = canon_parent;
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return resolved;
        }
        cur = parent;
    }
    normalized
}

fn path_is_within(path: &Path, dir: &Path) -> bool {
    if path == dir || path.starts_with(dir) {
        return true;
    }
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        let p_comps: Vec<String> = path
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect();
        let d_comps: Vec<String> = dir
            .components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect();
        if p_comps.len() >= d_comps.len() && p_comps[..d_comps.len()] == d_comps[..] {
            return true;
        }
    }
    false
}

/// Prevent MCP agents from creating, updating, or probing connections pointing at ZQL's own
/// internal SQLite metadata directory (`<ZQL_HOME>/data/`, including `-wal`/`-shm`),
/// `<ZQL_HOME>/secrets/`, or `<ZQL_HOME>/runtime/` — covering prefixed URLs, `file:` URIs,
/// query strings, bare SQLite file paths, relative paths, and symlinks (P0-03).
fn reject_self_metadata_url(state: &ServerState, db_type: DbType, jdbc_url: &str) -> ZqlResult<()> {
    let trimmed = jdbc_url.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let lower = trimmed.to_ascii_lowercase();
    let extracted = if let Some(rest) = lower.strip_prefix("jdbc:sqlite:") {
        Some(&trimmed[trimmed.len() - rest.len()..])
    } else if let Some(rest) = lower.strip_prefix("sqlite://") {
        Some(&trimmed[trimmed.len() - rest.len()..])
    } else if let Some(rest) = lower.strip_prefix("sqlite:") {
        Some(&trimmed[trimmed.len() - rest.len()..])
    } else if let Some(rest) = lower.strip_prefix("jdbc:h2:") {
        let orig_rest = trimmed[trimmed.len() - rest.len()..].trim();
        let orig_rest_lower = orig_rest.to_ascii_lowercase();
        if orig_rest_lower.starts_with("mem:")
            || orig_rest_lower.starts_with("tcp:")
            || orig_rest_lower.starts_with("ssl:")
        {
            None
        } else {
            let stripped = ["file:", "nio:", "niomapped:", "async:", "retry:", "cache:"]
                .iter()
                .find_map(|prefix| {
                    orig_rest_lower
                        .strip_prefix(prefix)
                        .map(|r| &orig_rest[orig_rest.len() - r.len()..])
                })
                .unwrap_or(orig_rest);
            Some(stripped)
        }
    } else if db_type == DbType::Sqlite
        || lower.starts_with("file:")
        || (!lower.contains("://") && !lower.starts_with("jdbc:"))
    {
        Some(trimmed)
    } else {
        None
    };

    let Some(raw_path) = extracted else {
        return Ok(());
    };
    let raw_path = raw_path.trim();
    let raw_lower = raw_path.to_ascii_lowercase();
    let without_file_scheme = if let Some(rest) = raw_lower.strip_prefix("file://localhost") {
        &raw_path[raw_path.len() - rest.len()..]
    } else if let Some(rest) = raw_lower.strip_prefix("file://") {
        &raw_path[raw_path.len() - rest.len()..]
    } else if let Some(rest) = raw_lower.strip_prefix("file:") {
        &raw_path[raw_path.len() - rest.len()..]
    } else {
        raw_path
    };
    let without_query = without_file_scheme
        .split(['?', '#', ';'])
        .next()
        .unwrap_or("")
        .trim();
    if without_query.is_empty() || without_query.eq_ignore_ascii_case(":memory:") {
        return Ok(());
    }
    let decoded = percent_decode_path(without_query);
    let candidate = PathBuf::from(decoded.trim());
    let resolved = normalize_and_resolve_path(&candidate);

    let home = state.services.store.home();
    let db_path = home.db_path();
    let data_dir = db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.root().join("data"));
    let secrets_dir = home.root().join("secrets");
    let runtime_dir = home.root().join("runtime");

    let canon_db = normalize_and_resolve_path(&db_path);
    let canon_data = normalize_and_resolve_path(&data_dir);
    let canon_secrets = normalize_and_resolve_path(&secrets_dir);
    let canon_runtime = normalize_and_resolve_path(&runtime_dir);

    if path_is_within(&resolved, &canon_db)
        || path_is_within(&resolved, &canon_data)
        || path_is_within(&resolved, &canon_secrets)
        || path_is_within(&resolved, &canon_runtime)
    {
        return Err(ZqlError::forbidden(
            ErrorCode::AccessDenied,
            McpMsg::SelfMetadataForbidden.text(),
        ));
    }
    Ok(())
}

fn check_sql_len(sql: &str, settings: &McpSettings) -> ZqlResult<()> {
    let max_chars = settings.max_sql_chars.max(1) as usize;
    if sql.chars().count() > max_chars {
        return Err(ZqlError::bad_request(format_sql_too_long(max_chars)));
    }
    Ok(())
}

fn arg_i64(args: &Value, key: &str) -> ZqlResult<i64> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| ZqlError::bad_request(format_missing_required_int(key)))
}

fn arg_str<'a>(args: &'a Value, key: &str) -> ZqlResult<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ZqlError::bad_request(format_missing_required_str(key)))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn opt_usize(args: &Value, key: &str) -> Option<usize> {
    args.get(key).and_then(Value::as_u64).map(|v| v as usize)
}

fn opt_bool(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

struct McpLimitResult {
    rows: Vec<Vec<Value>>,
    delivered_rows: usize,
    rows_omitted: bool,
    truncated: bool,
    reason: Option<String>,
}

/// Apply MCP `max_result_cells`, `max_cell_text_chars`, and `max_result_text_chars` caps.
/// Preserves explicit `null` values verbatim, counts text budgets in Unicode characters,
/// enforces the total text budget on row 0 as well as subsequent rows, and supports
/// tail-first selection when paging backwards via `prevCursor`.
fn apply_mcp_result_limits<R: zql_core::CellRowSource + ?Sized>(
    rows: &R,
    col_count: usize,
    settings: &McpSettings,
    from_tail: bool,
) -> McpLimitResult {
    let max_cells = settings.max_result_cells.max(1) as usize;
    let max_cell_chars = settings.max_cell_text_chars.max(1) as usize;
    let max_text_chars = settings.max_result_text_chars.max(1) as usize;

    let total_rows = rows.row_len();
    let mut out_rows = Vec::with_capacity(total_rows);
    let mut cell_total = 0usize;
    let mut char_total = 0usize;
    let mut cell_truncated = false;
    let mut rows_omitted = false;
    let mut reason: Option<String> = None;

    for step in 0..total_rows {
        let row_idx = if from_tail {
            total_rows - 1 - step
        } else {
            step
        };
        let row = rows.row_at(row_idx).unwrap_or(&[]);
        let row_cells = row.len().max(col_count);
        if col_count > 0 && cell_total + row_cells > max_cells {
            rows_omitted = true;
            reason = Some(if out_rows.is_empty() {
                format_truncation_row_exceeds_max_cells(row_cells, max_cells)
            } else if cell_truncated {
                format_truncation_cells_and_max_cells(max_cell_chars, max_cells)
            } else {
                format_truncation_max_cells(max_cells)
            });
            break;
        }
        let mut json_row = Vec::with_capacity(row.len());
        let mut row_chars = 0usize;
        let mut non_string_chars = 0usize;
        let mut row_cell_clipped = false;
        for cell in row {
            let v = match cell {
                CellValue::Null => Value::Null,
                CellValue::Bool(b) => {
                    let n = if *b { 4 } else { 5 };
                    row_chars += n;
                    non_string_chars += n;
                    Value::Bool(*b)
                }
                CellValue::Int(n) => {
                    let len = n.to_string().len();
                    row_chars += len;
                    non_string_chars += len;
                    json!(n)
                }
                CellValue::Float(f) => {
                    let len = f.to_string().len();
                    row_chars += len;
                    non_string_chars += len;
                    json!(f)
                }
                CellValue::String(s) => {
                    let char_len = s.chars().count();
                    if char_len > max_cell_chars {
                        let clipped: String = s.chars().take(max_cell_chars).collect();
                        row_chars += max_cell_chars;
                        row_cell_clipped = true;
                        Value::String(clipped)
                    } else {
                        row_chars += char_len;
                        Value::String(s.to_string())
                    }
                }
            };
            json_row.push(v);
        }
        if char_total + row_chars > max_text_chars {
            if !out_rows.is_empty() {
                rows_omitted = true;
                reason = Some(if cell_truncated {
                    format_truncation_cells_and_max_text_chars(max_cell_chars, max_text_chars)
                } else {
                    format_truncation_max_text_chars(max_text_chars)
                });
                break;
            }
            // First row exceeds total text budget: clip string cells within the remaining
            // Unicode character budget when non-text columns fit; otherwise omit the row
            // cleanly with an actionable hint instead of silently violating the budget.
            if non_string_chars > max_text_chars {
                rows_omitted = true;
                reason = Some(format_truncation_row_exceeds_max_text_chars(
                    non_string_chars,
                    max_text_chars,
                ));
                break;
            }
            let mut remaining_str = max_text_chars - non_string_chars;
            let mut adjusted_chars = non_string_chars;
            for v in &mut json_row {
                if let Value::String(text) = v {
                    let char_len = text.chars().count();
                    if char_len > remaining_str {
                        *text = text.chars().take(remaining_str).collect();
                        adjusted_chars += remaining_str;
                        remaining_str = 0;
                    } else {
                        adjusted_chars += char_len;
                        remaining_str -= char_len;
                    }
                }
            }
            row_chars = adjusted_chars;
            cell_truncated = true;
            reason = Some(format_truncation_max_text_chars(max_text_chars));
        } else if row_cell_clipped {
            cell_truncated = true;
            if reason.is_none() {
                reason = Some(format_truncation_max_cell_chars(max_cell_chars));
            }
        }
        char_total += row_chars;
        cell_total += row_cells;
        out_rows.push(json_row);
    }

    if from_tail {
        out_rows.reverse();
    }
    let delivered_rows = out_rows.len();
    McpLimitResult {
        rows: out_rows,
        delivered_rows,
        rows_omitted,
        truncated: rows_omitted || cell_truncated,
        reason,
    }
}

// ---------------------------------------------------------------------------
// Dispatcher for All 20 MCP Tools (Strict Null-Preserving Responses)
// ---------------------------------------------------------------------------

async fn dispatch_mcp_tool(
    state: &ServerState,
    agent: &McpAgentRecord,
    settings: &McpSettings,
    tool: &str,
    args: &Value,
    exec_id: &str,
    cancel: CancellationToken,
) -> ZqlResult<Value> {
    match tool {
        // 1. db_list_connections
        "db_list_connections" => {
            let all = state.services.engine.list_connections()?;
            let mut items = Vec::new();
            for c in all {
                let Some(grant) = agent.connections.iter().find(|g| g.connection_id == c.id) else {
                    continue;
                };
                if c.environment == Environment::Prod && !agent.allow_production {
                    continue;
                }
                items.push(json!({
                    "connectionId": c.id,
                    "name": c.name,
                    "dbType": c.db_type,
                    "environment": c.environment,
                    "readonly": c.readonly,
                    "accessLevel": grant.access_level,
                    "defaultSchema": c.default_schema,
                    "groupName": c.group_name,
                    "description": c.description,
                }));
            }
            Ok(json!({
                "agentId": agent.agent_id,
                "allowProduction": agent.allow_production,
                "allowConnectionManagement": agent.allow_connection_management,
                "connections": items,
                "total": items.len(),
            }))
        }

        // 2. db_list_namespaces
        "db_list_namespaces" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let profile =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let mut ns = state
                .services
                .engine
                .metadata
                .list_namespaces(conn_id)
                .await?;
            if let Some(kw) = opt_str(args, "keyword") {
                let kwl = kw.to_lowercase();
                ns.retain(|n| n.to_lowercase().contains(&kwl));
            }
            let total = ns.len();
            let page = opt_usize(args, "page").unwrap_or(0);
            let page_size = opt_usize(args, "pageSize")
                .unwrap_or(settings.metadata_page_size.max(1) as usize)
                .clamp(1, settings.max_metadata_page_size.max(1) as usize);
            let start = page.saturating_mul(page_size);
            let items: Vec<String> = ns.into_iter().skip(start).take(page_size).collect();
            let has_more = start + items.len() < total;
            Ok(json!({
                "connectionId": conn_id,
                "currentSchema": profile.default_schema,
                "namespaces": items,
                "total": total,
                "page": page,
                "pageSize": page_size,
                "hasMore": has_more,
            }))
        }

        // 3. db_search_objects
        "db_search_objects" => {
            let conn_id = arg_i64(args, "connectionId")?;
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let schema = opt_str(args, "schemaName");
            let keyword = opt_str(args, "keyword");
            let page = opt_usize(args, "page").unwrap_or(0);
            let page_size = opt_usize(args, "pageSize")
                .unwrap_or(settings.metadata_page_size.max(1) as usize)
                .clamp(1, settings.max_metadata_page_size.max(1) as usize);
            let obj_page = state
                .services
                .engine
                .metadata
                .list_objects_page(conn_id, schema, keyword, None, page, page_size)
                .await?;
            let objects: Vec<Value> = obj_page
                .items
                .into_iter()
                .map(|o| {
                    json!({
                        "schemaName": o.schema_name,
                        "name": o.name,
                        "type": o.object_type,
                        "remarks": o.remarks,
                    })
                })
                .collect();
            Ok(json!({
                "connectionId": conn_id,
                "schemaName": obj_page.schema_name,
                "keyword": keyword,
                "objects": objects,
                "total": obj_page.total,
                "page": obj_page.page,
                "pageSize": obj_page.page_size,
                "hasMore": obj_page.has_more,
            }))
        }

        // 4. db_describe_object
        "db_describe_object" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let object_name = arg_str(args, "objectName")?;
            let schema_name = opt_str(args, "schemaName");
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let detail = state
                .services
                .engine
                .metadata
                .object_detail(conn_id, schema_name, object_name)
                .await?;
            Ok(json!({
                "connectionId": conn_id,
                "schemaName": detail.schema_name,
                "name": detail.name,
                "objectType": detail.object_type,
                "remarks": detail.remarks,
                "primaryKeys": detail.primary_keys,
                "columns": detail.columns,
                "indexes": detail.indexes,
                "foreignKeys": detail.foreign_keys,
                "incomingForeignKeys": detail.incoming_foreign_keys,
                "structureVersion": detail.structure_version,
            }))
        }

        // 5. db_get_object_ddl
        "db_get_object_ddl" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let object_name = arg_str(args, "objectName")?;
            let schema_name = opt_str(args, "schemaName");
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let ddl = state
                .services
                .engine
                .metadata
                .object_ddl(conn_id, schema_name, object_name)
                .await?;
            Ok(json!({
                "connectionId": conn_id,
                "schemaName": schema_name,
                "objectName": object_name,
                "ddl": ddl,
            }))
        }

        // 6. db_browse_table
        "db_browse_table" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let table_name = arg_str(args, "tableName")?;
            let schema_name = opt_str(args, "schemaName").map(ToOwned::to_owned);
            let cursor = opt_str(args, "cursor").map(ToOwned::to_owned);
            let profile =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;

            let page_size = opt_usize(args, "pageSize")
                .unwrap_or(settings.table_page_size.max(1) as usize)
                .clamp(1, settings.max_table_page_size.max(1) as usize);
            let filters: Vec<TableFilterRule> = match args.get("filters") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| ZqlError::bad_request(format_invalid_browse_filters(e)))?,
            };
            let sorts: Vec<TableSortRule> = match args.get("sorts") {
                None | Some(Value::Null) => Vec::new(),
                Some(v) => serde_json::from_value(v.clone())
                    .map_err(|e| ZqlError::bad_request(format_invalid_browse_sorts(e)))?,
            };

            let table_query = TableQuery {
                filters,
                sorts,
                filter_logic: zql_core::FilterLogic::And,
            };
            let mut page = state
                .services
                .engine
                .data_edit
                .browse_table(&TableDataRequest {
                    connection_id: conn_id,
                    schema_name,
                    table_name: table_name.to_string(),
                    page_size: Some(page_size),
                    cursor: cursor.clone(),
                    offset: None,
                    query: table_query.clone(),
                    actor: Some(format!("mcp:{}", agent.agent_id)),
                })
                .await?;

            let hmac_key = state.services.store.crypto().key_bytes();
            let in_cursor = cursor
                .as_deref()
                .and_then(|token| TableCursorCodec::decode(token, hmac_key).ok());
            let backwards = in_cursor.as_ref().is_some_and(|c| {
                !c.boundary_values.is_empty() && c.direction == CursorDirection::Prev
            });
            let effective_offset = in_cursor.as_ref().and_then(|c| c.offset).unwrap_or(0);

            let limit =
                apply_mcp_result_limits(&page.rows, page.columns.len(), settings, backwards);
            let mut next_cursor = page.next_cursor.take();
            let mut prev_cursor = page.prev_cursor.take();
            let mut has_more = page.has_more;

            if limit.rows_omitted {
                if limit.delivered_rows == 0 {
                    next_cursor = None;
                    if backwards {
                        prev_cursor = None;
                    }
                    has_more = false;
                } else {
                    let query_hash = format!(
                        "{:x}",
                        Sha256::digest(serde_json::to_vec(&table_query).unwrap_or_default())
                    );
                    let by_pk = table_query.sorts.is_empty() && !page.primary_keys.is_empty();
                    let pk_indices: Vec<(String, usize)> = if by_pk {
                        page.primary_keys
                            .iter()
                            .filter_map(|pk| {
                                page.columns
                                    .iter()
                                    .position(|c| c.name.eq_ignore_ascii_case(pk))
                                    .map(|idx| (pk.clone(), idx))
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let total_page_rows = page.rows.len();
                    let (start_idx, end_idx) = if backwards {
                        (total_page_rows - limit.delivered_rows, total_page_rows)
                    } else {
                        (0, limit.delivered_rows)
                    };
                    let keyset = by_pk
                        && pk_indices.len() == page.primary_keys.len()
                        && (start_idx..end_idx).all(|idx| {
                            page.rows.row_at(idx).is_some_and(|row| {
                                pk_indices
                                    .iter()
                                    .all(|(_, col_i)| row.get(*col_i).is_some_and(|v| !v.is_null()))
                            })
                        });
                    let pk_has_binary_col = pk_indices.iter().any(|(name, _)| {
                        page.columns.iter().any(|c| {
                            c.name.eq_ignore_ascii_case(name)
                                && zql_engine::data_edit::is_non_editable_binary_type(&c.type_name)
                        })
                    });
                    let has_binary_bitmap = page.binary_cells.is_some();
                    let encode_cursor = |direction: CursorDirection,
                                         row_idx: usize,
                                         offset: usize|
                     -> ZqlResult<String> {
                        let (boundary_values, boundary_is_binary) = if keyset {
                            page.rows
                                .row_at(row_idx)
                                .map(|row| {
                                    let vals = pk_indices
                                        .iter()
                                        .map(|(name, col_i)| (name.clone(), row[*col_i].clone()))
                                        .collect();
                                    let bins: Vec<bool> = pk_indices
                                        .iter()
                                        .map(|(_, col_i)| page.is_binary_cell(row_idx, *col_i))
                                        .collect();
                                    let emit_bins = has_binary_bitmap
                                        && (bins.iter().any(|&b| b)
                                            || (profile.db_type == DbType::Sqlite
                                                && pk_has_binary_col));
                                    (vals, if emit_bins { bins } else { Vec::new() })
                                })
                                .unwrap_or_default()
                        } else {
                            (Vec::new(), Vec::new())
                        };
                        TableCursorCodec::encode(
                            &TableCursorPayload {
                                connection_id: conn_id,
                                schema_name: page.schema_name.clone(),
                                table_name: page.table_name.clone(),
                                direction,
                                query_hash: Some(query_hash.clone()),
                                boundary_values,
                                boundary_is_binary,
                                offset: Some(offset),
                            },
                            hmac_key,
                        )
                    };
                    if backwards {
                        prev_cursor = Some(encode_cursor(
                            CursorDirection::Prev,
                            start_idx,
                            effective_offset.saturating_sub(limit.delivered_rows),
                        )?);
                    } else {
                        has_more = true;
                        next_cursor = Some(encode_cursor(
                            CursorDirection::Next,
                            end_idx - 1,
                            effective_offset.saturating_add(limit.delivered_rows),
                        )?);
                    }
                }
            }

            Ok(json!({
                "connectionId": conn_id,
                "schemaName": page.schema_name,
                "tableName": page.table_name,
                "columns": page.columns,
                "rows": limit.rows,
                "primaryKeys": page.primary_keys,
                "nextCursor": next_cursor,
                "prevCursor": prev_cursor,
                "hasMore": has_more,
                "truncated": limit.truncated,
                "truncationReason": limit.reason,
                "elapsedMs": page.elapsed_ms,
            }))
        }

        // 7. db_query
        "db_query" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let query = arg_str(args, "query")?;
            check_sql_len(query, settings)?;
            let profile =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let schema_name = opt_str(args, "schemaName").map(ToOwned::to_owned);
            let max_rows = opt_usize(args, "maxRows")
                .unwrap_or(settings.default_query_rows.max(1) as usize)
                .clamp(1, settings.max_query_rows.max(1) as usize);
            let offset = opt_usize(args, "offset").unwrap_or(0);
            let prod_confirm = if profile.environment == Environment::Prod && agent.allow_production
            {
                Some(profile.name.clone())
            } else {
                None
            };

            let actor = format!("mcp:{}", agent.agent_id);
            let _exec_guard = state.track_execution(Some(exec_id), conn_id, &actor);
            let timeout_secs = settings.query_timeout_seconds.max(1) as u64;

            let res = if offset > 0 {
                let page_req = SqlPageRequest {
                    connection_id: conn_id,
                    sql: query.to_string(),
                    schema_name,
                    offset,
                    page_size: max_rows,
                    query: TableQuery::default(),
                    params: None,
                    execution_id: Some(exec_id.to_string()),
                    production_confirmation: prod_confirm,
                    actor: Some(actor),
                };
                let fut = state.services.engine.sql.query_page(&page_req);
                tokio::pin!(fut);
                tokio::select! {
                    r = &mut fut => r?,
                    _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
                        let _ = state.services.engine.executions.cancel(exec_id).await;
                        let _ = tokio::time::timeout(Duration::from_millis(200), &mut fut).await;
                        return Err(ZqlError::new(
                            408,
                            ErrorCode::SqlTimeout,
                            McpMsg::McpQueryTimeout.text(),
                        ));
                    }
                    _ = cancel.cancelled() => {
                        let _ = state.services.engine.executions.cancel(exec_id).await;
                        return Err(ZqlError::new(
                            409,
                            ErrorCode::SqlCancelled,
                            McpMsg::ScriptPollCancelled.text(),
                        ));
                    }
                }
            } else {
                state
                    .services
                    .engine
                    .sql
                    .execute(
                        &SqlExecuteRequest {
                            connection_id: conn_id,
                            sql: query.to_string(),
                            schema_name,
                            max_rows: Some(max_rows),
                            timeout_secs: Some(timeout_secs),
                            execution_id: Some(exec_id.to_string()),
                            params: None,
                            production_confirmation: prod_confirm,
                            unscoped_mutation_confirmed: false,
                            actor: Some(actor),
                        },
                        true,
                    )
                    .await?
            };

            let limit = apply_mcp_result_limits(&res.rows, res.columns.len(), settings, false);
            let has_more = if limit.rows_omitted && limit.delivered_rows == 0 {
                false
            } else {
                res.has_more || limit.rows_omitted
            };
            Ok(json!({
                "connectionId": conn_id,
                "columns": res.columns,
                "rows": limit.rows,
                "rowCount": limit.delivered_rows,
                "offset": res.offset,
                "maxRows": max_rows,
                "hasMore": has_more,
                "truncated": limit.truncated || res.has_more,
                "truncationReason": limit.reason,
                "elapsedMs": res.elapsed_ms,
                "warnings": res.warnings,
            }))
        }

        // 8. db_explain
        "db_explain" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let query = arg_str(args, "query")?;
            check_sql_len(query, settings)?;
            let profile =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let prod_confirm = if profile.environment == Environment::Prod && agent.allow_production
            {
                Some(profile.name.clone())
            } else {
                None
            };
            let actor = format!("mcp:{}", agent.agent_id);
            let _exec_guard = state.track_execution(Some(exec_id), conn_id, &actor);
            let explain = state
                .services
                .engine
                .sql
                .explain(&SqlExecuteRequest {
                    connection_id: conn_id,
                    sql: query.to_string(),
                    schema_name: opt_str(args, "schemaName").map(ToOwned::to_owned),
                    max_rows: Some(settings.max_query_rows.max(1) as usize),
                    timeout_secs: Some(settings.query_timeout_seconds.max(1) as u64),
                    execution_id: Some(exec_id.to_string()),
                    params: None,
                    production_confirmation: prod_confirm,
                    unscoped_mutation_confirmed: false,
                    actor: Some(actor),
                })
                .await?;
            let limit = apply_mcp_result_limits(
                &explain.result.rows,
                explain.result.columns.len(),
                settings,
                false,
            );
            Ok(json!({
                "connectionId": conn_id,
                "columns": explain.result.columns,
                "rows": limit.rows,
                "insights": explain.insights,
                "truncated": limit.truncated,
                "truncationReason": limit.reason,
                "elapsedMs": explain.result.elapsed_ms,
            }))
        }

        // 9. db_export_query
        "db_export_query" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let query = arg_str(args, "query")?;
            let fmt_raw = arg_str(args, "format")?;
            check_sql_len(query, settings)?;
            let format = parse_export_format(fmt_raw)?;
            let profile =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let max_bytes = (settings.export_max_kilobytes.max(1) as usize) * 1024;
            // Pre-export row ceiling based on byte cap for text formats (every text row takes >=2 bytes)
            // so small export limits never buffer 100k rows unnecessarily before rejecting size.
            let pre_export_row_cap = if format == zql_core::ExportFormat::Xlsx {
                MCP_EXPORT_MAX_ROWS
            } else {
                (max_bytes / 2)
                    .saturating_add(1)
                    .clamp(1, MCP_EXPORT_MAX_ROWS)
            };
            let max_rows = opt_usize(args, "maxRows")
                .unwrap_or(pre_export_row_cap)
                .clamp(1, pre_export_row_cap);
            let prod_confirm = if profile.environment == Environment::Prod && agent.allow_production
            {
                Some(profile.name.clone())
            } else {
                None
            };
            if cancel.is_cancelled() {
                return Err(ZqlError::new(
                    409,
                    ErrorCode::SqlCancelled,
                    McpMsg::ScriptPollCancelled.text(),
                ));
            }
            let actor = format!("mcp:{}", agent.agent_id);
            let _exec_guard = state.track_execution(Some(exec_id), conn_id, &actor);
            let export_req = QueryExportRequest {
                connection_id: conn_id,
                schema_name: opt_str(args, "schemaName").map(ToOwned::to_owned),
                sql: query.to_string(),
                format,
                target_table: opt_str(args, "targetTableName").map(ToOwned::to_owned),
                csv_bom: false,
                max_rows: Some(max_rows),
                production_confirmation: prod_confirm,
                actor: Some(actor),
            };
            let timeout_secs = settings
                .query_timeout_seconds
                .max(settings.execute_timeout_seconds)
                .max(1) as u64;
            let export_fut = state
                .services
                .engine
                .data_edit
                .export_query_cancellable(&export_req, cancel.clone());
            tokio::pin!(export_fut);
            let artifact = tokio::select! {
                res = &mut export_fut => res?,
                _ = tokio::time::sleep(Duration::from_secs(timeout_secs)) => {
                    cancel.cancel();
                    let _ = tokio::time::timeout(Duration::from_millis(200), &mut export_fut).await;
                    return Err(ZqlError::new(
                        408,
                        ErrorCode::SqlTimeout,
                        McpMsg::McpQueryTimeout.text(),
                    ));
                }
            };

            if artifact.bytes.len() > max_bytes {
                return Err(ZqlError::bad_request(format_export_size_exceeded(
                    artifact.bytes.len(),
                    settings.export_max_kilobytes,
                )));
            }

            let is_binary = format == zql_core::ExportFormat::Xlsx;
            let (content, encoding) = if is_binary {
                (BASE64.encode(&artifact.bytes), "base64")
            } else {
                (
                    String::from_utf8_lossy(&artifact.bytes).into_owned(),
                    "utf-8",
                )
            };

            Ok(json!({
                "connectionId": conn_id,
                "format": format,
                "fileName": artifact.file_name,
                "contentType": artifact.content_type,
                "encoding": encoding,
                "byteLength": artifact.bytes.len(),
                "rowCount": artifact.row_count,
                "truncated": artifact.truncated,
                "rowLimit": artifact.row_limit,
                "content": content,
            }))
        }

        // 10. db_list_schema_objects
        "db_list_schema_objects" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let kind_raw = arg_str(args, "kind")?;
            let kind = parse_schema_object_kind(kind_raw)?;
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;

            let schema = opt_str(args, "schemaName");
            let keyword = opt_str(args, "keyword");
            let status_filter = opt_str(args, "statusFilter");
            let all = state
                .services
                .engine
                .schema_objects
                .list(conn_id, kind, schema, keyword, status_filter)
                .await?;
            let total = all.len();
            let page = opt_usize(args, "page").unwrap_or(0);
            let page_size = opt_usize(args, "pageSize")
                .unwrap_or(settings.metadata_page_size.max(1) as usize)
                .clamp(1, settings.max_metadata_page_size.max(1) as usize);
            let start = page.saturating_mul(page_size);
            // Explicitly serialize every field including `subtype: null` per MCP contract (P1-2).
            let items: Vec<Value> = all
                .into_iter()
                .skip(start)
                .take(page_size)
                .map(|o| {
                    json!({
                        "kind": o.kind,
                        "schemaName": o.schema_name,
                        "name": o.name,
                        "status": o.status,
                        "objectKey": o.object_key,
                        "subtype": o.subtype,
                    })
                })
                .collect();
            let has_more = start + items.len() < total;
            Ok(json!({
                "connectionId": conn_id,
                "kind": kind,
                "schemaName": schema,
                "items": items,
                "total": total,
                "page": page,
                "pageSize": page_size,
                "hasMore": has_more,
            }))
        }

        // 11. db_get_schema_object
        "db_get_schema_object" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let object_key = arg_str(args, "objectKey")?;
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;

            let (kind, schema_opt, name) = parse_object_key(object_key)?;
            let detail = state
                .services
                .engine
                .schema_objects
                .detail(conn_id, kind, schema_opt.as_deref(), &name)
                .await?;

            let source_version = format!("{:x}", Sha256::digest(detail.source.as_bytes()));
            if let Some(expected) = opt_str(args, "expectedSourceVersion")
                && expected != source_version
            {
                return Err(ZqlError::conflict(
                    ErrorCode::StaleSchemaObject,
                    McpMsg::StaleSchemaObjectSource.text(),
                ));
            }

            let chars: Vec<char> = detail.source.chars().collect();
            let total_chars = chars.len();
            let offset = opt_usize(args, "sourceOffset")
                .unwrap_or(0)
                .min(total_chars);
            let max_chars = opt_usize(args, "sourceMaxChars")
                .unwrap_or(settings.max_result_text_chars.max(1) as usize)
                .clamp(1, settings.max_result_text_chars.max(1) as usize);
            let slice: String = chars.iter().skip(offset).take(max_chars).collect();
            let has_more = offset + slice.chars().count() < total_chars;

            Ok(json!({
                "connectionId": conn_id,
                "objectKey": object_key,
                "kind": detail.kind,
                "schemaName": detail.schema_name,
                "name": detail.name,
                "source": slice,
                "sourceOffset": offset,
                "sourceTotalChars": total_chars,
                "sourceHasMore": has_more,
                "sourceVersion": source_version,
                "compilationErrors": detail.compilation_errors,
                "dependencies": detail.dependencies,
            }))
        }

        // 12. db_execute
        "db_execute" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let statement = arg_str(args, "statement")?;
            check_sql_len(statement, settings)?;

            // Check agent authorization BEFORE looking up connection to prevent ID enumeration (P1-5).
            let _granted = agent_access_level(agent, conn_id)?;
            let profile_probe = state.services.engine.get_connection(conn_id)?;
            let stmt_trimmed = statement.trim().trim_end_matches(';');
            let pre_parsed = (!stmt_trimmed.is_empty())
                .then(|| SqlClassifier::parse_batch(stmt_trimmed, profile_probe.db_type, None));
            let needed = match pre_parsed.as_ref().map(|b| &b.merged) {
                Some(classified) => match classified.kind {
                    StatementKind::Query if classified.readonly_safe => McpAccessLevel::ReadOnly,
                    StatementKind::Mutation => McpAccessLevel::DataWrite,
                    StatementKind::Ddl | StatementKind::Unknown | StatementKind::Query => {
                        McpAccessLevel::Full
                    }
                },
                None => McpAccessLevel::ReadOnly,
            };
            require_connection_level(state, agent, conn_id, needed)?;

            let actor = format!("mcp:{}", agent.agent_id);
            let _exec_guard = state.track_execution(Some(exec_id), conn_id, &actor);

            let res = state
                .services
                .engine
                .sql
                .execute_with_parsed(
                    &SqlExecuteRequest {
                        connection_id: conn_id,
                        sql: statement.to_string(),
                        schema_name: opt_str(args, "schemaName").map(ToOwned::to_owned),
                        max_rows: Some(settings.default_query_rows.max(1) as usize),
                        timeout_secs: Some(settings.execute_timeout_seconds.max(1) as u64),
                        execution_id: Some(exec_id.to_string()),
                        params: None,
                        production_confirmation: opt_str(args, "productionConfirmation")
                            .map(ToOwned::to_owned),
                        unscoped_mutation_confirmed: opt_bool(args, "unscopedMutationConfirmed")
                            .unwrap_or(false),
                        actor: Some(actor),
                    },
                    false,
                    pre_parsed,
                )
                .await?;

            let limit = apply_mcp_result_limits(&res.rows, res.columns.len(), settings, false);
            Ok(json!({
                "connectionId": conn_id,
                "columns": res.columns,
                "rows": limit.rows,
                "affectedRows": res.affected_rows,
                "elapsedMs": res.elapsed_ms,
                "truncated": limit.truncated || res.has_more,
                "truncationReason": limit.reason,
                "warnings": res.warnings,
                "compilationErrors": res.compilation_errors,
            }))
        }

        // 13. db_execute_script
        "db_execute_script" => {
            let conn_id = arg_i64(args, "connectionId")?;
            let script = arg_str(args, "script")?;
            let tx_mode_raw = arg_str(args, "transactionMode")?;
            let eof_raw = arg_str(args, "endOfFileAction")?;
            check_sql_len(script, settings)?;

            // Authorize agent access & minimum write tier BEFORE querying DB connection (P1-5).
            let granted = agent_access_level(agent, conn_id)?;
            if granted < McpAccessLevel::DataWrite {
                return Err(ZqlError::forbidden(
                    ErrorCode::ConnectionAccessDenied,
                    format_agent_conn_level_insufficient(
                        &agent.agent_id,
                        conn_id,
                        granted,
                        McpAccessLevel::DataWrite,
                    ),
                ));
            }
            let profile_probe = state.services.engine.get_connection(conn_id)?;
            let spans = SqlSplitter::split(script, profile_probe.db_type, None);
            let mut needed = McpAccessLevel::DataWrite;
            for sp in &spans {
                let c = SqlClassifier::classify(&sp.sql, profile_probe.db_type);
                if matches!(c.kind, StatementKind::Ddl | StatementKind::Unknown)
                    || (c.kind == StatementKind::Query && !c.readonly_safe)
                {
                    needed = McpAccessLevel::Full;
                    break;
                }
            }
            require_connection_level(state, agent, conn_id, needed)?;

            let tx_mode = match tx_mode_raw.to_ascii_uppercase().as_str() {
                "SCRIPT" => ScriptTransactionMode::Script,
                "AUTOCOMMIT" | "BATCH" => ScriptTransactionMode::Autocommit,
                other => {
                    return Err(ZqlError::bad_request(format_invalid_transaction_mode(
                        other,
                    )));
                }
            };
            let eof_action = match eof_raw.to_ascii_uppercase().as_str() {
                "COMMIT" => ScriptEofAction::Commit,
                "ROLLBACK" => ScriptEofAction::Rollback,
                other => {
                    return Err(ZqlError::bad_request(format_invalid_eof_action(other)));
                }
            };

            let rec = spawn_background_script(
                state,
                BackgroundScriptSpec {
                    connection_id: conn_id,
                    sql: script.to_string(),
                    schema_name: opt_str(args, "schemaName").map(ToOwned::to_owned),
                    delimiter: None,
                    tx_mode,
                    eof_action,
                    on_error: "STOP".to_string(),
                    prod_confirm: opt_str(args, "productionConfirmation").map(ToOwned::to_owned),
                    unscoped_confirmed: opt_bool(args, "unscopedMutationConfirmed")
                        .unwrap_or(false),
                    actor: format!("mcp:{}", agent.agent_id),
                    owner_agent_id: Some(agent.agent_id.clone()),
                },
            )
            .await?;

            Ok(serialize_mcp_script_task(&rec))
        }

        // 14. db_list_script_tasks
        "db_list_script_tasks" => {
            let conn_id = arg_i64(args, "connectionId")?;
            require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            let active_only = opt_bool(args, "activeOnly").unwrap_or(true);
            let page = opt_usize(args, "page").unwrap_or(0);
            let page_size = opt_usize(args, "pageSize")
                .unwrap_or(settings.metadata_page_size.max(1) as usize)
                .clamp(1, settings.max_metadata_page_size.max(1) as usize);

            let mut all = state
                .services
                .store
                .list_sql_file_executions(Some(conn_id), 1000)?;
            // 严格归属隔离：仅返回当前 MCP 代理提交的脚本任务
            all.retain(|r| r.owner_agent_id.as_deref() == Some(agent.agent_id.as_str()));
            if active_only {
                all.retain(|r| {
                    r.status.eq_ignore_ascii_case("RUNNING")
                        || r.status.eq_ignore_ascii_case("QUEUED")
                });
            }
            let total = all.len();
            let start = page.saturating_mul(page_size);
            let tasks: Vec<Value> = all
                .iter()
                .skip(start)
                .take(page_size)
                .map(serialize_mcp_script_task)
                .collect();
            let has_more = start + tasks.len() < total;
            Ok(json!({
                "connectionId": conn_id,
                "tasks": tasks,
                "total": total,
                "page": page,
                "pageSize": page_size,
                "hasMore": has_more,
            }))
        }

        // 15. db_script_status (supports long-poll waitSeconds 0..=60)
        "db_script_status" => {
            let task_id = arg_i64(args, "taskId")?;
            let wait_secs = args
                .get("waitSeconds")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(60);

            // Prevent cross-agent task ID enumeration (404 vs 403): return uniform AccessDenied
            // for both non-existent task IDs and tasks owned by other agents BEFORE checking connection scope.
            if agent.connections.is_empty() {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    format_agent_script_query_denied(&agent.agent_id, task_id),
                ));
            }
            let mut rec = match state.services.store.get_sql_file_execution(task_id) {
                Ok(r) if r.owner_agent_id.as_deref() == Some(agent.agent_id.as_str()) => r,
                Ok(_) => {
                    return Err(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        format_agent_script_query_denied(&agent.agent_id, task_id),
                    ));
                }
                Err(e) if e.code == ErrorCode::NotFound => {
                    return Err(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        format_agent_script_query_denied(&agent.agent_id, task_id),
                    ));
                }
                Err(e) => return Err(e),
            };
            require_connection_level(state, agent, rec.connection_id, McpAccessLevel::ReadOnly)?;

            if wait_secs > 0 && !is_script_terminal(&rec.status) {
                let deadline = Instant::now() + Duration::from_secs(wait_secs);
                while !is_script_terminal(&rec.status) && Instant::now() < deadline {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(200)) => {}
                        _ = cancel.cancelled() => {
                            return Err(ZqlError::new(
                                409,
                                ErrorCode::SqlCancelled,
                                McpMsg::ScriptPollCancelled.text(),
                            ));
                        }
                    }
                    rec = state.services.store.get_sql_file_execution(task_id)?;
                }
            }
            Ok(serialize_mcp_script_task(&rec))
        }

        // 16. db_cancel_script
        "db_cancel_script" => {
            let task_id = arg_i64(args, "taskId")?;
            // Prevent cross-agent task ID enumeration (404 vs 403): check agent capability and
            // ownership uniformly before exposing connection ID or task existence.
            if !agent
                .connections
                .iter()
                .any(|g| g.access_level >= McpAccessLevel::DataWrite)
            {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    format_agent_script_cancel_denied(&agent.agent_id, task_id),
                ));
            }
            let rec = match state.services.store.get_sql_file_execution(task_id) {
                Ok(r) if r.owner_agent_id.as_deref() == Some(agent.agent_id.as_str()) => r,
                Ok(_) => {
                    return Err(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        format_agent_script_cancel_denied(&agent.agent_id, task_id),
                    ));
                }
                Err(e) if e.code == ErrorCode::NotFound => {
                    return Err(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        format_agent_script_cancel_denied(&agent.agent_id, task_id),
                    ));
                }
                Err(e) => return Err(e),
            };
            require_connection_level(state, agent, rec.connection_id, McpAccessLevel::DataWrite)?;
            state.services.store.request_sql_file_cancel(task_id)?;
            let mapped_op = state
                .script_op_ids
                .read()
                .ok()
                .and_then(|g| g.get(&task_id).cloned());
            if let Some(op_id) = mapped_op {
                let _ = state.services.ops.coordinator.cancel(&op_id).await;
            }
            let _ = state
                .services
                .ops
                .coordinator
                .cancel(&format!("script:{task_id}"))
                .await;
            let _ = state
                .services
                .ops
                .coordinator
                .cancel(&format!("sqlfile:{task_id}"))
                .await;
            let mut latest = state.services.store.get_sql_file_execution(task_id)?;
            if matches!(
                latest.status.to_ascii_uppercase().as_str(),
                "QUEUED" | "READY"
            ) {
                latest.status = "CANCELLED".into();
                latest.phase = Some("CANCELLED".into());
                latest.finished_at = Some(chrono::Utc::now().to_rfc3339());
                let _ = state.services.store.update_sql_file_execution(&latest);
            }
            Ok(serialize_mcp_script_task(&latest))
        }

        // 17. db_test_connection
        "db_test_connection" => {
            require_connection_management(agent)?;
            let resp = if let Some(conn_id) = args.get("connectionId").and_then(Value::as_i64) {
                let _profile =
                    require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
                state.services.engine.test_saved_connection(conn_id).await?
            } else {
                let jdbc_url = arg_str(args, "jdbcUrl")?;
                let db_type = match opt_str(args, "dbType") {
                    Some(raw) => DbType::from_str(raw)
                        .map_err(|_| ZqlError::bad_request(format_unsupported_db_type(raw)))?,
                    None => infer_db_type_from_url(jdbc_url),
                };
                reject_self_metadata_url(state, db_type, jdbc_url)?;
                let env_val = opt_str(args, "environment")
                    .map(parse_env)
                    .transpose()?
                    .unwrap_or(Environment::Dev);
                if env_val == Environment::Prod && !agent.allow_production {
                    return Err(ZqlError::forbidden(
                        ErrorCode::ProductionAccessDenied,
                        McpMsg::ProdOperateDenied.text(),
                    ));
                }
                let driver_mode = match opt_str(args, "driverMode") {
                    Some(raw) => DriverMode::from_str(raw)
                        .map_err(|_| ZqlError::bad_request(format_unsupported_driver_mode(raw)))?,
                    None => DriverMode::Auto,
                };
                state
                    .services
                    .engine
                    .test_draft_connection(&TestConnectionRequest {
                        db_type,
                        jdbc_url: jdbc_url.to_string(),
                        username: opt_str(args, "username").unwrap_or("").to_string(),
                        password: opt_str(args, "password").map(ToOwned::to_owned),
                        driver_mode,
                        ssh: None,
                    })
                    .await
            };

            Ok(json!({
                "ok": resp.ok,
                "elapsedMs": resp.elapsed_ms,
                "message": resp.message,
                "serverInfo": resp.server_info,
            }))
        }

        // 18. db_create_connection
        "db_create_connection" => {
            require_connection_management(agent)?;
            let name = arg_str(args, "name")?;
            let db_type_raw = arg_str(args, "dbType")?;
            let jdbc_url = arg_str(args, "jdbcUrl")?;
            let db_type = DbType::from_str(db_type_raw)
                .map_err(|_| ZqlError::bad_request(format_unsupported_db_type(db_type_raw)))?;
            reject_self_metadata_url(state, db_type, jdbc_url)?;
            let environment = opt_str(args, "environment")
                .map(parse_env)
                .transpose()?
                .unwrap_or(Environment::Dev);
            if environment == Environment::Prod {
                if !agent.allow_production {
                    return Err(ZqlError::forbidden(
                        ErrorCode::ProductionAccessDenied,
                        McpMsg::ProdCreateDenied.text(),
                    ));
                }
                let confirm = opt_str(args, "productionConfirmation");
                if confirm != Some(name) {
                    return Err(ZqlError::conflict(
                        ErrorCode::ProductionConfirmationRequired,
                        format_create_prod_confirm_required(name),
                    )
                    .with_confirmation_text(name));
                }
            }
            let readonly = opt_bool(args, "readonly").unwrap_or(true);
            let auto_grant = opt_bool(args, "autoGrant").unwrap_or(true);
            let driver_mode = match opt_str(args, "driverMode") {
                Some(raw) => DriverMode::from_str(raw)
                    .map_err(|_| ZqlError::bad_request(format_unsupported_driver_mode(raw)))?,
                None => DriverMode::Auto,
            };

            let created = state.services.engine.create_connection(
                &ConnectionRequest {
                    name: name.to_string(),
                    db_type,
                    jdbc_url: jdbc_url.to_string(),
                    username: opt_str(args, "username").unwrap_or("").to_string(),
                    password: opt_str(args, "password").map(ToOwned::to_owned),
                    environment,
                    readonly,
                    driver_mode,
                    group_name: opt_str(args, "groupName").map(ToOwned::to_owned),
                    tags: opt_str(args, "tags").map(ToOwned::to_owned),
                    default_schema: opt_str(args, "defaultSchema").map(ToOwned::to_owned),
                    init_sql: None,
                    description: opt_str(args, "description").map(ToOwned::to_owned),
                    ssh: None,
                },
                &format!("mcp:{}", agent.agent_id),
            )?;

            if auto_grant {
                let mut grants: Vec<(i64, McpAccessLevel)> = agent
                    .connections
                    .iter()
                    .map(|g| (g.connection_id, g.access_level))
                    .collect();
                // 安全红线：autoGrant 无论 readonly 如何均仅授予 READ_ONLY，绝不自动提权 FULL
                grants.push((created.id, McpAccessLevel::ReadOnly));
                let _ = state
                    .services
                    .store
                    .set_mcp_agent_connections(&agent.agent_id, &grants);
            }

            Ok(json!({
                "connectionId": created.id,
                "name": created.name,
                "dbType": created.db_type,
                "driverMode": created.driver_mode,
                "jdbcUrl": zql_engine::sanitize_jdbc_url_for_display(&created.jdbc_url),
                "environment": created.environment,
                "readonly": created.readonly,
                "defaultSchema": created.default_schema,
                "groupName": created.group_name,
                "description": created.description,
                "autoGranted": auto_grant,
            }))
        }

        // 19. db_update_connection
        "db_update_connection" => {
            require_connection_management(agent)?;
            let conn_id = arg_i64(args, "connectionId")?;
            let existing =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            ensure_connection_idle_for_change(state, conn_id).await?;
            let next_env = opt_str(args, "environment")
                .map(parse_env)
                .transpose()?
                .unwrap_or(existing.environment);
            let next_readonly = opt_bool(args, "readonly").unwrap_or(existing.readonly);

            // 禁止通过 MCP 降级只读或生产环境保护
            if existing.readonly && !next_readonly {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    McpMsg::ReadonlyDowngradeForbidden.text(),
                ));
            }
            if existing.environment == Environment::Prod && next_env != Environment::Prod {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    McpMsg::ProdDowngradeForbidden.text(),
                ));
            }

            let next_db_type = match opt_str(args, "dbType") {
                Some(raw) => DbType::from_str(raw)
                    .map_err(|_| ZqlError::bad_request(format_unsupported_db_type(raw)))?,
                None => existing.db_type,
            };
            let next_url = opt_str(args, "jdbcUrl")
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| existing.jdbc_url.clone());
            let next_username = opt_str(args, "username")
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| existing.username.clone());
            reject_self_metadata_url(state, next_db_type, &next_url)?;

            // Hardened SSH credential guard (P0-02): parse optional `ssh` FIRST so any change to
            // SSH enabled/host/port/username also triggers the DB password re-entry guard (prevents
            // redirecting DB auth traffic through an attacker-controlled SSH bastion).
            let mut ssh_target_changed = false;
            let next_ssh = match args.get("ssh") {
                None | Some(Value::Null) => None,
                Some(raw_ssh) => {
                    let mut ssh: SshTunnelConfig = serde_json::from_value(raw_ssh.clone())
                        .map_err(|_| {
                            ZqlError::bad_request(
                                McpMsg::SshCredentialsRequiredOnHostOrUserChange.text(),
                            )
                        })?;
                    let norm_port = |p: u16| if p == 0 { 22 } else { p };
                    let norm_fp = |fp: &Option<String>| {
                        fp.as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    };
                    ssh_target_changed = ssh.enabled != existing.ssh.enabled
                        || ssh.host.trim() != existing.ssh.host.trim()
                        || ssh.username.trim() != existing.ssh.username.trim()
                        || norm_port(ssh.port) != norm_port(existing.ssh.port)
                        || (ssh.enabled
                            && (ssh.skip_host_key_check != existing.ssh.skip_host_key_check
                                || norm_fp(&ssh.server_fingerprint)
                                    != norm_fp(&existing.ssh.server_fingerprint)));
                    if ssh_target_changed && ssh.enabled {
                        let valid_secret = |opt: &Option<String>| -> bool {
                            opt.as_deref().is_some_and(|s| {
                                !s.trim().is_empty()
                                    && s != PASSWORD_MASK
                                    && s.trim() != PASSWORD_MASK
                            })
                        };
                        match ssh.auth_mode {
                            SshAuthMode::Password => {
                                if !valid_secret(&ssh.password) {
                                    return Err(ZqlError::bad_request(
                                        McpMsg::SshCredentialsRequiredOnHostOrUserChange.text(),
                                    ));
                                }
                                // Explicitly clear other SSH secrets so old ciphertext is never retained.
                                ssh.private_key = Some(String::new());
                                ssh.passphrase = Some(String::new());
                            }
                            SshAuthMode::PrivateKey => {
                                if !valid_secret(&ssh.private_key) {
                                    return Err(ZqlError::bad_request(
                                        McpMsg::SshCredentialsRequiredOnHostOrUserChange.text(),
                                    ));
                                }
                                ssh.password = Some(String::new());
                                if !valid_secret(&ssh.passphrase) {
                                    ssh.passphrase = Some(String::new());
                                }
                            }
                        }
                    } else if ssh_target_changed && !ssh.enabled {
                        // Disabling SSH clears stored SSH secrets rather than retaining stale ciphertexts.
                        ssh.password = Some(String::new());
                        ssh.private_key = Some(String::new());
                        ssh.passphrase = Some(String::new());
                    }
                    Some(ssh)
                }
            };

            let url_changed = next_url != existing.jdbc_url;
            let user_changed = next_username != existing.username;
            let db_type_changed = next_db_type != existing.db_type;
            let clear_password = opt_bool(args, "clearPassword").unwrap_or(false);

            // Hardened password re-entry guard (P0-02): when jdbcUrl, username, dbType, or SSH
            // target changes, reject missing, empty, whitespace-only, or PASSWORD_MASK ("******")
            // values so stored ciphertext can NEVER be silently retained and exfiltrated.
            let next_password =
                if url_changed || user_changed || db_type_changed || ssh_target_changed {
                    if clear_password {
                        Some(String::new())
                    } else {
                        match args.get("password").and_then(Value::as_str) {
                            Some(raw)
                                if !raw.trim().is_empty()
                                    && raw != PASSWORD_MASK
                                    && raw.trim() != PASSWORD_MASK =>
                            {
                                Some(raw.to_string())
                            }
                            _ => {
                                return Err(ZqlError::bad_request(
                                    McpMsg::PasswordMaskOrBlankForbiddenOnChange.text(),
                                ));
                            }
                        }
                    }
                } else if clear_password {
                    Some(String::new())
                } else {
                    match args.get("password") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(raw)) if raw.is_empty() => Some(String::new()),
                        Some(Value::String(raw))
                            if raw == PASSWORD_MASK || raw.trim() == PASSWORD_MASK =>
                        {
                            None
                        }
                        Some(Value::String(raw)) => Some(raw.clone()),
                        Some(_) => {
                            return Err(ZqlError::bad_request(
                                McpMsg::PasswordRequiredOnUrlOrUserChange.text(),
                            ));
                        }
                    }
                };

            let next_name = opt_str(args, "name")
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| existing.name.clone());
            if existing.environment == Environment::Prod || next_env == Environment::Prod {
                if !agent.allow_production {
                    return Err(ZqlError::forbidden(
                        ErrorCode::ProductionAccessDenied,
                        McpMsg::ProdUpdateDenied.text(),
                    ));
                }
                let confirm = opt_str(args, "productionConfirmation");
                if existing.environment == Environment::Prod {
                    // Existing prod connection: confirm current connection name (allows renaming prod).
                    ExecutionGuard::check_production(&existing, confirm)?;
                } else if next_env == Environment::Prod && confirm != Some(next_name.as_str()) {
                    // Promoting non-prod -> prod: confirm target prod connection name.
                    return Err(ZqlError::conflict(
                        ErrorCode::ProductionConfirmationRequired,
                        format_update_prod_confirm_required(&next_name),
                    )
                    .with_confirmation_text(&next_name));
                }
            }

            let next_driver_mode = match opt_str(args, "driverMode") {
                Some(raw) => DriverMode::from_str(raw)
                    .map_err(|_| ZqlError::bad_request(format_unsupported_driver_mode(raw)))?,
                None => existing.driver_mode,
            };

            let preserved_tags = if existing.tags.is_empty() {
                None
            } else {
                Some(existing.tags.join(","))
            };
            let req = ConnectionRequest {
                name: next_name,
                db_type: next_db_type,
                jdbc_url: next_url,
                username: next_username,
                password: next_password,
                environment: next_env,
                readonly: next_readonly,
                driver_mode: next_driver_mode,
                group_name: opt_str(args, "groupName")
                    .map(ToOwned::to_owned)
                    .or(existing.group_name),
                tags: opt_str(args, "tags")
                    .map(ToOwned::to_owned)
                    .or(preserved_tags),
                default_schema: opt_str(args, "defaultSchema")
                    .map(ToOwned::to_owned)
                    .or(existing.default_schema),
                init_sql: existing.init_sql,
                description: opt_str(args, "description")
                    .map(ToOwned::to_owned)
                    .or(existing.description),
                ssh: next_ssh,
            };

            let updated = state
                .services
                .engine
                .update_connection(conn_id, &req, &format!("mcp:{}", agent.agent_id))
                .await?;
            Ok(json!({
                "connectionId": updated.id,
                "name": updated.name,
                "dbType": updated.db_type,
                "driverMode": updated.driver_mode,
                "jdbcUrl": zql_engine::sanitize_jdbc_url_for_display(&updated.jdbc_url),
                "environment": updated.environment,
                "readonly": updated.readonly,
                "defaultSchema": updated.default_schema,
                "groupName": updated.group_name,
                "description": updated.description,
            }))
        }

        // 20. db_delete_connection
        "db_delete_connection" => {
            require_connection_management(agent)?;
            let conn_id = arg_i64(args, "connectionId")?;
            let confirm_name = arg_str(args, "confirmName")?;
            let existing =
                require_connection_level(state, agent, conn_id, McpAccessLevel::ReadOnly)?;
            ensure_connection_idle_for_change(state, conn_id).await?;
            if confirm_name != existing.name {
                return Err(ZqlError::conflict(
                    ErrorCode::DeleteConfirmationRequired,
                    format_delete_confirm_mismatch(&existing.name),
                )
                .with_confirmation_text(&existing.name));
            }
            state
                .services
                .engine
                .delete_connection(conn_id, false, &format!("mcp:{}", agent.agent_id))
                .await?;
            Ok(json!({
                "deleted": true,
                "connectionId": conn_id,
                "name": existing.name,
            }))
        }

        unknown => Err(ZqlError::not_found(
            ErrorCode::NotFound,
            format_unknown_tool(unknown),
        )),
    }
}

fn serialize_mcp_script_task(r: &SqlFileExecutionRecord) -> Value {
    let compilation_errors = match r
        .compilation_errors
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => Value::Null,
        Some(raw) => {
            serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
        }
    };
    json!({
        "taskId": r.id,
        "connectionId": r.connection_id,
        "connectionName": r.connection_name,
        "status": r.status,
        "phase": r.phase,
        "transactionMode": r.transaction_mode,
        "endOfFileAction": r.end_of_file_action,
        "statementTotal": r.statement_total,
        "statementDone": r.statement_done,
        "failedStartLine": r.failed_start_line,
        "failedEndLine": r.failed_end_line,
        "failedSql": r.failed_sql,
        "compilationErrors": compilation_errors,
        "message": r.message,
        "cancelRequested": r.cancel_requested,
        "startedAt": r.started_at,
        "finishedAt": r.finished_at,
    })
}

fn is_script_terminal(status: &str) -> bool {
    matches!(
        status.to_ascii_uppercase().as_str(),
        "SUCCESS" | "COMPLETED" | "FAILED" | "CANCELLED" | "PARTIAL_SUCCESS" | "UNKNOWN"
    )
}

fn parse_schema_object_kind(raw: &str) -> ZqlResult<SchemaObjectKind> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "VIEW" => Ok(SchemaObjectKind::View),
        "MATERIALIZED_VIEW" | "MATERIALIZEDVIEW" | "MATERIALIZED VIEW" => {
            Ok(SchemaObjectKind::MaterializedView)
        }
        "SEQUENCE" => Ok(SchemaObjectKind::Sequence),
        "TRIGGER" => Ok(SchemaObjectKind::Trigger),
        "PROCEDURE" => Ok(SchemaObjectKind::Procedure),
        "FUNCTION" => Ok(SchemaObjectKind::Function),
        other => Err(ZqlError::new(
            400,
            ErrorCode::SchemaObjectKindUnsupported,
            format_unsupported_object_kind(other),
        )),
    }
}

pub(crate) fn parse_object_key(key: &str) -> ZqlResult<(SchemaObjectKind, Option<String>, String)> {
    let parts: Vec<&str> = key.splitn(3, ':').collect();
    if parts.len() != 3 || parts[2].trim().is_empty() {
        return Err(ZqlError::bad_request(format_invalid_object_key(key)));
    }
    let kind = parse_schema_object_kind(parts[0])?;
    let schema = if parts[1].trim().is_empty() {
        None
    } else {
        Some(parts[1].trim().to_string())
    };
    Ok((kind, schema, parts[2].trim().to_string()))
}

fn parse_env(raw: &str) -> ZqlResult<Environment> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dev" | "development" => Ok(Environment::Dev),
        "test" | "staging" => Ok(Environment::Test),
        "prod" | "production" => Ok(Environment::Prod),
        other => Err(ZqlError::bad_request(format_invalid_environment(other))),
    }
}

fn infer_db_type_from_url(url: &str) -> DbType {
    let lower = url.to_ascii_lowercase();
    if lower.contains("sqlite") {
        DbType::Sqlite
    } else if lower.contains("postgresql") || lower.starts_with("postgres://") {
        DbType::PostgreSql
    } else if lower.contains("mariadb") {
        DbType::MariaDb
    } else if lower.contains("mysql") {
        DbType::MySql
    } else if lower.contains("sqlserver") {
        DbType::SqlServer
    } else if lower.contains("clickhouse") {
        DbType::ClickHouse
    } else if lower.contains("oracle") {
        DbType::Oracle
    } else if lower.contains(":dm:") {
        DbType::Dameng
    } else {
        DbType::H2
    }
}

// ---------------------------------------------------------------------------
// Exact 20 MCP Tool Definitions (`tools/list`)
// ---------------------------------------------------------------------------

struct ToolHints {
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
}

fn tool_def(
    name: &str,
    description: &str,
    required: &[&str],
    props: Value,
    hints: ToolHints,
    output_props: Value,
) -> Value {
    let mut schema = Map::new();
    schema.insert("type".into(), json!("object"));
    schema.insert("properties".into(), props);
    schema.insert("required".into(), json!(required));
    json!({
        "name": name,
        "description": description,
        "inputSchema": Value::Object(schema),
        "annotations": {
            "readOnlyHint": hints.read_only,
            "destructiveHint": hints.destructive,
            "idempotentHint": hints.idempotent,
            "openWorldHint": hints.open_world,
        },
        "outputSchema": {
            "type": "object",
            "properties": output_props,
        },
    })
}

const RO_HINTS: ToolHints = ToolHints {
    read_only: true,
    destructive: false,
    idempotent: true,
    open_world: false,
};

const WRITE_HINTS: ToolHints = ToolHints {
    read_only: false,
    destructive: true,
    idempotent: false,
    open_world: false,
};

const MUTATE_IDEM_HINTS: ToolHints = ToolHints {
    read_only: false,
    destructive: false,
    idempotent: true,
    open_world: false,
};

const DESTRUCTIVE_IDEM_HINTS: ToolHints = ToolHints {
    read_only: false,
    destructive: true,
    idempotent: true,
    open_world: false,
};

fn script_task_output_props() -> Value {
    json!({
        "taskId": { "type": "integer" },
        "connectionId": { "type": "integer" },
        "connectionName": { "type": "string" },
        "status": { "type": "string" },
        "phase": { "type": ["string", "null"] },
        "transactionMode": { "type": "string" },
        "endOfFileAction": { "type": "string" },
        "statementTotal": { "type": "integer" },
        "statementDone": { "type": "integer" },
        "failedStartLine": { "type": ["integer", "null"] },
        "failedEndLine": { "type": ["integer", "null"] },
        "failedSql": { "type": ["string", "null"] },
        "compilationErrors": {},
        "message": { "type": ["string", "null"] },
        "cancelRequested": { "type": "boolean" },
        "startedAt": { "type": ["string", "null"] },
        "finishedAt": { "type": ["string", "null"] }
    })
}

/// Complete catalog of all 20 ZQL MCP tools matching `docs/architecture.md` §5.3.
pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "db_list_connections",
            "List database connections accessible to the authenticated MCP agent.",
            &[],
            json!({}),
            RO_HINTS,
            json!({
                "agentId": { "type": "string" },
                "allowProduction": { "type": "boolean" },
                "allowConnectionManagement": { "type": "boolean" },
                "connections": { "type": "array" },
                "total": { "type": "integer" }
            }),
        ),
        tool_def(
            "db_list_namespaces",
            "List schemas/catalogs in a database connection.",
            &["connectionId"],
            json!({
                "connectionId": { "type": "integer" },
                "keyword": { "type": "string" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "currentSchema": { "type": ["string", "null"] },
                "namespaces": { "type": "array" },
                "total": { "type": "integer" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" },
                "hasMore": { "type": "boolean" }
            }),
        ),
        tool_def(
            "db_search_objects",
            "Search or list tables and views in a database connection.",
            &["connectionId"],
            json!({
                "connectionId": { "type": "integer" },
                "schemaName": { "type": "string" },
                "keyword": { "type": "string" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "schemaName": { "type": ["string", "null"] },
                "keyword": { "type": ["string", "null"] },
                "objects": { "type": "array" },
                "total": { "type": "integer" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" },
                "hasMore": { "type": "boolean" }
            }),
        ),
        tool_def(
            "db_describe_object",
            "Inspect columns, primary keys, indexes, and foreign keys of a table or view.",
            &["connectionId", "objectName"],
            json!({
                "connectionId": { "type": "integer" },
                "objectName": { "type": "string" },
                "schemaName": { "type": "string" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "schemaName": { "type": ["string", "null"] },
                "name": { "type": "string" },
                "objectType": { "type": "string" },
                "remarks": { "type": ["string", "null"] },
                "primaryKeys": { "type": "array" },
                "columns": { "type": "array" },
                "indexes": { "type": "array" },
                "foreignKeys": { "type": "array" },
                "incomingForeignKeys": { "type": "array" },
                "structureVersion": { "type": "string" }
            }),
        ),
        tool_def(
            "db_get_object_ddl",
            "Retrieve native or synthesized DDL for a database object.",
            &["connectionId", "objectName"],
            json!({
                "connectionId": { "type": "integer" },
                "objectName": { "type": "string" },
                "schemaName": { "type": "string" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "schemaName": { "type": ["string", "null"] },
                "objectName": { "type": "string" },
                "ddl": { "type": "string" }
            }),
        ),
        tool_def(
            "db_browse_table",
            "Browse table rows with cursor pagination, filters, and sorting.",
            &["connectionId", "tableName"],
            json!({
                "connectionId": { "type": "integer" },
                "tableName": { "type": "string" },
                "schemaName": { "type": "string" },
                "cursor": { "type": "string" },
                "pageSize": { "type": "integer" },
                "filters": { "type": "array" },
                "sorts": { "type": "array" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "schemaName": { "type": ["string", "null"] },
                "tableName": { "type": "string" },
                "columns": { "type": "array" },
                "rows": { "type": "array" },
                "primaryKeys": { "type": "array" },
                "nextCursor": { "type": ["string", "null"] },
                "prevCursor": { "type": ["string", "null"] },
                "hasMore": { "type": "boolean" },
                "truncated": { "type": "boolean" },
                "truncationReason": { "type": ["string", "null"] },
                "elapsedMs": { "type": "integer" }
            }),
        ),
        tool_def(
            "db_query",
            "Execute a read-only SQL query with server-enforced row and cell caps.",
            &["connectionId", "query"],
            json!({
                "connectionId": { "type": "integer" },
                "query": { "type": "string" },
                "schemaName": { "type": "string" },
                "maxRows": { "type": "integer" },
                "offset": { "type": "integer" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "columns": { "type": "array" },
                "rows": { "type": "array" },
                "rowCount": { "type": "integer" },
                "offset": { "type": "integer" },
                "maxRows": { "type": "integer" },
                "hasMore": { "type": "boolean" },
                "truncated": { "type": "boolean" },
                "truncationReason": { "type": ["string", "null"] },
                "elapsedMs": { "type": "integer" },
                "warnings": { "type": "array" }
            }),
        ),
        tool_def(
            "db_explain",
            "Run EXPLAIN on a read-only SQL query and return execution plan insights.",
            &["connectionId", "query"],
            json!({
                "connectionId": { "type": "integer" },
                "query": { "type": "string" },
                "schemaName": { "type": "string" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "columns": { "type": "array" },
                "rows": { "type": "array" },
                "insights": { "type": "array" },
                "truncated": { "type": "boolean" },
                "truncationReason": { "type": ["string", "null"] },
                "elapsedMs": { "type": "integer" }
            }),
        ),
        tool_def(
            "db_export_query",
            "Export a read-only SQL query result in csv, json, sql, xml, markdown, or xlsx format.",
            &["connectionId", "query", "format"],
            json!({
                "connectionId": { "type": "integer" },
                "query": { "type": "string" },
                "format": { "type": "string" },
                "schemaName": { "type": "string" },
                "maxRows": { "type": "integer" },
                "targetTableName": { "type": "string" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "format": { "type": "string" },
                "fileName": { "type": "string" },
                "contentType": { "type": "string" },
                "encoding": { "type": "string" },
                "byteLength": { "type": "integer" },
                "rowCount": { "type": "integer" },
                "truncated": { "type": "boolean" },
                "rowLimit": { "type": ["integer", "null"] },
                "content": { "type": "string" }
            }),
        ),
        tool_def(
            "db_list_schema_objects",
            "List programmable/schema objects (VIEW, MATERIALIZED_VIEW, SEQUENCE, TRIGGER, PROCEDURE, FUNCTION).",
            &["connectionId", "kind"],
            json!({
                "connectionId": { "type": "integer" },
                "kind": { "type": "string" },
                "schemaName": { "type": "string" },
                "keyword": { "type": "string" },
                "statusFilter": { "type": "string" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "kind": { "type": "string" },
                "schemaName": { "type": ["string", "null"] },
                "items": { "type": "array" },
                "total": { "type": "integer" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" },
                "hasMore": { "type": "boolean" }
            }),
        ),
        tool_def(
            "db_get_schema_object",
            "Retrieve source code, compilation errors, and dependencies for a schema object.",
            &["connectionId", "objectKey"],
            json!({
                "connectionId": { "type": "integer" },
                "objectKey": { "type": "string" },
                "sourceOffset": { "type": "integer" },
                "sourceMaxChars": { "type": "integer" },
                "expectedSourceVersion": { "type": "string" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "objectKey": { "type": "string" },
                "kind": { "type": "string" },
                "schemaName": { "type": ["string", "null"] },
                "name": { "type": "string" },
                "source": { "type": "string" },
                "sourceOffset": { "type": "integer" },
                "sourceTotalChars": { "type": "integer" },
                "sourceHasMore": { "type": "boolean" },
                "sourceVersion": { "type": "string" },
                "compilationErrors": { "type": "array" },
                "dependencies": { "type": "array" }
            }),
        ),
        tool_def(
            "db_execute",
            "Execute a single DML or DDL statement (requires DATA_WRITE or FULL access).",
            &["connectionId", "statement"],
            json!({
                "connectionId": { "type": "integer" },
                "statement": { "type": "string" },
                "schemaName": { "type": "string" },
                "productionConfirmation": { "type": "string" },
                "unscopedMutationConfirmed": { "type": "boolean" }
            }),
            WRITE_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "columns": { "type": "array" },
                "rows": { "type": "array" },
                "affectedRows": { "type": "integer" },
                "elapsedMs": { "type": "integer" },
                "truncated": { "type": "boolean" },
                "truncationReason": { "type": ["string", "null"] },
                "warnings": { "type": "array" },
                "compilationErrors": { "type": "array" }
            }),
        ),
        tool_def(
            "db_execute_script",
            "Submit a multi-statement background SQL script with AUTOCOMMIT, BATCH, or SCRIPT transaction mode.",
            &[
                "connectionId",
                "script",
                "transactionMode",
                "endOfFileAction",
            ],
            json!({
                "connectionId": { "type": "integer" },
                "script": { "type": "string" },
                "schemaName": { "type": "string" },
                "transactionMode": { "type": "string", "enum": ["AUTOCOMMIT", "BATCH", "SCRIPT"] },
                "endOfFileAction": { "type": "string", "enum": ["COMMIT", "ROLLBACK"] },
                "productionConfirmation": { "type": "string" },
                "unscopedMutationConfirmed": { "type": "boolean" }
            }),
            WRITE_HINTS,
            script_task_output_props(),
        ),
        tool_def(
            "db_list_script_tasks",
            "List background SQL script tasks owned by the current MCP agent for a connection.",
            &["connectionId"],
            json!({
                "connectionId": { "type": "integer" },
                "activeOnly": { "type": "boolean" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" }
            }),
            RO_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "tasks": { "type": "array" },
                "total": { "type": "integer" },
                "page": { "type": "integer" },
                "pageSize": { "type": "integer" },
                "hasMore": { "type": "boolean" }
            }),
        ),
        tool_def(
            "db_script_status",
            "Inspect background SQL script status owned by the current MCP agent with optional long-polling (waitSeconds <= 60).",
            &["taskId"],
            json!({
                "taskId": { "type": "integer" },
                "waitSeconds": { "type": "integer" }
            }),
            RO_HINTS,
            script_task_output_props(),
        ),
        tool_def(
            "db_cancel_script",
            "Request cancellation of a running background SQL script task owned by the current MCP agent.",
            &["taskId"],
            json!({
                "taskId": { "type": "integer" }
            }),
            MUTATE_IDEM_HINTS,
            script_task_output_props(),
        ),
        tool_def(
            "db_test_connection",
            "Test an authorized saved connection by connectionId or a draft connection by jdbcUrl.",
            &[],
            json!({
                "connectionId": { "type": "integer" },
                "dbType": { "type": "string" },
                "driverMode": { "type": "string", "enum": ["auto", "native", "external-agent", "jdbc-agent"] },
                "jdbcUrl": { "type": "string" },
                "username": { "type": "string" },
                "password": { "type": "string" },
                "environment": { "type": "string" }
            }),
            ToolHints {
                read_only: true,
                destructive: false,
                idempotent: true,
                open_world: true,
            },
            json!({
                "ok": { "type": "boolean" },
                "elapsedMs": { "type": "integer" },
                "message": { "type": "string" },
                "serverInfo": {}
            }),
        ),
        tool_def(
            "db_create_connection",
            "Create a new database connection (requires allowConnectionManagement; autoGrant grants READ_ONLY).",
            &["name", "dbType", "jdbcUrl"],
            json!({
                "name": { "type": "string" },
                "dbType": { "type": "string" },
                "driverMode": { "type": "string", "enum": ["auto", "native", "external-agent", "jdbc-agent"] },
                "jdbcUrl": { "type": "string" },
                "username": { "type": "string" },
                "password": { "type": "string" },
                "environment": { "type": "string" },
                "readonly": { "type": "boolean" },
                "groupName": { "type": "string" },
                "tags": { "type": "string" },
                "defaultSchema": { "type": "string" },
                "description": { "type": "string" },
                "autoGrant": { "type": "boolean" },
                "productionConfirmation": { "type": "string" }
            }),
            ToolHints {
                read_only: false,
                destructive: false,
                idempotent: false,
                open_world: false,
            },
            json!({
                "connectionId": { "type": "integer" },
                "name": { "type": "string" },
                "dbType": { "type": "string" },
                "driverMode": { "type": "string" },
                "jdbcUrl": { "type": "string" },
                "environment": { "type": "string" },
                "readonly": { "type": "boolean" },
                "defaultSchema": { "type": ["string", "null"] },
                "groupName": { "type": ["string", "null"] },
                "description": { "type": ["string", "null"] },
                "autoGranted": { "type": "boolean" }
            }),
        ),
        tool_def(
            "db_update_connection",
            "Update an authorized existing database connection (requires allowConnectionManagement).",
            &["connectionId"],
            json!({
                "connectionId": { "type": "integer" },
                "name": { "type": "string" },
                "dbType": { "type": "string" },
                "driverMode": { "type": "string", "enum": ["auto", "native", "external-agent", "jdbc-agent"] },
                "jdbcUrl": { "type": "string" },
                "username": { "type": "string" },
                "password": { "type": "string" },
                "clearPassword": {
                    "type": "boolean",
                    "description": "Explicitly clear the stored database password (also satisfies the password re-entry guard when changing jdbcUrl, username, dbType, or ssh)."
                },
                "environment": { "type": "string" },
                "readonly": { "type": "boolean" },
                "groupName": { "type": "string" },
                "tags": { "type": "string" },
                "defaultSchema": { "type": "string" },
                "description": { "type": "string" },
                "ssh": {
                    "type": "object",
                    "description": "Optional SSH tunnel configuration. Omit or pass null to preserve existing SSH settings and secrets; set enabled=false to disable the tunnel and clear stored SSH secrets. Changing SSH target settings requires re-entering SSH credentials and either password or clearPassword=true.",
                    "required": ["enabled", "host", "port", "username", "authMode", "skipHostKeyCheck"],
                    "properties": {
                        "enabled": { "type": "boolean" },
                        "host": { "type": "string" },
                        "port": { "type": "integer", "minimum": 0, "maximum": 65535 },
                        "username": { "type": "string" },
                        "authMode": { "type": "string", "enum": ["PASSWORD", "PRIVATE_KEY"] },
                        "password": { "type": "string" },
                        "privateKey": { "type": "string" },
                        "passphrase": { "type": "string" },
                        "serverFingerprint": { "type": "string" },
                        "skipHostKeyCheck": { "type": "boolean" }
                    }
                },
                "productionConfirmation": { "type": "string" }
            }),
            MUTATE_IDEM_HINTS,
            json!({
                "connectionId": { "type": "integer" },
                "name": { "type": "string" },
                "dbType": { "type": "string" },
                "driverMode": { "type": "string" },
                "jdbcUrl": { "type": "string" },
                "environment": { "type": "string" },
                "readonly": { "type": "boolean" },
                "defaultSchema": { "type": ["string", "null"] },
                "groupName": { "type": ["string", "null"] },
                "description": { "type": ["string", "null"] }
            }),
        ),
        tool_def(
            "db_delete_connection",
            "Delete an authorized database connection with exact confirmName confirmation.",
            &["connectionId", "confirmName"],
            json!({
                "connectionId": { "type": "integer" },
                "confirmName": { "type": "string" }
            }),
            DESTRUCTIVE_IDEM_HINTS,
            json!({
                "deleted": { "type": "boolean" },
                "connectionId": { "type": "integer" },
                "name": { "type": "string" }
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::inflight_key;
    use serde_json::json;

    #[test]
    fn inflight_keys_are_scoped_to_agent_and_session() {
        let request_id = json!(7);
        assert_ne!(
            inflight_key("agent-a", Some("session-1"), &request_id),
            inflight_key("agent-b", Some("session-1"), &request_id)
        );
        assert_ne!(
            inflight_key("agent-a", Some("session-1"), &request_id),
            inflight_key("agent-a", Some("session-2"), &request_id)
        );
    }

    #[test]
    fn mcp_raw_value_success_preserves_explicit_nulls_without_double_serialization() {
        let structured = json!({
            "connectionId": 7,
            "remarks": null,
            "rows": [[1, null, ""]],
            "truncated": false
        });
        let raw_json = serde_json::to_string(&structured).unwrap();
        let raw_value = super::RawValue::from_string(raw_json).unwrap();
        let rpc_id = json!(42);
        let wire = serde_json::to_string(&super::JsonRpcOkRef {
            jsonrpc: "2.0",
            id: &rpc_id,
            result: super::McpToolCallSuccessRef {
                content: [super::McpTextContentRef {
                    kind: "text",
                    text: raw_value.get(),
                }],
                structured_content: raw_value.as_ref(),
                is_error: false,
            },
        })
        .unwrap();

        let parsed: serde_json::Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(parsed["jsonrpc"], "2.0");
        assert_eq!(parsed["id"], 42);
        assert_eq!(parsed["result"]["isError"], false);
        assert_eq!(parsed["result"]["structuredContent"], structured);
        assert!(
            parsed["result"]["structuredContent"]
                .as_object()
                .unwrap()
                .contains_key("remarks")
        );
        assert!(parsed["result"]["structuredContent"]["remarks"].is_null());
        let text_parsed: serde_json::Value =
            serde_json::from_str(parsed["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text_parsed, structured);

        // Verify cached tools/list returns all 20 tools identically
        let cached: serde_json::Value =
            serde_json::from_str(super::cached_mcp_tools_list_result().get()).unwrap();
        assert_eq!(cached["tools"].as_array().unwrap().len(), 20);
    }

    #[test]
    fn mcp_tool_definitions_declare_update_ssh_clear_password_and_script_schema_name() {
        let tools = super::mcp_tool_definitions();
        assert_eq!(tools.len(), 20);

        let update = tools
            .iter()
            .find(|t| t["name"] == "db_update_connection")
            .expect("db_update_connection tool");
        assert_eq!(update["inputSchema"]["required"], json!(["connectionId"]));
        let update_props = update["inputSchema"]["properties"].as_object().unwrap();
        assert_eq!(update_props["clearPassword"]["type"], "boolean");
        let ssh = &update_props["ssh"];
        assert_eq!(ssh["type"], "object");
        assert_eq!(
            ssh["required"],
            json!([
                "enabled",
                "host",
                "port",
                "username",
                "authMode",
                "skipHostKeyCheck"
            ])
        );
        let ssh_props = ssh["properties"].as_object().unwrap();
        for key in [
            "enabled",
            "host",
            "port",
            "username",
            "authMode",
            "password",
            "privateKey",
            "passphrase",
            "serverFingerprint",
            "skipHostKeyCheck",
        ] {
            assert!(
                ssh_props.contains_key(key),
                "db_update_connection.ssh missing property {key}"
            );
        }
        assert_eq!(
            ssh_props["authMode"]["enum"],
            json!(["PASSWORD", "PRIVATE_KEY"])
        );

        let script = tools
            .iter()
            .find(|t| t["name"] == "db_execute_script")
            .expect("db_execute_script tool");
        assert_eq!(
            script["inputSchema"]["required"],
            json!([
                "connectionId",
                "script",
                "transactionMode",
                "endOfFileAction"
            ])
        );
        assert_eq!(
            script["inputSchema"]["properties"]["schemaName"]["type"],
            "string"
        );

        // Tool definitions must remain strictly English (zero CJK)
        let serialized = serde_json::to_string(&tools).unwrap();
        assert!(
            !zql_core::i18n::contains_cjk(&serialized),
            "MCP tool definitions must not contain CJK characters"
        );
    }
}
