use super::*;
use crate::auth::AuthContext;
use zql_store::{SqlHistoryQuery, SqlHistoryRecord, SqlSnippetRecord, SqlSnippetRequest};

#[derive(Deserialize)]
pub(super) struct SqlText {
    sql: String,
}

pub(super) async fn parse_parameters(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<SqlText>,
) -> ApiResult<Json<Value>> {
    resolve_auth_context(&state, &headers, true)?.require_authenticated()?;
    Ok(Json(json!(zql_dialects::SqlParameters::parse(&req.sql))))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Parameter {
    Plain(CellValue),
    Typed {
        #[serde(rename = "type")]
        kind: String,
        value: Option<String>,
    },
}

impl Parameter {
    fn convert(self) -> Result<CellValue, &'static str> {
        let (kind, value) = match self {
            Self::Plain(v) => return Ok(v),
            Self::Typed { kind, value } => (kind, value),
        };
        let kind = kind.to_ascii_uppercase();
        let Some(value) = value else {
            return Ok(CellValue::Null);
        };
        match kind.as_str() {
            "TEXT" => Ok(CellValue::from(value)),
            "INTEGER" => value
                .parse()
                .map(CellValue::Int)
                .map_err(|_| ApiMsg::SqlParamInvalidInt.text()),
            "BOOLEAN" => match value.to_ascii_lowercase().as_str() {
                "true" | "1" => Ok(CellValue::Bool(true)),
                "false" | "0" => Ok(CellValue::Bool(false)),
                _ => Err(ApiMsg::SqlParamInvalidBool.text()),
            },
            "DECIMAL" => {
                if !value.parse::<f64>().is_ok_and(|v| v.is_finite()) {
                    return Err(ApiMsg::SqlParamInvalidDecimal.text());
                }
                // 保留十进制原文，避免在 HTTP 层舍入高精度值。
                Ok(CellValue::from(value))
            }
            "DATE" => chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d")
                .map(|_| CellValue::from(value))
                .map_err(|_| ApiMsg::SqlParamInvalidDate.text()),
            "TIMESTAMP" => chrono::NaiveDateTime::parse_from_str(
                &value.replace('T', " "),
                "%Y-%m-%d %H:%M:%S%.f",
            )
            .map(|_| CellValue::from(value))
            .map_err(|_| ApiMsg::SqlParamInvalidTimestamp.text()),
            _ => Err(ApiMsg::SqlParamUnsupportedType.text()),
        }
    }
}

pub(super) fn decode_parameters<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<HashMap<String, CellValue>>, D::Error> {
    let input = Option::<HashMap<String, Parameter>>::deserialize(d)?;
    input
        .map(|params| {
            if params.len() > 100 {
                return Err(serde::de::Error::custom(ApiMsg::SqlParamTooMany.text()));
            }
            params
                .into_iter()
                .map(|(k, v)| Ok((k, v.convert().map_err(serde::de::Error::custom)?)))
                .collect()
        })
        .transpose()
}

#[derive(Deserialize)]
pub(super) struct ResultFilter {
    column: String,
    operator: String,
    value: Option<String>,
}

pub(super) fn normalize_sql_page_query(
    existing: Option<TableQuery>,
    sort_column: Option<String>,
    sort_direction: Option<&str>,
    filters: Option<Vec<ResultFilter>>,
) -> ApiResult<TableQuery> {
    use zql_core::{FilterOperator as Op, SortDirection, TableFilterRule, TableSortRule};
    let mut query = existing.unwrap_or_default();
    if let Some(column) = sort_column.filter(|s| !s.is_empty()) {
        let direction = match sort_direction
            .unwrap_or("ASC")
            .to_ascii_uppercase()
            .as_str()
        {
            "ASC" => SortDirection::Asc,
            "DESC" => SortDirection::Desc,
            _ => return Err(ZqlError::bad_request(ApiMsg::InvalidSortDirection.text()).into()),
        };
        query.sorts.push(TableSortRule { column, direction });
    }
    for rule in filters.unwrap_or_default() {
        let operator = match rule.operator.to_ascii_lowercase().as_str() {
            "empty" => Op::IsNull,
            "notempty" => Op::IsNotNull,
            "equals" | "eq" => Op::Eq,
            "notequals" | "ne" => Op::Ne,
            "contains" => Op::Contains,
            "notcontains" => Op::NotContains,
            _ => return Err(ZqlError::bad_request(ApiMsg::InvalidFilterOperator.text()).into()),
        };
        query.filters.push(TableFilterRule {
            column: rule.column,
            operator,
            value: rule.value,
            second_value: None,
            values: vec![],
        });
    }
    Ok(query)
}

