//! HTTP/SSE 客户端实现（`HttpWorkbenchClient`）。
//!
//! 浏览器 `wasm32` 目标使用 `web_sys::fetch`（`credentials: "same-origin"`、`AbortController` 取消）
//! 与 `web_sys::EventSource`（指数退避断线重连）；原生目标在启用 `http-native` 特性时使用纯 Rust
//! `reqwest`（`rustls` + `ring`）与内存 Cookie Jar，供集成契约测试及远程连接使用。

#[path = "../i18n.rs"]
pub(crate) mod i18n;

mod admin;
mod auth_system;
mod connections_metadata;
mod ops;
mod sql_table;
pub(crate) mod transport;

use crate::api::AuthExpiredListener;
use crate::{
    AdminApi, AuthApi, ConnectionsApi, EventStreamApi, MetadataApi, OpsApi, PreferencesApi, SqlApi,
    SystemApi, TableDataApi, WorkbenchClient,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use zql_core::{ScriptEofAction, ScriptTransactionMode};

/// Configuration for [`HttpWorkbenchClient`] connecting to an embedded or remote `zql-server`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HttpClientConfig {
    /// Base URL prefix (empty string `""` for same-origin browser deployments).
    pub base_url: String,
    /// Optional initial CSRF token (automatically refreshed via `GET /api/auth/status` or `POST /api/auth/login`).
    pub csrf_token: Option<String>,
}

impl HttpClientConfig {
    pub fn same_origin() -> Self {
        Self::default()
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            csrf_token: None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CachedRestorePlan {
    pub(crate) plan_token: String,
    pub(crate) source_db_type: Option<String>,
    pub(crate) file_format: Option<String>,
}

#[cfg(target_family = "wasm")]
mod wasm_auth_listener {
    use crate::api::AuthExpiredListener;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_CLIENT_ID: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        static LISTENERS: RefCell<HashMap<u64, AuthExpiredListener>> =
            RefCell::new(HashMap::new());
    }

    /// Out-of-band single-threaded WASM listener slot so `HttpWorkbenchClient` stays `Send + Sync`
    /// without `unsafe` and cleans up automatically when the last client clone drops.
    pub(crate) struct Handle(u64);

    impl Handle {
        pub(crate) fn new() -> Self {
            Self(NEXT_CLIENT_ID.fetch_add(1, Ordering::Relaxed))
        }

        pub(crate) fn set(&self, listener: Option<AuthExpiredListener>) {
            LISTENERS.with(|map| {
                let mut map = map.borrow_mut();
                match listener {
                    Some(cb) => {
                        map.insert(self.0, cb);
                    }
                    None => {
                        map.remove(&self.0);
                    }
                }
            });
        }

        pub(crate) fn get(&self) -> Option<AuthExpiredListener> {
            LISTENERS.with(|map| map.borrow().get(&self.0).cloned())
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            LISTENERS.with(|map| {
                map.borrow_mut().remove(&self.0);
            });
        }
    }
}

type RestorePlanCache = Arc<RwLock<HashMap<(String, i64, i64), CachedRestorePlan>>>;
type SqlFileModeCache = Arc<RwLock<HashMap<i64, (ScriptTransactionMode, ScriptEofAction)>>>;
#[cfg(not(target_family = "wasm"))]
type AuthExpiredSlot = Arc<RwLock<Option<AuthExpiredListener>>>;
#[cfg(target_family = "wasm")]
type AuthExpiredSlot = Arc<wasm_auth_listener::Handle>;

/// Cross-platform HTTP + SSE implementation of [`WorkbenchClient`] talking to `zql-server`.
#[derive(Clone)]
pub struct HttpWorkbenchClient {
    pub(crate) base_url: String,
    pub(crate) csrf_token: Arc<RwLock<Option<String>>>,
    /// Cached admin privilege flag from `/api/auth/status`, `/api/auth/whoami`, or `/api/auth/login`.
    pub(crate) is_admin: Arc<RwLock<Option<bool>>>,
    /// Optional global listener notified when an authenticated request fails with HTTP 401.
    pub(crate) on_auth_expired: AuthExpiredSlot,
    /// Cache `backup_history.id -> backup_task.id` for task-scoped backup REST routes.
    pub(crate) backup_history_tasks: Arc<RwLock<HashMap<i64, i64>>>,
    /// Cache `scheduled_query_run.id -> scheduled_query.id` for task-scoped run download routes.
    pub(crate) scheduled_run_tasks: Arc<RwLock<HashMap<i64, i64>>>,
    /// Cache `(source_kind, source_id, target_connection_id) -> plan_token` between preflight & start.
    pub(crate) restore_plan_tokens: RestorePlanCache,
    /// Cache uploaded SQL file execution's requested transaction mode & EOF action until start.
    pub(crate) sql_file_modes: SqlFileModeCache,
    #[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
    pub(crate) native: transport::NativeTransport,
}

impl HttpWorkbenchClient {
    pub fn new(config: HttpClientConfig) -> Self {
        Self {
            base_url: config.base_url.trim_end_matches('/').to_string(),
            csrf_token: Arc::new(RwLock::new(config.csrf_token)),
            is_admin: Arc::new(RwLock::new(None)),
            #[cfg(not(target_family = "wasm"))]
            on_auth_expired: Arc::new(RwLock::new(None)),
            #[cfg(target_family = "wasm")]
            on_auth_expired: Arc::new(wasm_auth_listener::Handle::new()),
            backup_history_tasks: Arc::new(RwLock::new(HashMap::new())),
            scheduled_run_tasks: Arc::new(RwLock::new(HashMap::new())),
            restore_plan_tokens: Arc::new(RwLock::new(HashMap::new())),
            sql_file_modes: Arc::new(RwLock::new(HashMap::new())),
            #[cfg(all(not(target_family = "wasm"), feature = "http-native"))]
            native: transport::NativeTransport::new(),
        }
    }

