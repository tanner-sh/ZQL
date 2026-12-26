use axum::Json;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock};
use tokio::sync::{Mutex, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::{ConnectionPermission, ErrorCode, ZqlError, ZqlResult};
use zql_ops::AppServices;
use zql_store::{AppAccessTokenRecord, AppUserRecord, McpSettings, NewAuditEvent, Store};

use crate::i18n::auth::{
    AuthMsg, format_connection_access_denied, format_connection_admin_denied,
    format_connection_missing_any_permission, format_connection_missing_permission,
    format_connection_operation_denied, format_pat_connection_denied,
};
use crate::security::{
    LoginRateLimiter, TrustedProxies, append_audit_with_context, cookie_secure_from_env,
    current_audit_context,
};
use crate::web_static::static_dir_from_env;

pub const SESSION_COOKIE_NAME: &str = "zql_session";
pub const CSRF_HEADER_NAME: &str = "x-csrf-token";
const DEFAULT_SESSION_TTL_HOURS: i64 = 12;
pub const DEFAULT_MAX_SESSIONS: usize = 10_000;
pub const DEFAULT_MAX_MCP_SESSIONS: usize = 2_000;
pub const DEFAULT_MAX_MCP_SESSIONS_PER_AGENT: usize = 200;
pub const DEFAULT_MCP_SESSION_TTL_MINUTES: i32 = 60;
pub const DEFAULT_MAX_SSE_STREAMS: usize = 128;
pub const DEFAULT_SSE_MAX_DURATION_SECS: u64 = 30 * 60;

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

pub struct SessionStore {
    sessions: RwLock<HashMap<String, WebSession>>,
    max_sessions: usize,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_MAX_SESSIONS)
    }
}

impl SessionStore {
    pub fn with_capacity(max_sessions: usize) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            max_sessions: max_sessions.max(1),
        }
    }

    pub fn create(&self, user: &AppUserRecord) -> WebSession {
        let now = Utc::now();
        let session = WebSession {
            session_id: Uuid::new_v4().to_string(),
            user_id: user.id,
            issued_auth_version: user.auth_version,
            csrf_token: Uuid::new_v4().to_string(),
            expires_at: now + Duration::hours(DEFAULT_SESSION_TTL_HOURS),
        };
        if let Ok(mut guard) = self.sessions.write() {
            guard.retain(|_, s| s.expires_at > now);
            while guard.len() >= self.max_sessions {
                if let Some(oldest_id) = guard
                    .iter()
                    .min_by_key(|(_, s)| s.expires_at)
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_id);
                } else {
                    break;
                }
            }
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
        // Lazy cleanup if expired
        if let Ok(mut guard) = self.sessions.write()
            && guard.get(session_id).is_some_and(|s| s.expires_at <= now)
        {
            guard.remove(session_id);
        }
        None
    }

    pub fn remove(&self, session_id: &str) {
        if let Ok(mut guard) = self.sessions.write() {
            guard.remove(session_id);
        }
    }

    pub fn prune_expired(&self) -> usize {
        let now = Utc::now();
        if let Ok(mut guard) = self.sessions.write() {
            let before = guard.len();
            guard.retain(|_, s| s.expires_at > now);
            before.saturating_sub(guard.len())
        } else {
            0
        }
    }

    pub fn len(&self) -> usize {
        self.sessions.read().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[derive(Clone, Debug)]
pub struct McpSession {
    pub id: String,
    pub agent_id: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
}

struct McpSessionEntry {
    agent_id: String,
    last_used_ms: AtomicI64,
    last_used_seq: AtomicU64,
}

const MCP_SESSION_SWEEP_INTERVAL_MS: i64 = 30_000;

pub struct McpSessionStore {
    sessions: RwLock<HashMap<String, McpSessionEntry>>,
    last_cleanup_ms: AtomicI64,
    next_seq: AtomicU64,
    max_sessions: usize,
    max_per_agent: usize,
}

impl Default for McpSessionStore {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_MAX_MCP_SESSIONS, DEFAULT_MAX_MCP_SESSIONS_PER_AGENT)
    }
}

