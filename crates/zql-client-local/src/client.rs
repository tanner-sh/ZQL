//! `LocalWorkbenchClient` 核心实现：进程内直连 `Arc<AppServices>`，零本地 HTTP 回环。

use crate::i18n::{LocalClientMsg, format_driver_install_jdbc_title};
use crate::runtime::{
    run_blocking_on_handle, run_on_handle, run_on_handle_detached, tokio_handle,
};
use futures::stream;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::error::RecvError;
use zql_client::{
    AdminApi, AuthApi, ClientEventStream, ClientFuture, ConnectionsApi, EventStreamApi,
    MetadataApi, OpsApi, PreferencesApi, SqlApi, SystemApi, TableDataApi, WorkbenchClient,
    box_client_future,
};
use zql_core::i18n::current_locale;
use zql_core::{
    ActiveOperationsSnapshot, AuthMode, AuthStatus, BackendEvent, CapabilityReport,
    CompleteSchemaCatalog, CompletionCatalog, ConnectionDetail, ConnectionPoolOverview,
    ConnectionProfile, ConnectionRequest, ConnectionTestResponse, DatabaseServerInfo, DbType,
    DriverComponentState, DriverInstallHandle, DriverRuntimeOverview, ErrorCode, ForeignKeyInfo,
    LoginResult, MySqlTableProperties, MySqlTablePropertiesChange, ObjectDetail, ObjectPage,
    ObjectSearchResult, OperationKind, OracleTableStorage, PoolReapReport, RemotePoolSettings,
    RoutineInvokeRequest, RoutineInvokeResponse, SchemaExportResponse, SchemaObjectDetail,
    SchemaObjectKind, SchemaObjectLifecycleRequest, SchemaObjectLifecycleResponse,
    SchemaObjectOperation, SchemaObjectSummary, ServerMode, SystemInfo, TableDesignRequest,
    TableDesignResponse, TableLifecycleAction, TestConnectionRequest, UserPreferences, WhoAmI,
    ZqlError, ZqlResult, default_maven_artifact, schema_object_structure_version, sha256_hex,
};
use zql_ops::AppServices;
use zql_ops::i18n::with_locale_async;
use zql_store::{NewAuditEvent, PreferencesStore};

pub const LOCAL_API_VERSION: u32 = 1;

/// RAII cleanup guard ensuring staged temporary directories are always removed on error, panic,
/// or task abort.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Optional callback invoked when `set_mcp_status(false)` disables MCP in desktop mode so the
/// embedded `ZqlServer` can immediately invalidate active MCP sessions.
pub type OnMcpDisabledCallback = Arc<dyn Fn() + Send + Sync + 'static>;

/// In-process desktop & test [`WorkbenchClient`] backed directly by [`AppServices`].
#[derive(Clone)]
pub struct LocalWorkbenchClient {
    pub(crate) services: Arc<AppServices>,
    pub(crate) preferences: PreferencesStore,
    pub(crate) handle: tokio::runtime::Handle,
    pub(crate) actor: String,
    pub(crate) sql_file_schemas: Arc<Mutex<HashMap<i64, String>>>,
    pub(crate) on_mcp_disabled: Option<OnMcpDisabledCallback>,
}

impl LocalWorkbenchClient {
    pub fn new(services: Arc<AppServices>) -> Self {
        Self::with_handle(services, tokio_handle())
    }

    pub fn with_handle(services: Arc<AppServices>, handle: tokio::runtime::Handle) -> Self {
        let preferences = PreferencesStore::from_home(services.store.home());
        Self {
            services,
            preferences,
            handle,
            actor: "desktop".to_string(),
            sql_file_schemas: Arc::new(Mutex::new(HashMap::new())),
            on_mcp_disabled: None,
        }
    }

    pub fn with_actor(mut self, actor: impl Into<String>) -> Self {
        let trimmed = actor.into();
        if !trimmed.trim().is_empty() {
            self.actor = trimmed;
        }
        self
    }

    pub fn with_preferences_store(mut self, store: PreferencesStore) -> Self {
        self.preferences = store;
        self
    }