pub(super) async fn query_page(
    state: State<ServerState>,
    headers: HeaderMap,
    Json(mut req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    let query = normalize_sql_page_query(
        req.query.take(),
        req.sort_column.take(),
        req.sort_direction.as_deref(),
        req.filters.take(),
    )?;
    req.query = Some(query);
    post_sql_query(state, headers, Json(req)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryQuery {
    connection_id: i64,
    keyword: Option<String>,
    status: Option<String>,
    actor: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    scope: Option<String>,
    days: Option<u32>,
}

enum EffectiveHistoryActor {
    Any,
    Only(String),
    EmptyResult,
}

impl HistoryQuery {
    fn normalized_status(&self) -> Option<String> {
        self.status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase)
    }

    fn effective_actor(
        &self,
        state: &ServerState,
        ctx: &AuthContext,
    ) -> ApiResult<EffectiveHistoryActor> {
        ctx.require_permissions(&state.services.store, self.connection_id, &[Perm::Query])?;
        let requested_actor = self
            .actor
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        match self
            .scope
            .as_deref()
            .unwrap_or("mine")
            .to_ascii_lowercase()
            .as_str()
        {
            "all" => {
                ctx.require_admin()?;
                Ok(match requested_actor {
                    Some(a) => EffectiveHistoryActor::Only(a),
                    None => EffectiveHistoryActor::Any,
                })
            }
            "mine" => {
                if ctx.user.is_some() {
                    if let Some(ref req_actor) = requested_actor
                        && req_actor != &ctx.actor
                    {
                        return Ok(EffectiveHistoryActor::EmptyResult);
                    }
                    Ok(EffectiveHistoryActor::Only(ctx.actor.clone()))
                } else {
                    Ok(match requested_actor {
                        Some(a) => EffectiveHistoryActor::Only(a),
                        None => EffectiveHistoryActor::Any,
                    })
                }
            }
            _ => Err(ZqlError::bad_request(ApiMsg::InvalidHistoryScope.text()).into()),
        }
    }
}

fn public_history(row: &SqlHistoryRecord) -> Value {
    let mut value = json!(row);
    value["sql"] = json!(row.sql_text);
    value["type"] = json!(row.sql_type);
    value
}

pub(super) async fn history(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let actor = match q.effective_actor(&state, &ctx)? {
        EffectiveHistoryActor::Any => None,
        EffectiveHistoryActor::Only(a) => Some(a),
        EffectiveHistoryActor::EmptyResult => return Ok(Json(json!([]))),
    };
    let status = q.normalized_status();
    let rows = state.services.store.list_sql_history(&SqlHistoryQuery {
        connection_id: Some(q.connection_id),
        status,
        actor,
        keyword: q.keyword,
        limit: q.limit,
        offset: q.offset,
    })?;
    Ok(Json(json!(
        rows.iter().map(public_history).collect::<Vec<_>>()
    )))
}

pub(super) async fn history_stats(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    let days = q.days.unwrap_or(7).clamp(1, 365);
    let actor = match q.effective_actor(&state, &ctx)? {
        EffectiveHistoryActor::Any => None,
        EffectiveHistoryActor::Only(a) => Some(a),
        EffectiveHistoryActor::EmptyResult => {
            return Ok(Json(json!({
                "days": days,
                "summary": zql_store::HistorySummary {
                    total: 0,
                    failed: 0,
                    average_ms: 0,
                    slowest_ms: 0,
                },
                "slowest": [],
                "failures": [],
                "busiest": []
            })));
        }
    };
    let status = q.normalized_status();
    let since = (Utc::now() - chrono::Duration::days(days.into())).to_rfc3339();
    let stats = state.services.store.history_window_filtered(
        q.connection_id,
        actor.as_deref(),
        status.as_deref(),
        &since,
    )?;
    Ok(Json(json!({"days":days,"summary":stats.summary,
        "slowest":stats.slowest.iter().map(public_history).collect::<Vec<_>>(),
        "failures":stats.failures,"busiest":stats.busiest})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnippetFilter {
    keyword: Option<String>,
    db_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SnippetBody {
    name: String,
    description: Option<String>,
    sql: String,
    db_type: Option<String>,
    tags: Option<String>,
    parameters: Option<Vec<Value>>,
    visibility: Option<String>,
}

impl SnippetBody {
    fn request(self, ctx: &AuthContext) -> ApiResult<SqlSnippetRequest> {
        let user = ctx.user.as_ref().map(|u| u.id);
        let scope = self
            .visibility
            .unwrap_or_else(|| "PERSONAL".into())
            .trim()
            .to_ascii_uppercase();
        if !matches!(scope.as_str(), "PERSONAL" | "SHARED")
            || self.sql.trim().is_empty()
            || self.name.trim().is_empty()
        {
            return Err(ZqlError::bad_request(ApiMsg::SnippetInvalidFields.text()).into());
        }
        let store_visibility = if user.is_none() || scope == "SHARED" {
            "SHARED"
        } else {
            "PRIVATE"
        };
        Ok(SqlSnippetRequest {
            name: self.name,
            description: self.description,
            sql_text: self.sql,
            db_type: self.db_type,
            tags: self.tags,
            parameters_json: self.parameters.map(|p| json!(p).to_string()),
            visibility: Some(store_visibility.into()),
            owner_user_id: user,
            actor: Some(ctx.actor.clone()),
        })
    }
}

fn editable(ctx: &AuthContext, s: &SqlSnippetRecord) -> bool {
    ctx.auth_type == "DISABLED"
        || ctx
            .user
            .as_ref()
            .is_some_and(|u| Some(u.id) == s.owner_user_id)
}
fn snippet_response(ctx: &AuthContext, s: &SqlSnippetRecord) -> Value {
    let mut value = json!(s);
    value["sql"] = json!(s.sql_text);
    value["editable"] = json!(editable(ctx, s));
    if s.visibility == "PRIVATE" {
        value["visibility"] = json!("PERSONAL");
    }
    value["parameters"] = s
        .parameters_json
        .as_ref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!([]));
    value
}
fn check_snippet(state: &ServerState, ctx: &AuthContext, id: i64, write: bool) -> ApiResult<()> {
    ctx.require_authenticated()?;
    let s = state.services.store.get_sql_snippet(id)?;
    if !editable(ctx, &s) && (write || s.visibility != "SHARED") {
        return Err(ZqlError::forbidden(
            ErrorCode::AccessDenied,
            ApiMsg::SnippetAccessDenied.text(),
        )
        .into());
    }
    Ok(())
}
pub(super) async fn list_snippets(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<SnippetFilter>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let rows = state
        .services
        .store
        .list_sql_snippets(ctx.user.as_ref().map(|u| u.id), q.keyword.as_deref())?;
    let result: Vec<_> = rows
        .iter()
        .filter(|s| editable(&ctx, s) || s.visibility == "SHARED")
        .filter(|s| {
            q.db_type.as_ref().is_none_or(|db| {
                s.db_type
                    .as_ref()
                    .is_none_or(|v| v.eq_ignore_ascii_case(db))
            })
        })
        .map(|s| snippet_response(&ctx, s))
        .collect();
    Ok(Json(json!(result)))
}
pub(super) async fn create_snippet(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<SnippetBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_authenticated()?;
    Ok(Json(snippet_response(
        &ctx,
        &state
            .services
            .store
            .create_sql_snippet(&req.request(&ctx)?)?,
    )))
}
pub(super) async fn update_snippet(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<SnippetBody>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_snippet(&state, &ctx, id, true)?;
    Ok(Json(snippet_response(
        &ctx,
        &state
            .services
            .store
            .update_sql_snippet(id, &req.request(&ctx)?)?,
    )))
}
pub(super) async fn delete_snippet(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_snippet(&state, &ctx, id, true)?;
    state.services.store.delete_sql_snippet(id)?;
    Ok(Json(json!({"ok":true})))
}
pub(super) async fn use_snippet(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    check_snippet(&state, &ctx, id, false)?;
    Ok(Json(snippet_response(
        &ctx,
        &state.services.store.mark_sql_snippet_used(id)?,
    )))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectionId {
    connection_id: i64,
}

pub(super) async fn sessions(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ConnectionId>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_permissions(
        &state.services.store,
        q.connection_id,
        &[Perm::ViewMetadata],
    )?;
    let mut overview = state
        .services
        .engine
        .sessions
        .inspect_sessions(q.connection_id)
        .await?;
    overview.page.can_kill &= ctx.has_permissions(
        &state.services.store,
        q.connection_id,
        &[Perm::ConnectionAdmin],
    );
    Ok(Json(json!(overview.page)))
}
pub(super) async fn kill_session(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(q): Query<ConnectionId>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_permissions(
        &state.services.store,
        q.connection_id,
        &[Perm::ConnectionAdmin],
    )?;
    state
        .services
        .engine
        .sessions
        .kill_session(
            q.connection_id,
            &id,
            extract_production_confirmation(&headers).as_deref(),
            &ctx.actor,
        )
        .await?;
    Ok(Json(json!({"ok":true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_store::{AppUserRecord, Store};

    fn local_ctx(user: AppUserRecord) -> AuthContext {
        AuthContext {
            authenticated: true,
            auth_type: "SESSION".into(),
            actor: user.username.clone(),
            user: Some(user),
            pat: None,
            session_id: Some("sess-1".into()),
            csrf_token: Some("csrf-1".into()),
            store: None,
        }
    }

    fn disabled_ctx() -> AuthContext {
        AuthContext {
            authenticated: true,
            auth_type: "DISABLED".into(),
            actor: "desktop".into(),
            user: None,
            pat: None,
            session_id: None,
            csrf_token: None,
            store: None,
        }
    }

    fn body_with_visibility(name: &str, visibility: Option<&str>) -> SnippetBody {
        SnippetBody {
            name: name.into(),
            description: None,
            sql: "SELECT 1".into(),
            db_type: Some("sqlite".into()),
            tags: None,
            parameters: None,
            visibility: visibility.map(ToOwned::to_owned),
        }
    }

    #[test]
    fn snippet_body_maps_personal_to_store_private_in_local_mode_and_roundtrips() {
        let store = Store::open_in_memory("snippet-visibility-test-key").unwrap();
        let alice = store
            .create_local_user("alice", "Alice", "AlicePass#2026!", "OPERATOR")
            .unwrap();
        let bob = store
            .create_local_user("bob", "Bob", "BobPass#2026!!", "OPERATOR")
            .unwrap();
        let alice_ctx = local_ctx(alice.clone());

        // Explicit PERSONAL maps to PRIVATE in store and back to PERSONAL in HTTP response
        let req_personal = body_with_visibility("my-query", Some("PERSONAL"))
            .request(&alice_ctx)
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(req_personal.visibility.as_deref(), Some("PRIVATE"));
        assert_eq!(req_personal.owner_user_id, Some(alice.id));
        let saved = store.create_sql_snippet(&req_personal).unwrap();
        assert_eq!(saved.visibility, "PRIVATE");
        let resp = snippet_response(&alice_ctx, &saved);
        assert_eq!(resp["visibility"], "PERSONAL");
        assert_eq!(resp["editable"], true);

        // Omitted visibility defaults to PERSONAL -> PRIVATE
        let req_default = body_with_visibility("default-personal", None)
            .request(&alice_ctx)
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(req_default.visibility.as_deref(), Some("PRIVATE"));

        // SHARED remains SHARED
        let req_shared = body_with_visibility("team-query", Some("SHARED"))
            .request(&alice_ctx)
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(req_shared.visibility.as_deref(), Some("SHARED"));
        let shared = store.create_sql_snippet(&req_shared).unwrap();
        assert_eq!(snippet_response(&alice_ctx, &shared)["visibility"], "SHARED");

        // Another user cannot see Alice's PERSONAL/PRIVATE snippet via store listing
        let bob_rows = store.list_sql_snippets(Some(bob.id), None).unwrap();
        assert!(bob_rows.iter().all(|s| s.id != saved.id));
        assert!(bob_rows.iter().any(|s| s.id == shared.id));

        // Disabled mode (no user) keeps SHARED
        let req_disabled = body_with_visibility("desktop-query", Some("PERSONAL"))
            .request(&disabled_ctx())
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(req_disabled.visibility.as_deref(), Some("SHARED"));

        // Invalid visibility still returns 400 BadRequest
        let err = body_with_visibility("bad-scope", Some("PUBLIC"))
            .request(&alice_ctx)
            .map_err(|e| e.0)
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, ErrorCode::BadRequest);
    }
}