impl McpSessionStore {
    pub fn with_capacity(max_sessions: usize, max_per_agent: usize) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            last_cleanup_ms: AtomicI64::new(0),
            next_seq: AtomicU64::new(1),
            max_sessions: max_sessions.max(1),
            max_per_agent: max_per_agent.max(1),
        }
    }

    pub fn invalidate(&self, agent: Option<&str>) {
        let mut sessions = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        sessions.retain(|_, session| agent.is_some_and(|id| id != session.agent_id));
    }

    pub fn create(&self, agent_id: &str) -> McpSession {
        self.create_with_ttl(agent_id, DEFAULT_MCP_SESSION_TTL_MINUTES)
    }

    pub fn create_with_ttl(&self, agent_id: &str, ttl_minutes: i32) -> McpSession {
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let ttl_ms = i64::from(ttl_minutes.max(1)).saturating_mul(60_000);
        let id = Uuid::new_v4().to_string();
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let sess = McpSession {
            id: id.clone(),
            agent_id: agent_id.to_string(),
            created_at: now,
            last_used_at: now,
        };
        if let Ok(mut guard) = self.sessions.write() {
            guard.retain(|_, s| {
                now_ms.saturating_sub(s.last_used_ms.load(Ordering::Acquire)) <= ttl_ms
            });
            // Enforce per-agent LRU cap
            loop {
                let agent_count = guard.values().filter(|s| s.agent_id == agent_id).count();
                if agent_count < self.max_per_agent {
                    break;
                }
                if let Some(oldest_id) = guard
                    .iter()
                    .filter(|(_, s)| s.agent_id == agent_id)
                    .min_by_key(|(_, s)| {
                        (
                            s.last_used_ms.load(Ordering::Acquire),
                            s.last_used_seq.load(Ordering::Acquire),
                        )
                    })
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_id);
                } else {
                    break;
                }
            }
            // Enforce global LRU cap
            while guard.len() >= self.max_sessions {
                if let Some(oldest_id) = guard
                    .iter()
                    .min_by_key(|(_, s)| {
                        (
                            s.last_used_ms.load(Ordering::Acquire),
                            s.last_used_seq.load(Ordering::Acquire),
                        )
                    })
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_id);
                } else {
                    break;
                }
            }
            guard.insert(
                id,
                McpSessionEntry {
                    agent_id: agent_id.to_string(),
                    last_used_ms: AtomicI64::new(now_ms),
                    last_used_seq: AtomicU64::new(seq),
                },
            );
        }
        sess
    }

    pub fn prune_expired(&self, ttl_minutes: i32) -> usize {
        let ttl_ms = i64::from(ttl_minutes.max(1)).saturating_mul(60_000);
        let now_ms = Utc::now().timestamp_millis();
        if let Ok(mut guard) = self.sessions.write() {
            let before = guard.len();
            guard.retain(|_, s| {
                now_ms.saturating_sub(s.last_used_ms.load(Ordering::Acquire)) <= ttl_ms
            });
            before.saturating_sub(guard.len())
        } else {
            0
        }
    }

    pub fn len(&self) -> usize {
        self.sessions.read().map(|g| g.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn touch(&self, session_id: &str, agent_id: &str, ttl_minutes: i32) -> ZqlResult<()> {
        let ttl_ms = i64::from(ttl_minutes.max(1)).saturating_mul(60_000);
        let now_ms = Utc::now().timestamp_millis();

        // Hot path: acquire read lock only and update per-session atomic timestamp.
        let expired = {
            let guard = self
                .sessions
                .read()
                .map_err(|_| ZqlError::internal("MCP session store lock poisoned"))?;
            let Some(entry) = guard.get(session_id) else {
                return Err(ZqlError::new(
                    404,
                    ErrorCode::SessionRequired,
                    AuthMsg::McpSessionMissingOrExpired.text(),
                ));
            };
            let last_ms = entry.last_used_ms.load(Ordering::Acquire);
            if now_ms.saturating_sub(last_ms) > ttl_ms {
                true
            } else {
                if entry.agent_id != agent_id {
                    return Err(ZqlError::forbidden(
                        ErrorCode::AccessDenied,
                        AuthMsg::McpSessionOwnerMismatch.text(),
                    ));
                }
                entry.last_used_ms.store(now_ms, Ordering::Release);
                entry.last_used_seq.store(
                    self.next_seq.fetch_add(1, Ordering::Relaxed),
                    Ordering::Release,
                );
                false
            }
        };

        if expired {
            if let Ok(mut guard) = self.sessions.write()
                && let Some(entry) = guard.get(session_id)
                && now_ms.saturating_sub(entry.last_used_ms.load(Ordering::Acquire)) > ttl_ms
            {
                guard.remove(session_id);
            }
            return Err(ZqlError::new(
                404,
                ErrorCode::SessionRequired,
                AuthMsg::McpSessionMissingOrExpired.text(),
            ));
        }

        // Low-frequency opportunistic sweep under write lock (at most once per 30s).
        let prev_cleanup = self.last_cleanup_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev_cleanup) >= MCP_SESSION_SWEEP_INTERVAL_MS
            && self
                .last_cleanup_ms
                .compare_exchange(prev_cleanup, now_ms, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            && let Ok(mut guard) = self.sessions.write()
        {
            guard.retain(|_, s| {
                now_ms.saturating_sub(s.last_used_ms.load(Ordering::Acquire)) <= ttl_ms
            });
        }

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

/// Cached snapshot of `mcp_settings` + `mcp_allowed_origin`, versioned by
/// `Store::mcp_config_version()` so `/mcp` hot requests never hit SQLite on steady state while
/// staying instantaneously consistent across HTTP updates, archive imports, and direct store edits.
#[derive(Clone, Debug)]
pub struct CachedMcpConfig {
    pub version: u64,
    pub settings: McpSettings,
    pub allowed_origins: Arc<Vec<String>>,
}

/// In-flight MCP tool execution cancellation handle scoped by unique invocation token
/// so concurrent requests reusing the same JSON-RPC `id` never overwrite or remove each other.
#[derive(Clone, Debug)]
pub struct InflightMcpCall {
    pub token: Uuid,
    pub cancel: CancellationToken,
    pub exec_id: String,
}

/// Shared Axum router state.
#[derive(Clone)]
pub struct ServerState {
    pub services: Arc<AppServices>,
    pub mode: ServerMode,
    pub auth_mode: AuthMode,
    pub sessions: Arc<SessionStore>,
    pub mcp_sessions: Arc<McpSessionStore>,
    pub mcp_config_cache: Arc<RwLock<Option<CachedMcpConfig>>>,
    pub mcp_inflight: Arc<Mutex<HashMap<String, Vec<InflightMcpCall>>>>,
    /// Maps active manual transaction UUID -> `connection_id` for PAT/RBAC scope checks.
    pub tx_connections: Arc<RwLock<HashMap<String, i64>>>,
    /// Maps background script record ID -> coordinator operation ID for cancellation.
    pub(crate) migration_plans: crate::api::migration::PlanCache,
    pub(crate) restore_plans: Arc<Mutex<HashMap<String, (i64, String)>>>,
    pub script_op_ids: Arc<RwLock<HashMap<i64, String>>>,
    /// Maps uploaded SQL file execution ID -> optional `schemaName` preserved until execution completes.
    pub(crate) sql_file_schemas: Arc<StdMutex<HashMap<i64, String>>>,
    /// Maps in-flight server SQL `execution_id` -> owning `(connection_id, actor)` for cancel checks.
    pub execution_connections: Arc<RwLock<HashMap<String, TrackedExecution>>>,
    /// Trusted proxy IP/CIDR list (`ZQL_TRUSTED_PROXIES`).
    pub trusted_proxies: Arc<TrustedProxies>,
    /// Dual-dimension login brute-force limiter.
    pub login_limiter: Arc<LoginRateLimiter>,
    /// Whether `Set-Cookie` includes the `Secure` attribute (`ZQL_COOKIE_SECURE`).
    pub cookie_secure: bool,
    /// Optional custom static frontend directory for `ServerMode::Web`.
    pub static_dir: Option<PathBuf>,
    /// Global server shutdown cancellation token (closes all active SSE streams).
    pub shutdown_token: CancellationToken,
    /// Max lifetime of a single SSE stream before sending reconnect hint (default 30 min).
    pub sse_max_duration: std::time::Duration,
    /// Concurrency cap shared across `/api` and `/mcp` SSE endpoints.
    pub sse_permits: Arc<tokio::sync::Semaphore>,
    /// Whether this server rejects non-loopback `Host` headers to prevent DNS Rebinding.
    pub loopback_only: bool,
    /// In-flight SQL file IDs currently being claimed/started (prevents concurrent double-start).
    pub(crate) claiming_sql_files: Arc<StdMutex<HashSet<i64>>>,
    /// SQL file IDs currently synchronizing `sql_command_log` right after `execute_existing`.
    pub(crate) finalizing_sql_files: Arc<StdMutex<HashSet<i64>>>,
    /// Optional explicit server-level default locale (e.g. from `zql-web --lang`).
    pub default_locale: Option<zql_core::i18n::Locale>,
    /// Bounded concurrency limiter for CPU/memory-heavy crypto operations (Argon2id, PBKDF2).
    pub crypto_semaphore: Arc<Semaphore>,
}

impl ServerState {
    pub fn new(services: Arc<AppServices>, mode: ServerMode, auth_mode: AuthMode) -> Self {
        let crypto_permits = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 32);
        Self {
            services,
            mode,
            auth_mode,
            sessions: Arc::new(SessionStore::default()),
            mcp_sessions: Arc::new(McpSessionStore::default()),
            mcp_config_cache: Arc::new(RwLock::new(None)),
            mcp_inflight: Arc::new(Mutex::new(HashMap::new())),
            tx_connections: Arc::new(RwLock::new(HashMap::new())),
            migration_plans: Default::default(),
            restore_plans: Default::default(),
            script_op_ids: Arc::new(RwLock::new(HashMap::new())),
            sql_file_schemas: Arc::new(StdMutex::new(HashMap::new())),
            execution_connections: Arc::new(RwLock::new(HashMap::new())),
            trusted_proxies: Arc::new(TrustedProxies::from_env()),
            login_limiter: Arc::new(LoginRateLimiter::default()),
            cookie_secure: cookie_secure_from_env(),
            static_dir: static_dir_from_env(),
            shutdown_token: CancellationToken::new(),
            sse_max_duration: std::time::Duration::from_secs(DEFAULT_SSE_MAX_DURATION_SECS),
            sse_permits: Arc::new(tokio::sync::Semaphore::new(DEFAULT_MAX_SSE_STREAMS)),
            loopback_only: mode == ServerMode::Desktop,
            claiming_sql_files: Arc::new(StdMutex::new(HashSet::new())),
            finalizing_sql_files: Arc::new(StdMutex::new(HashSet::new())),
            default_locale: None,
            crypto_semaphore: Arc::new(Semaphore::new(crypto_permits)),
        }
    }

    /// Return cached `(McpSettings, allowed_origins)` without hitting SQLite when `Store::mcp_config_version()`
    /// matches the cached snapshot. Automatically refreshes on any settings/origin/archive mutation.
    pub fn get_mcp_config_cached(&self) -> ZqlResult<(McpSettings, Arc<Vec<String>>)> {
        let current_ver = self.services.store.mcp_config_version();
        if let Ok(guard) = self.mcp_config_cache.read()
            && let Some(cached) = guard.as_ref()
            && cached.version == current_ver
        {
            return Ok((cached.settings.clone(), cached.allowed_origins.clone()));
        }
        let ver_before = self.services.store.mcp_config_version();
        let settings = self.services.store.get_mcp_settings()?;
        let origins = Arc::new(self.services.store.list_mcp_allowed_origins()?);
        if self.services.store.mcp_config_version() == ver_before
            && let Ok(mut guard) = self.mcp_config_cache.write()
        {
            *guard = Some(CachedMcpConfig {
                version: ver_before,
                settings: settings.clone(),
                allowed_origins: origins.clone(),
            });
        }
        Ok((settings, origins))
    }

    /// Return cached `McpSettings` without acquiring SQLite locks on steady-state reads.
    pub fn get_mcp_settings_cached(&self) -> ZqlResult<McpSettings> {
        Ok(self.get_mcp_config_cached()?.0)
    }

    /// Explicitly clear the in-memory MCP settings & allowed origins cache.
    pub fn invalidate_mcp_cache(&self) {
        if let Ok(mut guard) = self.mcp_config_cache.write() {
            *guard = None;
        }
    }

    /// Execute a heavy synchronous cryptographic workload (Argon2id / PBKDF2) on Tokio's blocking
    /// thread pool while bounding concurrency to prevent memory and CPU exhaustion, propagating
    /// the caller's scoped request `Locale` across threads.
    pub async fn run_crypto_blocking<T, F>(&self, f: F) -> ZqlResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> ZqlResult<T> + Send + 'static,
    {
        let locale = zql_core::i18n::current_locale();
        let _permit = self
            .crypto_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ZqlError::internal("Crypto concurrency semaphore closed"))?;
        tokio::task::spawn_blocking(move || zql_core::i18n::with_locale(locale, f))
            .await
            .map_err(|e| ZqlError::internal(format!("Blocking crypto task failed: {e}")))?
    }

    /// Execute a heavy synchronous CPU or disk workload off Tokio's async worker threads while
    /// propagating the caller's scoped request `Locale`.
    pub async fn run_blocking<T, F>(&self, f: F) -> ZqlResult<T>
    where
        T: Send + 'static,
        F: FnOnce() -> ZqlResult<T> + Send + 'static,
    {
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || zql_core::i18n::with_locale(locale, f))
            .await
            .map_err(|e| ZqlError::internal(format!("Blocking task failed: {e}")))?
    }

    pub fn with_max_sse_streams(mut self, max_streams: usize) -> Self {
        self.sse_permits = Arc::new(tokio::sync::Semaphore::new(max_streams.max(1)));
        self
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
#[derive(Clone)]
pub struct AuthContext {
    pub authenticated: bool,
    pub auth_type: String,
    pub actor: String,
    pub user: Option<AppUserRecord>,
    pub pat: Option<AppAccessTokenRecord>,
    pub session_id: Option<String>,
    pub csrf_token: Option<String>,
    pub(crate) store: Option<Arc<Store>>,
}

impl std::fmt::Debug for AuthContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthContext")
            .field("authenticated", &self.authenticated)
            .field("auth_type", &self.auth_type)
            .field("actor", &self.actor)
            .field("user", &self.user)
            .field("pat", &self.pat)
            .field("has_session", &self.session_id.is_some())
            .field("has_csrf", &self.csrf_token.is_some())
            .finish()
    }
}