    /// Register a callback invoked whenever MCP is disabled via [`AdminApi::set_mcp_status`]
    /// so an embedded `ZqlServer` can invalidate active MCP sessions immediately.
    pub fn with_on_mcp_disabled(mut self, callback: OnMcpDisabledCallback) -> Self {
        self.on_mcp_disabled = Some(callback);
        self
    }

    pub fn services(&self) -> &Arc<AppServices> {
        &self.services
    }

    pub fn tokio_handle(&self) -> &tokio::runtime::Handle {
        &self.handle
    }

    pub fn actor(&self) -> &str {
        &self.actor
    }
}

impl WorkbenchClient for LocalWorkbenchClient {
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
}

// ── 1. AuthApi (Local Desktop Auto-Authenticated Mode) ───────────────────────

impl AuthApi for LocalWorkbenchClient {
    fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>> {
        let actor = self.actor.clone();
        box_client_future(async move {
            Ok(AuthStatus {
                mode: ServerMode::Desktop,
                auth_mode: AuthMode::Disabled,
                enabled: false,
                authenticated: true,
                auth_type: "DISABLED".to_string(),
                username: Some(actor.clone()),
                display_name: Some(actor),
                role: Some("ADMIN".to_string()),
                provider: "DISABLED".to_string(),
                password_login: false,
                login_url: None,
                csrf_token: None,
                csrf_header_name: None,
                redirect_loopback_host: false,
            })
        })
    }

    fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>> {
        let actor = self.actor.clone();
        box_client_future(async move {
            Ok(WhoAmI {
                authenticated: true,
                auth_type: "DISABLED".to_string(),
                username: Some(actor.clone()),
                display_name: Some(actor),
                role: Some("ADMIN".to_string()),
                token_id: None,
                token_name: None,
                connection_scope: None,
                allowed_connection_ids: None,
            })
        })
    }

    fn login(&self, _username: String, _password: String) -> ClientFuture<'_, ZqlResult<LoginResult>> {
        box_client_future(async move {
            Err(ZqlError::new(
                400,
                ErrorCode::AuthDisabled,
                LocalClientMsg::AuthNotEnabled.text(),
            ))
        })
    }

    fn logout(&self) -> ClientFuture<'_, ZqlResult<()>> {
        box_client_future(async { Ok(()) })
    }
}

// ── 2. SystemApi ─────────────────────────────────────────────────────────────

enum DriverInstallTarget {
    Jdbc(DbType),
    ManagedJre,
}

