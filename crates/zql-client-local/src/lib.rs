//! 桌面端与测试用进程内 [`zql_client::WorkbenchClient`] / [`zql_client::PlatformBridge`] 适配器。
//!
//! 进程内直接调用 `Arc<AppServices>`，通过共享 Tokio 运行时安全卸载 I/O 并捕获 panic，不经过本地 HTTP 回环。

mod client;
mod client_admin;
mod client_ops;
mod client_sql;
pub mod i18n;
mod platform;
pub mod runtime;

pub use client::{LOCAL_API_VERSION, LocalWorkbenchClient, OnMcpDisabledCallback};
pub use platform::{
    DesktopPlatformBridge, DesktopPlatformHooks, PickDirHook, PickFileHook, ReadClipboardHook,
    SavePathHook, WriteClipboardHook,
};
pub use runtime::{
    run_blocking_on_handle, run_blocking_on_tokio, run_on_handle, run_on_handle_detached,
    run_on_tokio, run_on_tokio_detached, tokio_handle,
};

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;
    use std::collections::HashMap;
    use std::sync::Arc;
    use zql_client::{
        ExportOutcome, ExportTarget, FileSource, ObjectPageQuery, PlatformBridge, WorkbenchClient,
    };
    use zql_core::{
        AuthMode, BackendEvent, CellValue, ConnectionRequest, DataChangeBatch, DbType, DriverMode,
        Environment, ErrorCode, ExportFormat, ImportConflictMode, ImportFormat, ImportRequest,
        OperationKind, PASSWORD_MASK, QueryExportRequest, RowUpdateChange, ScriptEofAction,
        ScriptTransactionMode, ServerMode, SqlExecuteRequest, SqlPageRequest, TableDataRequest,
        TableQuery, TestConnectionRequest, UserPreferences, ZqlResult,
    };
    use zql_ops::AppServices;
    use zql_store::{AppHome, CryptoService, PreferencesStore, Store};

    struct TestFixture {
        dir: tempfile::TempDir,
        client: LocalWorkbenchClient,
        bridge: DesktopPlatformBridge,
        services: Arc<AppServices>,
    }

    fn setup_fixture() -> TestFixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AppHome::new(dir.path().to_path_buf());
        home.ensure_dirs().expect("ensure dirs");
        let crypto = Arc::new(CryptoService::new("zql-client-local-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home.clone(), crypto).expect("open store"));
        let services = AppServices::from_store(store);
        let client = LocalWorkbenchClient::new(services.clone());
        let bridge = DesktopPlatformBridge::new()
            .with_preferences_store(PreferencesStore::from_home(&home));
        TestFixture {
            dir,
            client,
            bridge,
            services,
        }
    }

    fn sqlite_conn_req(name: &str, db_path: &std::path::Path, password: Option<&str>) -> ConnectionRequest {
        ConnectionRequest {
            name: name.to_string(),
            db_type: DbType::Sqlite,
            jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
            username: String::new(),
            password: password.map(ToString::to_string),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        }
    }

    #[tokio::test]
    async fn auth_system_connections_metadata_and_draft_anti_exfiltration() {
        let fx = setup_fixture();
        let client: &dyn WorkbenchClient = &fx.client;

        // Auth & System in desktop mode
        let auth = client.auth().status().await.unwrap();
        assert_eq!(auth.mode, ServerMode::Desktop);
        assert_eq!(auth.auth_mode, AuthMode::Disabled);
        assert!(auth.authenticated);
        let login_err = client
            .auth()
            .login("admin".into(), "pw".into())
            .await
            .unwrap_err();
        assert_eq!(login_err.code, ErrorCode::AuthDisabled);

        let info = client.system().info().await.unwrap();
        assert_eq!(info.product, "ZQL");
        assert_eq!(info.mode, ServerMode::Desktop);

        // Create SQLite connection with a saved password (to verify has_saved_password & anti-exfiltration)
        let db_path = fx.dir.path().join("demo.sqlite");
        let created = client
            .connections()
            .create(sqlite_conn_req("local-demo", &db_path, Some("s3cr3t")))
            .await
            .unwrap();
        assert_eq!(created.name, "local-demo");

        let detail = client.connections().get(created.id).await.unwrap();
        assert_eq!(detail.profile.id, created.id);
        assert!(detail.has_saved_password);

        // Saved test & same-target draft test with masked password succeed
        let saved_test = client.connections().test_saved(created.id).await.unwrap();
        assert!(saved_test.ok);

        let same_target = TestConnectionRequest {
            db_type: DbType::Sqlite,
            jdbc_url: created.jdbc_url.clone(),
            username: String::new(),
            password: Some(PASSWORD_MASK.to_string()),
            driver_mode: DriverMode::Auto,
            ssh: None,
        };
        let draft_ok = client
            .connections()
            .test_draft(same_target, Some(created.id))
            .await
            .unwrap();
        assert!(draft_ok.ok);

        // Changed-target draft test with masked password MUST be rejected (anti-exfiltration)
        let changed_target = TestConnectionRequest {
            db_type: DbType::Sqlite,
            jdbc_url: format!("jdbc:sqlite:{}", fx.dir.path().join("other.sqlite").display()),
            username: String::new(),
            password: Some(PASSWORD_MASK.to_string()),
            driver_mode: DriverMode::Auto,
            ssh: None,
        };
        let draft_err = client
            .connections()
            .test_draft(changed_target, Some(created.id))
            .await
            .unwrap_err();
        assert_eq!(draft_err.status, 400);

        // Seed table via SqlApi and verify MetadataApi
        client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: created.id,
                sql: "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, qty INTEGER)"
                    .into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let namespaces = client.metadata().namespaces(created.id).await.unwrap();
        assert!(!namespaces.is_empty());

        let page = client
            .metadata()
            .objects_page(
                created.id,
                ObjectPageQuery {
                    schema_name: Some("main".into()),
                    page: 0,
                    page_size: 50,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(page.items.iter().any(|o| o.name == "items"));

        let catalog = client
            .metadata()
            .complete_schema_catalog(created.id, Some("main".into()), true)
            .await
            .unwrap();
        assert!(catalog.tables().any(|t| t.name == "items"));

        let caps = client.connections().capabilities(created.id).await.unwrap();
        assert_eq!(caps.connection_id, created.id);
        assert!(caps.capabilities.table_browse);
        assert!(caps.capabilities.table_edit);
    }

    #[tokio::test]
    async fn sql_transactions_table_edit_import_and_export_work_end_to_end() {
        let fx = setup_fixture();
        let client: &dyn WorkbenchClient = &fx.client;

        let db_path = fx.dir.path().join("tx-edit.sqlite");
        let conn = client
            .connections()
            .create(sqlite_conn_req("tx-edit", &db_path, None))
            .await
            .unwrap();

        client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        // Manual transaction: insert, query page inside tx, rollback, verify empty
        let tx = client
            .sql()
            .begin_transaction(conn.id, None, None)
            .await
            .unwrap();
        assert!(client.sql().active_transaction(conn.id).await.unwrap().is_some());

        client
            .sql()
            .execute_in_transaction(
                tx.id.clone(),
                SqlExecuteRequest {
                    connection_id: conn.id,
                    sql: "INSERT INTO users (id, name) VALUES (:id, :name)".into(),
                    params: Some(HashMap::from([
                        ("id".to_string(), CellValue::Int(1)),
                        ("name".to_string(), CellValue::from("Alice")),
                    ])),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let tx_page = client
            .sql()
            .query_page_in_transaction(
                tx.id.clone(),
                SqlPageRequest {
                    connection_id: conn.id,
                    schema_name: None,
                    sql: "SELECT id, name FROM users ORDER BY id".into(),
                    offset: 0,
                    page_size: 10,
                    query: TableQuery::default(),
                    params: None,
                    execution_id: None,
                    production_confirmation: None,
                    actor: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(tx_page.rows.len(), 1);

        client.sql().rollback_transaction(tx.id).await.unwrap();
        let after_rb = client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "SELECT COUNT(*) AS cnt FROM users".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            after_rb.rows.get(0).and_then(|r| r.first()),
            Some(&CellValue::Int(0))
        );

        // TableDataApi: preview & execute JSON import
        let import_payload = br#"[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]"#.to_vec();
        let preview = client
            .table_data()
            .preview_import_table(ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "users".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Insert,
                payload: import_payload.clone(),
                production_confirmation: None,
                actor: None,
            })
            .await
            .unwrap();
        assert!(preview.preview_only);
        assert_eq!(preview.row_count, 2);

        let imported = client
            .table_data()
            .import_table(ImportRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "users".into(),
                format: ImportFormat::Json,
                conflict_mode: ImportConflictMode::Insert,
                payload: import_payload,
                production_confirmation: None,
                actor: None,
            })
            .await
            .unwrap();
        assert_eq!(imported.rows_imported, 2);

        // TableDataApi: browse & inline update via server-signed row_locator
        let page = client
            .table_data()
            .browse_table(TableDataRequest {
                connection_id: conn.id,
                schema_name: None,
                table_name: "users".into(),
                page_size: Some(20),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(page.rows.len(), 2);
        assert!(page.editable);
        assert_eq!(page.row_locators.len(), 2);

        let commit = client
            .table_data()
            .commit_changes(DataChangeBatch {
                connection_id: conn.id,
                schema_name: None,
                table_name: "users".into(),
                inserts: Vec::new(),
                updates: vec![RowUpdateChange {
                    row_locator: page.row_locators[0]
                        .clone()
                        .expect("primary key table should emit row_locator"),
                    original_values: HashMap::from([
                        ("id".into(), CellValue::Int(1)),
                        ("name".into(), CellValue::from("Alice")),
                    ]),
                    updates: HashMap::from([("name".into(), CellValue::from("Alicia"))]),
                }],
                deletes: Vec::new(),
                production_confirmation: None,
                actor: None,
            })
            .await
            .unwrap();
        assert_eq!(commit.updated, 1);

        // Query export to local file & in-memory artifact
        let out_csv = fx.dir.path().join("users.csv");
        let saved = client
            .sql()
            .export_query(
                QueryExportRequest {
                    connection_id: conn.id,
                    schema_name: None,
                    sql: "SELECT id, name FROM users ORDER BY id".into(),
                    format: ExportFormat::Csv,
                    target_table: None,
                    csv_bom: false,
                    max_rows: None,
                    production_confirmation: None,
                    actor: None,
                },
                None,
                ExportTarget::LocalFile(out_csv.clone()),
            )
            .await
            .unwrap();
        match saved {
            ExportOutcome::SavedToFile { path, summary } => {
                assert_eq!(path, out_csv);
                assert_eq!(summary.row_count, 2);
                assert!(std::fs::read_to_string(&out_csv).unwrap().contains("Alicia"));
            }
            _ => panic!("expected SavedToFile"),
        }
    }

    #[tokio::test]
    async fn preferences_platform_bridge_and_event_stream_work() {
        let fx = setup_fixture();
        let client: &dyn WorkbenchClient = &fx.client;

        // Preferences roundtrip + normalization
        let prefs = UserPreferences {
            theme: "dark".into(),
            sql_page_size: 999_999, // clamped to 10_000
            ..Default::default()
        };
        let saved = client.preferences().save(prefs).await.unwrap();
        assert_eq!(saved.theme, "dark");
        assert_eq!(saved.sql_page_size, 10_000);
        let loaded = client.preferences().load().await.unwrap();
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.sql_page_size, 10_000);

        // DesktopPlatformBridge capabilities & synchronous flush
        assert!(fx.bridge.capabilities().local_filesystem);
        let mut flush_prefs = loaded.clone();
        flush_prefs.theme = "system".into();
        fx.bridge.flush_preferences_sync(&flush_prefs).unwrap();
        assert_eq!(client.preferences().load().await.unwrap().theme, "system");

        // Real-time EventStreamApi + active operations + cancel
        let mut ev_stream = client.events().subscribe_operations(Some(42)).await.unwrap();
        let guard = fx
            .services
            .ops
            .coordinator
            .register_guarded("test-op-42", OperationKind::SqlFile, Some(42), "Run SQL", 10)
            .await
            .unwrap();

        let next_ev = tokio::time::timeout(std::time::Duration::from_secs(3), ev_stream.next())
            .await
            .expect("stream event timeout")
            .expect("stream yielded event");
        match next_ev {
            BackendEvent::OperationsChanged(snap) => {
                assert_eq!(snap.total, 1);
                assert_eq!(snap.items[0].id, "test-op-42");
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let cancelled = client
            .ops()
            .cancel_operation("test-op-42".into())
            .await
            .unwrap();
        assert!(cancelled);
        assert!(guard.is_cancelled());
        drop(guard);
    }

    #[tokio::test]
    async fn upload_and_start_sql_file_execution_transitions_from_ready_to_success() {
        let fx = setup_fixture();
        let client: &dyn WorkbenchClient = &fx.client;

        let db_path = fx.dir.path().join("sql-file.sqlite");
        let conn = client
            .connections()
            .create(sqlite_conn_req("sql-file", &db_path, None))
            .await
            .unwrap();

        let uploaded = client
            .sql()
            .upload_sql_file(
                conn.id,
                None,
                FileSource::Bytes {
                    file_name: "init.sql".into(),
                    bytes: b"CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT);\nINSERT INTO notes (id, body) VALUES (1, 'hello');".to_vec(),
                },
                None,
                ScriptTransactionMode::Script,
                ScriptEofAction::Commit,
            )
            .await
            .unwrap();
        assert_eq!(uploaded.status, "READY");
        assert_eq!(uploaded.phase.as_deref(), Some("READY"));
        assert_eq!(uploaded.transaction_mode, "SCRIPT");
        assert_eq!(uploaded.end_of_file_action, "COMMIT");

        let executed = client
            .sql()
            .start_file_execution(uploaded.id, None, false)
            .await
            .unwrap();
        assert_eq!(executed.id, uploaded.id);
        assert_eq!(executed.status, "SUCCESS");

        let check = client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "SELECT COUNT(*) FROM notes".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            check.rows.first().and_then(|r| r.first()),
            Some(&CellValue::Int(1))
        );
    }

    #[tokio::test]
    async fn tokio_runtime_helper_captures_panics_as_internal_error() {
        let err = run_blocking_on_tokio(|| -> ZqlResult<()> {
            panic!("simulated worker panic");
        })
        .await
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InternalError);
    }

    #[tokio::test]
    async fn upload_import_file_transitions_ready_to_success_and_inserts_rows() {
        let fx = setup_fixture();
        let client: &dyn WorkbenchClient = &fx.client;

        let db_path = fx.dir.path().join("import-bg.sqlite");
        let conn = client
            .connections()
            .create(sqlite_conn_req("import-bg", &db_path, None))
            .await
            .unwrap();

        client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)".into(),
                ..Default::default()
            })
            .await
            .unwrap();

        let uploaded = client
            .table_data()
            .upload_import_file(
                conn.id,
                None,
                "items".into(),
                zql_client::ImportUploadKind::Csv,
                ImportConflictMode::Insert,
                FileSource::Bytes {
                    file_name: "items.csv".into(),
                    bytes: b"id,name\n1,alpha\n2,beta\n".to_vec(),
                },
            )
            .await
            .unwrap();
        assert_eq!(uploaded.status, "READY");
        assert_eq!(uploaded.phase.as_deref(), Some("READY"));
        assert_eq!(uploaded.transaction_mode, "SCRIPT");
        assert_eq!(uploaded.end_of_file_action, "COMMIT");
        assert!(uploaded.statement_total >= 1);

        let done = client
            .sql()
            .start_file_execution(uploaded.id, None, false)
            .await
            .unwrap();
        assert_eq!(done.status, "SUCCESS");

        let count = client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "SELECT COUNT(*) FROM items".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            count.rows.first().and_then(|r| r.first()),
            Some(&CellValue::Int(2))
        );
    }

    #[tokio::test]
    async fn local_client_cancel_prefixes_snippets_scheduled_run_lookup_and_guards() {
        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicBool, Ordering};
        use zql_core::{
            BackupHistoryRecord, BackupTaskRequest, McpAccessLevel, McpAgentGrantInput,
            McpAgentUpsertRequest, McpConfigUpdateRequest, RestoreStartRequest,
            ScheduledQueryCreateRequest, ScheduledQueryRunRecord, SqlSnippetRequest,
            TableLifecycleAction,
        };

        let mut fx = setup_fixture();
        let mcp_disabled_fired = Arc::new(AtomicBool::new(false));
        let fired_clone = mcp_disabled_fired.clone();
        fx.client = fx
            .client
            .with_on_mcp_disabled(Arc::new(move || fired_clone.store(true, Ordering::SeqCst)));
        let client: &dyn WorkbenchClient = &fx.client;

        let db_path = fx.dir.path().join("guards.sqlite");
        let conn = client
            .connections()
            .create(sqlite_conn_req("guards-dev", &db_path, None))
            .await
            .unwrap();

        let mut prod_req = sqlite_conn_req("guards-prod", &fx.dir.path().join("prod.sqlite"), None);
        prod_req.environment = Environment::Prod;
        let prod_conn = client.connections().create(prod_req).await.unwrap();

        // 1. Snippets: generic (db_type=None) must be retained when filtering by db_type
        client
            .sql()
            .create_snippet(SqlSnippetRequest {
                name: "generic-ping".into(),
                description: None,
                sql_text: "SELECT 1".into(),
                db_type: None,
                tags: None,
                parameters_json: None,
                visibility: Some("SHARED".into()),
                owner_user_id: None,
                actor: None,
            })
            .await
            .unwrap();
        client
            .sql()
            .create_snippet(SqlSnippetRequest {
                name: "pg-only".into(),
                description: None,
                sql_text: "SELECT version()".into(),
                db_type: Some("postgresql".into()),
                tags: None,
                parameters_json: None,
                visibility: Some("SHARED".into()),
                owner_user_id: None,
                actor: None,
            })
            .await
            .unwrap();
        let sqlite_snips = client
            .sql()
            .list_snippets(Some("sqlite".into()), None)
            .await
            .unwrap();
        assert!(sqlite_snips.iter().any(|s| s.name == "generic-ping"));
        assert!(!sqlite_snips.iter().any(|s| s.name == "pg-only"));

        // 2. Cancel prefixes: backup:{task_id}:{started_at}, sched_query:{id}, migration-export-{id}, migration-import-{id}
        let bak_task = client
            .ops()
            .create_backup_task(BackupTaskRequest {
                name: "bak-cancel-test".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                schema_name: None,
                table_name: None,
                table_names: Vec::new(),
                backup_method: "SQL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: Some("0 0 2 * * *".into()),
                schedule_zone: Some("UTC".into()),
                retention_count: Some(5),
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: false,
            })
            .await
            .unwrap();
        let bak_hist = fx
            .services
            .store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bak_task.id,
                connection_id: conn.id,
                status: "RUNNING".into(),
                message: None,
                file_path: None,
                remote_path: None,
                storage_profile_id: None,
                staging_file_path: None,
                upload_status: None,
                file_size: None,
                checksum_sha256: None,
                cancel_requested: false,
                started_at: "2027-01-01T00:00:00Z".into(),
                finished_at: None,
            })
            .unwrap();
        let bak_guard = fx
            .services
            .ops
            .coordinator
            .register_guarded(
                format!("backup:{}:2027-01-01T00:00:00Z", bak_task.id),
                OperationKind::Backup,
                Some(conn.id),
                "bak",
                100,
            )
            .await
            .unwrap();
        assert!(client.ops().cancel_backup_task(bak_task.id).await.unwrap());
        assert!(bak_guard.is_cancelled());
        assert!(
            fx.services
                .store
                .get_backup_history(bak_hist.id)
                .unwrap()
                .cancel_requested
        );
        drop(bak_guard);

        let sched_guard = fx
            .services
            .ops
            .coordinator
            .register_guarded(
                "sched_query:77",
                OperationKind::ScheduledQuery,
                Some(conn.id),
                "sq",
                10,
            )
            .await
            .unwrap();
        assert!(client.ops().cancel_scheduled_query(77).await.unwrap());
        assert!(sched_guard.is_cancelled());
        drop(sched_guard);

        let mig_exp = fx
            .services
            .ops
            .coordinator
            .register_guarded(
                "migration-export-99",
                OperationKind::Migration,
                Some(conn.id),
                "exp",
                10,
            )
            .await
            .unwrap();
        assert!(
            client
                .ops()
                .cancel_operation("migration-export-99".into())
                .await
                .unwrap()
        );
        assert!(mig_exp.is_cancelled());
        drop(mig_exp);

        // 3. Active-task guard blocks update/delete/evict while a task holds the connection
        let busy_guard = fx
            .services
            .ops
            .coordinator
            .register_guarded("op-busy", OperationKind::SqlFile, Some(conn.id), "busy", 1)
            .await
            .unwrap();
        assert_eq!(
            client
                .connections()
                .update(conn.id, sqlite_conn_req("renamed", &db_path, None))
                .await
                .unwrap_err()
                .code,
            ErrorCode::ConnectionBackgroundBusy
        );
        assert_eq!(
            client
                .connections()
                .delete(conn.id)
                .await
                .unwrap_err()
                .code,
            ErrorCode::ConnectionBackgroundBusy
        );
        assert_eq!(
            client
                .connections()
                .evict_pool(conn.id)
                .await
                .unwrap_err()
                .code,
            ErrorCode::ConnectionBackgroundBusy
        );
        drop(busy_guard);

        // 4. MCP config origin validation, Prod agent guard, and on_mcp_disabled callback
        let bad_origins = client
            .admin()
            .update_mcp_config(McpConfigUpdateRequest {
                allowed_origins: vec!["ftp://evil.example".into()],
                limits: BTreeMap::new(),
            })
            .await
            .unwrap_err();
        assert_eq!(bad_origins.status, 400);

        let prod_denied = client
            .admin()
            .create_mcp_agent(McpAgentUpsertRequest {
                agent_id: Some("prod-sneak".into()),
                enabled: Some(true),
                grants: vec![McpAgentGrantInput {
                    connection_id: prod_conn.id,
                    access_level: McpAccessLevel::ReadOnly,
                }],
                allow_production: false,
                allow_connection_management: false,
            })
            .await
            .unwrap_err();
        assert_eq!(prod_denied.status, 400);

        client.admin().set_mcp_status(false).await.unwrap();
        assert!(mcp_disabled_fired.load(Ordering::SeqCst));

        // 5. Scheduled query run exact lookup by run_id works even for arbitrary IDs
        let sq = client
            .ops()
            .create_scheduled_query(ScheduledQueryCreateRequest {
                connection_id: conn.id,
                name: "daily-one".into(),
                sql_text: "SELECT 1".into(),
                export_format: ExportFormat::Csv,
                cron: "0 0 3 * * *".into(),
                schedule_zone: Some("UTC".into()),
                enabled: false,
                production_confirmation: None,
                actor: None,
            })
            .await
            .unwrap();
        let export_file = fx.dir.path().join("sq_run_export.csv");
        std::fs::write(&export_file, b"v\n1\n").unwrap();
        let run_rec = fx
            .services
            .store
            .insert_scheduled_query_run(&ScheduledQueryRunRecord {
                id: 0,
                task_id: sq.id,
                connection_id: conn.id,
                task_name: sq.name.clone(),
                status: "SUCCESS".into(),
                message: None,
                started_at: "2027-01-01T00:00:00Z".into(),
                finished_at: Some("2027-01-01T00:00:01Z".into()),
                file_name: Some("sq_run_export.csv".into()),
                file_path: Some(export_file.display().to_string()),
                file_size: Some(4),
            })
            .unwrap();
        let dl = client
            .ops()
            .download_scheduled_query_run(run_rec.id)
            .await
            .unwrap();
        assert_eq!(dl.bytes, b"v\n1\n");

        // 6. Optimistic concurrency check on checked table lifecycle rejects stale structureVersion
        client
            .sql()
            .execute(SqlExecuteRequest {
                connection_id: conn.id,
                sql: "CREATE TABLE ver_tbl (id INTEGER PRIMARY KEY)".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let stale_err = client
            .metadata()
            .preview_table_lifecycle_checked(
                conn.id,
                TableLifecycleAction::Drop {
                    schema_name: None,
                    table_name: "ver_tbl".into(),
                },
                Some("wrong-version-hash".into()),
            )
            .await
            .unwrap_err();
        assert_eq!(stale_err.code, ErrorCode::StaleTableDesign);

        // 7. Background restore mode returns immediately via submit_with_options
        let restore_sql = fx.dir.path().join("bg_restore.sql");
        std::fs::write(
            &restore_sql,
            b"CREATE TABLE restored_bg (id INTEGER PRIMARY KEY);\nINSERT INTO restored_bg VALUES (7);\n",
        )
        .unwrap();
        let job = client
            .ops()
            .start_restore_with_mode(
                RestoreStartRequest {
                    source_kind: "UPLOAD".into(),
                    source_id: 1,
                    source_name: "bg_restore.sql".into(),
                    source_file_path: restore_sql.display().to_string(),
                    target_connection_id: conn.id,
                    conflict_mode: "SAFE".into(),
                    namespace_mapping: None,
                    production_confirmation: None,
                    actor: None,
                },
                None,
                false,
                true,
            )
            .await
            .unwrap();
        assert!(job.id > 0);
        // Wait briefly for background restore to reach terminal SUCCESS
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let latest = client.ops().get_restore_job(job.id).await.unwrap();
                if latest.status == "SUCCESS" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("background restore should succeed");
    }
}