impl AuthContext {
    /// 客户端可复用执行编号，取消范围限定到原会话或原令牌。
    pub(crate) fn execution_key(&self, id: &str) -> String {
        let scope = serde_json::json!([
            self.auth_type,
            self.actor,
            self.session_id,
            self.user.as_ref().map(|u| u.id),
            self.pat.as_ref().map(|p| &p.id),
            id,
        ]);
        format!(
            "http:{}",
            zql_store::CryptoService::sha256_hex(scope.to_string().as_bytes())
        )
    }

    fn audit_auth_denied(&self, store: Option<&Store>, target: &str, detail: &str) {
        if let Some(store) = store.or(self.store.as_deref()) {
            let _ = append_audit_with_context(
                store,
                NewAuditEvent {
                    actor: self.actor.clone(),
                    action: "AUTHORIZATION_DENIED".into(),
                    connection_id: None,
                    target: Some(target.to_string()),
                    detail: Some(detail.to_string()),
                    ..Default::default()
                },
            );
        }
    }

    fn audit_conn_denied(&self, store: Option<&Store>, connection_id: i64, detail: &str) {
        if let Some(store) = store.or(self.store.as_deref()) {
            let _ = append_audit_with_context(
                store,
                NewAuditEvent {
                    actor: self.actor.clone(),
                    action: "CONNECTION_ACCESS_DENIED".into(),
                    connection_id: Some(connection_id),
                    target: Some(format!("connection:{connection_id}")),
                    detail: Some(detail.to_string()),
                    ..Default::default()
                },
            );
        }
    }