impl SystemApi for LocalWorkbenchClient {
    fn info(&self) -> ClientFuture<'_, ZqlResult<SystemInfo>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let driver_runtime = services.engine.driver_runtime_summary().await?;
            Ok(SystemInfo {
                product: "ZQL".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
                api_version: LOCAL_API_VERSION,
                mode: ServerMode::Desktop,
                auth_mode: AuthMode::Disabled,
                driver_runtime,
            })
        })
    }

    fn driver_overview(&self) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            Ok(services.engine.driver_overview())
        })
    }

    fn install_driver(
        &self,
        db_type: Option<DbType>,
        component: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverInstallHandle>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        let handle = self.handle.clone();
        run_on_handle_detached(handle.clone(), async move {
            let comp = component
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            let target = match comp.as_deref() {
                Some("jre") => DriverInstallTarget::ManagedJre,
                None | Some("jdbc") => {
                    let db = db_type.ok_or_else(|| {
                        ZqlError::bad_request(LocalClientMsg::DriverInstallTargetRequired.text())
                    })?;
                    if default_maven_artifact(db).is_none() {
                        return Err(ZqlError::bad_request(
                            LocalClientMsg::DriverInstallNotJdbcManaged.text(),
                        ));
                    }
                    DriverInstallTarget::Jdbc(db)
                }
                Some(_) => {
                    return Err(ZqlError::bad_request(
                        LocalClientMsg::DriverInstallUnsupportedComponent.text(),
                    ));
                }
            };

            let req_locale = current_locale();
            let (op_id, title, audit_target, comp_label, db_type_val) = match target {
                DriverInstallTarget::Jdbc(db) => (
                    format!("driver-{}", db.code()),
                    format_driver_install_jdbc_title(db.label_for(req_locale)),
                    format!("driver:jdbc:{}", db.code()),
                    "jdbc",
                    Some(db),
                ),
                DriverInstallTarget::ManagedJre => (
                    "driver-jre".to_string(),
                    LocalClientMsg::DriverInstallJreTitle.text().to_string(),
                    "driver:jre:managed".to_string(),
                    "jre",
                    None,
                ),
            };

            let guard = services
                .ops
                .coordinator
                .register_guarded(&op_id, OperationKind::DriverInstall, None, title, 0)
                .await?;

            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor: actor.clone(),
                action: "DRIVER_INSTALL_START".into(),
                connection_id: None,
                target: Some(audit_target.clone()),
                detail: Some(format!("component={comp_label}, operationId={op_id}")),
                ..Default::default()
            });

            let services_bg = services.clone();
            let op_id_bg = op_id.clone();
            handle.spawn(with_locale_async(req_locale, async move {
                let cancel = guard.cancel_token();
                let (tx, mut rx) = tokio::sync::watch::channel(String::from("PREPARING"));
                let coord_progress = services_bg.ops.coordinator.clone();
                let op_progress = op_id_bg.clone();
                let progress_task = tokio::spawn(async move {
                    while rx.changed().await.is_ok() {
                        let phase = rx.borrow_and_update().clone();
                        coord_progress
                            .update_progress(&op_progress, Some(&phase), 0, None)
                            .await;
                    }
                });

                let install_outcome: Result<Result<usize, ZqlError>, ()> = match target {
                    DriverInstallTarget::Jdbc(db) => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(()),
                        res = services_bg.engine.install_jdbc_driver(db, &tx) => Ok(res.map(|v| v.len())),
                    },
                    DriverInstallTarget::ManagedJre => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(()),
                        res = services_bg.engine.install_managed_jre(&tx) => Ok(res.map(|_| 1)),
                    },
                };

                drop(tx);
                let _ = progress_task.await;
                drop(guard);

                let (action, detail) = match install_outcome {
                    Err(()) => (
                        "DRIVER_INSTALL_CANCELLED",
                        format!("component={comp_label}, operationId={op_id_bg}, outcome=cancelled"),
                    ),
                    Ok(Ok(count)) => {
                        let _ = services_bg.engine.driver_runtime_summary().await;
                        (
                            "DRIVER_INSTALL_COMPLETE",
                            format!(
                                "component={comp_label}, operationId={op_id_bg}, componentsReady={count}"
                            ),
                        )
                    }
                    Ok(Err(err)) => (
                        "DRIVER_INSTALL_FAILED",
                        format!(
                            "component={comp_label}, operationId={op_id_bg}, errorCode={:?}",
                            err.code
                        ),
                    ),
                };
                let _ = services_bg.store.append_audit_log(&NewAuditEvent {
                    actor,
                    action: action.into(),
                    connection_id: None,
                    target: Some(audit_target),
                    detail: Some(detail),
                    ..Default::default()
                });
            }));

            Ok(DriverInstallHandle {
                operation_id: op_id,
                kind: OperationKind::DriverInstall,
                status: "RUNNING".to_string(),
                component: comp_label.to_string(),
                db_type: db_type_val,
            })
        })
    }

    fn import_driver_jar(
        &self,
        db_type: DbType,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverComponentState>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let safe_name = PathBuf::from(&file_name)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("driver.jar")
                .to_string();
            let drivers_root = services.store.home().drivers_dir();
            let staged_dir = zql_engine::drivers::components::staging_dir(&drivers_root)
                .join(uuid::Uuid::new_v4().to_string());
            std::fs::create_dir_all(&staged_dir)
                .map_err(|e| ZqlError::internal(format!("Failed to create staging dir: {e}")))?;
            let _cleanup_guard = TempDirGuard(staged_dir.clone());
            let staged_file = staged_dir.join(&safe_name);
            std::fs::write(&staged_file, &bytes)
                .map_err(|e| ZqlError::internal(format!("Failed to stage driver jar: {e}")))?;
            let imported = zql_engine::drivers::components::import_jdbc_jar(
                &staged_file,
                &drivers_root,
                db_type,
                expected_sha256.as_deref(),
            )?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "DRIVER_JAR_IMPORT".into(),
                target: Some(format!("driver:{}:{}", db_type.code(), safe_name)),
                detail: Some(format!("bytes={}", bytes.len())),
                ..Default::default()
            });
            Ok(imported)
        })
    }

    fn import_jre_archive(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let safe_name = PathBuf::from(&file_name)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("jre.tar.gz")
                .to_string();
            let total_bytes = bytes.len();
            let incoming_sha256 = sha256_hex(&bytes);
            let drivers_root = services.store.home().drivers_dir();
            let staged_dir = zql_engine::drivers::components::staging_dir(&drivers_root)
                .join(format!("jre-import-{}", uuid::Uuid::new_v4()));
            tokio::fs::create_dir_all(&staged_dir)
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to create JRE staging dir: {e}")))?;
            let _cleanup_guard = TempDirGuard(staged_dir.clone());
            let staged_file = staged_dir.join(&safe_name);
            tokio::fs::write(&staged_file, &bytes)
                .await
                .map_err(|e| ZqlError::internal(format!("Failed to stage JRE archive: {e}")))?;
            let imported = services
                .engine
                .import_jre_archive(staged_file, expected_sha256, None, None)
                .await?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "DRIVER_JRE_IMPORT".into(),
                connection_id: None,
                target: Some(format!("driver:jre:{safe_name}")),
                detail: Some(format!(
                    "file={safe_name}, bytes={total_bytes}, sha256={incoming_sha256}, version={}",
                    imported.version.as_deref().unwrap_or("unknown")
                )),
                ..Default::default()
            });
            Ok(services.engine.driver_overview())
        })
    }

    fn import_jre_directory(
        &self,
        path: PathBuf,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .import_jre_directory(path, None, None)
                .await?;
            Ok(services.engine.driver_overview())
        })
    }
}

