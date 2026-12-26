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

pub(super) async fn query_page(
    state: State<ServerState>,
    headers: HeaderMap,
    Json(mut req): Json<HttpSqlRequest>,
) -> ApiResult<Response> {
    use zql_core::{FilterOperator as Op, SortDirection, TableFilterRule, TableSortRule};
    let mut query = req.query.take().unwrap_or_default();
    if let Some(column) = req.sort_column.take().filter(|s| !s.is_empty()) {
        let direction = match req
            .sort_direction
            .as_deref()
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
    for rule in req.filters.take().unwrap_or_default() {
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
    req.query = Some(query);
    post_sql_query(state, headers, Json(req)).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HistoryQuery {
    connection_id: i64,
    keyword: Option<String>,
    limit: Option<usize>,
    scope: Option<String>,
    days: Option<u32>,
}

impl HistoryQuery {
    fn actor(&self, state: &ServerState, ctx: &AuthContext) -> ApiResult<Option<String>> {
        ctx.require_permissions(&state.services.store, self.connection_id, &[Perm::Query])?;
        match self
            .scope
            .as_deref()
            .unwrap_or("mine")
            .to_ascii_lowercase()
            .as_str()
        {
            "all" => {
                ctx.require_admin()?;
                Ok(None)
            }
            "mine" => Ok(ctx.user.as_ref().map(|_| ctx.actor.clone())),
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
    let rows = state.services.store.list_sql_history(&SqlHistoryQuery {
        connection_id: Some(q.connection_id),
        actor: q.actor(&state, &ctx)?,
        keyword: q.keyword,
        limit: q.limit,
        ..Default::default()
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
    let actor = q.actor(&state, &ctx)?;
    let days = q.days.unwrap_or(7).clamp(1, 365);
    let since = (Utc::now() - chrono::Duration::days(days.into())).to_rfc3339();
    let stats = state
        .services
        .store
        .history_window(q.connection_id, actor.as_deref(), &since)?;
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
            .to_ascii_uppercase();
        if !matches!(scope.as_str(), "PERSONAL" | "SHARED")
            || self.sql.trim().is_empty()
            || self.name.trim().is_empty()
        {
            return Err(ZqlError::bad_request(ApiMsg::SnippetInvalidFields.text()).into());
        }
        Ok(SqlSnippetRequest {
            name: self.name,
            description: self.description,
            sql_text: self.sql,
            db_type: self.db_type,
            tags: self.tags,
            parameters_json: self.parameters.map(|p| json!(p).to_string()),
            visibility: Some(if user.is_none() {
                "SHARED".into()
            } else {
                scope
            }),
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