    pub fn is_pat(&self) -> bool {
        self.pat.is_some()
    }

    /// Silent check for whether the caller is an unrestricted global admin (does NOT emit audit logs).
    pub fn is_admin(&self) -> bool {
        if !self.authenticated || self.is_pat() {
            return false;
        }
        if self.auth_type == "DISABLED" {
            return true;
        }
        self.user
            .as_ref()
            .is_some_and(|u| u.role.eq_ignore_ascii_case("ADMIN"))
    }

    /// Silent check for whether PAT scope allows `connection_id` (does NOT emit audit logs).
    pub fn has_connection_scope(&self, connection_id: i64) -> bool {
        if !self.authenticated {
            return false;
        }
        if let Some(ref token) = self.pat {
            return Store::token_allows_connection(token, connection_id);
        }
        true
    }

    /// Silent RBAC + PAT permission check for list filtering (does NOT emit audit logs).
    pub fn has_permissions(
        &self,
        store: &Store,
        connection_id: i64,
        required: &[ConnectionPermission],
    ) -> bool {
        if !self.has_connection_scope(connection_id) {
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
            .map(|granted| required.iter().all(|p| granted.contains(p)))
            .unwrap_or(false)
    }

    pub fn require_authenticated(&self) -> ZqlResult<()> {
        if !self.authenticated {
            self.audit_auth_denied(None, "auth:authenticated", "reason=unauthenticated");
            return Err(ZqlError::new(
                401,
                ErrorCode::AuthRequired,
                AuthMsg::AuthRequiredLoginOrPat.text(),
            ));
        }
        Ok(())
    }

    /// Personal Access Tokens are strictly blocked from admin & token management endpoints.
    pub fn require_non_pat(&self) -> ZqlResult<()> {
        self.require_authenticated()?;
        if self.is_pat() {
            self.audit_auth_denied(None, "auth:non_pat", "reason=pat_forbidden");
            return Err(ZqlError::forbidden(
                ErrorCode::AccessDenied,
                AuthMsg::PatAdminForbidden.text(),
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
            self.audit_auth_denied(None, "auth:admin", "reason=admin_required");
            return Err(ZqlError::forbidden(
                ErrorCode::AdminRequired,
                AuthMsg::AdminRequired.text(),
            ));
        }
        Ok(())
    }

    /// Verify connection administration rights:
    /// - PAT is always blocked;
    /// - Global `ADMIN` (or `AuthMode::Disabled`) is allowed on all connections;
    /// - When `connection_id` is `Some(cid)`, a non-global-ADMIN user who holds
    ///   `ConnectionPermission::ConnectionAdmin` on that `RESTRICTED` connection (via owner or
    ///   explicit grant, evaluated by `Store::evaluate_connection_permissions`) is also allowed;
    /// - Creating/testing draft connections (`connection_id == None`) requires global `ADMIN`.
    pub fn require_connection_admin(
        &self,
        store: &Store,
        connection_id: Option<i64>,
    ) -> ZqlResult<()> {
        self.require_non_pat()?;
        if self.auth_type == "DISABLED" {
            return Ok(());
        }
        if self.is_admin() {
            return Ok(());
        }
        let Some(cid) = connection_id else {
            self.audit_auth_denied(
                Some(store),
                "connection:admin",
                "reason=admin_required_for_draft_connection",
            );
            return Err(ZqlError::forbidden(
                ErrorCode::AdminRequired,
                AuthMsg::AdminRequired.text(),
            ));
        };
        if let Some(ref user) = self.user {
            let perms = store.evaluate_connection_permissions(user.id, cid)?;
            let is_restricted = store
                .access_policy(cid)
                .map(|p| p.access_mode.eq_ignore_ascii_case("RESTRICTED"))
                .unwrap_or(false);
            if is_restricted && perms.contains(&ConnectionPermission::ConnectionAdmin) {
                return Ok(());
            }
        }
        self.audit_conn_denied(Some(store), cid, "reason=missing_connection_admin");
        Err(ZqlError::forbidden(
            ErrorCode::ConnectionAccessDenied,
            format_connection_admin_denied(cid),
        ))
    }

    pub fn check_connection_scope(&self, connection_id: i64) -> ZqlResult<()> {
        self.require_authenticated()?;
        if let Some(ref token) = self.pat
            && !Store::token_allows_connection(token, connection_id)
        {
            self.audit_conn_denied(
                None,
                connection_id,
                &format!("reason=pat_scope_denied, token_id={}", token.id),
            );
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format_pat_connection_denied(connection_id),
            ));
        }
        Ok(())
    }

    pub fn require_permissions(
        &self,
        store: &Store,
        connection_id: i64,
        required: &[ConnectionPermission],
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
        self.audit_conn_denied(
            Some(store),
            connection_id,
            &format!("reason=missing_permissions, required={required:?}"),
        );
        Err(ZqlError::forbidden(
            ErrorCode::ConnectionAccessDenied,
            format_connection_operation_denied(connection_id),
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
                AuthMsg::AuthRequiredLoginOrPat.text(),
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
            self.audit_conn_denied(
                Some(store),
                connection_id,
                "reason=connection_access_denied",
            );
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format_connection_access_denied(connection_id),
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
            self.audit_conn_denied(
                Some(store),
                connection_id,
                &format!("reason=missing_permission, required={required:?}"),
            );
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format_connection_missing_permission(connection_id, required),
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
            self.audit_conn_denied(
                Some(store),
                connection_id,
                &format!("reason=missing_any_permission, required={required:?}"),
            );
            return Err(ZqlError::forbidden(
                ErrorCode::ConnectionAccessDenied,
                format_connection_missing_any_permission(connection_id),
            ));
        }
        Ok(())
    }

    /// Silent check: whether the caller has at least one effective RBAC permission on `connection_id`
    /// while also honoring PAT scope (does NOT emit audit logs).
    pub fn allows_connection_with_store(&self, store: &Store, connection_id: i64) -> bool {
        if !self.has_connection_scope(connection_id) {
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

    /// Silent check: whether the caller holds a specific `ConnectionPermission` on `connection_id`
    /// while also honoring PAT scope (does NOT emit audit logs).
    pub fn has_connection_permission(
        &self,
        store: &Store,
        connection_id: i64,
        required: ConnectionPermission,
    ) -> bool {
        self.has_permissions(store, connection_id, &[required])
    }
}

/// Resolve caller identity from headers/cookies according to `state.auth_mode`.
pub fn resolve_auth_context(
    state: &ServerState,
    headers: &HeaderMap,
    require_csrf_on_session: bool,
) -> ZqlResult<AuthContext> {
    let store = state.services.store.clone();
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
            store: Some(store),
        });
    }

    // 1. Bearer PAT (`Authorization: Bearer zql_pat_*`)
    if let Some(bearer) = extract_bearer_token(headers) {
        let client_ip = current_audit_context().and_then(|c| c.remote_address);
        let verified = store
            .verify_access_token(bearer, client_ip.as_deref())?
            .ok_or_else(|| {
                let _ = append_audit_with_context(
                    &store,
                    NewAuditEvent {
                        actor: "anonymous".into(),
                        action: "AUTHORIZATION_DENIED".into(),
                        target: Some("auth:pat".into()),
                        detail: Some("reason=invalid_access_token".into()),
                        ..Default::default()
                    },
                );
                ZqlError::new(
                    401,
                    ErrorCode::AuthRequired,
                    AuthMsg::AccessTokenInvalid.text(),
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
            store: Some(store),
        });
    }

    // 2. Session Cookie (`Cookie: zql_session=<id>`)
    if let Some(session_id) = extract_cookie(headers, SESSION_COOKIE_NAME)
        && let Some(sess) = state.sessions.get(&session_id)
        && let Ok(user) = store.get_user(sess.user_id)
        && user.enabled
        && user.auth_version == sess.issued_auth_version
    {
        if require_csrf_on_session {
            let provided_csrf = headers
                .get(CSRF_HEADER_NAME)
                .and_then(|v| v.to_str().ok())
                .map(str::trim);
            let csrf_valid = provided_csrf
                .is_some_and(|p| constant_time_eq(p.as_bytes(), sess.csrf_token.as_bytes()));
            if !csrf_valid {
                let _ = append_audit_with_context(
                    &store,
                    NewAuditEvent {
                        actor: user.username.clone(),
                        action: "AUTHORIZATION_DENIED".into(),
                        target: Some("auth:csrf".into()),
                        detail: Some("reason=invalid_csrf_token".into()),
                        ..Default::default()
                    },
                );
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    AuthMsg::CsrfTokenInvalid.text(),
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
            store: Some(store),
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
        store: Some(store),
    })
}

pub fn extract_bearer_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= usize::from(x ^ y);
    }
    diff == 0
}

fn extract_decoded_header(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(name).and_then(|v| v.to_str().ok())?.trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = percent_decode(raw);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Extract URL-decoded and trimmed `X-Production-Confirmation` header if present.
pub fn extract_production_confirmation(headers: &HeaderMap) -> Option<String> {
    extract_decoded_header(headers, "x-production-confirmation")
}

/// Extract URL-decoded and trimmed `X-Source-Production-Confirmation` header if present.
pub fn extract_source_production_confirmation(headers: &HeaderMap) -> Option<String> {
    extract_decoded_header(headers, "x-source-production-confirmation")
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
        let status =
            StatusCode::from_u16(self.0.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let retry_after = if self.0.code == ErrorCode::RemotePoolExhausted {
            let secs = self
                .0
                .details
                .as_ref()
                .and_then(|d| d.get("retryAfterSeconds"))
                .and_then(|v| v.as_u64())
                .map(|s| s.clamp(1, 3600))
                .unwrap_or(5);
            axum::http::HeaderValue::from_str(&secs.to_string())
                .ok()
                .or_else(|| Some(axum::http::HeaderValue::from_static("5")))
        } else {
            None
        };
        let mut resp = (status, Json(self.0)).into_response();
        if let Some(hv) = retry_after {
            resp.headers_mut()
                .insert(axum::http::header::RETRY_AFTER, hv);
        }
        resp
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
            user: None,
            csrf_token: None,
            authenticated: true,
            pat: None,
            store: None,
        };
        let key = caller.execution_key("sql-1");
        assert_eq!(key, caller.execution_key("sql-1"));
        caller.session_id = Some("two".into());
        assert_ne!(key, caller.execution_key("sql-1"));
        assert_ne!(key, caller.execution_key(&key));
    }

    #[test]
    fn session_store_enforces_capacity_and_prunes_expired() {
        let store = SessionStore::with_capacity(2);
        let mk_user = |id: i64| AppUserRecord {
            id,
            provider: "LOCAL".into(),
            subject: None,
            username: format!("u{id}"),
            display_name: format!("User {id}"),
            role: "VIEWER".into(),
            enabled: true,
            auth_version: 1,
            failed_login_attempts: 0,
            locked_until: None,
            last_login_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let s1 = store.create(&mk_user(1));
        let s2 = store.create(&mk_user(2));
        assert_eq!(store.len(), 2);
        let s3 = store.create(&mk_user(3));
        assert_eq!(store.len(), 2);
        assert!(store.get(&s1.session_id).is_none());
        assert!(store.get(&s2.session_id).is_some());
        assert!(store.get(&s3.session_id).is_some());
    }

    #[test]
    fn mcp_session_store_read_lock_touch_enforces_owner_and_ttl() {
        let store = McpSessionStore::default();
        let sess = store.create("agent-1");
        assert!(store.touch(&sess.id, "agent-1", 5).is_ok());

        let wrong_owner = store.touch(&sess.id, "agent-2", 5).unwrap_err();
        assert_eq!(wrong_owner.status, 403);

        // Force timestamp beyond TTL -> must expire and return 404
        {
            let guard = store.sessions.read().unwrap();
            let entry = guard.get(&sess.id).unwrap();
            entry
                .last_used_ms
                .store(Utc::now().timestamp_millis() - 120_000, Ordering::Release);
        }
        let expired = store.touch(&sess.id, "agent-1", 1).unwrap_err();
        assert_eq!(expired.status, 404);
        assert!(store.sessions.read().unwrap().get(&sess.id).is_none());
    }

    #[tokio::test]
    async fn blocking_helpers_preserve_scoped_locale_across_worker_threads() {
        use crate::i18n::with_locale_async;
        use zql_core::i18n::Locale;

        let store = Arc::new(Store::open_in_memory("test-master-key").unwrap());
        let services = AppServices::from_store(store);
        let state = ServerState::new(services, ServerMode::Web, AuthMode::Local);

        // Even if the global default locale is ZhCn, an En / ZhTw request scope must survive
        // `run_blocking` and `run_crypto_blocking` onto Tokio's blocking pool threads.
        let (en_loc, en_msg) = with_locale_async(Locale::En, async {
            state
                .run_blocking(|| {
                    Ok((
                        zql_core::i18n::current_locale(),
                        AuthMsg::McpSessionMissingOrExpired.text().to_string(),
                    ))
                })
                .await
                .unwrap()
        })
        .await;
        assert_eq!(en_loc, Locale::En);
        assert_eq!(en_msg, AuthMsg::McpSessionMissingOrExpired.get(Locale::En));

        let (tw_loc, tw_msg) = with_locale_async(Locale::ZhTw, async {
            state
                .run_crypto_blocking(|| {
                    Ok((
                        zql_core::i18n::current_locale(),
                        AuthMsg::McpSessionMissingOrExpired.text().to_string(),
                    ))
                })
                .await
                .unwrap()
        })
        .await;
        assert_eq!(tw_loc, Locale::ZhTw);
        assert_eq!(
            tw_msg,
            AuthMsg::McpSessionMissingOrExpired.get(Locale::ZhTw)
        );
    }

    #[test]
    fn mcp_config_cache_hits_and_invalidates_on_settings_and_origin_mutations() {
        let store = Arc::new(Store::open_in_memory("mcp-cache-test-key").unwrap());
        let services = AppServices::from_store(store.clone());
        let state = ServerState::new(services, ServerMode::Desktop, AuthMode::Disabled);

        let (s1, o1) = state.get_mcp_config_cached().unwrap();
        assert!(s1.enabled);
        assert!(o1.is_empty());

        // Second call hits memory cache directly (same Arc allocation for origins)
        let (s2, o2) = state.get_mcp_config_cached().unwrap();
        assert_eq!(s1.default_query_rows, s2.default_query_rows);
        assert!(Arc::ptr_eq(&o1, &o2));

        // Mutate settings -> store bumps mcp_config_version -> cache immediately refreshes
        let mut updated = s1.clone();
        updated.enabled = false;
        updated.default_query_rows = 42;
        store.update_mcp_settings(&updated).unwrap();
        let (s3, o3) = state.get_mcp_config_cached().unwrap();
        assert!(!s3.enabled);
        assert_eq!(s3.default_query_rows, 42);
        assert!(!Arc::ptr_eq(&o2, &o3));

        // Mutate allowed origins -> cache refreshes immediately
        store
            .add_mcp_allowed_origin("https://claude.local")
            .unwrap();
        let (_, o4) = state.get_mcp_config_cached().unwrap();
        assert_eq!(o4.as_slice(), &["https://claude.local".to_string()]);

        store
            .remove_mcp_allowed_origin("https://claude.local")
            .unwrap();
        let (_, o5) = state.get_mcp_config_cached().unwrap();
        assert!(o5.is_empty());

        // Explicit invalidate_mcp_cache forces reload even without version change
        state.invalidate_mcp_cache();
        let (_, o6) = state.get_mcp_config_cached().unwrap();
        assert!(!Arc::ptr_eq(&o5, &o6));
    }

    #[test]
    fn mcp_session_store_enforces_global_and_per_agent_caps_and_prunes() {
        let store = McpSessionStore::with_capacity(3, 2);
        let a1 = store.create_with_ttl("agent-a", 60);
        let a2 = store.create_with_ttl("agent-a", 60);
        let a3 = store.create_with_ttl("agent-a", 60);
        // Per-agent cap = 2 evicted a1
        assert_eq!(store.len(), 2);
        assert!(store.touch(&a1.id, "agent-a", 60).is_err());
        assert!(store.touch(&a2.id, "agent-a", 60).is_ok());
        assert!(store.touch(&a3.id, "agent-a", 60).is_ok());

        // Global cap = 3 evicts globally oldest across agents
        let b1 = store.create_with_ttl("agent-b", 60);
        assert_eq!(store.len(), 3);
        let b2 = store.create_with_ttl("agent-b", 60);
        assert_eq!(store.len(), 3);
        assert!(store.touch(&b1.id, "agent-b", 60).is_ok());
        assert!(store.touch(&b2.id, "agent-b", 60).is_ok());

        // Debug redacts session_id
        let ctx = AuthContext {
            authenticated: true,
            auth_type: "SESSION".into(),
            actor: "alice".into(),
            user: None,
            pat: None,
            session_id: Some("secret-session-uuid".into()),
            csrf_token: Some("secret-csrf".into()),
            store: None,
        };
        let dbg = format!("{ctx:?}");
        assert!(!dbg.contains("secret-session-uuid"));
        assert!(!dbg.contains("secret-csrf"));
        assert!(dbg.contains("has_session: true"));
    }

    #[test]
    fn source_production_confirmation_percent_decodes_and_trims() {
        let mut h = HeaderMap::new();
        h.insert(
            "x-source-production-confirmation",
            axum::http::HeaderValue::from_static("%20%E7%94%9F%E4%BA%A7%E5%BA%93A%20"),
        );
        assert_eq!(
            extract_source_production_confirmation(&h).as_deref(),
            Some("生产库A")
        );
        h.insert(
            "x-source-production-confirmation",
            axum::http::HeaderValue::from_static("   "),
        );
        assert_eq!(extract_source_production_confirmation(&h), None);
    }

    #[test]
    fn remote_pool_exhausted_api_error_sets_retry_after_header() {
        let err = ZqlError::new(503, ErrorCode::RemotePoolExhausted, "pool busy");
        let resp = ApiError(err).into_response();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers()
                .get(axum::http::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok()),
            Some("5")
        );
    }
}