// ── 3. ConnectionsApi (with Shared Anti-Exfiltration & Active-Task Guards) ───

async fn ensure_connection_idle_for_change(
    services: &AppServices,
    connection_id: i64,
) -> ZqlResult<()> {
    if services
        .engine
        .sql
        .has_active_transaction_for_connection(connection_id)
        .await
    {
        return Err(ZqlError::conflict(
            ErrorCode::ConnectionTransactionOpen,
            LocalClientMsg::ConnectionHasActiveTransaction.text(),
        ));
    }
    if services.has_active_tasks_for_connection(connection_id).await {
        return Err(ZqlError::conflict(
            ErrorCode::ConnectionBackgroundBusy,
            LocalClientMsg::ConnectionHasActiveTasks.text(),
        ));
    }
    Ok(())
}

impl ConnectionsApi for LocalWorkbenchClient {
    fn list(&self) -> ClientFuture<'_, ZqlResult<Vec<ConnectionProfile>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || services.engine.list_connections())
    }

    fn get(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionDetail>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let profile = services.engine.get_connection(id)?;
            let has_saved_password = services.connection_has_saved_password(id)?;
            Ok(ConnectionDetail {
                profile,
                has_saved_password,
            })
        })
    }

    fn create(&self, req: ConnectionRequest) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.engine.create_connection(&req, &actor)
        })
    }

    fn update(
        &self,
        id: i64,
        req: ConnectionRequest,
    ) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            ensure_connection_idle_for_change(&services, id).await?;
            services
                .engine
                .update_connection_checked(id, &req, &actor)
                .await
        })
    }

    fn delete(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            ensure_connection_idle_for_change(&services, id).await?;
            services.engine.delete_connection(id, false, &actor).await
        })
    }

    fn test_draft(
        &self,
        mut req: TestConnectionRequest,
        editing_connection_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            if let Some(cid) = editing_connection_id {
                let saved = services.store.get_connection(cid)?;
                let secrets = services.store.get_connection_secrets(cid)?;
                zql_ops::resolve_connection_draft_test_credentials(&saved, &secrets, &mut req)?;
            }
            Ok(services.engine.test_draft_connection(&req).await)
        })
    }

    fn test_saved(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.test_saved_connection(id).await
        })
    }

    fn server_info(&self, id: i64) -> ClientFuture<'_, ZqlResult<DatabaseServerInfo>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.server_info(id).await
        })
    }

    fn capabilities(&self, id: i64) -> ClientFuture<'_, ZqlResult<CapabilityReport>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.capability_report(id).await
        })
    }

    fn pool_overview(&self) -> ClientFuture<'_, ZqlResult<ConnectionPoolOverview>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.engine.pool_overview().await)
        })
    }

    fn pool_settings(&self) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.get_remote_pool_settings()
        })
    }

    fn update_pool_settings(
        &self,
        maximum_pool_size: i32,
    ) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .update_pool_settings(maximum_pool_size, &actor)
                .await
        })
    }

    fn evict_pool(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            ensure_connection_idle_for_change(&services, id).await?;
            services.engine.close_pool_checked(id, &actor).await?;
            Ok(())
        })
    }

    fn reap_idle_pools(&self) -> ClientFuture<'_, ZqlResult<PoolReapReport>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let (reaped_sessions, reaped_pools, reaped_agents) =
                services.engine.reap_idle_resources().await;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "CONNECTION_POOL_REAP".into(),
                target: Some("global:pools".into()),
                detail: Some(format!(
                    "sessions={reaped_sessions}, pools={reaped_pools}, agents={reaped_agents}"
                )),
                ..Default::default()
            });
            Ok(PoolReapReport {
                ok: true,
                reaped_sessions,
                reaped_pools,
                reaped_agents,
            })
        })
    }

    fn has_active_tasks(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.has_active_tasks_for_connection(id).await)
        })
    }
}

