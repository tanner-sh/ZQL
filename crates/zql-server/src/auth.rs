use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use zql_core::{ConnectionPermission, ErrorCode, ZqlError, ZqlResult};
use zql_ops::AppServices;
use zql_store::{AppAccessTokenRecord, AppUserRecord, Store};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const SESSION_COOKIE_NAME: &str = "zql_session";
pub const CSRF_HEADER_NAME: &str = "x-csrf-token";
const DEFAULT_SESSION_TTL_HOURS: i64 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerMode {
    Desktop,
    Web,
}

impl ServerMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Web => "web",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AuthMode {
    Disabled,
    Local,
}

impl AuthMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "DISABLED",
            Self::Local => "LOCAL",
        }
    }
}

#[derive(Clone, Debug)]
pub struct WebSession {
    pub session_id: String,
    pub user_id: i64,
    pub issued_auth_version: i64,
    pub csrf_token: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct SessionStore {
    sessions: RwLock<HashMap<String, WebSession>>,
}

impl SessionStore {
    pub fn create(&self, user: &AppUserRecord) -> WebSession {
        let session = WebSession {
            session_id: Uuid::new_v4().to_string(),
            user_id: user.id,
            issued_auth_version: user.auth_version,
            csrf_token: Uuid::new_v4().to_string(),
            expires_at: Utc::now() + Duration::hours(DEFAULT_SESSION_TTL_HOURS),
        };
        if let Ok(mut guard) = self.sessions.write() {
            guard.insert(session.session_id.clone(), session.clone());
        }
        session
    }

    pub fn get(&self, session_id: &str) -> Option<WebSession> {
        let now = Utc::now();
        if let Ok(guard) = self.sessions.read()
            && let Some(sess) = guard.get(session_id)
            && sess.expires_at > now
        {
            return Some(sess.clone());
        }
        None
    }

    pub fn remove(&self, session_id: &str) {
        if let Ok(mut guard) = self.sessions.write() {
            guard.remove(session_id);
        }
    }
}

#[derive(Clone, Debug)]
pub struct McpSession {
    pub id: String,
    pub agent_id: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct McpSessionStore {
    sessions: RwLock<HashMap<String, McpSession>>,
}

impl McpSessionStore {
    pub fn invalidate(&self, agent: Option<&str>) {
        let mut sessions = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        sessions.retain(|_, session| agent.is_some_and(|id| id != session.agent_id));
    }

    pub fn create(&self, agent_id: &str) -> McpSession {
        let now = Utc::now();
        let sess = McpSession {
            id: Uuid::new_v4().to_string(),
            agent_id: agent_id.to_string(),
            created_at: now,
            last_used_at: now,
        };
        if let Ok(mut guard) = self.sessions.write() {
            guard.insert(sess.id.clone(), sess.clone());
        }
        sess
    }

    pub fn touch(&self, session_id: &str, agent_id: &str, ttl_minutes: i32) -> ZqlResult<()> {
        let ttl = Duration::minutes(i64::from(ttl_minutes.max(1)));
        let now = Utc::now();
        let mut guard = self.sessions.write().map_err(|_| {
            ZqlError::internal("MCP session store lock poisoned")
        })?;
        guard.retain(|_, s| now - s.last_used_at <= ttl);
        let Some(sess) = guard.get_mut(session_id) else {
            return Err(ZqlError::new(
                404,
                ErrorCode::SessionRequired,
                "MCP 会话不存在或已过期，请重新执行 initialize。",
            ));
        };
        if sess.agent_id != agent_id {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                "MCP 会话不属于当前代理身份。",
            ));
        }
        sess.last_used_at = now;
        Ok(())
    }

    pub fn remove(&self, session_id: &str) -> bool {
        self.sessions
            .write()
            .ok()
            .and_then(|mut g| g.remove(session_id))
            .is_some()
    }
}

/// Ownership metadata for an in-flight SQL execution initiated through `zql-server`.
#[derive(Clone, Debug)]
pub struct TrackedExecution {
    pub connection_id: i64,
    pub actor: String,
}

/// RAII guard that removes an in-flight `execution_id -> TrackedExecution` entry when dropped.
pub struct ExecutionScopeGuard {
    map: Arc<RwLock<HashMap<String, TrackedExecution>>>,
    execution_id: Option<String>,
}