    pub fn same_origin() -> Self {
        Self::new(HttpClientConfig::same_origin())
    }

    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        Self::new(HttpClientConfig::with_base_url(base_url))
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn csrf_token(&self) -> Option<String> {
        self.csrf_token.read().ok().and_then(|g| g.clone())
    }

    pub fn set_csrf_token(&self, token: Option<String>) {
        if let Ok(mut g) = self.csrf_token.write() {
            *g = token.filter(|s| !s.trim().is_empty());
        }
    }

    pub(crate) fn set_is_admin(&self, is_admin: Option<bool>) {
        if let Ok(mut g) = self.is_admin.write() {
            *g = is_admin;
        }
    }

    pub(crate) fn is_admin_cached(&self) -> bool {
        self.is_admin.read().ok().and_then(|g| *g).unwrap_or(false)
    }

    pub(crate) fn notify_auth_expired(&self) {
        self.set_csrf_token(None);
        self.set_is_admin(None);
        #[cfg(not(target_family = "wasm"))]
        let listener = self.on_auth_expired.read().ok().and_then(|g| g.clone());
        #[cfg(target_family = "wasm")]
        let listener = self.on_auth_expired.get();
        if let Some(cb) = listener {
            cb();
        }
    }

    pub(crate) fn remember_backup_history_task(&self, history_id: i64, task_id: i64) {
        if let Ok(mut g) = self.backup_history_tasks.write() {
            g.insert(history_id, task_id);
        }
    }

    pub(crate) fn lookup_backup_history_task(&self, history_id: i64) -> Option<i64> {
        self.backup_history_tasks
            .read()
            .ok()
            .and_then(|g| g.get(&history_id).copied())
    }

    pub(crate) fn remember_scheduled_run_task(&self, run_id: i64, task_id: i64) {
        if let Ok(mut g) = self.scheduled_run_tasks.write() {
            g.insert(run_id, task_id);
        }
    }

    pub(crate) fn lookup_scheduled_run_task(&self, run_id: i64) -> Option<i64> {
        self.scheduled_run_tasks
            .read()
            .ok()
            .and_then(|g| g.get(&run_id).copied())
    }

    pub(crate) fn remember_restore_plan(
        &self,
        source_kind: &str,
        source_id: i64,
        target_conn_id: i64,
        plan: CachedRestorePlan,
    ) {
        if let Ok(mut g) = self.restore_plan_tokens.write() {
            g.insert(
                (normalize_restore_kind(source_kind), source_id, target_conn_id),
                plan,
            );
        }
    }

    pub(crate) fn peek_restore_plan(
        &self,
        source_kind: &str,
        source_id: i64,
        target_conn_id: i64,
    ) -> Option<CachedRestorePlan> {
        self.restore_plan_tokens.read().ok().and_then(|g| {
            g.get(&(
                normalize_restore_kind(source_kind),
                source_id,
                target_conn_id,
            ))
            .cloned()
        })
    }

    pub(crate) fn forget_restore_plan(
        &self,
        source_kind: &str,
        source_id: i64,
        target_conn_id: i64,
    ) {
        if let Ok(mut g) = self.restore_plan_tokens.write() {
            g.remove(&(
                normalize_restore_kind(source_kind),
                source_id,
                target_conn_id,
            ));
        }
    }

    pub(crate) fn remember_sql_file_mode(
        &self,
        exec_id: i64,
        tx_mode: ScriptTransactionMode,
        eof: ScriptEofAction,
    ) {
        if let Ok(mut g) = self.sql_file_modes.write() {
            g.insert(exec_id, (tx_mode, eof));
        }
    }

    pub(crate) fn peek_sql_file_mode(
        &self,
        exec_id: i64,
    ) -> (ScriptTransactionMode, ScriptEofAction) {
        self.sql_file_modes
            .read()
            .ok()
            .and_then(|g| g.get(&exec_id).copied())
            .unwrap_or_default()
    }

    pub(crate) fn forget_sql_file_mode(&self, exec_id: i64) {
        if let Ok(mut g) = self.sql_file_modes.write() {
            g.remove(&exec_id);
        }
    }
}

fn normalize_restore_kind(kind: &str) -> String {
    match kind.trim().to_ascii_uppercase().as_str() {
        "HISTORY" | "BACKUP_HISTORY" => "BACKUP_HISTORY".to_string(),
        other => other.to_string(),
    }
}

impl WorkbenchClient for HttpWorkbenchClient {
    fn auth(&self) -> &dyn AuthApi {
        self
    }
    fn system(&self) -> &dyn SystemApi {
        self
    }
    fn connections(&self) -> &dyn ConnectionsApi {
        self
    }
    fn metadata(&self) -> &dyn MetadataApi {
        self
    }
    fn sql(&self) -> &dyn SqlApi {
        self
    }
    fn table_data(&self) -> &dyn TableDataApi {
        self
    }
    fn ops(&self) -> &dyn OpsApi {
        self
    }
    fn admin(&self) -> &dyn AdminApi {
        self
    }
    fn preferences(&self) -> &dyn PreferencesApi {
        self
    }
    fn events(&self) -> &dyn EventStreamApi {
        self
    }
    fn set_on_auth_expired(&self, listener: Option<AuthExpiredListener>) {
        #[cfg(not(target_family = "wasm"))]
        if let Ok(mut g) = self.on_auth_expired.write() {
            *g = listener;
        }
        #[cfg(target_family = "wasm")]
        self.on_auth_expired.set(listener);
    }
}
