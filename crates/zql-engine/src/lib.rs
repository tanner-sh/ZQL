pub mod data_edit;
pub mod design;
pub mod drivers;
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
    QueryExportRequest, RowDeleteChange, RowUpdateChange, TableDataRequest, TableExportRequest,
};
pub use design::{
    MySqlTablePropertiesChange, TableDesignResponse, TableDesignService, TableLifecycleAction,
};
pub use drivers::{
    agent::AgentSession,
    open_session, parse_endpoint,
    registry::{DriverRoute, inspect_driver_overview, resolve_driver_route},
    rewrite_url_for_tunnel, uses_postgres_wire_protocol, ConnectParams, DatabaseServerInfo,
    DbSession, ParsedEndpoint, RawObjectSummary, RawQueryResult,
};
pub use import::{DataImportService, ImportFormat, ImportRequest, ImportResult};
pub use metadata::{
    CompletionCatalog, MetadataCacheService, MySqlTableProperties, ObjectPage, ObjectSearchHit,
    OracleTableStorage,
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

use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, DriverRuntimeOverview,
    MinedTableRelation, SshTunnelConfig, ZqlResult,
};
use zql_dialects::{DialectCapabilities, DialectRegistry, SqlJoinMiner};
use zql_store::{ConnectionSecrets, NewAuditEvent, RemotePoolSettings, SqlHistoryQuery, Store, TableRelationRecord};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;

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

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableRelationsView {
    pub decided: Vec<TableRelationRecord>,
    pub mined: Vec<MinedTableRelation>,
    pub scanned_statements: usize,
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
        let routines = Arc::new(RoutineInvocationService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            executions.clone(),
        ));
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
            detail: Some(format!("dbType={:?}, env={:?}", profile.db_type, profile.environment)),
            ..Default::default()
        });
        Ok(profile)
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
            detail: Some(format!("dbType={:?}, env={:?}", profile.db_type, profile.environment)),
            ..Default::default()
        });
        Ok(profile)
    }

    pub async fn delete_connection(
        &self,
        id: i64,
        force: bool,
        actor: &str,
    ) -> ZqlResult<()> {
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

    /// Inspect runtime readiness of all 11 database drivers under the tiered driver strategy.
    pub fn driver_overview(&self) -> DriverRuntimeOverview {
        inspect_driver_overview(Some(&self.store.home().drivers_dir()))
    }

    pub async fn test_draft_connection(&self, req: &TestConnectionRequest) -> ConnectionTestResponse {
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
            let (params, _tunnel) =
                pool::build_connect_params(&profile, &secrets, Some(self.store.home().drivers_dir()))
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
                message: format!("连接成功：{} {}", info.product_name, info.product_version),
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

    pub async fn test_saved_connection(&self, connection_id: i64) -> ZqlResult<ConnectionTestResponse> {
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
                message: format!("连接成功：{} {}", info.product_name, info.product_version),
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
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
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

    pub async fn update_pool_settings(
        &self,
        maximum_pool_size: i32,
        actor: &str,
    ) -> ZqlResult<RemotePoolSettings> {
        let updated = self.store.update_remote_pool_settings(maximum_pool_size)?;
        self.pools.evict_all().await;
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

    /// Return user-decided relations + JOIN pairs mined from successful SQL execution history.
    pub fn table_relations_view(&self, connection_id: i64) -> ZqlResult<TableRelationsView> {
        let decided = self.store.list_table_relations(connection_id, None)?;
        let history = self.store.list_sql_history(&SqlHistoryQuery {
            connection_id: Some(connection_id),
            keyword: None,
            status: Some("SUCCESS".into()),
            actor: None,
            limit: Some(500),
            offset: None,
        })?;
        let stmts: Vec<String> = history.into_iter().map(|h| h.sql_text).collect();
        let scanned_statements = stmts.len();
        let mined = SqlJoinMiner::mine(&stmts);
        Ok(TableRelationsView {
            decided,
            mined,
            scanned_statements,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn decide_table_relation(
        &self,
        connection_id: i64,
        left_table: &str,
        left_column: &str,
        right_table: &str,
        right_column: &str,
        status: &str,
        actor: &str,
    ) -> ZqlResult<TableRelationRecord> {
        let rec = self.store.upsert_table_relation(
            connection_id,
            left_table,
            left_column,
            right_table,
            right_column,
            status,
            "USER",
            Some(actor),
        )?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "TABLE_RELATION_DECIDE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} {left_table}.{left_column}={right_table}.{right_column}")),
            detail: Some(format!("status={status}")),
            ..Default::default()
        });
        Ok(rec)
    }

    pub fn remove_table_relation(
        &self,
        connection_id: i64,
        relation_id: i64,
        actor: &str,
    ) -> ZqlResult<()> {
        self.store.delete_table_relation(connection_id, relation_id)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "TABLE_RELATION_REMOVE".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id} relation:{relation_id}")),
            detail: None,
            ..Default::default()
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{
        CellValue, ColumnDesign, Environment, ErrorCode, ExportFormat, FilterLogic, FilterOperator,
        ImportConflictMode, IndexDesign, SchemaObjectKind, SchemaObjectOperation,
        ScriptEofAction, ScriptTransactionMode, SortDirection, TableDesignRequest,
        TableFilterRule, TableQuery, TableSortRule,
    };
    use zql_store::AuditLogQuery;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use uuid::Uuid;

    fn temp_sqlite_url(tag: &str) -> (String, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "zql_engine_test_{tag}_{}.db",
            Uuid::new_v4()
        ));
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
        assert!(hub.metadata.list_namespaces(conn.id).await.unwrap().contains(&"main".to_string()));
        let overview2 = hub.pool_overview().await;
        assert_eq!(overview2.active_pools, 1);
        assert!(hub.close_pool(conn.id, "tester").await.unwrap());
        assert_eq!(hub.pool_overview().await.active_pools, 0);

        // Metadata object detail + DDL + ER diagram
        let objs = hub.metadata.list_objects_page(conn.id, Some("main"), None, Some("TABLE"), 0, 50).await.unwrap();
        assert_eq!(objs.items.len(), 2);
        let detail = hub.metadata.object_detail(conn.id, Some("main"), "orders").await.unwrap();
        assert_eq!(detail.primary_keys, vec!["id"]);
        assert_eq!(detail.foreign_keys.len(), 1);
        assert_eq!(detail.foreign_keys[0].referenced_table, "users");
        let ddl = hub.metadata.object_ddl(conn.id, Some("main"), "orders").await.unwrap();
        assert!(ddl.contains("CREATE TABLE orders"));

        let diagram = hub.metadata.schema_diagram(conn.id, Some("main")).await.unwrap();
        assert_eq!(diagram.tables.len(), 2);
        assert_eq!(diagram.relations.len(), 1);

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
        let tx = hub.sql.begin_transaction(dev.id, None, "tester", None).await.unwrap();
        assert!(hub.sql.active_transaction(dev.id, "tester").await.is_some());
        assert!(hub.sql.execute_in_transaction(&tx.id, "CREATE TABLE bad (x INT)", "tester", false).await.is_err());
        hub.sql.execute_in_transaction(&tx.id, "INSERT INTO items VALUES (99, 'temp', 1)", "tester", false).await.unwrap();
        hub.sql.finish_transaction(&tx.id, false, "tester").await.unwrap();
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
        assert_eq!(script_tx.transaction_outcome.as_deref(), Some("ROLLED_BACK"));

        // JOIN mining via table_relations_view
        hub.sql
            .execute(
                &SqlExecuteRequest {
                    connection_id: dev.id,
                    sql: "SELECT a.id FROM items a JOIN items b ON a.id = b.price".into(),
                    ..Default::default()
                },
                true,
            )
            .await
            .unwrap();
        let rel_view = hub.table_relations_view(dev.id).unwrap();
        assert!(rel_view.scanned_statements >= 1);

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn keyset_composite_keys_survive_insert_delete_and_reverse() {
        let hub = make_hub();
        let (url, path) = temp_sqlite_url("keyset");
        let conn = create_sqlite_conn(&hub, "seek", &url, Environment::Dev, false);
        let execute = |sql: &str| SqlScriptRequest {
            connection_id: conn.id, script: sql.into(), ..Default::default()
        };
        hub.sql.execute_script(&execute("CREATE TABLE t (a INTEGER, b INTEGER, PRIMARY KEY(a,b));
            INSERT INTO t VALUES (1,1),(1,2),(1,3),(2,1),(3,1);")).await.unwrap();
        let mut req = TableDataRequest {
            connection_id: conn.id, table_name: "t".into(), page_size: Some(2), ..Default::default()
        };
        let first = hub.data_edit.browse_table(&req).await.unwrap();
        req.cursor = first.next_cursor;
        hub.sql.execute_script(&execute("DELETE FROM t WHERE a=1 AND b=1;")).await.unwrap();
        let second = hub.data_edit.browse_table(&req).await.unwrap();
        assert_eq!(second.rows, vec![vec![CellValue::Int(1), CellValue::Int(3)],
                                    vec![CellValue::Int(2), CellValue::Int(1)]]);
        hub.sql.execute_script(&execute("INSERT INTO t VALUES (0,1),(0,2);")).await.unwrap();
        req.cursor = second.prev_cursor;
        let previous = hub.data_edit.browse_table(&req).await.unwrap();
        assert_eq!(previous.rows, vec![vec![CellValue::Int(0), CellValue::Int(2)],
                                      vec![CellValue::Int(1), CellValue::Int(2)]]);
        assert!(previous.prev_cursor.is_some());
        req.cursor = previous.next_cursor;
        assert_eq!(hub.data_edit.browse_table(&req).await.unwrap().rows, second.rows);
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
        assert_eq!(hub.data_edit.count_rows(conn.id, None, "products", 10).await.unwrap(), 2);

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
        let conflict_err = hub.data_edit.commit_changes(&stale_batch).await.unwrap_err();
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
        assert_eq!(imp.rows_imported, 2);
        assert_eq!(hub.data_edit.count_rows(conn.id, None, "products", 10).await.unwrap(), 4);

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
            .execute_lifecycle(conn.id, &TableLifecycleAction::Create { design: create_req }, None, "tester")
            .await
            .unwrap();

        let detail = hub.metadata.object_detail(conn.id, None, "widgets").await.unwrap();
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
        let detail2 = hub.metadata.object_detail(conn.id, None, "widgets").await.unwrap();
        assert_eq!(detail2.columns.len(), 3);

        // SchemaObjectService: create & list & detail & drop VIEW on SQLite
        let view_ddl = hub.schema_objects.template(conn.id, SchemaObjectKind::View, None, "v_widgets").unwrap();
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
        let views = hub.schema_objects.list(conn.id, SchemaObjectKind::View, None, None, None).await.unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].name, "v_widgets");
        let v_detail = hub.schema_objects.detail(conn.id, SchemaObjectKind::View, None, "v_widgets").await.unwrap();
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
        assert!(hub.schema_objects.list(conn.id, SchemaObjectKind::View, None, None, None).await.unwrap().is_empty());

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
        assert!(dm_res.message.contains("达梦"));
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
        assert_eq!(hub.data_edit.count_rows(conn.id, None, "logs", 10).await.unwrap(), 2);

        // SQLite trigger creation & listing
        hub.schema_objects
            .execute_lifecycle(
                conn.id,
                &SchemaObjectLifecycleRequest {
                    kind: SchemaObjectKind::Trigger,
                    operation: SchemaObjectOperation::Create,
                    schema_name: None,
                    name: "trg_logs".into(),
                    ddl: Some("CREATE TRIGGER trg_logs AFTER INSERT ON logs BEGIN SELECT 1; END".into()),
                    production_confirmation: None,
                },
                "tester",
            )
            .await
            .unwrap();
        let trigs = hub.schema_objects.list(conn.id, SchemaObjectKind::Trigger, None, None, None).await.unwrap();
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
                original_values: HashMap::from([("label".into(), CellValue::String("STALE".into()))]),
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
        assert!(hub.data_edit.commit_changes(&cross_schema_del).await.is_err());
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
        hub.sql.finish_transaction(&tx.id, false, "tester").await.unwrap();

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
        let stats = overview.pools.iter().find(|p| p.connection_id == conn.id).unwrap();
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
        assert_eq!(err_unscoped.code, ErrorCode::UnscopedMutationConfirmationRequired);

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
        assert_eq!(err_imp_unscoped.code, ErrorCode::UnscopedMutationConfirmationRequired);
        // Verify rows survived intact
        assert_eq!(hub.data_edit.count_rows(conn.id, None, "orders", 10).await.unwrap(), 2);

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
        assert!(hub.sql.active_transaction(conn.id, "race-actor").await.is_some());
        hub.sql
            .finish_transaction(&ok_txs[0].id, false, "race-actor")
            .await
            .unwrap();
        assert!(hub.sql.active_transaction(conn.id, "race-actor").await.is_none());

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
        assert!(uses_postgres_wire_protocol(DbType::PostgreSql, "jdbc:postgresql://h:5432/db"));
        assert!(uses_postgres_wire_protocol(DbType::H2, "jdbc:postgresql://h:5435/db"));
        assert!(uses_postgres_wire_protocol(DbType::H2, "postgresql://h:5435/db"));
        assert!(!uses_postgres_wire_protocol(DbType::H2, "jdbc:h2:mem:test"));
        assert!(!uses_postgres_wire_protocol(DbType::MySql, "jdbc:mysql://h:3306/db"));

        let _ = std::fs::remove_file(path);
    }
}