impl Drop for ExecutionScopeGuard {
    fn drop(&mut self) {
        if let Some(exec_id) = self.execution_id.take()
            && let Ok(mut guard) = self.map.write()
        {
            guard.remove(&exec_id);
        }
    }
}

/// Shared Axum router state.
#[derive(Clone)]
pub struct ServerState {
    pub services: Arc<AppServices>,
    pub mode: ServerMode,
    pub auth_mode: AuthMode,
    pub sessions: Arc<SessionStore>,
    pub mcp_sessions: Arc<McpSessionStore>,
    pub mcp_inflight: Arc<Mutex<HashMap<String, CancellationToken>>>,
    /// Maps active manual transaction UUID -> `connection_id` for PAT/RBAC scope checks.
    pub tx_connections: Arc<RwLock<HashMap<String, i64>>>,
    /// Maps background script record ID -> coordinator operation ID for cancellation.
    pub(crate) migration_plans: crate::api::migration::PlanCache,
    pub(crate) restore_plans: Arc<Mutex<HashMap<String, (i64, String)>>>,
    pub script_op_ids: Arc<RwLock<HashMap<i64, String>>>,
    /// Maps in-flight server SQL `execution_id` -> owning `(connection_id, actor)` for cancel checks.
    pub execution_connections: Arc<RwLock<HashMap<String, TrackedExecution>>>,
}