// ── 4. MetadataApi ───────────────────────────────────────────────────────────

impl MetadataApi for LocalWorkbenchClient {
    fn namespaces(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.metadata.list_namespaces(conn_id).await
        })
    }

    fn objects_page(
        &self,
        conn_id: i64,
        query: zql_client::ObjectPageQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectPage>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .list_objects_page(
                    conn_id,
                    query.schema_name.as_deref(),
                    query.keyword.as_deref(),
                    query.object_type.as_deref(),
                    query.page,
                    query.page_size.max(1),
                )
                .await
        })
    }

    fn complete_schema_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompleteSchemaCatalog>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            if refresh {
                services
                    .engine
                    .metadata
                    .invalidate_schema(conn_id, schema.as_deref())
                    .await;
            }
            services
                .engine
                .metadata
                .list_complete_schema_catalog(conn_id, schema.as_deref())
                .await
        })
    }

    fn object_remarks(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<String, String>>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .list_object_remarks(conn_id, schema.as_deref())
                .await
        })
    }

    fn object_detail(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<ObjectDetail>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .object_detail(conn_id, schema.as_deref(), &name)
                .await
        })
    }

    fn incoming_foreign_keys(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<Vec<ForeignKeyInfo>>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .incoming_foreign_keys(conn_id, schema.as_deref(), &table)
                .await
        })
    }

    fn object_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .object_ddl(conn_id, schema.as_deref(), &name)
                .await
        })
    }

    fn object_row_count(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .object_row_count(conn_id, schema.as_deref(), &name, timeout_secs.unwrap_or(15))
                .await
        })
    }

    fn search_objects(
        &self,
        conn_id: i64,
        query: zql_client::ObjectSearchQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectSearchResult>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .search_objects_with_truncation(
                    conn_id,
                    query.schema_name.as_deref(),
                    &query.keyword,
                    query.limit.max(1),
                )
                .await
        })
    }

    fn completion_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompletionCatalog>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            if refresh {
                services
                    .engine
                    .metadata
                    .invalidate_schema(conn_id, schema.as_deref())
                    .await;
            }
            services
                .engine
                .metadata
                .completion_catalog(conn_id, schema.as_deref())
                .await
        })
    }

    fn mysql_table_properties(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<MySqlTableProperties>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .inspect_mysql_table_properties(conn_id, schema.as_deref(), &table)
                .await
        })
    }

    fn oracle_table_storage(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<OracleTableStorage>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .inspect_oracle_table_storage(conn_id, schema.as_deref(), &table)
                .await
        })
    }

    fn invalidate_connection(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.metadata.invalidate_connection(conn_id).await;
            Ok(())
        })
    }

    fn invalidate_schema(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .metadata
                .invalidate_schema(conn_id, schema.as_deref())
                .await;
            Ok(())
        })
    }

    fn preview_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.design.preview_design(conn_id, &req).await
        })
    }

    fn execute_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .design
                .execute_design(conn_id, &req, &actor)
                .await
        })
    }

    fn preview_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.preview_table_lifecycle_checked(conn_id, action, None)
    }

    fn preview_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            verify_table_lifecycle_version(
                &services,
                conn_id,
                &action,
                expected_structure_version.as_deref(),
            )
            .await?;
            services
                .engine
                .design
                .preview_lifecycle(conn_id, &action)
                .await
        })
    }

    fn execute_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.execute_table_lifecycle_checked(conn_id, action, production_confirmation, None)
    }

    fn execute_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            verify_table_lifecycle_version(
                &services,
                conn_id,
                &action,
                expected_structure_version.as_deref(),
            )
            .await?;
            services
                .engine
                .design
                .execute_lifecycle(conn_id, &action, production_confirmation.as_deref(), &actor)
                .await
        })
    }

    fn preview_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services
                .engine
                .design
                .preview_mysql_properties(conn_id, &change)
        })
    }

    fn execute_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .design
                .execute_mysql_properties(conn_id, &change, &actor)
                .await
        })
    }

    fn list_schema_objects(
        &self,
        conn_id: i64,
        schema: Option<String>,
        kind: Option<SchemaObjectKind>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaObjectSummary>>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            match kind {
                Some(k) => {
                    services
                        .engine
                        .schema_objects
                        .list(conn_id, k, schema.as_deref(), keyword.as_deref(), None)
                        .await
                }
                None => {
                    services
                        .engine
                        .schema_objects
                        .list_all_supported(conn_id, schema.as_deref(), keyword.as_deref())
                        .await
                }
            }
        })
    }

    fn schema_object_detail(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectDetail>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .schema_objects
                .detail(conn_id, kind, schema.as_deref(), &name)
                .await
        })
    }

    fn schema_object_template(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services
                .engine
                .schema_objects
                .template(conn_id, kind, schema.as_deref(), &name)
        })
    }

    fn preview_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.preview_schema_object_lifecycle_checked(conn_id, req, target_table, None)
    }

    fn preview_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            verify_schema_object_version(
                &services,
                conn_id,
                &req,
                expected_structure_version.as_deref(),
            )
            .await?;
            services
                .engine
                .schema_objects
                .preview_lifecycle_for_table(conn_id, &req, target_table.as_deref())
        })
    }

    fn execute_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.execute_schema_object_lifecycle_checked(conn_id, req, target_table, None)
    }

    fn execute_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            verify_schema_object_version(
                &services,
                conn_id,
                &req,
                expected_structure_version.as_deref(),
            )
            .await?;
            services
                .engine
                .schema_objects
                .execute_lifecycle_for_table(conn_id, &req, target_table.as_deref(), &actor)
                .await
        })
    }

    fn invoke_routine(
        &self,
        req: RoutineInvokeRequest,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        self.invoke_routine_checked(req, None)
    }

    fn invoke_routine_checked(
        &self,
        mut req: RoutineInvokeRequest,
        expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            if let Some(expected) = expected_structure_version
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let current = services
                    .engine
                    .schema_objects
                    .detail(req.connection_id, req.kind, req.schema_name.as_deref(), &req.name)
                    .await?;
                if schema_object_structure_version(&current.source) != expected {
                    return Err(ZqlError::conflict(
                        ErrorCode::StaleTableDesign,
                        LocalClientMsg::RoutineChangedRefresh.text(),
                    ));
                }
            }
            services.engine.routines.invoke(&req).await
        })
    }

    fn export_schema_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        objects: Option<Vec<String>>,
    ) -> ClientFuture<'_, ZqlResult<SchemaExportResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .ops
                .schema_export
                .export_schema_ddl(conn_id, schema.as_deref(), objects.as_deref(), &actor)
                .await
        })
    }
}

