use super::*;
use crate::auth::AuthContext;
use zql_store::{
    AppAccessTokenRecord, AppUserRecord, NewAuditEvent,
    rbac_repo::admin::{AccessPolicy, GroupInput, UserInput},
};

const ALL: [Perm; 7] = [
    Perm::ViewMetadata,
    Perm::Query,
    Perm::Export,
    Perm::DataWrite,
    Perm::Ddl,
    Perm::BackupRestore,
    Perm::ConnectionAdmin,
];

fn admin(state: &ServerState, headers: &HeaderMap, write: bool) -> ApiResult<AuthContext> {
    let ctx = resolve_auth_context(state, headers, write)?;
    ctx.require_admin()?;
    Ok(ctx)
}
fn audit(state: &ServerState, ctx: AuthContext, action: &str, id: impl std::fmt::Display) {
    let _ = state.services.store.append_audit_log(&NewAuditEvent {
        actor: ctx.actor,
        action: action.into(),
        target: Some(id.to_string()),
        ..Default::default()
    });
}
fn user_id(ctx: &AuthContext) -> Option<i64> {
    ctx.user.as_ref().map(|u| u.id)
}

pub(super) async fn create_user(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<UserInput>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    let user = state
        .services
        .store
        .save_local_user(None, user_id(&ctx), &req)?;
    audit(&state, ctx, "USER_CREATE", user.id);
    Ok(Json(json!(user)))
}
pub(super) async fn update_user(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(req): Json<UserInput>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    let previous = state.services.store.get_user(id)?;
    let user = state
        .services
        .store
        .save_local_user(Some(id), user_id(&ctx), &req)?;
    if user.role != previous.role {
        audit(&state, ctx.clone(), "USER_ROLE_CHANGE", id);
    }
    if !user.enabled && previous.enabled {
        audit(&state, ctx.clone(), "USER_DISABLE", id);
    }
    audit(&state, ctx, "USER_UPDATE", id);
    Ok(Json(json!(user)))
}
pub(super) async fn delete_user(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    state.services.store.delete_local_user(id, user_id(&ctx))?;
    audit(&state, ctx, "USER_DELETE", id);
    Ok(Json(json!({"ok":true})))
}

fn group_view(group: &zql_store::AppUserGroupRecord) -> Value {
    let mut value = json!(group);
    value["externalMemberUserIds"] = json!([]);
    value
}
pub(super) async fn groups(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    Ok(Json(json!(
        state
            .services
            .store
            .list_user_groups()?
            .iter()
            .map(group_view)
            .collect::<Vec<_>>()
    )))
}
pub(super) async fn create_group(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(input): Json<GroupInput>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    let group = state.services.store.save_user_group(None, &input)?;
    audit(&state, ctx, "GROUP_CREATE", group.id);
    Ok(Json(group_view(&group)))
}
pub(super) async fn update_group(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(input): Json<GroupInput>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    let group = state.services.store.save_user_group(Some(id), &input)?;
    audit(&state, ctx, "GROUP_UPDATE", id);
    Ok(Json(group_view(&group)))
}
pub(super) async fn delete_group(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    state.services.store.delete_user_group(id)?;
    audit(&state, ctx, "GROUP_DELETE", id);
    Ok(Json(json!({"ok":true})))
}

pub(super) async fn templates(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    Ok(Json(json!([
        {"key":"READ_ONLY","name":"只读分析","description":"浏览元数据、执行查询、导出结果","permissions":&ALL[..3]},
        {"key":"DEVELOPER","name":"开发人员","description":"读写数据并维护表结构","permissions":&ALL[..5]},
        {"key":"OPERATIONS","name":"运维人员","description":"维护数据库并执行备份恢复","permissions":&ALL[..6]},
        {"key":"CONNECTION_OWNER","name":"连接管理员","description":"管理指定连接的所有功能","permissions":[Perm::ConnectionAdmin]}
    ])))
}
fn policy_response(state: &ServerState, id: i64) -> ApiResult<Json<Value>> {
    let mut value = json!(state.services.store.access_policy(id)?);
    value["connectionId"] = json!(id);
    value["availablePermissions"] = json!(ALL);
    Ok(Json(value))
}
pub(super) async fn policy(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    policy_response(&state, id)
}
pub(super) async fn save_policy(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(input): Json<AccessPolicy>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    state.services.store.replace_access_policy(id, &input)?;
    audit(&state, ctx, "CONNECTION_ACCESS_UPDATE", id);
    policy_response(&state, id)
}

pub(super) async fn my_permissions(
    State(state): State<ServerState>,
    headers: HeaderMap,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_authenticated()?;
    let raw = raw
        .unwrap_or_default()
        .replace("%2C", ",")
        .replace("%2c", ",");
    let mut result = json!({});
    let connections = state.services.engine.list_connections()?;
    for text in raw
        .split('&')
        .filter_map(|s| s.strip_prefix("connectionIds="))
        .flat_map(|s| s.split(','))
    {
        let id = text
            .parse::<i64>()
            .map_err(|_| ZqlError::bad_request("连接编号无效。"))?;
        if !connections.iter().any(|c| c.id == id) || ctx.check_connection_scope(id).is_err() {
            result[id.to_string()] = json!([]);
            continue;
        }
        let granted = if let Some(user) = &ctx.user {
            let perms = state
                .services
                .store
                .evaluate_connection_permissions(user.id, id)?;
            ALL.iter()
                .copied()
                .filter(|p| perms.contains(p))
                .collect::<Vec<_>>()
        } else {
            ALL.to_vec()
        };
        result[id.to_string()] = json!(granted);
    }
    Ok(Json(result))
}