impl ServerState {
    pub fn new(services: Arc<AppServices>, mode: ServerMode, auth_mode: AuthMode) -> Self {
        Self {
            services,
            mode,
            auth_mode,
            sessions: Arc::new(SessionStore::default()),
            mcp_sessions: Arc::new(McpSessionStore::default()),
            mcp_inflight: Arc::new(Mutex::new(HashMap::new())),
            tx_connections: Arc::new(RwLock::new(HashMap::new())),
            migration_plans: Default::default(),
            restore_plans: Default::default(),
            script_op_ids: Arc::new(RwLock::new(HashMap::new())),
            execution_connections: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Register an in-flight SQL execution's owning connection and actor until the returned guard drops.
    pub fn track_execution(
        &self,
        execution_id: Option<&str>,
        connection_id: i64,
        actor: &str,
    ) -> ExecutionScopeGuard {
        let tracked = execution_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(ref id) = tracked
            && let Ok(mut guard) = self.execution_connections.write()
        {
            guard.insert(
                id.clone(),
                TrackedExecution {
                    connection_id,
                    actor: actor.to_string(),
                },
            );
        }
        ExecutionScopeGuard {
            map: self.execution_connections.clone(),
            execution_id: tracked,
        }
    }
}

/// Authenticated caller context resolved from request headers/cookies.
#[derive(Clone, Debug)]
pub struct AuthContext {
    pub authenticated: bool,
    pub auth_type: String,
    pub actor: String,
    pub user: Option<AppUserRecord>,
    pub pat: Option<AppAccessTokenRecord>,
    pub session_id: Option<String>,
    pub csrf_token: Option<String>,
}

impl AuthContext {
    /// 客户端可复用执行编号，取消范围限定到原会话或原令牌。
    pub(crate) fn execution_key(&self, id: &str) -> String {
        let scope = serde_json::json!([
            self.auth_type, self.actor, self.session_id,
            self.user.as_ref().map(|u|u.id), self.pat.as_ref().map(|p|&p.id), id,
        ]);
        format!("http:{}",zql_store::CryptoService::sha256_hex(scope.to_string().as_bytes()))
    }


    pub fn is_pat(&self) -> bool {
        self.pat.is_some()
    }

    pub fn require_authenticated(&self) -> ZqlResult<()> {
        if !self.authenticated {
            return Err(ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                "请先登录或提供有效的 Personal Access Token。",
            ));
        }
        Ok(())
    }

    /// Personal Access Tokens are strictly blocked from admin & token management endpoints.
    pub fn require_non_pat(&self) -> ZqlResult<()> {
        self.require_authenticated()?;
        if self.is_pat() {
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                "个人访问令牌（PAT）禁止访问管理员或令牌管理接口。",
            ));
        }
        Ok(())
    }

    pub fn require_admin(&self) -> ZqlResult<()> {
        self.require_non_pat()?;
        if self.auth_type == "DISABLED" {
            return Ok(());
        }
        let is_admin = self
            .user
            .as_ref()
            .is_some_and(|u| u.role.eq_ignore_ascii_case("ADMIN"));
        if !is_admin {
            return Err(ZqlError::forbidden(
                ErrorCode::AdminRequired,
                "该操作需要管理员权限。",
            ));
        }
        Ok(())
    }

    /// Require `ADMIN` (or `AuthMode::Disabled`) for connection mutation & pool management endpoints.
    pub fn require_connection_admin(
        &self,
        _store: &Store,
        _connection_id: Option<i64>,
    ) -> ZqlResult<()> {
        self.require_admin()
    }

    pub fn check_connection_scope(&self, connection_id: i64) -> ZqlResult<()> {
        self.require_authenticated()?;
        if let Some(ref token) = self.pat
            && !Store::token_allows_connection(token, connection_id)
        {
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format!("当前访问令牌无权访问连接 #{connection_id}。"),
            ));
        }
        Ok(())
    }

    pub fn require_permissions(
        &self,
        store: &Store,
        connection_id: i64,
        required: &[zql_core::ConnectionPermission],
    ) -> ZqlResult<()> {
        self.check_connection_scope(connection_id)?;
        if self.auth_type == "DISABLED" {
            return Ok(());
        }
        if let Some(user) = &self.user {
            let granted = store.evaluate_connection_permissions(user.id, connection_id)?;
            if required.iter().all(|p| granted.contains(p)) {
                return Ok(());
            }
        }
        Err(ZqlError::forbidden(
            ErrorCode::ConnectionAccessDenied,
            format!("当前账号无权对连接 #{connection_id} 执行此操作。"),
        ))
    }

    /// Resolve effective RBAC permissions for `connection_id` after verifying authentication and
    /// PAT connection scope. Returns `Ok(None)` in `AuthMode::Disabled` (unrestricted desktop mode).
    pub fn evaluate_connection_permissions(
        &self,
        store: &Store,
        connection_id: i64,
    ) -> ZqlResult<Option<HashSet<ConnectionPermission>>> {
        self.check_connection_scope(connection_id)?;
        if self.auth_type == "DISABLED" {
            return Ok(None);
        }
        let user = self.user.as_ref().ok_or_else(|| {
            ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                "请先登录或提供有效的 Personal Access Token。",
            )
        })?;
        let perms = store.evaluate_connection_permissions(user.id, connection_id)?;
        Ok(Some(perms))
    }

    /// Require at least one effective RBAC permission on `connection_id` (plus PAT scope when applicable).
    pub fn check_any_connection_permission(
        &self,
        store: &Store,
        connection_id: i64,
    ) -> ZqlResult<()> {
        if let Some(perms) = self.evaluate_connection_permissions(store, connection_id)?
            && perms.is_empty()
        {
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format!("当前用户无权访问连接 #{connection_id}。"),
            ));
        }
        Ok(())
    }

    /// Require a specific `ConnectionPermission` on `connection_id` (plus PAT scope when applicable).
    pub fn check_connection_permission(
        &self,
        store: &Store,
        connection_id: i64,
        required: ConnectionPermission,
    ) -> ZqlResult<()> {
        if let Some(perms) = self.evaluate_connection_permissions(store, connection_id)?
            && !perms.contains(&required)
        {
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format!("当前用户对连接 #{connection_id} 缺少所需权限 {required:?}。"),
            ));
        }
        Ok(())
    }

    /// Require at least one of the listed `ConnectionPermission`s on `connection_id`.
    pub fn check_connection_permissions_any(
        &self,
        store: &Store,
        connection_id: i64,
        required: &[ConnectionPermission],
    ) -> ZqlResult<()> {
        if let Some(perms) = self.evaluate_connection_permissions(store, connection_id)?
            && !required.iter().any(|p| perms.contains(p))
        {
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format!("当前用户对连接 #{connection_id} 缺少所需访问权限。"),
            ));
        }
        Ok(())
    }

    /// Check whether the caller has at least one effective RBAC permission on `connection_id`
    /// while also honoring PAT scope.
    pub fn allows_connection_with_store(&self, store: &Store, connection_id: i64) -> bool {
        if self.check_connection_scope(connection_id).is_err() {
            return false;
        }
        if self.auth_type == "DISABLED" {
            return true;
        }
        let Some(ref user) = self.user else {
            return false;
        };
        store
            .evaluate_connection_permissions(user.id, connection_id)
            .map(|perms| !perms.is_empty())
            .unwrap_or(false)
    }

    /// Check whether the caller holds a specific `ConnectionPermission` on `connection_id`
    /// while also honoring PAT scope.
    pub fn has_connection_permission(
        &self,
        store: &Store,
        connection_id: i64,
        required: ConnectionPermission,
    ) -> bool {
        if self.check_connection_scope(connection_id).is_err() {
            return false;
        }
        if self.auth_type == "DISABLED" {
            return true;
        }
        let Some(ref user) = self.user else {
            return false;
        };
        store
            .evaluate_connection_permissions(user.id, connection_id)
            .map(|perms| perms.contains(&required))
            .unwrap_or(false)
    }
}