// ── 9. PreferencesApi ────────────────────────────────────────────────────────

async fn verify_table_lifecycle_version(
    services: &AppServices,
    conn_id: i64,
    action: &TableLifecycleAction,
    expected_version: Option<&str>,
) -> ZqlResult<()> {
    let Some(expected) = expected_version.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let (schema_name, table_name) = match action {
        TableLifecycleAction::Create { .. } => return Ok(()),
        TableLifecycleAction::Rename {
            schema_name,
            table_name,
            ..
        }
        | TableLifecycleAction::Drop {
            schema_name,
            table_name,
        } => (schema_name.as_deref(), table_name.as_str()),
    };
    services.engine.metadata.invalidate_connection(conn_id).await;
    let current = services
        .engine
        .metadata
        .object_detail(conn_id, schema_name, table_name)
        .await?;
    if current.structure_version.is_empty() || current.structure_version != expected {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            LocalClientMsg::TableStructureChangedRefresh.text(),
        ));
    }
    Ok(())
}

async fn verify_schema_object_version(
    services: &AppServices,
    conn_id: i64,
    req: &SchemaObjectLifecycleRequest,
    expected_version: Option<&str>,
) -> ZqlResult<()> {
    if req.operation == SchemaObjectOperation::Create {
        return Ok(());
    }
    let Some(expected) = expected_version.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let current = services
        .engine
        .schema_objects
        .detail(conn_id, req.kind, req.schema_name.as_deref(), &req.name)
        .await?;
    if schema_object_structure_version(&current.source) != expected {
        return Err(ZqlError::conflict(
            ErrorCode::StaleTableDesign,
            LocalClientMsg::ObjectIdentityOrVersionMismatch.text(),
        ));
    }
    Ok(())
}

