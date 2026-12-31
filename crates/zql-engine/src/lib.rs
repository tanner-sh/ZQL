pub mod data_edit;
pub mod design;
pub mod drivers;
mod execution_policy;
pub use execution_policy::validate_managed_statement;
pub mod i18n;
pub mod import;
pub mod metadata;
pub mod pool;
pub mod routines;
pub mod schema_objects;
pub mod sessions;
pub mod sql;
pub mod ssh;

pub use data_edit::{
    DataChangeBatch, DataCommitResponse, DataEditService, DataPreviewResponse, ExportArtifact,
    FileExportSummary, MAX_DATA_COMMIT_CHANGES, QueryExportRequest, RowDeleteChange,
    RowUpdateChange, TableDataRequest, TableExportRequest,
};
pub use design::{
    MySqlTablePropertiesChange, TableDesignResponse, TableDesignService, TableLifecycleAction,
};
pub use drivers::{
    AgentProbeInfo, AgentRoutineInvokeParams, AgentRoutineInvokeResult, AgentRoutineParam,
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, ParsedEndpoint, QueryBatch,
    QueryBatchSummary, RawObjectSummary, RawQueryResult,
    agent::AgentSession,
    open_session, parse_endpoint,
    registry::{
        DriverRoute, inspect_driver_overview, probe_external_agent, probe_jdbc_agent,
        resolve_driver_route,
    },
    rewrite_url_for_tunnel, sanitize_jdbc_url_for_display,
    summary::DriverRuntimeSummary,
    uses_postgres_wire_protocol,
};
pub use import::{
    DataImportService, ImportFormat, ImportRequest, ImportResult, join_import_script,
};
pub use metadata::{
    CompleteSchemaCatalog, CompletionCatalog, MetadataCacheService, MySqlTableProperties,
    ObjectPage, ObjectSearchHit, ObjectSearchResult, OracleTablePartition, OracleTableStorage,
    normalize_schema_key,
};
pub use pool::{ConnectionPoolOverview, ConnectionPoolStats, PoolRegistry, PooledSession};
pub use routines::{
    RoutineInvocationService, RoutineInvokeRequest, RoutineInvokeResponse, RoutineParamInput,
    RoutineParamMode,
};
pub use schema_objects::{
    SchemaObjectDetail, SchemaObjectLifecycleRequest, SchemaObjectLifecycleResponse,
    SchemaObjectService, SchemaObjectSummary,
};
pub use sessions::{DatabaseSessionService, SessionOverview};
pub use sql::{
    ExplainInsight, ExplainResponse, SqlExecuteRequest, SqlExecutionRegistry, SqlPageRequest,
    SqlScriptRequest, SqlScriptResponse, SqlService, SqlStatementResult, SqlTransactionInfo,
    SqlTransactionScriptResponse,
};
pub use ssh::{SshTunnelGuard, SshTunnelManager};

use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverComponentState, DriverMode,
    DriverRuntimeOverview, SshTunnelConfig, ZqlResult,
};
use zql_dialects::{DialectCapabilities, DialectRegistry};
use zql_store::{ConnectionSecrets, NewAuditEvent, RemotePoolSettings, Store};

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionRequest {
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub password: Option<String>,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub ssh: Option<SshTunnelConfig>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResponse {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub server_info: Option<DatabaseServerInfo>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityReport {
    pub connection_id: i64,
    pub db_type: DbType,
    pub capabilities: DialectCapabilities,
    pub server_info: Option<DatabaseServerInfo>,
}

/// Unified `Arc`-friendly engine facade consumed by UI crates, `zql-ops`, and `zql-server`.
pub struct EngineHub {
    pub store: Arc<Store>,
    pub dialects: Arc<DialectRegistry>,
    pub pools: Arc<PoolRegistry>,
    pub metadata: Arc<MetadataCacheService>,
    pub executions: Arc<SqlExecutionRegistry>,
    pub sql: Arc<SqlService>,
    pub data_edit: Arc<DataEditService>,
    pub import: Arc<DataImportService>,
    pub design: Arc<TableDesignService>,
    pub schema_objects: Arc<SchemaObjectService>,
    pub routines: Arc<RoutineInvocationService>,
    pub sessions: Arc<DatabaseSessionService>,
    driver_summary: drivers::summary::DriverSummaryCache,
}

impl EngineHub {
    pub fn new(store: Arc<Store>, dialects: Arc<DialectRegistry>) -> Self {
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let executions = Arc::new(SqlExecutionRegistry::default());
        let sql = Arc::new(SqlService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
            executions.clone(),
        ));
        let data_edit = Arc::new(DataEditService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
        ));
        let import = Arc::new(DataImportService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
        ));
        let design = Arc::new(TableDesignService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
        ));
        let schema_objects = Arc::new(SchemaObjectService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
        ));
        let routines = Arc::new(
            RoutineInvocationService::new(
                store.clone(),
                pools.clone(),
                dialects.clone(),
                executions.clone(),
            )
            .with_metadata(metadata.clone()),
        );
        let sessions = Arc::new(DatabaseSessionService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));

        Self {
            store,
            dialects,
            pools,
            metadata,
            executions,
            sql,
            data_edit,
            import,
            design,
            schema_objects,
            routines,
            sessions,
            driver_summary: Default::default(),
        }
    }

    // ------------------------------------------------------------------------
    // Connection lifecycle + Pool management
    // ------------------------------------------------------------------------

    pub fn list_connections(&self) -> ZqlResult<Vec<ConnectionProfile>> {
        self.store.list_connections()
    }

    pub fn get_connection(&self, id: i64) -> ZqlResult<ConnectionProfile> {
        self.store.get_connection(id)
    }

    pub fn create_connection(
        &self,
        req: &ConnectionRequest,
        actor: &str,
    ) -> ZqlResult<ConnectionProfile> {
        let profile = self.store.create_connection(req)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_CREATE".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} {}", profile.id, profile.name)),
            detail: Some(format!(
                "dbType={:?}, env={:?}",
                profile.db_type, profile.environment
            )),
            ..Default::default()
        });
        Ok(profile)
    }

    /// Check whether `connection_id` has any active manual transaction (R-11).
    pub async fn has_active_transaction_for_connection(&self, connection_id: i64) -> bool {
        self.sql
            .has_active_transaction_for_connection(connection_id)
            .await
    }

    /// Return all active manual transactions on `connection_id` (R-11).
    pub async fn active_transactions_for_connection(
        &self,
        connection_id: i64,
    ) -> Vec<SqlTransactionInfo> {
        self.sql
            .active_transactions_for_connection(connection_id)
            .await
    }

    /// Reject connection mutation/deletion/pool eviction while any manual transaction is open (R-11).
    pub async fn ensure_no_active_transaction(&self, connection_id: i64) -> ZqlResult<()> {
        self.sql.ensure_no_active_transaction(connection_id).await
    }

    /// Update a connection only when no active manual transaction is open on it (R-11).
    pub async fn update_connection_checked(
        &self,
        id: i64,
        req: &ConnectionRequest,
        actor: &str,
    ) -> ZqlResult<ConnectionProfile> {
        self.ensure_no_active_transaction(id).await?;
        self.update_connection(id, req, actor).await
    }

    /// Delete a connection, rejecting when `!force` and an active manual transaction exists (R-11).
    pub async fn delete_connection_checked(
        &self,
        id: i64,
        force: bool,
        actor: &str,
    ) -> ZqlResult<()> {
        if !force {
            self.ensure_no_active_transaction(id).await?;
        }
        self.delete_connection(id, force, actor).await
    }

    pub async fn update_connection(
        &self,
        id: i64,
        req: &ConnectionRequest,
        actor: &str,
    ) -> ZqlResult<ConnectionProfile> {
        let profile = self.store.update_connection(id, req)?;
        // Always evict pool and metadata cache when connection configuration changes
        self.pools.evict(id).await;
        self.metadata.invalidate_connection(id).await;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_UPDATE".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{} {}", profile.id, profile.name)),
            detail: Some(format!(
                "dbType={:?}, env={:?}",
                profile.db_type, profile.environment
            )),
            ..Default::default()
        });
        Ok(profile)
    }

    pub async fn delete_connection(&self, id: i64, force: bool, actor: &str) -> ZqlResult<()> {
        if !force {
            self.ensure_no_active_transaction(id).await?;
        }
        let profile = self.store.get_connection(id)?;
        self.store.delete_connection(id, force)?;
        self.pools.evict(id).await;
        self.metadata.invalidate_connection(id).await;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_DELETE".into(),
            connection_id: Some(id),
            target: Some(format!("connection:{id} {}", profile.name)),
            detail: None,
            ..Default::default()
        });
        Ok(())
    }

    /// Convenience facade returning the cached full catalog (`objects` + `schema_objects`)
    /// for `(connection_id, schema)` backed by shared `moka` `Arc` slices.
    pub async fn list_complete_schema_catalog(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> ZqlResult<CompleteSchemaCatalog> {
        self.metadata
            .list_complete_schema_catalog(connection_id, schema)
            .await
    }

    /// Inspect runtime readiness of all 11 database drivers under the tiered driver strategy.
    pub fn driver_overview(&self) -> DriverRuntimeOverview {
        inspect_driver_overview(Some(&self.store.home().drivers_dir()))
    }

    /// 系统信息仅需代理就绪状态与组件计数。
    pub async fn driver_runtime_summary(&self) -> ZqlResult<DriverRuntimeSummary> {
        self.driver_summary
            .get(self.store.home().drivers_dir())
            .await
    }

    /// 按默认路由准备组件。纯原生驱动与已安装的独立代理无需联网。
    pub async fn prepare_driver_components(
        &self,
        db_type: DbType,
    ) -> ZqlResult<Vec<DriverComponentState>> {
        let root = self.store.home().drivers_dir();
        if !drivers::uses_jdbc(db_type, db_type.default_url(), DriverMode::Auto, &root) {
            return Ok(Vec::new());
        }
        drivers::prepare_components(db_type, &root, None).await
    }

    /// 显式安装 JDBC 组件，包括原生数据库可选的 JDBC 兼容驱动。
    pub async fn install_jdbc_driver(
        &self,
        db_type: DbType,
        progress: &tokio::sync::watch::Sender<String>,
    ) -> ZqlResult<Vec<DriverComponentState>> {
        drivers::prepare_components(db_type, &self.store.home().drivers_dir(), Some(progress)).await
    }

    /// Import a local JRE/JDK archive (`.tar.gz` / `.tgz` / `.zip`) into ZQL's managed JRE directory.
    pub async fn import_jre_archive(
        &self,
        source: std::path::PathBuf,
        expected_sha256: Option<String>,
        progress: Option<tokio::sync::watch::Sender<String>>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> ZqlResult<DriverComponentState> {
        drivers::import_jre_archive_locked(
            source,
            self.store.home().drivers_dir(),
            expected_sha256,
            progress,
            cancel,
        )
        .await
    }

    /// Import an already-extracted local JRE/JDK directory into ZQL's managed JRE directory.
    pub async fn import_jre_directory(
        &self,
        source: std::path::PathBuf,
        progress: Option<tokio::sync::watch::Sender<String>>,
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> ZqlResult<DriverComponentState> {
        drivers::import_jre_directory_locked(
            source,
            self.store.home().drivers_dir(),
            progress,
            cancel,
        )
        .await
    }

    pub async fn test_draft_connection(
        &self,
        req: &TestConnectionRequest,
    ) -> ConnectionTestResponse {
        let started = Instant::now();
        let profile = ConnectionProfile {
            id: 0,
            name: "draft".into(),
            db_type: req.db_type,
            jdbc_url: req.jdbc_url.clone(),
            username: req.username.clone(),
            environment: zql_core::Environment::Dev,
            readonly: true,
            driver_mode: req.driver_mode,
            group_name: None,
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: req
                .ssh
                .as_ref()
                .map(|s| zql_core::SshTunnelSummary {
                    enabled: s.enabled,
                    host: s.host.clone(),
                    port: s.port,
                    username: s.username.clone(),
                    auth_mode: s.auth_mode,
                    has_password: s.password.as_deref().is_some_and(|p| !p.is_empty()),
                    has_private_key: s.private_key.as_deref().is_some_and(|p| !p.is_empty()),
                    has_passphrase: s.passphrase.as_deref().is_some_and(|p| !p.is_empty()),
                    server_fingerprint: s.server_fingerprint.clone(),
                    skip_host_key_check: s.skip_host_key_check,
                })
                .unwrap_or_default(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let secrets = ConnectionSecrets {
            password: req.password.clone(),
            ssh_password: req.ssh.as_ref().and_then(|s| s.password.clone()),
            ssh_private_key: req.ssh.as_ref().and_then(|s| s.private_key.clone()),
            ssh_passphrase: req.ssh.as_ref().and_then(|s| s.passphrase.clone()),
        };

        let result = async {
            let (params, _tunnel) = pool::build_connect_params(
                &profile,
                &secrets,
                Some(self.store.home().drivers_dir()),
            )
            .await?;
            let sess = open_session(&params).await?;
            sess.ping().await?;
            sess.server_info().await
        }
        .await;

        let elapsed_ms = started.elapsed().as_millis() as u64;
        match result {
            Ok(info) => ConnectionTestResponse {
                ok: true,
                elapsed_ms,
                message: crate::i18n::drivers::format_connection_test_ok(
                    &info.product_name,
                    &info.product_version,
                ),
                server_info: Some(info),
            },
            Err(err) => ConnectionTestResponse {
                ok: false,
                elapsed_ms,
                server_info: None,
                message: err.message,
            },
        }
    }

    pub async fn test_saved_connection(
        &self,
        connection_id: i64,
    ) -> ZqlResult<ConnectionTestResponse> {
        let started = Instant::now();
        let res = async {
            let (sess, _tunnel) = self.pools.open_dedicated(connection_id).await?;
            sess.ping().await?;
            sess.server_info().await
        }
        .await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        match res {
            Ok(info) => Ok(ConnectionTestResponse {
                ok: true,
                elapsed_ms,
                message: crate::i18n::drivers::format_connection_test_ok(
                    &info.product_name,
                    &info.product_version,
                ),
                server_info: Some(info),
            }),
            Err(err) => Ok(ConnectionTestResponse {
                ok: false,
                elapsed_ms,
                server_info: None,
                message: err.message,
            }),
        }
    }

    pub async fn server_info(&self, connection_id: i64) -> ZqlResult<DatabaseServerInfo> {
        let pooled = self.pools.borrow(connection_id).await?;
        pooled.session().server_info().await
    }

    pub async fn capability_report(&self, connection_id: i64) -> ZqlResult<CapabilityReport> {
        let profile = self.store.get_connection(connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let server_info = self.server_info(connection_id).await.ok();
        Ok(CapabilityReport {
            connection_id,
            db_type: profile.db_type,
            capabilities: dialect.capabilities(),
            server_info,
        })
    }

    pub async fn pool_overview(&self) -> ConnectionPoolOverview {
        self.pools.overview().await
    }

    pub async fn close_pool(&self, connection_id: i64, actor: &str) -> ZqlResult<bool> {
        let closed = self.pools.evict(connection_id).await;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_POOL_CLOSE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id}")),
            detail: Some(format!("evicted={closed}")),
            ..Default::default()
        });
        Ok(closed)
    }

    /// Close a connection's pool only when no active manual transaction is open on it (R-11).
    pub async fn close_pool_checked(&self, connection_id: i64, actor: &str) -> ZqlResult<bool> {
        self.ensure_no_active_transaction(connection_id).await?;
        self.close_pool(connection_id, actor).await
    }

    pub async fn update_pool_settings(
        &self,
        maximum_pool_size: i32,
        actor: &str,
    ) -> ZqlResult<RemotePoolSettings> {
        let updated = self.store.update_remote_pool_settings(maximum_pool_size)?;
        self.pools
            .resize_all(updated.maximum_pool_size.clamp(1, 100) as usize)
            .await;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "CONNECTION_POOL_SETTINGS_UPDATE".into(),
            connection_id: None,
            target: Some("global:pool_settings".into()),
            detail: Some(format!("maximumPoolSize={maximum_pool_size}")),
            ..Default::default()
        });
        Ok(updated)
    }

    /// Reap idle pooled DB sessions, idle SSH tunnels, and idle external driver agent processes.
    pub async fn reap_idle_resources(&self) -> (usize, usize, usize) {
        let (sessions, pools) = self
            .pools
            .reap_idle(pool::DEFAULT_IDLE_SESSION_TTL, pool::DEFAULT_IDLE_POOL_TTL)
            .await;
        let agents =
            drivers::agent::reap_idle_agents(drivers::agent::DEFAULT_AGENT_IDLE_TIMEOUT).await;
        (sessions, pools, agents)
    }

    /// Cleanly drop all pooled DB sessions / SSH tunnels and terminate external agent child processes.
    pub async fn shutdown_all_resources(&self) {
        self.pools.evict_all().await;
        let _ = drivers::agent::shutdown_all_agents().await;
    }
}

