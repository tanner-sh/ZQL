use super::*;
use zql_core::{Environment, McpAccessLevel};
use zql_store::{McpAgentRecord, McpSettings, NewAuditEvent};

fn admin(state: &ServerState, headers: &HeaderMap, write: bool) -> ApiResult<String> {
    let ctx = resolve_auth_context(state, headers, write)?;
    ctx.require_admin()?;
    Ok(ctx.actor)
}

fn audit(state: &ServerState, actor: String, action: &str, agent: Option<&str>) {
    let _ = crate::security::append_audit_with_context(
        &state.services.store,
        NewAuditEvent {
            actor,
            action: action.into(),
            target: agent.map(str::to_string),
            ..Default::default()
        },
    );
}

fn agent_view(agent: &McpAgentRecord) -> Value {
    let mut value = json!(agent);
    value["grants"] = json!(
        agent
            .connections
            .iter()
            .map(|g| json!({"connectionId":g.connection_id,"accessLevel":g.access_level}))
            .collect::<Vec<_>>()
    );
    if let Some(obj) = value.as_object_mut() {
        obj.remove("connections");
    }
    value
}
fn config(state: &ServerState) -> ApiResult<Json<Value>> {
    let store = &state.services.store;
    let settings = store.get_mcp_settings()?;
    let mut limits = json!(settings);
    if let Some(obj) = limits.as_object_mut() {
        for field in [
            "enabled",
            "createdAt",
            "updatedAt",
            "scriptMaxConcurrentPerConnection",
        ] {
            obj.remove(field);
        }
    }
    limits["maxScriptsPerConnection"] = json!(settings.script_max_concurrent_per_connection);
    let agents = store
        .list_mcp_agents()?
        .iter()
        .map(agent_view)
        .collect::<Vec<_>>();
    let connections=state.services.engine.list_connections()?.iter().map(|c|json!({
        "id":c.id,"name":c.name,"dbType":c.db_type.code(),"environment":c.environment,"readonly":c.readonly
    })).collect::<Vec<_>>();
    Ok(Json(
        json!({"enabled":settings.enabled,"endpointPath":"/mcp","allowedOrigins":store.list_mcp_allowed_origins()?,
        "limits":limits,"agents":agents,"connections":connections}),
    ))
}
pub(super) async fn mcp_config(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    config(&state)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConfigRequest {
    allowed_origins: Vec<String>,
    limits: serde_json::Map<String, Value>,
}

fn validate_limits(s: &McpSettings) -> ApiResult<()> {
    let limits = [
        (s.default_query_rows, s.max_query_rows),
        (s.max_query_rows, 5000),
        (s.max_result_cells, 200000),
        (s.max_result_text_chars, 20000000),
        (s.max_cell_text_chars, s.max_result_text_chars.min(100000)),
        (s.max_sql_chars, 1000000),
        (s.query_timeout_seconds, 300),
        (s.execute_timeout_seconds, 300),
        (s.metadata_page_size, s.max_metadata_page_size),
        (s.max_metadata_page_size, 1000),
        (s.table_page_size, s.max_table_page_size),
        (s.max_table_page_size, 1000),
        (s.script_max_concurrent_per_connection, 16),
        (s.session_ttl_minutes, 1440),
    ];
    if limits.iter().any(|&(v, max)| v < 1 || v > max)
        || !(64..=10240).contains(&s.export_max_kilobytes)
    {
        return Err(ZqlError::bad_request(ApiMsg::McpConfigOutOfRange.text()).into());
    }
    Ok(())
}

pub(super) async fn update_mcp_config(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<ConfigRequest>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let store = &state.services.store;
    let mut settings = json!(store.get_mcp_settings()?);
    for (mut k, v) in req.limits {
        if k == "maxScriptsPerConnection" {
            k = "scriptMaxConcurrentPerConnection".into()
        }
        if v.is_null() {
            continue;
        }
        if !settings[&k].is_number() || !v.is_i64() {
            return Err(ZqlError::bad_request(ApiMsg::McpLimitFieldInvalid.text()).into());
        }
        settings[&k] = v;
    }
    let settings: McpSettings = serde_json::from_value(settings)
        .map_err(|_| ZqlError::bad_request(ApiMsg::McpLimitOutOfRange.text()))?;
    validate_limits(&settings)?;
    if req.allowed_origins.len() > 100 {
        return Err(ZqlError::bad_request(ApiMsg::McpMaxOriginsExceeded.text()).into());
    }
    let mut origins = Vec::new();
    for raw in req.allowed_origins {
        let uri: axum::http::Uri = raw
            .trim()
            .parse()
            .map_err(|_| ZqlError::bad_request(ApiMsg::McpInvalidOrigin.text()))?;
        if !matches!(uri.scheme_str(), Some("http" | "https"))
            || uri.host().is_none()
            || uri.path() != "/"
            || uri.query().is_some()
            || raw.contains(['@', '#', '*'])
            || raw.len() > 500
        {
            return Err(ZqlError::bad_request(ApiMsg::McpOriginHttpOnly.text()).into());
        }
        origins.push(raw.trim().trim_end_matches('/').to_ascii_lowercase());
    }
    store.save_mcp_configuration(&settings, Some(&origins))?;
    state.invalidate_mcp_cache();
    audit(&state, actor, "MCP_CONFIG_UPDATE", None);
    config(&state)
}
#[derive(Deserialize)]
pub(super) struct Status {
    enabled: bool,
}
pub(super) async fn mcp_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<Status>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let mut settings = state.services.store.get_mcp_settings()?;
    settings.enabled = req.enabled;
    state.services.store.update_mcp_settings(&settings)?;
    state.invalidate_mcp_cache();
    if !req.enabled {
        state.mcp_sessions.invalidate(None);
    }
    audit(&state, actor, "MCP_STATUS_UPDATE", None);
    config(&state)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    connection_id: i64,
    access_level: McpAccessLevel,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AgentRequest {
    agent_id: Option<String>,
    enabled: Option<bool>,
    grants: Vec<Grant>,
    #[serde(default)]
    allow_production: bool,
    #[serde(default)]
    allow_connection_management: bool,
}
impl AgentRequest {
    fn grants(&self, state: &ServerState) -> ApiResult<Vec<(i64, McpAccessLevel)>> {
        if self.grants.len() > 200 || (self.grants.is_empty() && !self.allow_connection_management)
        {
            return Err(ZqlError::bad_request(ApiMsg::McpGrantsRequiredOrTooMany.text()).into());
        }
        let mut seen = std::collections::HashSet::new();
        self.grants
            .iter()
            .map(|g| {
                let conn = state.services.store.get_connection(g.connection_id)?;
                if !seen.insert(conn.id)
                    || (conn.readonly && g.access_level != McpAccessLevel::ReadOnly)
                    || (conn.environment == Environment::Prod && !self.allow_production)
                {
                    return Err(
                        ZqlError::bad_request(ApiMsg::McpGrantDuplicateOrConflict.text()).into(),
                    );
                }
                Ok((conn.id, g.access_level))
            })
            .collect()
    }
}
fn agent_id(state: &ServerState, id: i64) -> ApiResult<String> {
    Ok(state
        .services
        .store
        .list_mcp_agents()?
        .into_iter()
        .find(|a| a.id == id)
        .ok_or_else(|| ZqlError::not_found(ErrorCode::NotFound, ApiMsg::McpAgentNotFound.text()))?
        .agent_id)
}
pub(super) async fn create_agent(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<AgentRequest>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let id = req.agent_id.as_deref().unwrap_or_default().trim();
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(ZqlError::bad_request(ApiMsg::McpAgentIdInvalid.text()).into());
    }
    let saved = state.services.store.create_mcp_agent(
        id,
        req.allow_production,
        req.allow_connection_management,
        &req.grants(&state)?,
    )?;
    audit(&state, actor, "MCP_AGENT_CREATE", Some(id));
    Ok(Json(
        json!({"agent":agent_view(&saved.agent),"credential":format!("{id}.{}",saved.api_key)}),
    ))
}
pub(super) async fn update_agent(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<AgentRequest>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let id = agent_id(&state, id)?;
    let enabled = req
        .enabled
        .ok_or_else(|| ZqlError::bad_request(ApiMsg::McpMissingEnabled.text()))?;
    let record = state.services.store.save_mcp_agent(
        &id,
        &req.grants(&state)?,
        Some((
            enabled,
            req.allow_production,
            req.allow_connection_management,
        )),
    )?;
    state.mcp_sessions.invalidate(Some(&id));
    audit(&state, actor, "MCP_AGENT_UPDATE", Some(&id));
    Ok(Json(agent_view(&record)))
}
pub(super) async fn rotate_agent(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let id = agent_id(&state, id)?;
    let key = state.services.store.rotate_mcp_agent_key(&id)?;
    state.mcp_sessions.invalidate(Some(&id));
    audit(&state, actor, "MCP_AGENT_ROTATE", Some(&id));
    Ok(Json(
        json!({"agent":agent_view(&state.services.store.get_mcp_agent(&id)?),"credential":format!("{id}.{key}")}),
    ))
}
pub(super) async fn delete_agent(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let actor = admin(&state, &headers, true)?;
    let id = agent_id(&state, id)?;
    state.services.store.delete_mcp_agent(&id)?;
    state.mcp_sessions.invalidate(Some(&id));
    audit(&state, actor, "MCP_AGENT_DELETE", Some(&id));
    Ok(Json(json!({"ok":true,"message":"deleted"})))
}