/// Resolve caller identity from headers/cookies according to `state.auth_mode`.
pub fn resolve_auth_context(
    state: &ServerState,
    headers: &HeaderMap,
    require_csrf_on_session: bool,
) -> ZqlResult<AuthContext> {
    if state.auth_mode == AuthMode::Disabled {
        let actor = headers
            .get("x-user")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("desktop")
            .to_string();
        return Ok(AuthContext {
            authenticated: true,
            auth_type: "DISABLED".to_string(),
            actor,
            user: None,
            pat: None,
            session_id: None,
            csrf_token: None,
        });
    }

    // 1. Bearer PAT (`Authorization: Bearer zql_pat_*`)
    if let Some(bearer) = extract_bearer_token(headers) {
        let verified = state
            .services
            .store
            .verify_access_token(bearer, None)?
            .ok_or_else(|| {
                ZqlError::new(
                    401,
                    ErrorCode::AuthRequired,
                    "访问令牌无效、已过期或已吊销。",
                )
            })?;
        return Ok(AuthContext {
            authenticated: true,
            auth_type: "PAT".to_string(),
            actor: verified.user.username.clone(),
            user: Some(verified.user),
            pat: Some(verified.token),
            session_id: None,
            csrf_token: None,
        });
    }

    // 2. Session Cookie (`Cookie: zql_session=<id>`)
    if let Some(session_id) = extract_cookie(headers, SESSION_COOKIE_NAME)
        && let Some(sess) = state.sessions.get(&session_id)
        && let Ok(user) = state.services.store.get_user(sess.user_id)
        && user.enabled
        && user.auth_version == sess.issued_auth_version
    {
        if require_csrf_on_session {
            let provided_csrf = headers
                .get(CSRF_HEADER_NAME)
                .and_then(|v| v.to_str().ok())
                .map(str::trim);
            if provided_csrf != Some(sess.csrf_token.as_str()) {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    "缺少或无效的 CSRF 令牌。",
                ));
            }
        }
        return Ok(AuthContext {
            authenticated: true,
            auth_type: "SESSION".to_string(),
            actor: user.username.clone(),
            user: Some(user),
            pat: None,
            session_id: Some(sess.session_id),
            csrf_token: Some(sess.csrf_token),
        });
    }

    Ok(AuthContext {
        authenticated: false,
        auth_type: "NONE".to_string(),
        actor: "anonymous".to_string(),
        user: None,
        pat: None,
        session_id: None,
        csrf_token: None,
    })
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    let rest = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?;
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.trim().split_once('=')
            && k.trim() == name
        {
            let val = v.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Extract URL-decoded `X-Production-Confirmation` header if present.
pub fn extract_production_confirmation(headers: &HeaderMap) -> Option<String> {
    let raw = headers
        .get("x-production-confirmation")
        .and_then(|v| v.to_str().ok())?
        .trim();
    if raw.is_empty() {
        return None;
    }
    Some(percent_decode(raw))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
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

/// Convert `ZqlError` into a standardized Axum JSON error response.
pub struct ApiError(pub ZqlError);

impl From<ZqlError> for ApiError {
    fn from(value: ZqlError) -> Self {
        Self(value)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(self.0)).into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[cfg(test)]
mod cancellation_scope_tests {
    use super::*;

    #[test]
    fn same_execution_number_is_isolated_between_sessions() {
        let mut caller = AuthContext {
            actor: "employee".into(),
            auth_type: "SESSION".into(),
            session_id: Some("one".into()),
            user: None, csrf_token: None, authenticated: true, pat: None,
        };
        let key = caller.execution_key("sql-1");
        assert_eq!(key, caller.execution_key("sql-1"));
        caller.session_id = Some("two".into());
        assert_ne!(key, caller.execution_key("sql-1"));
        assert_ne!(key, caller.execution_key(&key));
    }
}