#[cfg(test)]
mod execution_regression;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use uuid::Uuid;
    use zql_core::{
        CellValue, ColumnDesign, Environment, ErrorCode, ExportFormat, FilterLogic, FilterOperator,
        ImportConflictMode, IndexDesign, SchemaObjectKind, SchemaObjectOperation, ScriptEofAction,
        ScriptTransactionMode, SortDirection, TableDesignRequest, TableFilterRule, TableQuery,
        TableSortRule,
    };
    use zql_store::{AuditLogQuery, SqlHistoryQuery};

    fn temp_sqlite_url(tag: &str) -> (String, PathBuf) {
        let path =
            std::env::temp_dir().join(format!("zql_engine_test_{tag}_{}.db", Uuid::new_v4()));
        (format!("jdbc:sqlite:{}", path.display()), path)
    }

    fn make_hub() -> EngineHub {
        let store = Arc::new(Store::open_in_memory("engine-test-master-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        EngineHub::new(store, dialects)
    }

    fn create_sqlite_conn(
        hub: &EngineHub,
        name: &str,
        url: &str,
        env: Environment,
        readonly: bool,
    ) -> ConnectionProfile {
        hub.create_connection(
            &ConnectionRequest {
                name: name.into(),
                db_type: DbType::Sqlite,
                jdbc_url: url.into(),
                username: String::new(),
                password: None,
                environment: env,
                readonly,
                driver_mode: DriverMode::Auto,
                group_name: Some("Test".into()),
                tags: Some("sqlite".into()),
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "tester",
        )
        .unwrap()
    }

    #[tokio::test]
    async fn sqlite_connections_pool_metadata_er_and_audit() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("meta");
        let conn = create_sqlite_conn(&hub, "local-sqlite", &url, Environment::Dev, false);

        // Test saved connection & server info
        let test_res = hub.test_saved_connection(conn.id).await.unwrap();
        assert!(test_res.ok);
        assert!(test_res.server_info.unwrap().product_name == "SQLite");

        // Create schema with FK via script
        let script_res = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n\
                         CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users(id), amount REAL);\n\
                         CREATE INDEX idx_orders_user ON orders(user_id);\n\
                         INSERT INTO users VALUES (1, 'Alice'), (2, 'Bob');\n\
                         INSERT INTO orders VALUES (10, 1, 99.5), (11, 2, 12.0);"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(script_res.status, "SUCCESS");
        assert!(script_res.metadata_changed);

        // Pool stats & eviction
        let pool_view = hub.pool_overview().await;
        assert!(pool_view.active_pools <= 1);
        assert!(
            hub.metadata
                .list_namespaces(conn.id)
                .await
                .unwrap()
                .contains(&"main".to_string())
        );
        let overview2 = hub.pool_overview().await;
        assert_eq!(overview2.active_pools, 1);
        assert!(hub.close_pool(conn.id, "tester").await.unwrap());
        assert_eq!(hub.pool_overview().await.active_pools, 0);

        // Metadata object detail + DDL + inbound physical foreign keys
        let objs = hub
            .metadata
            .list_objects_page(conn.id, Some("main"), None, Some("TABLE"), 0, 50)
            .await
            .unwrap();
        assert_eq!(objs.items.len(), 2);
        let detail = hub
            .metadata
            .object_detail(conn.id, Some("main"), "orders")
            .await
            .unwrap();
        assert_eq!(detail.primary_keys, vec!["id"]);
        assert_eq!(detail.foreign_keys.len(), 1);
        assert_eq!(detail.foreign_keys[0].referenced_table, "users");
        let ddl = hub
            .metadata
            .object_ddl(conn.id, Some("main"), "orders")
            .await
            .unwrap();
        assert!(ddl.contains("CREATE TABLE orders"));

        let incoming = hub
            .metadata
            .incoming_foreign_keys(conn.id, Some("main"), "users")
            .await
            .unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].referenced_table, "orders");
        assert_eq!(incoming[0].referenced_column, "user_id");
        assert_eq!(incoming[0].column, "id");

        // Audit chain valid
        let verify = hub.store.verify_audit_chain().unwrap();
        assert_eq!(verify.status, zql_store::AuditChainStatus::Valid);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn sql_params_paging_pushdown_explain_manual_tx_and_safety_guards() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("sql");
        let dev = create_sqlite_conn(&hub, "dev-db", &url, Environment::Dev, false);
        let prod = create_sqlite_conn(&hub, "prod-db", &url, Environment::Prod, false);
        let ro = create_sqlite_conn(&hub, "ro-db", &url, Environment::Dev, true);

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: dev.id,
                script: "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, price INT);\n\
                         INSERT INTO items VALUES (1,'apple',10),(2,'apricot',20),(3,'banana',30),(4,'cherry',40),(5,'',50);"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // Read-only connection blocks writes
        let err = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: ro.id,
                    sql: "DELETE FROM items WHERE id = 1".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ReadonlyConnection);

        // Production connection requires exact name confirmation
        let err = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: prod.id,
                    sql: "SELECT * FROM items".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ProductionConfirmationRequired);
        assert_eq!(err.confirmation_text.as_deref(), Some("prod-db"));

        // Unscoped DELETE requires secondary confirmation
        let err = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: dev.id,
                    sql: "DELETE FROM items".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::UnscopedMutationConfirmationRequired);

        // Parameterized query
        let mut params = HashMap::new();
        params.insert("min_p".into(), CellValue::Int(25));
        let p_res = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: dev.id,
                    sql: "SELECT id, label FROM items WHERE price >= :min_p ORDER BY id".into(),
                    params: Some(params),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        assert_eq!(p_res.rows.len(), 3);
        assert!(p_res.editable); // single-table SELECT with PK!

        // Server-side pushdown paging + filter + sort
        let page = hub
            .sql
            .query_page(&SqlPageRequest {
                connection_id: dev.id,
                schema_name: None,
                sql: "SELECT id, label, price FROM items".into(),
                offset: 0,
                page_size: 1,
                query: TableQuery {
                    filter_logic: FilterLogic::And,
                    filters: vec![TableFilterRule {
                        column: "label".into(),
                        operator: FilterOperator::StartsWith,
                        value: Some("ap".into()),
                        second_value: None,
                        values: vec![],
                    }],
                    sorts: vec![TableSortRule {
                        column: "id".into(),
                        direction: SortDirection::Desc,
                    }],
                },
                params: None,
                execution_id: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert!(page.has_more);
        assert_eq!(page.rows[0][1], CellValue::String("apricot".into()));

        // EXPLAIN + insights
        let exp = hub
            .sql
            .explain(&SqlExecuteRequest {
                connection_id: dev.id,
                sql: "SELECT * FROM items WHERE label = 'apple'".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(!exp.result.rows.is_empty());
        assert!(!exp.insights.is_empty());

        // Manual transaction: insert, rollback, verify row not persisted; reject DDL inside tx
        let tx = hub
            .sql
            .begin_transaction(dev.id, None, "tester", None)
            .await
            .unwrap();
        assert!(hub.sql.active_transaction(dev.id, "tester").await.is_some());
        assert!(
            hub.sql
                .execute_in_transaction(&tx.id, "CREATE TABLE bad (x INT)", "tester", false)
                .await
                .is_err()
        );
        hub.sql
            .execute_in_transaction(
                &tx.id,
                "INSERT INTO items VALUES (99, 'temp', 1)",
                "tester",
                false,
            )
            .await
            .unwrap();
        hub.sql
            .finish_transaction(&tx.id, false, "tester")
            .await
            .unwrap();
        let after_rb = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: dev.id,
                    sql: "SELECT COUNT(*) FROM items WHERE id = 99".into(),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        assert_eq!(after_rb.rows[0][0], CellValue::Int(0));

        // Script transaction mode with ROLLBACK EOF
        let script_tx = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: dev.id,
                script: "INSERT INTO items VALUES (100, 'rolled', 1);".into(),
                transaction_mode: ScriptTransactionMode::Script,
                end_of_file_action: ScriptEofAction::Rollback,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            script_tx.transaction_outcome.as_deref(),
            Some("ROLLED_BACK")
        );

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn keyset_composite_keys_survive_insert_delete_and_reverse() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("keyset");
        let conn = create_sqlite_conn(&hub, "seek", &url, Environment::Dev, false);
        let execute = |sql: &str| SqlScriptRequest {
            connection_id: conn.id,
            script: sql.into(),
            ..Default::default()
        };
        hub.sql
            .execute_script(&execute(
                "CREATE TABLE t (a INTEGER, b INTEGER, PRIMARY KEY(a,b));
            INSERT INTO t VALUES (1,1),(1,2),(1,3),(2,1),(3,1);",
            ))
            .await
            .unwrap();
        let mut req = TableDataRequest {
            connection_id: conn.id,
            table_name: "t".into(),
            page_size: Some(2),
            ..Default::default()
        };
        let first = hub.data_edit.browse_table(&req).await.unwrap();
        req.cursor = first.next_cursor;
        hub.sql
            .execute_script(&execute("DELETE FROM t WHERE a=1 AND b=1;"))
            .await
            .unwrap();
        let second = hub.data_edit.browse_table(&req).await.unwrap();
        assert_eq!(
            second.rows,
            zql_core::CellRows::from(vec![
                vec![CellValue::Int(1), CellValue::Int(3)],
                vec![CellValue::Int(2), CellValue::Int(1)]
            ])
        );
        hub.sql
            .execute_script(&execute("INSERT INTO t VALUES (0,1),(0,2);"))
            .await
            .unwrap();
        req.cursor = second.prev_cursor;
        let previous = hub.data_edit.browse_table(&req).await.unwrap();
        assert_eq!(
            previous.rows,
            zql_core::CellRows::from(vec![
                vec![CellValue::Int(0), CellValue::Int(2)],
                vec![CellValue::Int(1), CellValue::Int(2)]
            ])
        );
        assert!(previous.prev_cursor.is_some());
        req.cursor = previous.next_cursor;
        assert_eq!(
            hub.data_edit.browse_table(&req).await.unwrap().rows,
            second.rows
        );
        req.query.filter_logic = zql_core::FilterLogic::Or;
        assert!(hub.data_edit.browse_table(&req).await.is_err());
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn table_browse_optimistic_edit_conflict_export_all_6_formats_and_import() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("data");
        let conn = create_sqlite_conn(&hub, "data-db", &url, Environment::Dev, false);

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE products (id INTEGER PRIMARY KEY, sku TEXT, qty INT);\n\
                         INSERT INTO products VALUES (1, 'A01', 10), (2, 'A02', 20);"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // Browse + cursor pagination
        let page1 = hub
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn.id,
                table_name: "products".into(),
                page_size: Some(1),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(page1.editable);
        assert!(page1.has_more);
        let loc1 = page1.row_locators[0].clone().unwrap();
        let page2 = hub
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn.id,
                table_name: "products".into(),
                page_size: Some(1),
                cursor: page1.next_cursor.clone(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page2.rows[0][0], CellValue::Int(2));
        assert_eq!(
            hub.data_edit
                .count_rows(conn.id, None, "products", 10)
                .await
                .unwrap(),
            2
        );

        // Preview + commit insert & update
        let batch = DataChangeBatch {
            connection_id: conn.id,
            schema_name: None,
            table_name: "products".into(),
            inserts: vec![HashMap::from([
                ("id".into(), CellValue::Int(3)),
                ("sku".into(), CellValue::String("A03".into())),
                ("qty".into(), CellValue::Int(30)),
            ])],
            updates: vec![RowUpdateChange {
                row_locator: loc1.clone(),
                original_values: HashMap::from([("qty".into(), CellValue::Int(10))]),
                updates: HashMap::from([("qty".into(), CellValue::Int(15))]),
            }],
            deletes: vec![],
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let preview = hub.data_edit.preview_changes(&batch).await.unwrap();
        assert_eq!(preview.statements.len(), 2);
        let commit = hub.data_edit.commit_changes(&batch).await.unwrap();
        assert_eq!((commit.inserted, commit.updated), (1, 1));

        // Optimistic concurrency conflict when original_values is stale!
        let stale_batch = DataChangeBatch {
            connection_id: conn.id,
            schema_name: None,
            table_name: "products".into(),
            inserts: vec![],
            updates: vec![RowUpdateChange {
                row_locator: loc1.clone(),
                original_values: HashMap::from([("qty".into(), CellValue::Int(10))]), // now 15 in DB!
                updates: HashMap::from([("qty".into(), CellValue::Int(99))]),
            }],
            deletes: vec![],
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let conflict_err = hub
            .data_edit
            .commit_changes(&stale_batch)
            .await
            .unwrap_err();
        assert_eq!(conflict_err.code, ErrorCode::DataEditConflict);
        let live_row = hub
            .data_edit
            .fetch_conflict_row(conn.id, None, "products", &loc1, "tester")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live_row.get("qty"), Some(&CellValue::Int(15)));

        // Export all 6 formats!
        for fmt in [
            ExportFormat::Csv,
            ExportFormat::Json,
            ExportFormat::Sql,
            ExportFormat::Xml,
            ExportFormat::Markdown,
            ExportFormat::Xlsx,
        ] {
            let art = hub
                .data_edit
                .export_table(&TableExportRequest {
                    connection_id: conn.id,
                    schema_name: None,
                    table_name: "products".into(),
                    format: fmt,
                    query: TableQuery::default(),
                    csv_bom: true,
                    max_rows: None,
                    production_confirmation: None,
                    actor: Some("tester".into()),
                })
                .await
                .unwrap();
            assert_eq!(art.row_count, 3);
            assert!(!art.bytes.is_empty());
        }

        // Import CSV with SKIP conflict mode (id=1 skipped, id=4 inserted)
        let csv_bytes = b"id,sku,qty\n1,DUP,999\n4,A04,40\n".to_vec();
        let imp = hub
            .import
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "products".into(),
                format: ImportFormat::Csv,
                conflict_mode: ImportConflictMode::Skip,
                payload: csv_bytes,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(imp.rows_imported, 1);
        assert_eq!(imp.rows_skipped, 1);
        assert_eq!(
            hub.data_edit
                .count_rows(conn.id, None, "products", 10)
                .await
                .unwrap(),
            4
        );

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn table_designer_lifecycle_and_schema_objects() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("design");
        let conn = create_sqlite_conn(&hub, "design-db", &url, Environment::Dev, false);

        // Create table via TableLifecycleAction
        let create_req = TableDesignRequest {
            schema_name: None,
            table_name: "widgets".into(),
            columns: vec![
                ColumnDesign {
                    original_name: None,
                    name: "id".into(),
                    type_name: "INTEGER".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                },
                ColumnDesign {
                    original_name: None,
                    name: "title".into(),
                    type_name: "TEXT".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![IndexDesign {
                original_name: None,
                name: "idx_widgets_title".into(),
                unique: false,
                columns: vec!["title".into()],
            }],
            expected_structure_version: None,
            production_confirmation: None,
        };
        hub.design
            .execute_lifecycle(
                conn.id,
                &TableLifecycleAction::Create { design: create_req },
                None,
                "tester",
            )
            .await
            .unwrap();

        let detail = hub
            .metadata
            .object_detail(conn.id, None, "widgets")
            .await
            .unwrap();
        assert_eq!(detail.columns.len(), 2);

        // Stale structure version rejected
        let stale_err = hub
            .design
            .preview_design(
                conn.id,
                &TableDesignRequest {
                    schema_name: None,
                    table_name: "widgets".into(),
                    columns: vec![],
                    indexes: vec![],
                    expected_structure_version: Some("wrong-version".into()),
                    production_confirmation: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(stale_err.code, ErrorCode::StaleTableDesign);

        // Alter table adding column `active`
        let mut alt_cols: Vec<ColumnDesign> = detail
            .columns
            .iter()
            .map(|c| ColumnDesign {
                original_name: Some(c.name.clone()),
                name: c.name.clone(),
                type_name: c.type_name.clone(),
                nullable: c.nullable,
                default_value: c.default_value.clone(),
                primary_key: c.primary_key,
                auto_increment: c.auto_increment,
                remarks: None,
            })
            .collect();
        alt_cols.push(ColumnDesign {
            original_name: None,
            name: "active".into(),
            type_name: "INTEGER".into(),
            nullable: true,
            default_value: Some("1".into()),
            primary_key: false,
            auto_increment: false,
            remarks: None,
        });
        hub.design
            .execute_design(
                conn.id,
                &TableDesignRequest {
                    schema_name: None,
                    table_name: "widgets".into(),
                    columns: alt_cols,
                    indexes: vec![IndexDesign {
                        original_name: Some("idx_widgets_title".into()),
                        name: "idx_widgets_title".into(),
                        unique: false,
                        columns: vec!["title".into()],
                    }],
                    expected_structure_version: Some(detail.structure_version),
                    production_confirmation: None,
                },
                "tester",
            )
            .await
            .unwrap();
        let detail2 = hub
            .metadata
            .object_detail(conn.id, None, "widgets")
            .await
            .unwrap();
        assert_eq!(detail2.columns.len(), 3);

        // SchemaObjectService: create & list & detail & drop VIEW on SQLite
        let view_ddl = hub
            .schema_objects
            .template(conn.id, SchemaObjectKind::View, None, "v_widgets")
            .unwrap();
        assert!(view_ddl.contains("CREATE VIEW"));
        hub.schema_objects
            .execute_lifecycle(
                conn.id,
                &SchemaObjectLifecycleRequest {
                    kind: SchemaObjectKind::View,
                    operation: SchemaObjectOperation::Create,
                    schema_name: None,
                    name: "v_widgets".into(),
                    ddl: Some("CREATE VIEW v_widgets AS SELECT id, title FROM widgets".into()),
                    production_confirmation: None,
                },
                "tester",
            )
            .await
            .unwrap();
        let views = hub
            .schema_objects
            .list(conn.id, SchemaObjectKind::View, None, None, None)
            .await
            .unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, "v_widgets");
        let v_detail = hub
            .schema_objects
            .detail(conn.id, SchemaObjectKind::View, None, "v_widgets")
            .await
            .unwrap();
        assert!(v_detail.source.contains("SELECT id, title FROM widgets"));

        hub.schema_objects
            .execute_lifecycle(
                conn.id,
                &SchemaObjectLifecycleRequest {
                    kind: SchemaObjectKind::View,
                    operation: SchemaObjectOperation::Drop,
                    schema_name: None,
                    name: "v_widgets".into(),
                    ddl: None,
                    production_confirmation: None,
                },
                "tester",
            )
            .await
            .unwrap();
        assert!(
            hub.schema_objects
                .list(conn.id, SchemaObjectKind::View, None, None, None)
                .await
                .unwrap()
                .is_empty()
        );

        // Drop table + verify audit trail recorded all events
        hub.design
            .execute_lifecycle(
                conn.id,
                &TableLifecycleAction::Drop {
                    schema_name: None,
                    table_name: "widgets".into(),
                },
                None,
                "tester",
            )
            .await
            .unwrap();
        let audits = hub
            .store
            .query_audit_logs(&AuditLogQuery {
                connection_id: Some(conn.id),
                ..Default::default()
            })
            .unwrap();
        assert!(audits.iter().any(|a| a.action == "TABLE_CREATE"));
        assert!(audits.iter().any(|a| a.action == "TABLE_DESIGN_EXECUTE"));
        assert!(audits.iter().any(|a| a.action == "TABLE_DROP"));

        // Unsupported sessions graceful response on SQLite
        let sess = hub.sessions.inspect_sessions(conn.id).await.unwrap();
        assert!(!sess.page.supported);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn proprietary_drivers_return_clear_actionable_diagnostics() {
        let hub = make_hub();
        let _iso = drivers::registry::isolate_drivers_root(
            hub.store.home().drivers_dir(),
            drivers::registry::DriverIsolationPolicy {
                isolate_from_host_env: true,
                disable_auto_download: true,
            },
        );
        let res = hub
            .test_draft_connection(&TestConnectionRequest {
                db_type: DbType::Oracle,
                jdbc_url: "jdbc:oracle:thin:@//db.corp:1521/ORCLPDB1".into(),
                username: "hr".into(),
                password: Some("pw".into()),
                driver_mode: DriverMode::Auto,
                ssh: None,
            })
            .await;
        assert!(!res.ok);
        assert!(res.message.contains("Oracle"));
        assert!(res.message.contains("db.corp:1521"));

        let dm_res = hub
            .test_draft_connection(&TestConnectionRequest {
                db_type: DbType::Dameng,
                jdbc_url: "jdbc:dm://10.0.0.5:5236".into(),
                username: "SYSDBA".into(),
                password: None,
                driver_mode: DriverMode::Auto,
                ssh: None,
            })
            .await;
        assert!(!dm_res.ok);
        assert!(dm_res.message.contains("10.0.0.5:5236"));
        assert!(dm_res.message.contains(DbType::Dameng.label()));

        for &locale in zql_core::i18n::Locale::ALL {
            let err = zql_core::i18n::with_locale(locale, || {
                drivers::unsupported::proprietary_driver_diagnostic(
                    DbType::Dameng,
                    "jdbc:dm://10.0.0.5:5236",
                )
            });
            assert_eq!(err.status, 501);
            assert_eq!(err.code, ErrorCode::ConnectionTestFailed);
            assert!(err.message.contains(DbType::Dameng.label_for(locale)));
            assert!(err.message.contains("10.0.0.5:5236"));
            if locale == zql_core::i18n::Locale::En {
                assert!(!zql_core::i18n::contains_cjk(&err.message));
            }
        }
    }

    #[tokio::test]
    async fn prepare_driver_components_is_idempotent_for_native_and_clear_when_agent_missing() {
        let hub = make_hub();
        let _iso = drivers::registry::isolate_drivers_root(
            hub.store.home().drivers_dir(),
            drivers::registry::DriverIsolationPolicy {
                isolate_from_host_env: true,
                disable_auto_download: true,
            },
        );
        let native_sqlite = hub.prepare_driver_components(DbType::Sqlite).await.unwrap();
        assert!(native_sqlite.is_empty());

        #[cfg(feature = "driver-postgres")]
        {
            let native_pg = hub
                .prepare_driver_components(DbType::PostgreSql)
                .await
                .unwrap();
            assert!(native_pg.is_empty());
        }

        let missing_agent = hub
            .prepare_driver_components(DbType::Dameng)
            .await
            .unwrap_err();
        assert_eq!(missing_agent.status, 424);
        assert_eq!(missing_agent.code, ErrorCode::ArtifactFileMissing);
        assert!(missing_agent.message.contains("JDBC Agent"));
        assert_eq!(
            missing_agent.message,
            crate::i18n::DriverMsg::MissingBundledJdbcAgent.get(zql_core::i18n::Locale::ZhCn)
        );
    }

    #[tokio::test]
    async fn sql_cancellation_and_xlsx_json_import_and_query_export() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("cancel_imp");
        let conn = create_sqlite_conn(&hub, "imp-db", &url, Environment::Dev, false);

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE logs (id INTEGER PRIMARY KEY, msg TEXT);".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // Pre-cancel an execution token via SqlExecutionRegistry
        let cancel_id = "exec-cancel-test";
        let tok = hub.executions.register(cancel_id).await;
        assert!(hub.sql.cancel(cancel_id).await);
        assert!(tok.is_cancelled());
        hub.executions.unregister(cancel_id).await;

        // Import JSON array
        let json_bytes = br#"[{"id":1,"msg":"alpha"},{"id":2,"msg":"beta"}]"#.to_vec();
        let res = hub
            .import
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "logs".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Insert,
                payload: json_bytes,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(res.rows_imported, 2);

        // Export query to XLSX, then re-import that XLSX with UPSERT!
        let xlsx_art = hub
            .data_edit
            .export_query(&QueryExportRequest {
                connection_id: conn.id,
                schema_name: None,
                sql: "SELECT id, msg FROM logs ORDER BY id".into(),
                format: ExportFormat::Xlsx,
                target_table: None,
                csv_bom: false,
                max_rows: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(xlsx_art.row_count, 2);

        let reimp = hub
            .import
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "logs".into(),
                format: ImportFormat::Xlsx,
                conflict_mode: ImportConflictMode::Upsert,
                payload: xlsx_art.bytes,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(reimp.rows_imported, 2);
        assert_eq!(
            hub.data_edit
                .count_rows(conn.id, None, "logs", 10)
                .await
                .unwrap(),
            2
        );

        // SQLite trigger creation & listing
        hub.schema_objects
            .execute_lifecycle(
                conn.id,
                &SchemaObjectLifecycleRequest {
                    kind: SchemaObjectKind::Trigger,
                    operation: SchemaObjectOperation::Create,
                    schema_name: None,
                    name: "trg_logs".into(),
                    ddl: Some(
                        "CREATE TRIGGER trg_logs AFTER INSERT ON logs BEGIN SELECT 1; END".into(),
                    ),
                    production_confirmation: None,
                },
                "tester",
            )
            .await
            .unwrap();
        let trigs = hub
            .schema_objects
            .list(conn.id, SchemaObjectKind::Trigger, None, None, None)
            .await
            .unwrap();
        assert_eq!(trigs.len(), 1);
        assert_eq!(trigs[0].name, "trg_logs");

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn verifier_regression_delete_conflict_schema_guard_error_codes_and_broken_pool() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("regressions");
        let conn = create_sqlite_conn(&hub, "reg-db", &url, Environment::Dev, false);

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT);\n\
                         INSERT INTO items VALUES (1, 'v1'), (2, 'v2');"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let page = hub
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                table_name: "items".into(),
                page_size: Some(1),
                ..Default::default()
            })
            .await
            .unwrap();
        let loc1 = page.row_locators[0].clone().unwrap();
        let cur1 = page.next_cursor.clone().unwrap();

        // #3a: DELETE with stale original_values raises DataEditConflict
        let stale_del = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "items".into(),
            inserts: vec![],
            updates: vec![],
            deletes: vec![RowDeleteChange {
                row_locator: loc1.clone(),
                original_values: HashMap::from([(
                    "label".into(),
                    CellValue::String("STALE".into()),
                )]),
            }],
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let err = hub.data_edit.commit_changes(&stale_del).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::DataEditConflict);

        // #3b: Cross-schema locator & cursor replay rejected
        let cross_schema_del = DataChangeBatch {
            schema_name: Some("other_schema".into()),
            ..stale_del.clone()
        };
        assert!(
            hub.data_edit
                .commit_changes(&cross_schema_del)
                .await
                .is_err()
        );
        assert!(
            hub.data_edit
                .fetch_conflict_row(conn.id, Some("other_schema"), "items", &loc1, "tester")
                .await
                .is_err()
        );
        assert!(
            hub.data_edit
                .browse_table(&TableDataRequest {
                    connection_id: conn.id,
                    schema_name: Some("other_schema".into()),
                    table_name: "items".into(),
                    page_size: Some(1),
                    cursor: Some(cur1),
                    ..Default::default()
                })
                .await
                .is_err()
        );

        // Matching DELETE succeeds
        let ok_del = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "items".into(),
            inserts: vec![],
            updates: vec![],
            deletes: vec![RowDeleteChange {
                row_locator: loc1,
                original_values: HashMap::from([("label".into(), CellValue::String("v1".into()))]),
            }],
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let res = hub.data_edit.commit_changes(&ok_del).await.unwrap();
        assert_eq!(res.deleted, 1);

        // #7: Exact domain ErrorCode variants emitted directly (not BadRequest)
        let tx = hub
            .sql
            .begin_transaction(conn.id, None, "tester", None)
            .await
            .unwrap();
        let tx_err = hub
            .sql
            .execute_in_transaction(&tx.id, "CREATE TABLE tmp_x (id INT)", "tester", false)
            .await
            .unwrap_err();
        assert_eq!(tx_err.code, ErrorCode::TransactionStatementUnsupported);
        hub.sql
            .finish_transaction(&tx.id, false, "tester")
            .await
            .unwrap();

        let obj_err = hub
            .schema_objects
            .list(conn.id, SchemaObjectKind::Sequence, None, None, None)
            .await
            .unwrap_err();
        assert_eq!(obj_err.code, ErrorCode::SchemaObjectKindUnsupported);

        let kill_err = hub
            .sessions
            .kill_session(conn.id, "123", None, "tester")
            .await
            .unwrap_err();
        assert_eq!(kill_err.code, ErrorCode::SessionKillUnsupported);

        // #5: mark_broken() evicts session instead of returning it to idle queue
        hub.pools.evict(conn.id).await;
        {
            let mut pooled = hub.pools.borrow(conn.id).await.unwrap();
            pooled.mark_broken();
        }
        let overview = hub.pools.overview().await;
        let stats = overview
            .pools
            .iter()
            .find(|p| p.connection_id == conn.id)
            .unwrap();
        assert_eq!(stats.idle, 0);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn qa_regressions_bug02_bug13_bug14_bug25_bug28() {
        let hub = Arc::new(make_hub());
        let (url, path) = temp_sqlite_url("qa_regressions");
        let conn = create_sqlite_conn(&hub, "qa-rw", &url, Environment::Dev, false);
        let ro_conn = create_sqlite_conn(&hub, "qa-ro", &url, Environment::Dev, true);

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT);\n\
                         INSERT INTO orders VALUES (1, 'a'), (2, 'b');"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // BUG-02: Multi-statement batch `SELECT 1; DELETE FROM orders` blocked in query, readonly execute, and unscoped execute
        let (ms_cls, ms_unscoped, ms_cnt) =
            sql::classify_sql_batch("SELECT 1; DELETE FROM dbo.orders", DbType::SqlServer);
        assert_eq!(ms_cnt, 2);
        assert!(!ms_cls.readonly_safe);
        assert_eq!(ms_cls.kind, zql_core::StatementKind::Mutation);
        assert!(ms_cls.is_unscoped_mutation);
        assert_eq!(ms_unscoped.len(), 1);

        let err_ro_query = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn.id,
                    sql: "SELECT 1; DELETE FROM orders".into(),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(err_ro_query.code, ErrorCode::ReadonlyQueryRequired);

        let err_ro_conn = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: ro_conn.id,
                    sql: "SELECT 1; DELETE FROM orders".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err_ro_conn.code, ErrorCode::ReadonlyConnection);

        let err_unscoped = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn.id,
                    sql: "SELECT 1; DELETE FROM orders".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err_unscoped.code,
            ErrorCode::UnscopedMutationConfirmationRequired
        );

        // BUG-13: SQL format import enforces unscoped mutation guard & invalidates metadata cache on DDL
        let before_objs = hub.metadata.list_all_objects(conn.id, None).await.unwrap();
        assert!(!before_objs.iter().any(|o| o.name == "imported_ddl_tbl"));

        let err_imp_unscoped = hub
            .import
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "orders".into(),
                format: ImportFormat::Sql,
                conflict_mode: ImportConflictMode::Insert,
                payload: b"DELETE FROM orders;".to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(
            err_imp_unscoped.code,
            ErrorCode::UnscopedMutationConfirmationRequired
        );
        // Verify rows survived intact
        assert_eq!(
            hub.data_edit
                .count_rows(conn.id, None, "orders", 10)
                .await
                .unwrap(),
            2
        );

        hub.import
            .execute_import(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "imported_ddl_tbl".into(),
                format: ImportFormat::Sql,
                conflict_mode: ImportConflictMode::Insert,
                payload: b"CREATE TABLE imported_ddl_tbl (id INTEGER PRIMARY KEY);".to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        let after_objs = hub.metadata.list_all_objects(conn.id, None).await.unwrap();
        assert!(after_objs.iter().any(|o| o.name == "imported_ddl_tbl"));

        // BUG-25: Concurrent begin_transaction TOCTOU — only 1 of 8 succeeds for the same (actor, connection_id)
        let mut futs = Vec::new();
        for _ in 0..8 {
            let h = Arc::clone(&hub);
            let cid = conn.id;
            futs.push(tokio::spawn(async move {
                h.sql.begin_transaction(cid, None, "race-actor", None).await
            }));
        }
        let mut ok_txs = Vec::new();
        let mut conflicts = 0usize;
        for f in futs {
            match f.await.unwrap() {
                Ok(info) => ok_txs.push(info),
                Err(e) if e.code == ErrorCode::TransactionAlreadyOpen => conflicts += 1,
                Err(other) => panic!("unexpected tx error: {other:?}"),
            }
        }
        assert_eq!(ok_txs.len(), 1);
        assert_eq!(conflicts, 7);
        assert!(
            hub.sql
                .active_transaction(conn.id, "race-actor")
                .await
                .is_some()
        );
        hub.sql
            .finish_transaction(&ok_txs[0].id, false, "race-actor")
            .await
            .unwrap();
        assert!(
            hub.sql
                .active_transaction(conn.id, "race-actor")
                .await
                .is_none()
        );

        // BUG-25: RAII execution guard cleans up on early borrow failure
        let bad_conn = hub
            .store
            .create_connection(&ConnectionRequest {
                name: "bad-oracle".into(),
                db_type: DbType::Oracle,
                jdbc_url: "jdbc:oracle:thin:@//localhost:1521/ORCL".into(),
                username: "sys".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let _ = hub
            .sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: bad_conn.id,
                    sql: "SELECT 1 FROM DUAL".into(),
                    execution_id: Some("raii-early-exit".into()),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap_err();
        assert_eq!(hub.executions.active_count(), 0);

        // BUG-14: PooledSession drop outside Tokio runtime does not panic
        let pooled_for_sync_drop = hub.pools.borrow(conn.id).await.unwrap();
        std::thread::spawn(move || {
            drop(pooled_for_sync_drop);
        })
        .join()
        .expect("dropping PooledSession outside Tokio runtime must not panic");

        // BUG-28 (H2-PG): uses_postgres_wire_protocol
        assert!(uses_postgres_wire_protocol(
            DbType::PostgreSql,
            "jdbc:postgresql://h:5432/db"
        ));
        assert!(uses_postgres_wire_protocol(
            DbType::H2,
            "jdbc:postgresql://h:5435/db"
        ));
        assert!(uses_postgres_wire_protocol(
            DbType::H2,
            "postgresql://h:5435/db"
        ));
        assert!(!uses_postgres_wire_protocol(DbType::H2, "jdbc:h2:mem:test"));
        assert!(!uses_postgres_wire_protocol(
            DbType::MySql,
            "jdbc:mysql://h:3306/db"
        ));

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn wave2_typed_filter_conflict_target_validation_import_init_sql_pool_resize_and_relations_cache()
     {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("wave2_sqlite");

        // Multi-statement init_sql executes via SqlSplitter::split
        let conn = hub
            .create_connection(
                &ConnectionRequest {
                    name: "w2-sqlite".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: url,
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: Some("PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY;".into()),
                    description: None,
                    ssh: None,
                },
                "tester",
            )
            .unwrap();

        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "CREATE TABLE products (id INTEGER PRIMARY KEY, price INTEGER NOT NULL, name TEXT, raw_bin BLOB);\n\
                         INSERT INTO products VALUES (3, 100, 'Pro', NULL), (1, 9, 'Mini', NULL), (2, 50, 'Std', NULL);\n\
                         CREATE TRIGGER trg_products_ins AFTER INSERT ON products BEGIN SELECT 1; END;"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // 1. Typed numeric filter: price > 9 returns 50 and 100 (NOT empty due to '9' > '100' text comparison)
        let page = hub
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn.id,
                table_name: "products".into(),
                query: TableQuery {
                    filter_logic: FilterLogic::And,
                    filters: vec![TableFilterRule {
                        column: "price".into(),
                        operator: FilterOperator::Gt,
                        value: Some("9".into()),
                        second_value: None,
                        values: vec![],
                    }],
                    sorts: vec![],
                },
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0][1], CellValue::Int(50));
        assert_eq!(page.rows[1][1], CellValue::Int(100));

        // 2. export_table preserves primary-key order when no sorts are given
        let exp = hub
            .data_edit
            .export_table(&TableExportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "products".into(),
                format: ExportFormat::Csv,
                query: TableQuery::default(),
                csv_bom: false,
                max_rows: Some(100),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        let csv_text = String::from_utf8(exp.bytes).unwrap();
        let lines: Vec<&str> = csv_text.lines().collect();
        assert!(
            lines[1].starts_with("1,"),
            "expected PK-ordered first row id=1, got: {csv_text}"
        );
        assert!(
            lines[2].starts_with("2,"),
            "expected PK-ordered second row id=2, got: {csv_text}"
        );
        assert!(
            lines[3].starts_with("3,"),
            "expected PK-ordered third row id=3, got: {csv_text}"
        );

        // 3. Optimistic conflict returns 409 DATA_EDIT_CONFLICT with change_index & key_token
        let all_page = hub
            .data_edit
            .browse_table(&TableDataRequest {
                connection_id: conn.id,
                table_name: "products".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let locator_row1 = all_page.row_locators[0].clone().unwrap();
        let mut stale_orig = HashMap::new();
        stale_orig.insert("id".into(), CellValue::Int(1));
        stale_orig.insert("price".into(), CellValue::Int(9999)); // stale!
        stale_orig.insert("name".into(), CellValue::String("Mini".into()));
        let mut new_vals = HashMap::new();
        new_vals.insert("name".into(), CellValue::String("Mini2".into()));
        let conflict_err = hub
            .data_edit
            .commit_changes(&DataChangeBatch {
                connection_id: conn.id,
                schema_name: None,
                table_name: "products".into(),
                inserts: vec![],
                updates: vec![RowUpdateChange {
                    row_locator: locator_row1.clone(),
                    original_values: stale_orig,
                    updates: new_vals,
                }],
                deletes: vec![],
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(conflict_err.status, 409);
        assert_eq!(conflict_err.code, ErrorCode::DataEditConflict);
        assert_eq!(conflict_err.change_index, Some(0));
        assert_eq!(
            conflict_err.key_token.as_deref(),
            Some(locator_row1.as_str())
        );

        // 4. Commit validation: unknown column, BLOB column, and >1000 change limit
        let mut unknown_col = HashMap::new();
        unknown_col.insert("nonexistent_col".into(), CellValue::Int(1));
        let unk_err = hub
            .data_edit
            .commit_changes(&DataChangeBatch {
                connection_id: conn.id,
                table_name: "products".into(),
                inserts: vec![unknown_col],
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(unk_err.status, 400);
        assert!(unk_err.message.contains("nonexistent_col"));

        let mut blob_edit = HashMap::new();
        blob_edit.insert("id".into(), CellValue::Int(99));
        blob_edit.insert("price".into(), CellValue::Int(10));
        blob_edit.insert("raw_bin".into(), CellValue::String("0xdeadbeef".into()));
        let blob_err = hub
            .data_edit
            .commit_changes(&DataChangeBatch {
                connection_id: conn.id,
                table_name: "products".into(),
                inserts: vec![blob_edit],
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(blob_err.status, 400);
        assert_eq!(blob_err.code, ErrorCode::BadRequest);
        assert!(blob_err.message.contains("raw_bin"));
        assert!(blob_err.message.contains("BLOB"));

        let too_many = (0..=MAX_DATA_COMMIT_CHANGES)
            .map(|i| {
                let mut m = HashMap::new();
                m.insert("id".into(), CellValue::Int(i as i64));
                m
            })
            .collect();
        let limit_err = hub
            .data_edit
            .commit_changes(&DataChangeBatch {
                connection_id: conn.id,
                table_name: "products".into(),
                inserts: too_many,
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(limit_err.status, 400);
        assert!(limit_err.message.contains("1000"));

        // 5. export_bound_query redacts bound parameter values in sql_history on failure
        let mut secret_params = HashMap::new();
        secret_params.insert(
            "tok".into(),
            CellValue::String("SUPER_SECRET_TOKEN_123".into()),
        );
        let _ = hub
            .data_edit
            .export_bound_query(
                &QueryExportRequest {
                    connection_id: conn.id,
                    schema_name: None,
                    sql: "SELECT * FROM no_such_tbl WHERE token = :tok".into(),
                    format: ExportFormat::Csv,
                    target_table: None,
                    csv_bom: false,
                    max_rows: Some(10),
                    production_confirmation: None,
                    actor: Some("tester".into()),
                },
                Some(&secret_params),
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap_err();
        let failed_hist = hub
            .store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(conn.id),
                status: Some("FAILED".into()),
                keyword: None,
                actor: None,
                limit: Some(10),
                offset: None,
            })
            .unwrap();
        assert!(!failed_hist.is_empty());
        assert!(!failed_hist[0].sql_text.contains("SUPER_SECRET_TOKEN_123"));
        assert!(
            failed_hist[0]
                .error_message
                .as_deref()
                .is_none_or(|m| !m.contains("SUPER_SECRET_TOKEN_123"))
        );

        // 6. Import validation rejects unknown header columns
        let imp_err = hub
            .import
            .generate_import_statements(&ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "products".into(),
                format: ImportFormat::Csv,
                conflict_mode: ImportConflictMode::Insert,
                payload: b"id,bad_col\n10,foo\n".to_vec(),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap_err();
        assert_eq!(imp_err.status, 400);
        assert!(imp_err.message.contains("bad_col"));

        // 7. Manual transaction writes sql_history and supports cancellation
        let tx = hub
            .sql
            .begin_transaction(conn.id, None, "tx-user", None)
            .await
            .unwrap();
        let tx_res = hub
            .sql
            .execute_in_transaction_cancellable(
                &tx.id,
                "INSERT INTO products (id, price, name) VALUES (4, 200, 'Ultra')",
                "tx-user",
                false,
                Some("tx-exec-1"),
            )
            .await
            .unwrap();
        assert_eq!(tx_res.status, "SUCCESS");
        hub.sql
            .finish_transaction(&tx.id, true, "tx-user")
            .await
            .unwrap();
        let tx_hist = hub
            .store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(conn.id),
                keyword: Some("Ultra".into()),
                status: Some("SUCCESS".into()),
                actor: Some("tx-user".into()),
                limit: Some(10),
                offset: None,
            })
            .unwrap();
        assert_eq!(tx_hist.len(), 1);

        // 8. Smooth in-place pool resize preserves active borrowed session without evicting pool
        let active_sess = hub.pools.borrow(conn.id).await.unwrap();
        hub.update_pool_settings(4, "admin").await.unwrap();
        let ov_after_resize = hub.pool_overview().await;
        assert_eq!(ov_after_resize.active_pools, 1);
        assert_eq!(ov_after_resize.pools[0].active, 1);
        assert_eq!(ov_after_resize.pools[0].max_pool_size, 4);
        active_sess.session().ping().await.unwrap();
        drop(active_sess);
        hub.update_pool_settings(2, "admin").await.unwrap();
        let ov_shrunk = hub.pool_overview().await;
        assert_eq!(ov_shrunk.pools[0].max_pool_size, 2);

        // 9. Trigger list populates subtype (owning table) & detail populates operations
        let triggers = hub
            .schema_objects
            .list(conn.id, SchemaObjectKind::Trigger, Some("main"), None, None)
            .await
            .unwrap();
        assert_eq!(triggers.len(), 1);
        assert_eq!(triggers[0].subtype.as_deref(), Some("products"));
        let trig_detail = hub
            .schema_objects
            .get_detail(
                conn.id,
                SchemaObjectKind::Trigger,
                Some("main"),
                "trg_products_ins",
            )
            .await
            .unwrap();
        assert_eq!(trig_detail.target_table.as_deref(), Some("products"));
        assert!(
            trig_detail
                .operations
                .contains(&SchemaObjectOperation::Drop)
        );

        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wave2_mock_oracle_agent_explain_storage_routines_and_multi_result_sets() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-w2-oracle-{}", Uuid::new_v4()));
        let home = zql_store::AppHome::new(&dir);
        home.ensure_dirs().unwrap();
        let agents_dir = home.drivers_dir().join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let log_file = dir.join("oracle-agent-ops.log");

        let agent_bin = agents_dir.join("zql-agent-oracle");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys

LOG = {log_path:?}

def record(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {{}})
    if m == "session.open":
        res = {{"sessionId": "ora-sess-1"}}
    elif m == "session.ping":
        res = {{"ok": True, "agent": "zql-agent-oracle", "protocolVersion": "2.0"}}
    elif m == "session.current_namespace":
        res = {{"namespace": "HR"}}
    elif m == "session.activate_namespace":
        res = {{"ok": True}}
    elif m == "session.update":
        sql = p.get("sql", "")
        record("UPDATE:" + sql)
        res = {{"affectedRows": 1, "warnings": []}}
    elif m in ("session.query", "session.multi_query"):
        sql = p.get("sql", "")
        record("QUERY:" + sql)
        if "DBMS_XPLAN.DISPLAY" in sql:
            res = {{
                "columns": [{{"key": "PLAN_TABLE_OUTPUT", "label": "PLAN_TABLE_OUTPUT", "typeName": "VARCHAR2", "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                "rows": [["| Id | Operation | Name |"], ["| 0 | TABLE ACCESS FULL | ORDERS |"]],
                "affectedRows": 0, "hasMore": False, "warnings": [], "extraResultSets": []
            }}
        elif "ALL_TABLES" in sql:
            res = {{
                "columns": [],
                "rows": [["HR", "ORDERS", "USERS", "YES", "N", "ENABLED", 10, 65536, 1048576, 50000, 1024, "RANGE", "NONE", 2]],
                "affectedRows": 0, "hasMore": False, "warnings": [], "extraResultSets": []
            }}
        elif "ALL_TAB_PARTITIONS" in sql:
            res = {{
                "columns": [],
                "rows": [["P_2025", 1, "USERS", "2026", 20000, "ENABLED"], ["P_2026", 2, "USERS", "2027", 30000, "ENABLED"]],
                "affectedRows": 0, "hasMore": False, "warnings": [], "extraResultSets": []
            }}
        elif "ALL_SOURCE" in sql:
            res = {{
                "columns": [{{"key": "LINE_TEXT", "label": "LINE_TEXT", "typeName": "VARCHAR2", "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                "rows": [["PROCEDURE SP_ORDERS(p_id IN NUMBER, p_out OUT VARCHAR2) AS BEGIN NULL; END;"]],
                "affectedRows": 0, "hasMore": False, "warnings": [], "extraResultSets": []
            }}
        else:
            res = {{
                "columns": [{{"key": "A", "label": "A", "typeName": "NUMBER", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                "rows": [[1]],
                "affectedRows": 0, "hasMore": False, "warnings": ["W1"],
                "extraResultSets": [{{
                    "name": "ResultSet #2",
                    "columns": [{{"key": "B", "label": "B", "typeName": "VARCHAR2", "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                    "rows": [["two"]],
                    "affectedRows": 0, "hasMore": False, "warnings": []
                }}]
            }}
    elif m == "session.inspect_routine_parameters":
        res = {{
            "parameters": [
                {{"name": "P_ID", "mode": "IN", "typeName": "NUMBER", "jdbcType": 2, "ordinalPosition": 1, "nullable": False, "specificName": None, "remarks": None}},
                {{"name": "P_OUT", "mode": "OUT", "typeName": "VARCHAR2", "jdbcType": 12, "ordinalPosition": 2, "nullable": True, "specificName": None, "remarks": None}},
                {{"name": "P_CUR", "mode": "OUT", "typeName": "SYS_REFCURSOR", "jdbcType": -10, "ordinalPosition": 3, "nullable": True, "specificName": None, "remarks": None}}
            ]
        }}
    elif m == "session.invoke_routine":
        record("INVOKE:" + p.get("name", ""))
        res = {{
            "elapsedMs": 9,
            "returnValue": None,
            "outParams": [{{"name": "P_OUT", "value": "DONE"}}],
            "resultSets": [{{
                "name": "P_CUR",
                "columns": [{{"key": "ORDER_ID", "label": "ORDER_ID", "typeName": "NUMBER", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                "rows": [[1001], [1002]],
                "affectedRows": 0, "hasMore": False, "warnings": []
            }}],
            "outputLines": ["DBMS_OUTPUT: processed 2 orders"],
            "warnings": ["SQLWarning: minor note"],
            "affectedRows": 0
        }}
    else:
        res = {{"ok": True}}
    sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": res}}) + "\n")
    sys.stdout.flush()
"#,
            log_path = log_file.display().to_string()
        );
        std::fs::write(&agent_bin, script).unwrap();
        let mut perms = std::fs::metadata(&agent_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agent_bin, perms).unwrap();

        let crypto = Arc::new(zql_store::CryptoService::new("w2-oracle-test-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).unwrap());
        let hub = EngineHub::new(store, Arc::new(DialectRegistry::new()));

        let ora = hub
            .create_connection(
                &ConnectionRequest {
                    name: "ora-mock".into(),
                    db_type: DbType::Oracle,
                    jdbc_url: "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1".into(),
                    username: "hr".into(),
                    password: Some("pwd".into()),
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: Some("HR".into()),
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
                "tester",
            )
            .unwrap();

        // 1. Multi-result set query via SqlService::execute_multi
        let multi = hub
            .sql
            .execute_multi(
                &SqlExecuteRequest {
                    connection_id: ora.id,
                    sql: "SELECT 1 FROM DUAL".into(),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        assert_eq!(multi.primary.rows.len(), 1);
        assert_eq!(multi.extra_result_sets.len(), 1);
        assert_eq!(
            multi.extra_result_sets[0].rows[0][0],
            CellValue::String("two".into())
        );

        // 2. Oracle two-step EXPLAIN (EXPLAIN PLAN -> DBMS_XPLAN.DISPLAY -> DELETE FROM PLAN_TABLE)
        let exp = hub
            .sql
            .explain(&SqlExecuteRequest {
                connection_id: ora.id,
                sql: "SELECT * FROM ORDERS".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(exp.insights.iter().any(|i| i.severity == "warning"
            && i.title == crate::i18n::SqlMsg::ExplainFullScanTitle.text()));
        let ops_log = std::fs::read_to_string(&log_file).unwrap();
        assert!(
            ops_log.contains("UPDATE:EXPLAIN PLAN SET STATEMENT_ID = 'ZQL_"),
            "log={ops_log}"
        );
        assert!(
            ops_log.contains("QUERY:SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY"),
            "log={ops_log}"
        );
        assert!(
            ops_log.contains("UPDATE:DELETE FROM PLAN_TABLE WHERE STATEMENT_ID = 'ZQL_"),
            "log={ops_log}"
        );

        // 3. Oracle table storage & partitions inspection (replaces 501)
        let storage = hub
            .metadata
            .inspect_oracle_table_storage(ora.id, Some("HR"), "ORDERS")
            .await
            .unwrap();
        assert_eq!(storage.tablespace_name.as_deref(), Some("USERS"));
        assert!(storage.partitioned);
        assert_eq!(storage.num_rows, Some(50000));
        assert_eq!(storage.partitions.len(), 2);
        assert_eq!(storage.partitions[0].partition_name, "P_2025");

        let info = hub
            .metadata
            .inspect_oracle_table_storage_info(ora.id, Some("HR"), "ORDERS")
            .await
            .unwrap();
        assert_eq!(info.partitioning_type.as_deref(), Some("RANGE"));
        assert_eq!(info.partition_count, Some(2));

        // 4. SchemaObjectService::detail introspects routine parameters & full operations
        let proc_detail = hub
            .schema_objects
            .detail(ora.id, SchemaObjectKind::Procedure, Some("HR"), "SP_ORDERS")
            .await
            .unwrap();
        assert_eq!(proc_detail.parameters.len(), 3);
        assert_eq!(proc_detail.parameters[2].data_type, "SYS_REFCURSOR");
        assert!(
            proc_detail
                .operations
                .contains(&SchemaObjectOperation::Replace)
        );
        assert!(
            proc_detail
                .operations
                .contains(&SchemaObjectOperation::Invoke)
        );

        // 5. RoutineInvocationService::invoke uses Agent session.invoke_routine (OUT + SYS_REFCURSOR + DBMS_OUTPUT + history)
        let inv = hub
            .routines
            .invoke(&RoutineInvokeRequest {
                connection_id: ora.id,
                kind: SchemaObjectKind::Procedure,
                schema_name: Some("HR".into()),
                name: "SP_ORDERS".into(),
                params: vec![
                    RoutineParamInput {
                        name: "P_ID".into(),
                        mode: RoutineParamMode::In,
                        value: CellValue::Int(10),
                    },
                    RoutineParamInput {
                        name: "P_OUT".into(),
                        mode: RoutineParamMode::Out,
                        value: CellValue::Null,
                    },
                ],
                execution_id: None,
                timeout_secs: Some(10),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert_eq!(
            inv.out_params,
            vec![("P_OUT".into(), CellValue::String("DONE".into()))]
        );
        assert_eq!(inv.result_sets.len(), 1);
        assert_eq!(inv.result_sets[0].rows.len(), 2);
        assert!(
            inv.output_lines
                .iter()
                .any(|l| l.contains("DBMS_OUTPUT: processed 2 orders"))
        );
        assert_eq!(inv.warnings, vec!["SQLWarning: minor note"]);

        let hist = hub
            .store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(ora.id),
                keyword: Some("SP_ORDERS".into()),
                status: Some("SUCCESS".into()),
                actor: None,
                limit: Some(10),
                offset: None,
            })
            .unwrap();
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].sql_type, "RoutineCall");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn explorer_auto_load_and_editable_script_and_paged_queries() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("ux_polish");
        let conn = create_sqlite_conn(&hub, "ux-polish-sqlite", &url, Environment::Dev, false);

        let setup = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script:
                    "CREATE TABLE items (id INTEGER PRIMARY KEY, title TEXT NOT NULL, note TEXT);\n\
                         INSERT INTO items VALUES (1, 'Alpha', NULL), (2, 'Beta', 'ok');\n\
                         CREATE VIEW v_items AS SELECT id, title FROM items;\n\
                         CREATE TRIGGER trg_items_ins AFTER INSERT ON items BEGIN SELECT 1; END;"
                        .into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(setup.status, "SUCCESS");

        // 1. Auto-loading all supported non-table objects returns both View and Trigger
        let all_objs = hub
            .schema_objects
            .list_all_supported(conn.id, Some("main"), None)
            .await
            .unwrap();
        assert!(
            all_objs
                .iter()
                .any(|o| o.kind == SchemaObjectKind::View && o.name == "v_items")
        );
        assert!(
            all_objs
                .iter()
                .any(|o| o.kind == SchemaObjectKind::Trigger && o.name == "trg_items_ins")
        );

        // 2. Multi-statement script resolves editability + HMAC row locators per query statement
        let multi = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                script: "SELECT t.* FROM items t ORDER BY t.id;\nSELECT id, title FROM items WHERE id = 2;"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(multi.status, "SUCCESS");
        assert_eq!(multi.results.len(), 2);
        let first_res = multi.results[0].result.as_ref().unwrap();
        assert!(first_res.editable);
        assert_eq!(first_res.edit_table.as_deref(), Some("items"));
        assert_eq!(first_res.row_locators.len(), 2);
        assert!(first_res.row_locators.iter().all(|l| l.is_some()));

        let second_res = multi.results[1].result.as_ref().unwrap();
        assert!(second_res.editable);
        assert_eq!(second_res.edit_table.as_deref(), Some("items"));
        assert_eq!(second_res.row_locators.len(), 1);
        assert!(second_res.row_locators[0].is_some());

        // 3. Paged query preserves editability and row locators
        let paged = hub
            .sql
            .query_page(&SqlPageRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                sql: "SELECT t.* FROM items t".into(),
                offset: 0,
                page_size: 10,
                query: TableQuery::default(),
                params: None,
                execution_id: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await
            .unwrap();
        assert!(paged.editable);
        assert_eq!(paged.edit_table.as_deref(), Some("items"));
        assert_eq!(paged.row_locators.len(), 2);
        assert!(paged.row_locators.iter().all(|l| l.is_some()));

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn manual_tx_params_paging_connection_guard_and_export_params_work_end_to_end() {
        let path = std::env::temp_dir().join(format!("zql-w2a-{}.db", uuid::Uuid::new_v4()));
        let hub = make_hub();
        let mut req = ConnectionRequest {
            name: "w2a-sqlite".into(),
            db_type: DbType::Sqlite,
            jdbc_url: format!("jdbc:sqlite:{}", path.display()),
            username: String::new(),
            password: None,
            environment: zql_core::Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        };
        let conn = hub.create_connection(&req, "tester").unwrap();
        hub.sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: conn.id,
                    sql: "CREATE TABLE orders (id INTEGER PRIMARY KEY, tag TEXT, amount INTEGER)"
                        .into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();

        // 1. Open manual tx -> R-11 guards block checked update/delete/pool-close and non-force delete
        let tx = hub
            .sql
            .begin_transaction(conn.id, None, "tester", None)
            .await
            .unwrap();
        assert!(hub.has_active_transaction_for_connection(conn.id).await);
        assert_eq!(
            hub.update_connection_checked(conn.id, &req, "tester")
                .await
                .unwrap_err()
                .code,
            zql_core::ErrorCode::ConnectionTransactionOpen
        );
        assert_eq!(
            hub.delete_connection(conn.id, false, "tester")
                .await
                .unwrap_err()
                .code,
            zql_core::ErrorCode::ConnectionTransactionOpen
        );
        assert_eq!(
            hub.close_pool_checked(conn.id, "tester")
                .await
                .unwrap_err()
                .code,
            zql_core::ErrorCode::ConnectionTransactionOpen
        );

        // 2. execute_in_transaction_with_params binds `:param` cleanly
        let mut params = std::collections::HashMap::new();
        params.insert("id".into(), zql_core::CellValue::Int(1));
        params.insert("tag".into(), zql_core::CellValue::String("alpha".into()));
        params.insert("amt".into(), zql_core::CellValue::Int(100));
        let ins1 = hub
            .sql
            .execute_in_transaction_with_params(
                &tx.id,
                "INSERT INTO orders VALUES (:id, :tag, :amt)",
                Some(&params),
                "tester",
                false,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(ins1.status, "SUCCESS");

        params.insert("id".into(), zql_core::CellValue::Int(2));
        params.insert("tag".into(), zql_core::CellValue::String("beta".into()));
        params.insert("amt".into(), zql_core::CellValue::Int(250));
        let ins2 = hub
            .sql
            .execute_in_transaction_with_params(
                &tx.id,
                "INSERT INTO orders VALUES (:id, :tag, :amt)",
                Some(&params),
                "tester",
                false,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(ins2.status, "SUCCESS");

        // 3. query_page_in_transaction sees uncommitted rows inside manual tx with paging + params
        let mut page_params = std::collections::HashMap::new();
        page_params.insert("min_amt".into(), zql_core::CellValue::Int(50));
        let page = hub
            .sql
            .query_page_in_transaction(
                &tx.id,
                &SqlPageRequest {
                    connection_id: conn.id,
                    schema_name: None,
                    sql: "SELECT id, tag, amount FROM orders WHERE amount >= :min_amt ORDER BY id"
                        .into(),
                    offset: 0,
                    page_size: 1,
                    query: zql_core::TableQuery::default(),
                    params: Some(page_params),
                    execution_id: None,
                    production_confirmation: None,
                    actor: Some("tester".into()),
                },
                "tester",
            )
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 1);
        assert!(page.has_more);
        assert_eq!(page.rows[0][1], zql_core::CellValue::String("alpha".into()));

        // Dialect-aware `:param` binding inside manual tx must not treat `\'` as escape on SQLite
        let mut bs_params = std::collections::HashMap::new();
        bs_params.insert("id".into(), zql_core::CellValue::Int(77));
        let bs_res = hub
            .sql
            .execute_in_transaction_with_params(
                &tx.id,
                r"SELECT '\' AS bs, :id AS val",
                Some(&bs_params),
                "tester",
                false,
                None,
                Some(10),
            )
            .await
            .unwrap();
        assert_eq!(bs_res.status, "SUCCESS");
        let bs_rows = &bs_res.results[0].result.as_ref().unwrap().rows;
        assert_eq!(bs_rows[0][0], zql_core::CellValue::String("\\".into()));
        assert_eq!(bs_rows[0][1], zql_core::CellValue::Int(77));

        hub.sql
            .finish_transaction(&tx.id, true, "tester")
            .await
            .unwrap();
        assert!(!hub.has_active_transaction_for_connection(conn.id).await);

        // Checked update & pool close now succeed
        req.description = Some("updated".into());
        hub.update_connection_checked(conn.id, &req, "tester")
            .await
            .unwrap();

        // 4. export_query_with_params & export_query_to_file_with_params bind `:param`
        //    (including SQLite standard-SQL trailing backslash literal before `:t`)
        let mut exp_params = std::collections::HashMap::new();
        exp_params.insert("t".into(), zql_core::CellValue::String("beta".into()));
        let exp_req = QueryExportRequest {
            connection_id: conn.id,
            schema_name: None,
            sql: r"SELECT '\' AS bs, id, tag FROM orders WHERE tag = :t".into(),
            format: zql_core::ExportFormat::Csv,
            target_table: None,
            csv_bom: false,
            max_rows: Some(100),
            production_confirmation: None,
            actor: Some("tester".into()),
        };
        let artifact = hub
            .data_edit
            .export_query_with_params(&exp_req, Some(&exp_params))
            .await
            .unwrap();
        assert_eq!(artifact.row_count, 1);
        assert!(String::from_utf8_lossy(&artifact.bytes).contains("beta"));

        let out_file = std::env::temp_dir().join(format!("zql-exp-{}.csv", uuid::Uuid::new_v4()));
        let summary = hub
            .data_edit
            .export_query_to_file_with_params(
                &exp_req,
                Some(&exp_params),
                &out_file,
                false,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(summary.row_count, 1);
        assert!(std::fs::read_to_string(&out_file).unwrap().contains("beta"));

        // 5. export_table failure records FAILED sql_history (P-02)
        let bad_export = hub
            .data_edit
            .export_table(&TableExportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "nonexistent_tbl_xyz".into(),
                format: zql_core::ExportFormat::Csv,
                query: zql_core::TableQuery::default(),
                csv_bom: false,
                max_rows: Some(10),
                production_confirmation: None,
                actor: Some("tester".into()),
            })
            .await;
        assert!(bad_export.is_err());
        let history = hub
            .store
            .list_sql_history(&zql_store::SqlHistoryQuery {
                connection_id: Some(conn.id),
                limit: Some(20),
                ..Default::default()
            })
            .unwrap();
        assert!(
            history
                .iter()
                .any(|h| h.status == "FAILED" && h.sql_text.contains("nonexistent_tbl_xyz")),
            "failed export_table must record sql_history: {history:?}"
        );

        // 6. P2-14: proprietary & H2 diagnostics redact inline URL passwords
        let ora_err = drivers::unsupported::proprietary_driver_diagnostic(
            DbType::Oracle,
            "jdbc:oracle:thin:scott/SuperSecret99@bad-tns",
        );
        assert!(
            !ora_err.message.contains("SuperSecret99"),
            "msg={}",
            ora_err.message
        );
        let h2_err = drivers::unsupported::h2_embedded_diagnostic(
            "jdbc:h2:mem:test;USER=sa;PASSWORD=TopSecret123",
        );
        assert!(
            !h2_err.message.contains("TopSecret123"),
            "msg={}",
            h2_err.message
        );

        let _ = std::fs::remove_file(out_file);
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wave2a_routine_call_result_sets_script_rollback_failure_explain_teardown_and_ssh_url_redaction()
     {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-w2a-agent-{}", Uuid::new_v4()));
        let home = zql_store::AppHome::new(&dir);
        home.ensure_dirs().unwrap();
        let agents_dir = home.drivers_dir().join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let log_file = dir.join("w2a-agent-ops.log");

        let agent_bin = agents_dir.join("zql-agent-oracle");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, sys

LOG = {log_path:?}

def record(line):
    with open(LOG, "a") as f:
        f.write(line + "\n")

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {{}})
    if m == "session.open":
        res = {{"sessionId": "w2a-sess-1"}}
    elif m == "session.ping":
        res = {{"ok": True, "agent": "zql-agent-oracle", "protocolVersion": "2.0"}}
    elif m == "session.current_namespace":
        res = {{"namespace": "HR"}}
    elif m == "session.activate_namespace":
        res = {{"ok": True}}
    elif m == "session.tx_begin":
        record("TX_BEGIN")
        res = {{"ok": True}}
    elif m == "session.tx_rollback":
        record("TX_ROLLBACK")
        sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32002, "message": "socket dropped during rollback"}}}}) + "\n")
        sys.stdout.flush()
        continue
    elif m == "session.update":
        sql = p.get("sql", "")
        record("UPDATE:" + sql)
        if "FAIL_SECOND" in sql:
            sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32000, "message": "constraint violated"}}}}) + "\n")
            sys.stdout.flush()
            continue
        res = {{"affectedRows": 1, "warnings": []}}
    elif m in ("session.query", "session.multi_query"):
        sql = p.get("sql", "")
        record(m.upper() + ":" + sql)
        if "DBMS_XPLAN.DISPLAY" in sql:
            sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": rid, "error": {{"code": -32008, "message": "explain display timed out"}}}}) + "\n")
            sys.stdout.flush()
            continue
        res = {{
            "columns": [{{"key": "ORDER_ID", "label": "ORDER_ID", "typeName": "NUMBER", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False}}],
            "rows": [[42], [43]],
            "affectedRows": 0, "hasMore": False, "warnings": [],
            "extraResultSets": [{{
                "name": "ResultSet #2",
                "columns": [{{"key": "STATUS", "label": "STATUS", "typeName": "VARCHAR2", "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False}}],
                "rows": [["PAID"]],
                "affectedRows": 0, "hasMore": False, "warnings": []
            }}]
        }}
    else:
        res = {{"ok": True}}
    sys.stdout.write(json.dumps({{"jsonrpc": "2.0", "id": rid, "result": res}}) + "\n")
    sys.stdout.flush()
"#,
            log_path = log_file.display().to_string()
        );
        std::fs::write(&agent_bin, script).unwrap();
        let mut perms = std::fs::metadata(&agent_bin).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&agent_bin, perms).unwrap();

        let crypto = Arc::new(zql_store::CryptoService::new("w2a-agent-test-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).unwrap());
        let hub = EngineHub::new(store, Arc::new(DialectRegistry::new()));

        let ora = hub
            .create_connection(
                &ConnectionRequest {
                    name: "ora-w2a".into(),
                    db_type: DbType::Oracle,
                    jdbc_url: "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1".into(),
                    username: "hr".into(),
                    password: Some("pwd".into()),
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: Some("HR".into()),
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
                "tester",
            )
            .unwrap();

        // 1. R-09: `CALL ...` in execute_multi preserves primary + extra result sets
        let call_multi = hub
            .sql
            .execute_multi(
                &SqlExecuteRequest {
                    connection_id: ora.id,
                    sql: "CALL sp_fetch_orders()".into(),
                    ..Default::default()
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(call_multi.primary.columns.len(), 1);
        assert_eq!(call_multi.primary.rows.len(), 2);
        assert_eq!(call_multi.primary.rows[0][0], CellValue::Int(42));
        assert_eq!(call_multi.extra_result_sets.len(), 1);
        assert_eq!(
            call_multi.extra_result_sets[0].rows[0][0],
            CellValue::String("PAID".into())
        );

        // 2. R-09: `CALL ...` in execute_script preserves returned rows
        let call_script = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: ora.id,
                script: "CALL sp_fetch_orders()".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(call_script.status, "SUCCESS");
        let stmt_res = call_script.results[0].result.as_ref().unwrap();
        assert_eq!(stmt_res.rows.len(), 2);
        assert_eq!(stmt_res.rows[1][0], CellValue::Int(43));

        // 3. P2-5: Script transaction rollback failure must NOT swallow executed statement results
        let script_fail = hub
            .sql
            .execute_script(&SqlScriptRequest {
                connection_id: ora.id,
                script: "INSERT INTO t VALUES (1);\nINSERT INTO t VALUES ('FAIL_SECOND');".into(),
                transaction_mode: ScriptTransactionMode::Script,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(script_fail.status, "FAILED");
        assert_eq!(script_fail.results.len(), 2);
        assert_eq!(script_fail.results[0].status, "SUCCESS");
        assert_eq!(script_fail.results[1].status, "FAILED");
        assert_eq!(
            script_fail.transaction_outcome.as_deref(),
            Some("ROLLBACK_FAILED")
        );

        // 4. P2-3: Explain query timeout must skip teardown DELETE FROM PLAN_TABLE on desynced session
        let exp_err = hub
            .sql
            .explain(&SqlExecuteRequest {
                connection_id: ora.id,
                sql: "SELECT * FROM ORDERS".into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(exp_err.code, ErrorCode::SqlTimeout);
        let ops_log = std::fs::read_to_string(&log_file).unwrap();
        assert!(
            ops_log.contains("UPDATE:EXPLAIN PLAN SET STATEMENT_ID = 'ZQL_"),
            "expected explain setup in log: {ops_log}"
        );
        assert!(
            !ops_log.contains("DELETE FROM PLAN_TABLE"),
            "timed-out explain must skip teardown on desynced session (P2-3): {ops_log}"
        );

        // 5. P2-14: pool::build_connect_params redacts inline password on SSH URL parse failure
        let mut ssh_profile = hub.store.get_connection(ora.id).unwrap();
        ssh_profile.ssh.enabled = true;
        ssh_profile.jdbc_url = "jdbc:oracle:thin:scott/MySshSecret99@bad-unparseable-tns".into();
        let ssh_err = crate::pool::build_connect_params(
            &ssh_profile,
            &zql_store::ConnectionSecrets::default(),
            None,
        )
        .await
        .err()
        .unwrap();
        assert!(
            !ssh_err.message.contains("MySshSecret99"),
            "pool::build_connect_params leaked password: {}",
            ssh_err.message
        );

        let _ = std::fs::remove_dir_all(dir);
    }
}