impl PreferencesApi for LocalWorkbenchClient {
    fn load(&self) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        let store = self.preferences.clone();
        run_blocking_on_handle(self.handle.clone(), move || store.load())
    }

    fn save(&self, mut prefs: UserPreferences) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        let store = self.preferences.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            prefs.normalize();
            store.save(&prefs)?;
            Ok(prefs)
        })
    }
}

// ── 10. EventStreamApi ───────────────────────────────────────────────────────

fn filter_backend_event(event: BackendEvent, conn_id: Option<i64>) -> Option<BackendEvent> {
    let Some(cid) = conn_id else {
        return Some(event);
    };
    match event {
        BackendEvent::OperationsChanged(mut snap) => {
            snap.items.retain(|it| it.connection_id == Some(cid));
            Some(BackendEvent::OperationsChanged(
                ActiveOperationsSnapshot::from_items(snap.items),
            ))
        }
        other => Some(other),
    }
}

impl EventStreamApi for LocalWorkbenchClient {
    fn subscribe_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ClientEventStream>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let rx = services.subscribe_events();
            let stream = stream::unfold((rx, services, conn_id), |(mut rx, services, cid)| async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if let Some(filtered) = filter_backend_event(ev, cid) {
                                return Some((filtered, (rx, services, cid)));
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            let snap = services.ops.coordinator.snapshot(cid).await;
                            return Some((
                                BackendEvent::OperationsChanged(snap),
                                (rx, services, cid),
                            ));
                        }
                        Err(RecvError::Closed) => return None,
                    }
                }
            });
            let boxed: ClientEventStream = Box::pin(stream);
            Ok(boxed)
        })
    }
}