pub(super) fn token_view(user: &AppUserRecord, t: &AppAccessTokenRecord) -> Value {
    let mut value = json!(t);
    value["username"] = json!(user.username);
    value["displayName"] = json!(user.display_name);
    value["active"] = json!(
        user.enabled
            && user.auth_version == t.issued_auth_version
            && t.revoked_at.is_none()
            && t.expires_at.as_deref().is_none_or(
                |s| chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|v| v > Utc::now())
            )
    );
    value
}
pub(super) fn validate_scope(
    state: &ServerState,
    user: &AppUserRecord,
    scope: &str,
    ids: &[i64],
) -> ApiResult<()> {
    if !matches!(scope, "ALL" | "SELECTED") || (scope == "SELECTED") == ids.is_empty() {
        return Err(ZqlError::bad_request("令牌范围与连接列表不符。").into());
    }
    for &id in ids {
        state.services.store.get_connection(id)?;
        if state
            .services
            .store
            .evaluate_connection_permissions(user.id, id)?
            .is_empty()
        {
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                "不能授权无权访问的连接。",
            )
            .into());
        }
    }
    Ok(())
}
pub(super) async fn admin_tokens(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    let mut result = Vec::new();
    for user in state.services.store.list_users()? {
        for token in state.services.store.list_user_access_tokens(user.id)? {
            result.push(token_view(&user, &token));
        }
    }
    Ok(Json(json!(result)))
}
pub(super) async fn admin_revoke_token(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    state.services.store.revoke_access_token(&id)?;
    audit(&state, ctx, "TOKEN_REVOKE", id);
    Ok(Json(json!({"ok":true})))
}
pub(super) async fn token_connections(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, false)?;
    ctx.require_non_pat()?;
    let mut result = Vec::new();
    for c in state.services.engine.list_connections()? {
        if let Some(uid) = user_id(&ctx)
            && state
                .services
                .store
                .evaluate_connection_permissions(uid, c.id)?
                .is_empty()
        {
            continue;
        }
        result.push(
            json!({"id":c.id,"name":c.name,"dbType":c.db_type.code(),"environment":c.environment,
            "shared":state.services.store.access_policy(c.id)?.access_mode=="SHARED"}),
        );
    }
    Ok(Json(json!(result)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TokenScope {
    connection_scope: String,
    connection_ids: Option<Vec<i64>>,
}
pub(super) async fn change_token_scope(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(input): Json<TokenScope>,
) -> ApiResult<Json<Value>> {
    let ctx = resolve_auth_context(&state, &headers, true)?;
    ctx.require_non_pat()?;
    let user = ctx
        .user
        .as_ref()
        .ok_or_else(|| ZqlError::bad_request("修改令牌需要登录。"))?;
    let scope = input.connection_scope.to_ascii_uppercase();
    let ids = input.connection_ids.unwrap_or_default();
    validate_scope(&state, user, &scope, &ids)?;
    state
        .services
        .store
        .change_token_connections(user.id, &id, &scope, &ids)?;
    let token = state
        .services
        .store
        .list_user_access_tokens(user.id)?
        .into_iter()
        .find(|t| t.id == id)
        .ok_or_else(|| ZqlError::bad_request("令牌不存在。"))?;
    let result = token_view(user, &token);
    audit(&state, ctx, "TOKEN_UPDATE_SCOPE", id);
    Ok(Json(result))
}

pub(super) async fn alert_status(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    admin(&state, &headers, false)?;
    Ok(Json(json!(state.services.store.alert_status())))
}

pub(super) async fn test_alert(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&state, &headers, true)?;
    state.services.store.append_audit_log(&NewAuditEvent {
        actor: ctx.actor,
        action: "AUDIT_ALERT_TEST".into(),
        target: Some("audit:webhook".into()),
        detail: Some("管理员发送测试安全告警".into()),
        ..Default::default()
    })?;
    Ok(Json(json!({"ok":true})))
}

use zql_store::connections::archive::Envelope;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ExportArchive {
    passphrase: String,
    connection_ids: Option<Vec<i64>>,
    include_mcp: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Conflict {
    Skip,
    Rename,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ImportArchive {
    passphrase: String,
    archive: Envelope,
    on_conflict: Option<Conflict>,
    import_mcp: Option<bool>,
}
pub(super) async fn archive_export(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(req): Json<ExportArchive>,
) -> ApiResult<Json<Envelope>> {
    let ctx = admin(&s, &h, true)?;
    let store = s.services.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        store.export_legacy_archive(
            &ctx.actor,
            &req.passphrase,
            &req.connection_ids.unwrap_or_default(),
            req.include_mcp.unwrap_or(false),
        )
    })
    .await
    .map_err(|_| ZqlError::internal("归档导出任务失败。"))??;
    Ok(Json(result))
}
pub(super) async fn archive_import(
    State(s): State<ServerState>,
    h: HeaderMap,
    Json(req): Json<ImportArchive>,
) -> ApiResult<Json<Value>> {
    let ctx = admin(&s, &h, true)?;
    let store = s.services.store.clone();
    let result = tokio::task::spawn_blocking(move || {
        store.import_legacy_archive(
            &ctx.actor,
            &req.passphrase,
            req.archive,
            matches!(req.on_conflict, Some(Conflict::Rename)),
            req.import_mcp.unwrap_or(true),
        )
    })
    .await
    .map_err(|_| ZqlError::internal("归档导入任务失败。"))??;
    Ok(Json(result))
}
