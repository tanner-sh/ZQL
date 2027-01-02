//! End-to-end contract tests verifying [`HttpWorkbenchClient`] against a real in-memory
//! [`zql_server::ZqlServer`] (`ServerMode::Web`, `AuthMode::Local`) across all 10 API domains.

#![cfg(all(not(target_family = "wasm"), feature = "http-native"))]

use futures::StreamExt as _;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;
use tempfile::TempDir;
use zql_client::http::HttpWorkbenchClient;
use zql_client::{
    ExportOutcome, ExportTarget, FileSource, ImportUploadKind, ObjectPageQuery, ObjectSearchQuery,
    RestorePreflightRequest, ScriptSubmitRequest, SnapshotTargetSaveRequest, WorkbenchClient,
};
use zql_core::{
    AccessPolicy, AuditChainStatus, AuditLogQuery, AuthMode, BackendEvent, BackupTaskRequest,
    CellValue, ColumnDesign, CommandWindowRequest, ConfigArchiveConflictStrategy,
    ConfigArchiveExportOptions, ConfigArchiveImportOptions, ConnectionPermission,
    ConnectionRequest, CreateTokenRequest, DataChangeBatch, DataDiffRequest, DataSearchRequest,
    DataTransferRequest, DbType, DirectMigrationRequest, DriverMode, Environment, ErrorCode,
    ExportFormat, GroupInput, ImportConflictMode, ImportFormat, ImportRequest, McpAccessLevel,
    McpAgentGrantInput, McpAgentUpsertRequest, MigrationAssessRequest, MigrationConflictMode,
    MigrationOptions, OperationKind, PASSWORD_MASK, QueryExportRequest, RestoreConflictMode,
    RestoreNativeOptions, RestoreStartRequest, RowDeleteChange, RowUpdateChange,
    ScheduledQueryCreateRequest,
    SchemaDiffOptions, SchemaDiffRequest, SchemaObjectKind, SchemaObjectLifecycleRequest,
    SchemaObjectOperation, ScriptEofAction, ScriptTransactionMode, ServerMode, SqlExecuteRequest,
    SqlFormatOptions, SqlHistoryQuery, SqlPageRequest, SqlScriptRequest, SqlSnippetRequest,
    StorageProfileRequest, TableDataRequest, TableDesignRequest, TableExportRequest,
    TableLifecycleAction, TableQuery, TestConnectionRequest, TokenScopeUpdateRequest, UserInput,
    UserPreferences, VerificationLevel,
};
use zql_ops::AppServices;
use zql_server::{ServerHandle, ZqlServer, ZqlServerConfig};
use zql_store::{AppHome, CryptoService, Store};

static INIT_TLS: Once = Once::new();

#[allow(deprecated)]
fn init_tls() {
    INIT_TLS.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

fn sqlite_conn_req(
    name: &str,
    url: String,
    environment: Environment,
    readonly: bool,
) -> ConnectionRequest {
    ConnectionRequest {
        name: name.to_string(),
        db_type: DbType::Sqlite,
        jdbc_url: url,
        username: String::new(),
        password: None,
        environment,
        readonly,
        driver_mode: DriverMode::Native,
        group_name: None,
        tags: None,
        default_schema: Some("main".to_string()),
        init_sql: None,
        description: None,
        ssh: None,
    }
}

struct TestHarness {
    _dir: TempDir,
    db_dir: PathBuf,
    services: Arc<AppServices>,
    server: ServerHandle,
    client: HttpWorkbenchClient,
}

impl TestHarness {
    async fn start() -> Self {
        init_tls();
        let dir = TempDir::new().expect("tempdir");
        let home_dir = dir.path().join("zql-home");
        let db_dir = dir.path().join("dbs");
        std::fs::create_dir_all(&home_dir).expect("home dir");
        std::fs::create_dir_all(&db_dir).expect("db dir");

        let home = AppHome::new(home_dir);
        let store = Arc::new(
            Store::open_with_crypto(home, Arc::new(CryptoService::new("http-contract-test-key")))
                .expect("open store"),
        );
        let services = AppServices::from_store(store.clone());

        store
            .create_local_user("contract_admin", "Contract Admin", "AdminPass#2026!", "ADMIN")
            .expect("create admin");

        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let server = ZqlServer::start_with_config(
            services.clone(),
            addr,
            ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
        )
        .await
        .expect("start ZqlServer");

        let client = HttpWorkbenchClient::with_base_url(server.base_url());
        Self {
            _dir: dir,
            db_dir,
            services,
            server,
            client,
        }
    }

    fn sqlite_url(&self, name: &str) -> String {
        let p = self.db_dir.join(format!("{name}.db"));
        format!("jdbc:sqlite:{}", p.display())
    }
}

#[tokio::test]
async fn http_client_covers_auth_system_connections_metadata_sql_table_prefs_admin_and_sse() {
    let harness = TestHarness::start().await;
    let client = &harness.client;

    // ── 1. Auth & System ─────────────────────────────────────────────────────
    let status_anon = client.auth().status().await.expect("anon status");
    assert!(!status_anon.authenticated);
    assert_eq!(status_anon.mode, ServerMode::Web);
    assert_eq!(status_anon.auth_mode, AuthMode::Local);
    assert!(status_anon.password_login);
    assert!(client.csrf_token().is_none());

    let whoami_anon = client.auth().whoami().await.expect("anon whoami");
    assert!(!whoami_anon.authenticated);

    let bad_login = client
        .auth()
        .login("contract_admin".into(), "WrongPass#1".into())
        .await
        .expect_err("wrong password must fail");
    assert_eq!(bad_login.status, 401);

    let login = client
        .auth()
        .login("contract_admin".into(), "AdminPass#2026!".into())
        .await
        .expect("admin login");
    assert!(login.authenticated);
    assert_eq!(login.username, "contract_admin");
    assert_eq!(login.role, "ADMIN");
    assert_eq!(client.csrf_token().as_deref(), Some(login.csrf_token.as_str()));

    let status_authed = client.auth().status().await.expect("authed status");
    assert!(status_authed.authenticated);
    assert_eq!(status_authed.username.as_deref(), Some("contract_admin"));

    let whoami_authed = client.auth().whoami().await.expect("authed whoami");
    assert!(whoami_authed.authenticated);
    assert_eq!(whoami_authed.role.as_deref(), Some("ADMIN"));

    let sys_info = client.system().info().await.expect("system info");
    assert_eq!(sys_info.product, "ZQL");
    assert_eq!(sys_info.mode, ServerMode::Web);
    assert_eq!(sys_info.auth_mode, AuthMode::Local);

    let driver_overview = client
        .system()
        .driver_overview()
        .await
        .expect("driver overview");
    assert!(
        driver_overview
            .entries
            .iter()
            .any(|e| e.db_type == DbType::Sqlite)
    );

    let jre_dir_err = client
        .system()
        .import_jre_directory(PathBuf::from("/nonexistent"))
        .await
        .expect_err("desktop-only JRE dir import must reject on HTTP");
    assert_eq!(jre_dir_err.status, 501);

    // ── 2. Connections & Pools ───────────────────────────────────────────────
    let mut dev_req = sqlite_conn_req(
        "dev-contract",
        harness.sqlite_url("dev_main"),
        Environment::Dev,
        false,
    );
    dev_req.password = Some("saved-demo-pass".into());
    let dev_conn = client
        .connections()
        .create(dev_req.clone())
        .await
        .expect("create dev conn");

    let prod_conn = client
        .connections()
        .create(sqlite_conn_req(
            "prod-contract",
            harness.sqlite_url("prod_main"),
            Environment::Prod,
            false,
        ))
        .await
        .expect("create prod conn");

    let target_conn = client
        .connections()
        .create(sqlite_conn_req(
            "target-contract",
            harness.sqlite_url("target_main"),
            Environment::Dev,
            false,
        ))
        .await
        .expect("create target conn");

    let conns = client.connections().list().await.expect("list connections");
    assert_eq!(conns.len(), 3);

    let dev_detail = client
        .connections()
        .get(dev_conn.id)
        .await
        .expect("get dev detail");
    assert!(dev_detail.has_saved_password);
    let prod_detail = client
        .connections()
        .get(prod_conn.id)
        .await
        .expect("get prod detail");
    assert!(!prod_detail.has_saved_password);

    let saved_test = client
        .connections()
        .test_saved(dev_conn.id)
        .await
        .expect("test saved");
    assert!(saved_test.ok);

    // Draft test with PASSWORD_MASK reusing saved password on same target succeeds
    let draft_same = client
        .connections()
        .test_draft(
            TestConnectionRequest {
                db_type: DbType::Sqlite,
                jdbc_url: dev_req.jdbc_url.clone(),
                username: String::new(),
                password: Some(PASSWORD_MASK.into()),
                driver_mode: DriverMode::Native,
                ssh: None,
            },
            Some(dev_conn.id),
        )
        .await
        .expect("draft test same target");
    assert!(draft_same.ok);

    // Anti-exfiltration: changing target URL while keeping PASSWORD_MASK must be rejected
    let draft_exfil = client
        .connections()
        .test_draft(
            TestConnectionRequest {
                db_type: DbType::Sqlite,
                jdbc_url: harness.sqlite_url("other_exfil"),
                username: String::new(),
                password: Some(PASSWORD_MASK.into()),
                driver_mode: DriverMode::Native,
                ssh: None,
            },
            Some(dev_conn.id),
        )
        .await
        .expect_err("draft test changed URL with PASSWORD_MASK must fail");
    assert_eq!(draft_exfil.status, 400);

    let srv_info = client
        .connections()
        .server_info(dev_conn.id)
        .await
        .expect("server info");
    assert_eq!(srv_info.db_type, DbType::Sqlite);
    assert!(!srv_info.product_name.is_empty());

    let caps = client
        .connections()
        .capabilities(dev_conn.id)
        .await
        .expect("capabilities");
    assert_eq!(caps.db_type, DbType::Sqlite);

    let pool_overview = client
        .connections()
        .pool_overview()
        .await
        .expect("pool overview");
    assert!(pool_overview.maximum_pool_size > 0);

    let pool_settings = client
        .connections()
        .pool_settings()
        .await
        .expect("pool settings");
    let updated_pool = client
        .connections()
        .update_pool_settings(pool_settings.maximum_pool_size)
        .await
        .expect("update pool settings");
    assert_eq!(
        updated_pool.maximum_pool_size,
        pool_settings.maximum_pool_size
    );

    let reap = client
        .connections()
        .reap_idle_pools()
        .await
        .expect("reap pools");
    assert!(reap.ok);
    assert!(
        !client
            .connections()
            .has_active_tasks(dev_conn.id)
            .await
            .expect("has_active_tasks")
    );

    // ── 3. SQL Execution, Guard 409, Transactions, History, Snippets, Export ─
    let params = client
        .sql()
        .parse_parameters("SELECT * FROM users WHERE id = :uid AND name = :uname".into())
        .await
        .expect("parse params");
    assert_eq!(params, vec!["uid".to_string(), "uname".to_string()]);

    let formatted = client
        .sql()
        .format_sql(
            Some(DbType::Sqlite),
            "select id,name from users where id=1".into(),
            SqlFormatOptions::default(),
        )
        .await
        .expect("format sql");
    assert!(formatted.to_ascii_uppercase().contains("SELECT"));

    // Setup schema & seed data on dev_conn
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, score INTEGER)"
                .into(),
            ..Default::default()
        })
        .await
        .expect("create users table");

    let script_resp = client
        .sql()
        .execute_script(SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "INSERT INTO users (id, name, score) VALUES (1, 'Alice', 90);\nINSERT INTO users (id, name, score) VALUES (2, 'Bob', 80);\nINSERT INTO users (id, name, score) VALUES (3, 'Charlie', 70);".into(),
            transaction_mode: ScriptTransactionMode::Script,
            end_of_file_action: ScriptEofAction::Commit,
            ..Default::default()
        })
        .await
        .expect("execute script");
    assert_eq!(script_resp.status, "SUCCESS");
    assert_eq!(script_resp.executed_count, 3);
    assert_eq!(script_resp.results.len(), 3);

    // Bound parameter SELECT
    let mut param_map = HashMap::new();
    param_map.insert("min_score".to_string(), CellValue::Int(80));
    let query_res = client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "SELECT id, name, score FROM users WHERE score >= :min_score ORDER BY id".into(),
            params: Some(param_map.clone()),
            ..Default::default()
        })
        .await
        .expect("param query");
    assert_eq!(query_res.rows.len(), 2);

    let multi_res = client
        .sql()
        .execute_multi(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "SELECT id, name FROM users ORDER BY id".into(),
            ..Default::default()
        })
        .await
        .expect("execute multi");
    assert_eq!(multi_res.primary.rows.len(), 3);

    let page_res = client
        .sql()
        .query_page(SqlPageRequest {
            connection_id: dev_conn.id,
            schema_name: None,
            sql: "SELECT id, name, score FROM users ORDER BY id".into(),
            offset: 1,
            page_size: 2,
            query: TableQuery::default(),
            params: None,
            execution_id: None,
            production_confirmation: None,
            actor: None,
        })
        .await
        .expect("query page");
    assert_eq!(page_res.rows.len(), 2);

    let explain_res = client
        .sql()
        .explain(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "SELECT id, name FROM users WHERE id = 1".into(),
            ..Default::default()
        })
        .await
        .expect("explain");
    assert!(!explain_res.result.columns.is_empty());

    // ExecutionGuard 409 ProductionConfirmationRequired must be preserved losslessly!
    let prod_err = client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: prod_conn.id,
            sql: "CREATE TABLE prod_items (id INTEGER PRIMARY KEY, label TEXT)".into(),
            ..Default::default()
        })
        .await
        .expect_err("prod DDL without confirmation must return 409");
    assert_eq!(prod_err.status, 409);
    assert_eq!(prod_err.code, ErrorCode::ProductionConfirmationRequired);
    assert_eq!(prod_err.confirmation_text.as_deref(), Some("prod-contract"));

    // Confirmed PROD DDL succeeds
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: prod_conn.id,
            sql: "CREATE TABLE prod_items (id INTEGER PRIMARY KEY, label TEXT)".into(),
            production_confirmation: Some("prod-contract".into()),
            ..Default::default()
        })
        .await
        .expect("confirmed prod DDL");

    // Unscoped DELETE without confirmation must return 409 UnscopedMutationConfirmationRequired
    let unscoped_err = client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "DELETE FROM users".into(),
            ..Default::default()
        })
        .await
        .expect_err("unscoped DELETE must return 409");
    assert_eq!(unscoped_err.status, 409);
    assert_eq!(
        unscoped_err.code,
        ErrorCode::UnscopedMutationConfirmationRequired
    );
    assert!(!unscoped_err.statements.is_empty());

    // Manual transaction: insert -> query_page_in_transaction -> rollback -> verify absent
    let tx = client
        .sql()
        .begin_transaction(dev_conn.id, None, None)
        .await
        .expect("begin tx");
    let active_tx = client
        .sql()
        .active_transaction(dev_conn.id)
        .await
        .expect("active tx");
    assert_eq!(active_tx.as_ref().map(|t| t.id.as_str()), Some(tx.id.as_str()));

    let mut tx_params = HashMap::new();
    tx_params.insert("n".to_string(), CellValue::from("TempTxUser"));
    let tx_exec = client
        .sql()
        .execute_in_transaction(
            tx.id.clone(),
            SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "INSERT INTO users (id, name, score) VALUES (99, :n, 50)".into(),
                params: Some(tx_params),
                ..Default::default()
            },
        )
        .await
        .expect("execute in tx");
    assert_eq!(tx_exec.status, "SUCCESS");

    let tx_page = client
        .sql()
        .query_page_in_transaction(
            tx.id.clone(),
            SqlPageRequest {
                connection_id: dev_conn.id,
                schema_name: None,
                sql: "SELECT id, name FROM users WHERE id = 99".into(),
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
        .expect("query page in tx");
    assert_eq!(tx_page.rows.len(), 1);

    let _rolled_back = client
        .sql()
        .rollback_transaction(tx.id)
        .await
        .expect("rollback tx");
    assert!(
        client
            .sql()
            .active_transaction(dev_conn.id)
            .await
            .expect("no active tx")
            .is_none()
    );

    // Commit a manual transaction
    let tx2 = client
        .sql()
        .begin_transaction(dev_conn.id, None, None)
        .await
        .expect("begin tx2");
    client
        .sql()
        .execute_in_transaction(
            tx2.id.clone(),
            SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "INSERT INTO users (id, name, score) VALUES (4, 'Dana', 95)".into(),
                ..Default::default()
            },
        )
        .await
        .expect("insert in tx2");
    client
        .sql()
        .commit_transaction(tx2.id)
        .await
        .expect("commit tx2");

    // SQL History & Stats
    let history = client
        .sql()
        .list_history(SqlHistoryQuery {
            connection_id: Some(dev_conn.id),
            limit: Some(20),
            ..Default::default()
        })
        .await
        .expect("list history");
    assert!(!history.is_empty());

    let stats = client
        .sql()
        .history_stats(Some(dev_conn.id))
        .await
        .expect("history stats");
    assert!(stats.total_count > 0);

    // SQL Snippets CRUD (Local auth: PERSONAL & PRIVATE both map cleanly to store PRIVATE -> PERSONAL)
    let created_snip = client
        .sql()
        .create_snippet(SqlSnippetRequest {
            name: "top-users".into(),
            description: Some("Top scoring users".into()),
            sql_text: "SELECT * FROM users ORDER BY score DESC".into(),
            db_type: Some("sqlite".into()),
            tags: Some("demo".into()),
            parameters_json: None,
            visibility: Some("PERSONAL".into()),
            owner_user_id: None,
            actor: None,
        })
        .await
        .expect("create personal snippet");
    assert_eq!(created_snip.visibility, "PERSONAL");
    let created_private = client
        .sql()
        .create_snippet(SqlSnippetRequest {
            name: "top-users-private".into(),
            description: Some("Private alias".into()),
            sql_text: "SELECT id FROM users ORDER BY score DESC".into(),
            db_type: Some("sqlite".into()),
            tags: Some("demo".into()),
            parameters_json: None,
            visibility: Some("PRIVATE".into()),
            owner_user_id: None,
            actor: None,
        })
        .await
        .expect("create private-alias snippet");
    assert_eq!(created_private.visibility, "PERSONAL");
    let snippets = client
        .sql()
        .list_snippets(Some("sqlite".into()), Some("top".into()))
        .await
        .expect("list snippets");
    assert_eq!(snippets.len(), 2);
    assert!(snippets.iter().any(|s| s.id == created_snip.id && s.visibility == "PERSONAL"));
    assert!(snippets.iter().any(|s| s.id == created_private.id && s.visibility == "PERSONAL"));
    client
        .sql()
        .delete_snippet(created_private.id)
        .await
        .expect("delete private-alias snippet");
    let updated_snip = client
        .sql()
        .update_snippet(
            created_snip.id,
            SqlSnippetRequest {
                name: "top-users-v2".into(),
                description: Some("Updated".into()),
                sql_text: "SELECT id, name FROM users ORDER BY score DESC".into(),
                db_type: Some("sqlite".into()),
                tags: None,
                parameters_json: None,
                visibility: Some("SHARED".into()),
                owner_user_id: None,
                actor: None,
            },
        )
        .await
        .expect("update snippet");
    assert_eq!(updated_snip.name, "top-users-v2");
    assert_eq!(updated_snip.visibility, "SHARED");
    client
        .sql()
        .mark_snippet_used(created_snip.id)
        .await
        .expect("mark snippet used");
    client
        .sql()
        .delete_snippet(created_snip.id)
        .await
        .expect("delete snippet");

    // SQL Export (BrowserDownload)
    let export_q = client
        .sql()
        .export_query(
            QueryExportRequest {
                connection_id: dev_conn.id,
                schema_name: None,
                sql: "SELECT id, name, score FROM users ORDER BY id".into(),
                format: ExportFormat::Csv,
                target_table: None,
                csv_bom: false,
                max_rows: Some(100),
                production_confirmation: None,
                actor: None,
            },
            None,
            ExportTarget::BrowserDownload {
                suggested_name: "users.csv".into(),
            },
        )
        .await
        .expect("export query");
    match export_q {
        ExportOutcome::Artifact(art) => {
            let csv = String::from_utf8_lossy(&art.bytes);
            assert!(csv.contains("Alice"));
            assert!(csv.contains("Dana"));
        }
        other => panic!("expected Artifact export outcome, got {other:?}"),
    }

    // Background SQL file upload + command window + submit_script
    let uploaded_sql = client
        .sql()
        .upload_sql_file(
            dev_conn.id,
            None,
            FileSource::Bytes {
                file_name: "seed_extra.sql".into(),
                bytes: b"INSERT INTO users (id, name, score) VALUES (5, 'Eve', 88);".to_vec(),
            },
            None,
            ScriptTransactionMode::Autocommit,
            ScriptEofAction::Commit,
        )
        .await
        .expect("upload sql file");
    assert_eq!(uploaded_sql.status, "READY");
    let started_sql = client
        .sql()
        .start_file_execution(uploaded_sql.id, None, false)
        .await
        .expect("start sql file");
    assert_eq!(started_sql.id, uploaded_sql.id);
    // Wait briefly for background file execution to finish
    for _ in 0..30 {
        let cur = client
            .sql()
            .get_file_execution(uploaded_sql.id)
            .await
            .expect("poll file exec");
        if matches!(cur.status.as_str(), "SUCCESS" | "FAILED" | "CANCELLED") {
            assert_eq!(cur.status, "SUCCESS");
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let file_execs = client
        .sql()
        .list_file_executions(Some(dev_conn.id), 20)
        .await
        .expect("list file executions");
    assert!(!file_execs.is_empty());

    // Regression: start_file_execution must preserve cached transactionMode/endOfFileAction
    // across a 409 confirmation retry and only evict after the start request succeeds.
    let retry_sql = client
        .sql()
        .upload_sql_file(
            dev_conn.id,
            None,
            FileSource::Bytes {
                file_name: "unscoped_retry.sql".into(),
                bytes: b"UPDATE users SET score = score + 1;".to_vec(),
            },
            None,
            ScriptTransactionMode::Script,
            ScriptEofAction::Commit,
        )
        .await
        .expect("upload unscoped sql file");
    assert_eq!(retry_sql.status, "READY");
    let unscoped_err = client
        .sql()
        .start_file_execution(retry_sql.id, None, false)
        .await
        .expect_err("unscoped mutation without confirmation must return 409");
    assert_eq!(
        unscoped_err.code,
        ErrorCode::UnscopedMutationConfirmationRequired
    );
    let retried_start = client
        .sql()
        .start_file_execution(retry_sql.id, None, true)
        .await
        .expect("retry start sql file after 409 confirmation");
    assert_eq!(retried_start.transaction_mode, "SCRIPT");
    assert_eq!(retried_start.end_of_file_action, "COMMIT");
    for _ in 0..30 {
        let cur = client
            .sql()
            .get_file_execution(retry_sql.id)
            .await
            .expect("poll retried file exec");
        if matches!(cur.status.as_str(), "SUCCESS" | "FAILED" | "CANCELLED") {
            assert_eq!(cur.status, "SUCCESS");
            assert_eq!(cur.transaction_mode, "SCRIPT");
            assert_eq!(cur.end_of_file_action, "COMMIT");
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let cmd_view = client
        .sql()
        .submit_command_window(CommandWindowRequest {
            connection_id: dev_conn.id,
            script: "SELECT COUNT(*) FROM users;".into(),
            delimiter: None,
            on_error: "STOP".into(),
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: None,
        })
        .await
        .expect("submit command window");
    assert_eq!(cmd_view.execution.status, "SUCCESS");
    let cmd_log = client
        .sql()
        .command_log(cmd_view.execution.id, 0, 50)
        .await
        .expect("command log");
    assert!(!cmd_log.logs.is_empty());

    let bg_script = client
        .sql()
        .submit_script(ScriptSubmitRequest {
            connection_id: dev_conn.id,
            schema_name: None,
            script: "SELECT 1;".into(),
            file_name: None,
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Rollback,
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
        })
        .await
        .expect("submit script");
    assert!(bg_script.id > 0);
    for _ in 0..30 {
        let cur = client
            .sql()
            .get_file_execution(bg_script.id)
            .await
            .expect("poll script");
        if matches!(cur.status.as_str(), "SUCCESS" | "FAILED" | "CANCELLED") {
            assert_eq!(cur.status, "SUCCESS");
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // ── 4. Metadata & Schema Objects ─────────────────────────────────────────
    let namespaces = client
        .metadata()
        .namespaces(dev_conn.id)
        .await
        .expect("namespaces");
    assert!(namespaces.iter().any(|n| n.eq_ignore_ascii_case("main")));

    let obj_page = client
        .metadata()
        .objects_page(
            dev_conn.id,
            ObjectPageQuery {
                schema_name: Some("main".into()),
                object_type: Some("TABLE".into()),
                keyword: Some("user".into()),
                page: 0,
                page_size: 50,
            },
        )
        .await
        .expect("objects page");
    assert!(obj_page.items.iter().any(|o| o.name == "users"));

    let catalog = client
        .metadata()
        .complete_schema_catalog(dev_conn.id, Some("main".into()), true)
        .await
        .expect("complete catalog");
    assert!(catalog.tables().any(|t| t.name == "users"));

    let _remarks = client
        .metadata()
        .object_remarks(dev_conn.id, Some("main".into()))
        .await
        .expect("object remarks");

    let detail = client
        .metadata()
        .object_detail(dev_conn.id, Some("main".into()), "users".into())
        .await
        .expect("object detail");
    assert_eq!(detail.name, "users");
    assert_eq!(detail.columns.len(), 3);

    // Verify MetadataApi::incoming_foreign_keys via /api/metadata/{id}/objects/relations
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "CREATE TABLE user_orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id))".into(),
            ..Default::default()
        })
        .await
        .expect("create user_orders child table");
    client
        .metadata()
        .invalidate_connection(dev_conn.id)
        .await
        .expect("invalidate before incoming fk check");
    let incoming_fks = client
        .metadata()
        .incoming_foreign_keys(dev_conn.id, Some("main".into()), "users".into())
        .await
        .expect("incoming foreign keys");
    assert!(
        incoming_fks.iter().any(|fk| {
            fk.column.eq_ignore_ascii_case("id")
                && fk.referenced_table.eq_ignore_ascii_case("user_orders")
                && fk.referenced_column.eq_ignore_ascii_case("user_id")
        }),
        "expected incoming FK from user_orders(user_id) -> users(id), got {incoming_fks:?}"
    );
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "DROP TABLE user_orders".into(),
            ..Default::default()
        })
        .await
        .expect("drop user_orders");
    client
        .metadata()
        .invalidate_connection(dev_conn.id)
        .await
        .expect("invalidate after dropping user_orders");

    let ddl = client
        .metadata()
        .object_ddl(dev_conn.id, Some("main".into()), "users".into())
        .await
        .expect("object ddl");
    assert!(ddl.to_ascii_uppercase().contains("CREATE TABLE"));

    let count = client
        .metadata()
        .object_row_count(dev_conn.id, Some("main".into()), "users".into(), Some(15))
        .await
        .expect("object row count");
    assert_eq!(count, 5);

    let search_obj = client
        .metadata()
        .search_objects(
            dev_conn.id,
            ObjectSearchQuery {
                schema_name: Some("main".into()),
                keyword: "users".into(),
                limit: 20,
            },
        )
        .await
        .expect("search objects");
    assert!(!search_obj.items.is_empty());

    let comp = client
        .metadata()
        .completion_catalog(dev_conn.id, Some("main".into()), false)
        .await
        .expect("completion catalog");
    assert!(comp.names.iter().any(|n| n == "users"));

    // Table lifecycle: Create -> Preview -> Execute -> Rename -> Drop
    let create_action = TableLifecycleAction::Create {
        design: TableDesignRequest {
            schema_name: Some("main".into()),
            table_name: "temp_notes".into(),
            columns: vec![
                ColumnDesign {
                    name: "id".into(),
                    original_name: None,
                    type_name: "INTEGER".into(),
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                },
                ColumnDesign {
                    name: "body".into(),
                    original_name: None,
                    type_name: "TEXT".into(),
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                },
            ],
            indexes: vec![],
            expected_structure_version: None,
            production_confirmation: None,
        },
    };
    let lc_preview = client
        .metadata()
        .preview_table_lifecycle(dev_conn.id, create_action.clone())
        .await
        .expect("preview create table");
    assert!(!lc_preview.executed);
    assert!(!lc_preview.statements.is_empty());

    let lc_exec = client
        .metadata()
        .execute_table_lifecycle(dev_conn.id, create_action, None)
        .await
        .expect("execute create table");
    assert!(lc_exec.executed);

    client
        .metadata()
        .execute_table_lifecycle(
            dev_conn.id,
            TableLifecycleAction::Drop {
                schema_name: Some("main".into()),
                table_name: "temp_notes".into(),
            },
            None,
        )
        .await
        .expect("drop temp_notes");

    // Schema object (VIEW) template + lifecycle + detail + list + schema DDL export
    let tpl = client
        .metadata()
        .schema_object_template(
            dev_conn.id,
            SchemaObjectKind::View,
            Some("main".into()),
            "v_high_scores".into(),
        )
        .await
        .expect("view template");
    assert!(tpl.to_ascii_uppercase().contains("VIEW"));

    let view_req = SchemaObjectLifecycleRequest {
        kind: SchemaObjectKind::View,
        operation: SchemaObjectOperation::Create,
        schema_name: Some("main".into()),
        name: "v_high_scores".into(),
        ddl: Some("CREATE VIEW main.v_high_scores AS SELECT id, name FROM users WHERE score >= 85".into()),
        production_confirmation: None,
    };
    let view_exec = client
        .metadata()
        .execute_schema_object_lifecycle(dev_conn.id, view_req, None)
        .await
        .expect("create view");
    assert!(view_exec.executed);

    let schema_objs = client
        .metadata()
        .list_schema_objects(
            dev_conn.id,
            Some("main".into()),
            Some(SchemaObjectKind::View),
            None,
        )
        .await
        .expect("list views");
    assert!(schema_objs.iter().any(|o| o.name == "v_high_scores"));

    let view_detail = client
        .metadata()
        .schema_object_detail(
            dev_conn.id,
            SchemaObjectKind::View,
            Some("main".into()),
            "v_high_scores".into(),
        )
        .await
        .expect("view detail");
    assert!(view_detail.source.to_ascii_uppercase().contains("SELECT"));

    let schema_export = client
        .metadata()
        .export_schema_ddl(dev_conn.id, Some("main".into()), Some(vec!["users".into()]))
        .await
        .expect("export schema ddl");
    assert!(schema_export.script.to_ascii_uppercase().contains("USERS"));

    client
        .metadata()
        .invalidate_schema(dev_conn.id, Some("main".into()))
        .await
        .expect("invalidate schema");
    client
        .metadata()
        .invalidate_connection(dev_conn.id)
        .await
        .expect("invalidate connection");

    // ── 5. Table Browse, Inline Edit, Import & Export ────────────────────────
    let table_page = client
        .table_data()
        .browse_table(TableDataRequest {
            connection_id: dev_conn.id,
            schema_name: Some("main".into()),
            table_name: "users".into(),
            page_size: Some(20),
            ..Default::default()
        })
        .await
        .expect("browse table");
    assert_eq!(table_page.rows.len(), 5);
    assert!(table_page.editable);
    let first_locator = table_page.row_locators[0]
        .clone()
        .expect("first row locator");

    let row_cnt = client
        .table_data()
        .count_rows(dev_conn.id, Some("main".into()), "users".into(), Some(15))
        .await
        .expect("count rows");
    assert_eq!(row_cnt, 5);

    let conflict_row = client
        .table_data()
        .fetch_conflict_row(
            dev_conn.id,
            Some("main".into()),
            "users".into(),
            first_locator.clone(),
        )
        .await
        .expect("fetch conflict row")
        .expect("row found");
    assert_eq!(conflict_row.get("name"), Some(&CellValue::from("Alice")));

    // Preview & commit inline insert + update
    let mut new_row = HashMap::new();
    new_row.insert("id".into(), CellValue::Int(6));
    new_row.insert("name".into(), CellValue::from("Frank"));
    new_row.insert("score".into(), CellValue::Int(77));

    let mut upd_vals = HashMap::new();
    upd_vals.insert("score".into(), CellValue::Int(99));

    let change_batch = DataChangeBatch {
        connection_id: dev_conn.id,
        schema_name: Some("main".into()),
        table_name: "users".into(),
        inserts: vec![new_row],
        updates: vec![RowUpdateChange {
            row_locator: first_locator,
            original_values: conflict_row,
            updates: upd_vals,
        }],
        deletes: vec![],
        production_confirmation: None,
        actor: None,
    };
    let preview = client
        .table_data()
        .preview_changes(change_batch.clone())
        .await
        .expect("preview changes");
    assert_eq!(preview.insert_count, 1);
    assert_eq!(preview.update_count, 1);

    let committed = client
        .table_data()
        .commit_changes(change_batch)
        .await
        .expect("commit changes");
    assert_eq!(committed.inserted, 1);
    assert_eq!(committed.updated, 1);

    // Delete the newly inserted row id=6
    let refreshed = client
        .table_data()
        .browse_table(TableDataRequest {
            connection_id: dev_conn.id,
            schema_name: Some("main".into()),
            table_name: "users".into(),
            page_size: Some(20),
            ..Default::default()
        })
        .await
        .expect("browse after commit");
    assert_eq!(refreshed.rows.len(), 6);
    let frank_idx = refreshed
        .rows
        .iter()
        .position(|r| r.first() == Some(&CellValue::Int(6)))
        .expect("Frank row");
    let frank_loc = refreshed.row_locators[frank_idx].clone().unwrap();
    let frank_orig = client
        .table_data()
        .fetch_conflict_row(
            dev_conn.id,
            Some("main".into()),
            "users".into(),
            frank_loc.clone(),
        )
        .await
        .expect("fetch Frank")
        .unwrap();
    let del_commit = client
        .table_data()
        .commit_changes(DataChangeBatch {
            connection_id: dev_conn.id,
            schema_name: Some("main".into()),
            table_name: "users".into(),
            deletes: vec![RowDeleteChange {
                row_locator: frank_loc,
                original_values: frank_orig,
            }],
            ..Default::default()
        })
        .await
        .expect("delete Frank");
    assert_eq!(del_commit.deleted, 1);

    // Table Import preview + execute (CSV) and PROD 409 guard check
    let csv_bytes = b"id,name,score\n10,Grace,91\n11,Heidi,84\n".to_vec();
    let import_preview = client
        .table_data()
        .preview_import_table(ImportRequest {
            connection_id: dev_conn.id,
            schema_name: Some("main".into()),
            table_name: "users".into(),
            format: ImportFormat::Csv,
            conflict_mode: ImportConflictMode::Insert,
            payload: csv_bytes.clone(),
            production_confirmation: None,
            actor: None,
        })
        .await
        .expect("preview import");
    assert!(import_preview.preview_only);
    assert_eq!(import_preview.row_count, 2);

    let import_res = client
        .table_data()
        .import_table(ImportRequest {
            connection_id: dev_conn.id,
            schema_name: Some("main".into()),
            table_name: "users".into(),
            format: ImportFormat::Csv,
            conflict_mode: ImportConflictMode::Insert,
            payload: csv_bytes,
            production_confirmation: None,
            actor: None,
        })
        .await
        .expect("execute import");
    assert_eq!(import_res.rows_imported, 2);

    let prod_import_err = client
        .table_data()
        .import_table(ImportRequest {
            connection_id: prod_conn.id,
            schema_name: Some("main".into()),
            table_name: "prod_items".into(),
            format: ImportFormat::Json,
            conflict_mode: ImportConflictMode::Insert,
            payload: br#"[{"id":1,"label":"alpha"}]"#.to_vec(),
            production_confirmation: None,
            actor: None,
        })
        .await
        .expect_err("prod import without confirmation must return 409");
    assert_eq!(prod_import_err.code, ErrorCode::ProductionConfirmationRequired);

    let prod_import_ok = client
        .table_data()
        .import_table(ImportRequest {
            connection_id: prod_conn.id,
            schema_name: Some("main".into()),
            table_name: "prod_items".into(),
            format: ImportFormat::Json,
            conflict_mode: ImportConflictMode::Insert,
            payload: br#"[{"id":1,"label":"alpha"}]"#.to_vec(),
            production_confirmation: Some("prod-contract".into()),
            actor: None,
        })
        .await
        .expect("confirmed prod import");
    assert_eq!(prod_import_ok.rows_imported, 1);

    let upload_csv = client
        .table_data()
        .upload_import_file(
            dev_conn.id,
            Some("main".into()),
            "users".into(),
            ImportUploadKind::Csv,
            ImportConflictMode::Skip,
            FileSource::Bytes {
                file_name: "extra.csv".into(),
                bytes: b"id,name,score\n12,Ivan,72\n".to_vec(),
            },
        )
        .await
        .expect("upload csv import file");
    assert_eq!(upload_csv.status, "READY");

    let table_export = client
        .table_data()
        .export_table(
            TableExportRequest {
                connection_id: dev_conn.id,
                schema_name: Some("main".into()),
                table_name: "users".into(),
                format: ExportFormat::Json,
                query: TableQuery::default(),
                csv_bom: false,
                max_rows: Some(100),
                production_confirmation: None,
                actor: None,
            },
            ExportTarget::BrowserDownload {
                suggested_name: "users.json".into(),
            },
        )
        .await
        .expect("export table");
    match table_export {
        ExportOutcome::Artifact(art) => {
            let txt = String::from_utf8_lossy(&art.bytes);
            assert!(txt.contains("Grace"));
        }
        other => panic!("expected Artifact export outcome, got {other:?}"),
    }

    // ── 6. Preferences ───────────────────────────────────────────────────────
    let prefs_initial = client.preferences().load().await.expect("load prefs");
    let mut prefs_next = UserPreferences {
        theme: "dark".into(),
        language: "zh-HK".into(),
        sql_page_size: 25_000,
        ..prefs_initial
    };
    prefs_next.explorer_width = 9_000.0;
    let prefs_saved = client
        .preferences()
        .save(prefs_next)
        .await
        .expect("save prefs");
    assert_eq!(prefs_saved.theme, "dark");
    assert_eq!(prefs_saved.language, "zh-TW");
    assert_eq!(prefs_saved.sql_page_size, 10_000);
    assert!((prefs_saved.explorer_width - 640.0).abs() < f32::EPSILON);

    let prefs_reloaded = client.preferences().load().await.expect("reload prefs");
    assert_eq!(prefs_reloaded.theme, "dark");
    assert_eq!(prefs_reloaded.language, "zh-TW");

    // ── 7. Admin (Audit, MCP, Config Archive, RBAC, PAT) ─────────────────────
    let audit_logs = client
        .admin()
        .query_audit_logs(AuditLogQuery {
            limit: Some(20),
            ..Default::default()
        })
        .await
        .expect("query audit logs");
    assert!(!audit_logs.is_empty());
    let first_audit = client
        .admin()
        .get_audit_entry(audit_logs[0].id)
        .await
        .expect("get audit entry");
    assert_eq!(first_audit.id, audit_logs[0].id);
    let _detail_resp = client
        .admin()
        .get_audit_detail(audit_logs[0].id)
        .await
        .expect("get audit detail");
    let facets = client.admin().audit_facets().await.expect("audit facets");
    assert!(!facets.actions.is_empty());
    let chain = client
        .admin()
        .verify_audit_chain(None)
        .await
        .expect("verify audit chain");
    assert_eq!(chain.status, AuditChainStatus::Valid);
    let csv_audit = client
        .admin()
        .export_audit_csv(AuditLogQuery::default())
        .await
        .expect("export audit csv");
    assert!(csv_audit.row_count > 0);
    assert!(!csv_audit.csv_bytes.is_empty());
    let _alert_status = client
        .admin()
        .audit_alert_status()
        .await
        .expect("audit alert status");
    client
        .admin()
        .test_audit_alert()
        .await
        .expect("test audit alert");

    // MCP Config & Agent lifecycle
    let mcp_cfg = client.admin().mcp_config().await.expect("mcp config");
    assert_eq!(mcp_cfg.endpoint_path, "/mcp");
    let mcp_toggled = client
        .admin()
        .set_mcp_status(!mcp_cfg.enabled)
        .await
        .expect("toggle mcp");
    assert_eq!(mcp_toggled.enabled, !mcp_cfg.enabled);
    let _mcp_restored = client
        .admin()
        .set_mcp_status(mcp_cfg.enabled)
        .await
        .expect("restore mcp");
    let created_agent = client
        .admin()
        .create_mcp_agent(McpAgentUpsertRequest {
            agent_id: Some("contract-agent".into()),
            enabled: Some(true),
            grants: vec![McpAgentGrantInput {
                connection_id: dev_conn.id,
                access_level: McpAccessLevel::ReadOnly,
            }],
            allow_production: false,
            allow_connection_management: false,
        })
        .await
        .expect("create mcp agent");
    assert!(created_agent.credential.starts_with("contract-agent."));
    let updated_agent = client
        .admin()
        .update_mcp_agent(
            created_agent.agent.id,
            McpAgentUpsertRequest {
                agent_id: None,
                enabled: Some(false),
                grants: vec![McpAgentGrantInput {
                    connection_id: dev_conn.id,
                    access_level: McpAccessLevel::ReadOnly,
                }],
                allow_production: false,
                allow_connection_management: false,
            },
        )
        .await
        .expect("update mcp agent");
    assert!(!updated_agent.enabled);
    let rotated = client
        .admin()
        .rotate_mcp_agent_key(created_agent.agent.id)
        .await
        .expect("rotate mcp agent");
    assert_ne!(rotated.credential, created_agent.credential);
    client
        .admin()
        .delete_mcp_agent(created_agent.agent.id)
        .await
        .expect("delete mcp agent");

    // Config archive export & import (skip strategy)
    let archive = client
        .admin()
        .export_config_archive(
            "ArchivePass#2026!".into(),
            ConfigArchiveExportOptions {
                connection_ids: Some(vec![dev_conn.id]),
                include_mcp: true,
                actor: None,
            },
        )
        .await
        .expect("export config archive");
    let import_sum = client
        .admin()
        .import_config_archive(
            archive,
            "ArchivePass#2026!".into(),
            ConfigArchiveImportOptions {
                conflict_strategy: ConfigArchiveConflictStrategy::Skip,
                include_mcp: false,
                actor: None,
            },
        )
        .await
        .expect("import config archive");
    assert_eq!(import_sum.skipped, 1);

    // RBAC Users, Groups, Templates, Policies, Permissions, PATs
    let new_user = client
        .admin()
        .create_user(UserInput {
            username: "contract_op".into(),
            display_name: "Contract Operator".into(),
            role: "OPERATOR".into(),
            enabled: true,
            password: Some("OpPass#2026!!".into()),
        })
        .await
        .expect("create user");
    let users = client.admin().list_users().await.expect("list users");
    assert!(users.iter().any(|u| u.id == new_user.id));
    let _updated_user = client
        .admin()
        .update_user(
            new_user.id,
            UserInput {
                username: "contract_op".into(),
                display_name: "Contract Operator V2".into(),
                role: "OPERATOR".into(),
                enabled: true,
                password: None,
            },
        )
        .await
        .expect("update user");

    let new_group = client
        .admin()
        .create_group(GroupInput {
            name: "contract-devs".into(),
            description: Some("Dev team".into()),
            member_user_ids: vec![new_user.id],
        })
        .await
        .expect("create group");
    let groups = client.admin().list_groups().await.expect("list groups");
    assert!(groups.iter().any(|g| g.group.id == new_group.group.id));
    let _updated_group = client
        .admin()
        .update_group(
            new_group.group.id,
            GroupInput {
                name: "contract-devs-v2".into(),
                description: None,
                member_user_ids: vec![],
            },
        )
        .await
        .expect("update group");

    let templates = client
        .admin()
        .access_templates()
        .await
        .expect("access templates");
    assert!(!templates.is_empty());

    let policy = client
        .admin()
        .get_connection_policy(dev_conn.id)
        .await
        .expect("get policy");
    let saved_policy = client
        .admin()
        .save_connection_policy(
            dev_conn.id,
            AccessPolicy {
                access_mode: policy.access_mode,
                owner_user_id: policy.owner_user_id,
                grants: policy.grants,
            },
        )
        .await
        .expect("save policy");
    assert_eq!(saved_policy.connection_id, dev_conn.id);

    let my_perms = client
        .admin()
        .my_permissions(vec![dev_conn.id, prod_conn.id])
        .await
        .expect("my permissions");
    assert!(
        my_perms
            .get(&dev_conn.id)
            .is_some_and(|p| p.contains(&ConnectionPermission::Query))
    );

    let pat = client
        .admin()
        .create_my_token(CreateTokenRequest {
            name: "contract-pat".into(),
            connection_ids: vec![],
            expires_at: None,
            expires_in_days: Some(7),
            connection_scope: Some("ALL".into()),
        })
        .await
        .expect("create pat");
    assert!(pat.plaintext.starts_with("zql_pat_"));
    let my_tokens = client.admin().list_my_tokens().await.expect("list my tokens");
    assert!(my_tokens.iter().any(|t| t.token.id == pat.token.id));
    let tok_conns = client
        .admin()
        .list_token_connections()
        .await
        .expect("token connections");
    assert!(!tok_conns.is_empty());
    let scoped_tok = client
        .admin()
        .update_token_scope(
            pat.token.id.clone(),
            TokenScopeUpdateRequest {
                connection_scope: "SELECTED".into(),
                connection_ids: Some(vec![dev_conn.id]),
            },
        )
        .await
        .expect("update token scope");
    assert_eq!(scoped_tok.token.connection_scope, "SELECTED");
    let admin_tokens = client
        .admin()
        .list_admin_tokens()
        .await
        .expect("list admin tokens");
    assert!(admin_tokens.iter().any(|t| t.token.id == pat.token.id));
    client
        .admin()
        .revoke_my_token(pat.token.id)
        .await
        .expect("revoke pat");

    client
        .admin()
        .delete_group(new_group.group.id)
        .await
        .expect("delete group");
    client
        .admin()
        .delete_user(new_user.id)
        .await
        .expect("delete user");

    // ── 8. Ops (Tools, Cron, Storage, Backups, Restore, Scheduled, Diff, Snapshots, Search, Transfer, Migration, Sessions) ──
    let _tools = client.ops().native_tools().await.expect("native tools");
    let cron = client
        .ops()
        .preview_cron("0 3 * * *".into(), Some("UTC".into()), 3)
        .await
        .expect("preview cron");
    assert_eq!(cron.next_runs.len(), 3);

    // Storage profiles CRUD (tests nfsGroups Vec<u32> -> Option<String> wire adapter)
    let created_sp = client
        .ops()
        .create_storage_profile(StorageProfileRequest {
            name: "contract-sftp".into(),
            storage_type: "SFTP".into(),
            host: "127.0.0.1".into(),
            port: Some(22),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            password: Some("demo-secret".into()),
            enabled: true,
            ..Default::default()
        })
        .await
        .expect("create storage profile");
    let fetched_sp = client
        .ops()
        .get_storage_profile(created_sp.id)
        .await
        .expect("get storage profile");
    assert_eq!(fetched_sp.name, "contract-sftp");
    let sps = client
        .ops()
        .list_storage_profiles()
        .await
        .expect("list storage profiles");
    assert_eq!(sps.len(), 1);
    client
        .ops()
        .delete_storage_profile(created_sp.id)
        .await
        .expect("delete storage profile");

    // Backup task CRUD (including retention_days) + run + history + verify + download + prune + delete
    let backup_task = client
        .ops()
        .create_backup_task(BackupTaskRequest {
            name: "dev-sql-backup".into(),
            connection_id: dev_conn.id,
            scope: "FULL".into(),
            backup_method: "SQL".into(),
            retention_count: Some(2),
            retention_days: Some(30),
            enabled: true,
            ..Default::default()
        })
        .await
        .expect("create backup task");
    assert_eq!(backup_task.retention_days, Some(30));
    let backup_task = client
        .ops()
        .update_backup_task(
            backup_task.id,
            BackupTaskRequest {
                name: "dev-sql-backup".into(),
                connection_id: dev_conn.id,
                scope: "FULL".into(),
                backup_method: "SQL".into(),
                retention_count: Some(2),
                retention_days: Some(14),
                enabled: true,
                ..Default::default()
            },
        )
        .await
        .expect("update backup task retention_days");
    assert_eq!(backup_task.retention_days, Some(14));
    let backup_tasks = client
        .ops()
        .list_backup_tasks(Some(dev_conn.id))
        .await
        .expect("list backup tasks");
    assert_eq!(backup_tasks.len(), 1);
    let toggled_bk = client
        .ops()
        .toggle_backup_task(backup_task.id, false)
        .await
        .expect("toggle backup task");
    assert!(!toggled_bk.enabled);

    let bk_exec = client
        .ops()
        .run_backup_task(backup_task.id)
        .await
        .expect("run backup task");
    let mut bk_done_id = bk_exec.id;
    for _ in 0..40 {
        let hist = client
            .ops()
            .list_backup_history(Some(backup_task.id), 10)
            .await
            .expect("poll backup history");
        if let Some(row) = hist.into_iter().find(|r| r.id == bk_exec.id)
            && matches!(row.status.as_str(), "SUCCESS" | "FAILED" | "CANCELLED")
        {
            assert_eq!(row.status, "SUCCESS");
            bk_done_id = row.id;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let verified_bk = client
        .ops()
        .verify_backup(bk_done_id)
        .await
        .expect("verify backup");
    assert!(verified_bk.valid);
    let downloaded_bk = client
        .ops()
        .download_backup(bk_done_id)
        .await
        .expect("download backup");
    assert!(!downloaded_bk.bytes.is_empty());

    let pruned_count = client
        .ops()
        .prune_backup_task(backup_task.id)
        .await
        .expect("prune backup task");
    assert_eq!(pruned_count, 0);

    // Restore: upload -> preflight -> start -> list -> get
    let restore_upload = client
        .ops()
        .upload_restore_file(
            FileSource::Bytes {
                file_name: "restore_demo.sql".into(),
                bytes: b"CREATE TABLE restored_items (id INTEGER PRIMARY KEY, title TEXT);\nINSERT INTO restored_items (id, title) VALUES (1, 'Restored');".to_vec(),
            },
            Some("sqlite".into()),
        )
        .await
        .expect("upload restore file");
    let preflight = client
        .ops()
        .preflight_restore(RestorePreflightRequest {
            source_kind: "UPLOAD".into(),
            source_id: restore_upload.id,
            target_connection_id: target_conn.id,
            source_db_type: Some("sqlite".into()),
            file_format: Some("SQL".into()),
            namespace_mapping: None,
            conflict_mode: Some(RestoreConflictMode::Safe),
        })
        .await
        .expect("preflight restore");
    assert!(preflight.valid);

    let restore_job = client
        .ops()
        .start_restore(
            RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: restore_upload.id,
                source_name: restore_upload.original_name.clone(),
                source_file_path: String::new(),
                target_connection_id: target_conn.id,
                conflict_mode: "SAFE".into(),
                namespace_mapping: None,
                production_confirmation: None,
                actor: None,
            },
            None,
            false,
        )
        .await
        .expect("start restore");
    for _ in 0..40 {
        let cur = client
            .ops()
            .get_restore_job(restore_job.id)
            .await
            .expect("poll restore job");
        if matches!(cur.status.as_str(), "SUCCESS" | "FAILED" | "CANCELLED") {
            assert_eq!(cur.status, "SUCCESS");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let restore_jobs = client
        .ops()
        .list_restore_jobs(10)
        .await
        .expect("list restore jobs");
    assert!(restore_jobs.iter().any(|j| j.id == restore_job.id));

    client
        .ops()
        .delete_backup_history(bk_done_id)
        .await
        .expect("delete backup history");
    client
        .ops()
        .delete_backup_task(backup_task.id)
        .await
        .expect("delete backup task");

    // Scheduled Queries CRUD + run + runs + download
    let sq = client
        .ops()
        .create_scheduled_query(ScheduledQueryCreateRequest {
            connection_id: dev_conn.id,
            name: "daily-users".into(),
            sql_text: "SELECT id, name FROM users ORDER BY id".into(),
            export_format: ExportFormat::Csv,
            cron: "0 2 * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: false,
            production_confirmation: None,
            actor: None,
        })
        .await
        .expect("create scheduled query");
    let sqs = client
        .ops()
        .list_scheduled_queries(Some(dev_conn.id))
        .await
        .expect("list scheduled queries");
    assert_eq!(sqs.len(), 1);
    let sq_run = client
        .ops()
        .run_scheduled_query(sq.id, None)
        .await
        .expect("run scheduled query");
    assert_eq!(sq_run.status, "SUCCESS");
    let sq_runs = client
        .ops()
        .list_scheduled_query_runs(Some(dev_conn.id), Some(sq.id), 10)
        .await
        .expect("list sq runs");
    assert_eq!(sq_runs.len(), 1);
    let sq_dl = client
        .ops()
        .download_scheduled_query_run(sq_run.id)
        .await
        .expect("download sq run");
    assert!(String::from_utf8_lossy(&sq_dl.bytes).contains("Alice"));
    client
        .ops()
        .delete_scheduled_query(sq.id)
        .await
        .expect("delete sq");

    // Schema Diff, Snapshots, Drift, Targets, Data Search, Data Transfer, Data Diff
    let schema_diff = client
        .ops()
        .compare_schema_diff(
            SchemaDiffRequest {
                source_connection_id: dev_conn.id,
                source_schema: Some("main".into()),
                target_connection_id: target_conn.id,
                target_schema: Some("main".into()),
                actor: None,
            },
            SchemaDiffOptions::default(),
        )
        .await
        .expect("schema diff");
    assert!(schema_diff.added_tables >= 1);

    let snap = client
        .ops()
        .capture_schema_snapshot(dev_conn.id, "main".into(), Some("v1".into()))
        .await
        .expect("capture snapshot");
    assert!(!snap.result.deduplicated);
    let snaps = client
        .ops()
        .list_schema_snapshots(dev_conn.id, Some("main".into()), 10)
        .await
        .expect("list snapshots");
    assert_eq!(snaps.len(), 1);
    let drift = client
        .ops()
        .check_schema_drift(dev_conn.id, snap.result.snapshot.id, None)
        .await
        .expect("check drift");
    assert_eq!(drift.baseline_id, snap.result.snapshot.id);
    let target_cfg = client
        .ops()
        .save_snapshot_target(SnapshotTargetSaveRequest {
            connection_id: dev_conn.id,
            schema_name: "main".into(),
            cron: "0 4 * * *".into(),
            schedule_zone: "UTC".into(),
            enabled: false,
            keep_snapshots: 10,
        })
        .await
        .expect("save snapshot target");
    assert_eq!(
        client
            .ops()
            .list_snapshot_targets(dev_conn.id)
            .await
            .expect("list snapshot targets")
            .len(),
        1
    );
    client
        .ops()
        .delete_snapshot_target(target_cfg.id)
        .await
        .expect("delete snapshot target");
    client
        .ops()
        .delete_schema_snapshot(snap.result.snapshot.id)
        .await
        .expect("delete snapshot");

    let search_res = client
        .ops()
        .search_data(
            DataSearchRequest {
                connection_id: dev_conn.id,
                schema_name: Some("main".into()),
                keyword: "Alice".into(),
                max_tables: Some(10),
                max_rows_per_table: Some(10),
                time_budget_secs: Some(10),
                production_confirmation: None,
                actor: None,
            },
            false,
        )
        .await
        .expect("search data");
    assert!(!search_res.hits.is_empty());

    // Create matching table on target_conn for Data Transfer & Data Diff
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: target_conn.id,
            sql: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, score INTEGER)"
                .into(),
            ..Default::default()
        })
        .await
        .expect("create target users");
    let transfer = client
        .ops()
        .execute_data_transfer(DataTransferRequest {
            source_connection_id: dev_conn.id,
            source_schema: Some("main".into()),
            source_table: Some("users".into()),
            source_sql: None,
            target_connection_id: target_conn.id,
            target_schema: Some("main".into()),
            target_table: "users".into(),
            conflict_mode: ImportConflictMode::Upsert,
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: None,
        })
        .await
        .expect("execute data transfer");
    assert!(transfer.rows_transferred >= 5);

    let data_diff = client
        .ops()
        .compare_data_diff(DataDiffRequest {
            source_connection_id: dev_conn.id,
            source_schema: Some("main".into()),
            source_table: "users".into(),
            target_connection_id: target_conn.id,
            target_schema: Some("main".into()),
            target_table: "users".into(),
            include_delete: false,
            max_rows: Some(100),
            actor: None,
        })
        .await
        .expect("compare data diff");
    assert_eq!(data_diff.modified_count, 0);
    assert!(data_diff.identical_count >= 5);

    // Migration: dialects -> assess -> direct migration -> jobs -> items -> verify -> report
    let dialects = client
        .ops()
        .migration_dialects()
        .await
        .expect("migration dialects");
    assert!(!dialects.is_empty());

    let mig_target_conn = client
        .connections()
        .create(sqlite_conn_req(
            "mig-target",
            harness.sqlite_url("mig_target"),
            Environment::Dev,
            false,
        ))
        .await
        .expect("create mig target");

    let assessment = client
        .ops()
        .assess_migration(MigrationAssessRequest {
            source_connection_id: Some(dev_conn.id),
            source_artifact_id: None,
            source_schema: Some("main".into()),
            target_connection_id: Some(mig_target_conn.id),
            target_db_type: Some(DbType::Sqlite),
            target_schema: Some("main".into()),
            tables: vec!["users".into()],
            options: MigrationOptions::default(),
        })
        .await
        .expect("assess migration");
    assert!(assessment.ready);

    let mig_run = client
        .ops()
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: dev_conn.id,
            source_schema: Some("main".into()),
            target_connection_id: mig_target_conn.id,
            target_schema: Some("main".into()),
            tables: vec!["users".into()],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions::default(),
            actor: String::new(),
        })
        .await
        .expect("start direct migration");
    assert_eq!(mig_run.job.status, "COMPLETED");

    let mig_jobs = client
        .ops()
        .list_migration_jobs(10)
        .await
        .expect("list mig jobs");
    assert!(mig_jobs.iter().any(|j| j.id == mig_run.job.id));
    let fetched_mig = client
        .ops()
        .get_migration_job(mig_run.job.id)
        .await
        .expect("get mig job");
    assert_eq!(fetched_mig.id, mig_run.job.id);
    let mig_items = client
        .ops()
        .list_migration_items(mig_run.job.id)
        .await
        .expect("list mig items");
    assert!(!mig_items.is_empty());
    let mig_verify = client
        .ops()
        .verify_migration_job(mig_run.job.id, VerificationLevel::L1Count)
        .await
        .expect("verify mig job");
    assert!(mig_verify.passed);
    let mig_md = client
        .ops()
        .migration_report_markdown(mig_run.job.id)
        .await
        .expect("mig report md");
    assert!(!mig_md.trim().is_empty());

    // Migration artifact export -> download -> upload_migration_artifact -> delete
    let export_mig = client
        .ops()
        .start_export_artifact(zql_core::ExportArtifactRequest {
            source_connection_id: dev_conn.id,
            source_schema: Some("main".into()),
            tables: vec!["users".into()],
            artifact_name: Some("contract-export.zqlpkg".into()),
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: String::new(),
        })
        .await
        .expect("export migration artifact");
    let exported_art = export_mig.artifact.expect("exported artifact");
    let downloaded_pkg = client
        .ops()
        .download_migration_artifact(exported_art.id)
        .await
        .expect("download migration artifact");
    assert!(!downloaded_pkg.bytes.is_empty());
    let uploaded_pkg = client
        .ops()
        .upload_migration_artifact(FileSource::Bytes {
            file_name: "reupload-contract.zqlpkg".into(),
            bytes: downloaded_pkg.bytes,
        })
        .await
        .expect("upload migration artifact");
    assert_eq!(uploaded_pkg.name, "reupload-contract.zqlpkg");
    client
        .ops()
        .delete_migration_artifact(uploaded_pkg.id)
        .await
        .expect("delete uploaded artifact");
    client
        .ops()
        .delete_migration_artifact(exported_art.id)
        .await
        .expect("delete exported artifact");

    // Sessions (SQLite returns supported=false cleanly)
    let sessions = client
        .ops()
        .inspect_sessions(dev_conn.id)
        .await
        .expect("inspect sessions");
    assert!(!sessions.page.supported);

    // ── 9. Real-time SSE Event Stream + Operation Cancel ─────────────────────
    let mut ev_stream = client
        .events()
        .subscribe_operations(None)
        .await
        .expect("subscribe operations SSE");

    // Server sends initial snapshot immediately
    let first_ev = tokio::time::timeout(Duration::from_secs(5), ev_stream.next())
        .await
        .expect("initial SSE timeout")
        .expect("initial SSE item");
    assert!(matches!(first_ev, BackendEvent::OperationsChanged(_)));

    // Register a synthetic operation in coordinator and verify SSE delivers it + HTTP cancel works
    let op_guard = harness
        .services
        .ops
        .coordinator
        .register_guarded(
            "contract-op:1",
            OperationKind::SqlFile,
            Some(dev_conn.id),
            "Contract SSE probe",
            10,
        )
        .await
        .expect("register op");

    let live_ev = tokio::time::timeout(Duration::from_secs(5), ev_stream.next())
        .await
        .expect("live SSE timeout")
        .expect("live SSE item");
    match live_ev {
        BackendEvent::OperationsChanged(snap) => {
            assert!(snap.items.iter().any(|it| it.id == "contract-op:1"));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    assert!(
        client
            .connections()
            .has_active_tasks(dev_conn.id)
            .await
            .expect("has active tasks during op")
    );
    let cancelled = client
        .ops()
        .cancel_operation("contract-op:1".into())
        .await
        .expect("cancel op via HTTP");
    assert!(cancelled);
    assert!(op_guard.cancel_token().is_cancelled());
    op_guard.finish();
    drop(ev_stream);

    // Clean up connections & evict pools
    client
        .connections()
        .evict_pool(mig_target_conn.id)
        .await
        .expect("evict pool");
    client
        .connections()
        .delete(mig_target_conn.id)
        .await
        .expect("delete mig target");

    // ── 10. Logout clears CSRF & invalidates session ─────────────────────────
    client.auth().logout().await.expect("logout");
    assert!(client.csrf_token().is_none());
    let after_logout = client.auth().status().await.expect("status after logout");
    assert!(!after_logout.authenticated);

    harness.server.shutdown().await;
}

#[tokio::test]
async fn http_client_review_track_2a_regressions() {
    let harness = TestHarness::start().await;
    let client = &harness.client;

    // ── 1. [H-03] Global 401 listener (fires on 401, ignores /api/auth/login & /logout) ──
    let expired_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = expired_hits.clone();
    client.set_on_auth_expired(Some(Arc::new(move || {
        hits_clone.fetch_add(1, Ordering::SeqCst);
    })));

    // Wrong password on /api/auth/login must NOT fire on_auth_expired
    let bad_login = client
        .auth()
        .login("contract_admin".into(), "BadPass#999!".into())
        .await
        .expect_err("wrong password must fail with 401");
    assert_eq!(bad_login.status, 401);
    assert_eq!(expired_hits.load(Ordering::SeqCst), 0);

    // Unauthenticated call to business API returns 401, clears stale CSRF, and fires listener
    client.set_csrf_token(Some("stale-csrf-token".into()));
    let unauth_err = client
        .connections()
        .list()
        .await
        .expect_err("unauthenticated list must fail with 401");
    assert_eq!(unauth_err.status, 401);
    assert_eq!(expired_hits.load(Ordering::SeqCst), 1);
    assert!(client.csrf_token().is_none());

    // Admin login populates CSRF + admin role cache
    client
        .auth()
        .login("contract_admin".into(), "AdminPass#2026!".into())
        .await
        .expect("admin login");

    let dev_conn = client
        .connections()
        .create(sqlite_conn_req(
            "dev-track2a",
            harness.sqlite_url("dev_track2a"),
            Environment::Dev,
            false,
        ))
        .await
        .expect("create dev conn");
    let prod_conn = client
        .connections()
        .create(sqlite_conn_req(
            "prod-track2a",
            harness.sqlite_url("prod_track2a"),
            Environment::Prod,
            false,
        ))
        .await
        .expect("create prod conn");

    // ── 2. [M-05] Accurate metadataChanged on execute_script & execute_in_transaction ──
    let ddl_script = client
        .sql()
        .execute_script(SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT);\nINSERT INTO items VALUES (1, 'one'), (2, 'two'), (3, 'three');".into(),
            ..Default::default()
        })
        .await
        .expect("DDL script");
    assert_eq!(ddl_script.status, "SUCCESS");
    assert!(ddl_script.metadata_changed);

    let select_script = client
        .sql()
        .execute_script(SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "SELECT id, label FROM items ORDER BY id; SELECT COUNT(*) FROM items;".into(),
            ..Default::default()
        })
        .await
        .expect("pure SELECT script");
    assert_eq!(select_script.status, "SUCCESS");
    assert!(
        !select_script.metadata_changed,
        "pure SELECT script must report metadata_changed=false"
    );

    let tx = client
        .sql()
        .begin_transaction(dev_conn.id, None, None)
        .await
        .expect("begin tx");
    let tx_select = client
        .sql()
        .execute_in_transaction(
            tx.id.clone(),
            SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "SELECT COUNT(*) FROM items".into(),
                ..Default::default()
            },
        )
        .await
        .expect("tx select");
    assert_eq!(tx_select.status, "SUCCESS");
    assert!(
        !tx_select.metadata_changed,
        "pure SELECT in transaction must report metadata_changed=false"
    );
    let tx_dml = client
        .sql()
        .execute_in_transaction(
            tx.id.clone(),
            SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "INSERT INTO items (id, label) VALUES (4, 'four')".into(),
                ..Default::default()
            },
        )
        .await
        .expect("tx dml");
    assert_eq!(tx_dml.status, "SUCCESS");
    assert!(
        !tx_dml.metadata_changed,
        "DML in manual transaction must report metadata_changed=false"
    );
    client
        .sql()
        .rollback_transaction(tx.id)
        .await
        .expect("rollback tx");

    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "CREATE TABLE items_extra (id INTEGER PRIMARY KEY)".into(),
            ..Default::default()
        })
        .await
        .expect("create second table");

    // ── 3. [H-11] & [L-02] export_query_cancellable + export_table row_count ──
    let q_export = client
        .sql()
        .export_query_cancellable(
            QueryExportRequest {
                connection_id: dev_conn.id,
                schema_name: None,
                sql: "SELECT id, label FROM items ORDER BY id".into(),
                format: ExportFormat::Csv,
                target_table: None,
                csv_bom: false,
                max_rows: Some(100),
                production_confirmation: None,
                actor: None,
            },
            None,
            ExportTarget::BrowserDownload {
                suggested_name: "items.csv".into(),
            },
            Some("track2a-export-exec-1".into()),
        )
        .await
        .expect("cancellable query export");
    match q_export {
        ExportOutcome::Artifact(art) => {
            assert_eq!(art.row_count, 3, "x-export-row-count must populate row_count");
        }
        other => panic!("expected Artifact, got {other:?}"),
    }

    let t_export = client
        .table_data()
        .export_table(
            TableExportRequest {
                connection_id: dev_conn.id,
                schema_name: Some("main".into()),
                table_name: "items".into(),
                format: ExportFormat::Csv,
                query: TableQuery::default(),
                csv_bom: false,
                max_rows: Some(100),
                production_confirmation: None,
                actor: None,
            },
            ExportTarget::BrowserDownload {
                suggested_name: "table_items.csv".into(),
            },
        )
        .await
        .expect("table export");
    match t_export {
        ExportOutcome::Artifact(art) => {
            assert_eq!(art.row_count, 3, "table export must populate row_count");
        }
        other => panic!("expected Artifact, got {other:?}"),
    }

    // ── 4. [M-06] objects_page objectType pushdown & backup history across deleted tasks ──
    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "CREATE VIEW v_items AS SELECT id, label FROM items".into(),
            ..Default::default()
        })
        .await
        .expect("create view");
    client
        .metadata()
        .invalidate_connection(dev_conn.id)
        .await
        .expect("invalidate metadata");

    let view_page = client
        .metadata()
        .objects_page(
            dev_conn.id,
            ObjectPageQuery {
                schema_name: Some("main".into()),
                object_type: Some("VIEW".into()),
                keyword: None,
                page: 0,
                page_size: 10,
            },
        )
        .await
        .expect("objects_page VIEW");
    assert_eq!(view_page.total, 1);
    assert_eq!(view_page.items.len(), 1);
    assert_eq!(view_page.items[0].name, "v_items");

    let table_page = client
        .metadata()
        .objects_page(
            dev_conn.id,
            ObjectPageQuery {
                schema_name: Some("main".into()),
                object_type: Some("TABLE".into()),
                keyword: None,
                page: 0,
                page_size: 10,
            },
        )
        .await
        .expect("objects_page TABLE");
    assert!(table_page.total >= 2);
    assert!(
        table_page
            .items
            .iter()
            .all(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
    );

    let backup_task = client
        .ops()
        .create_backup_task(BackupTaskRequest {
            name: "ephemeral-backup".into(),
            connection_id: dev_conn.id,
            scope: "FULL".into(),
            backup_method: "SQL".into(),
            retention_count: Some(3),
            enabled: false,
            ..Default::default()
        })
        .await
        .expect("create backup task");
    let backup_run = client
        .ops()
        .run_backup_task(backup_task.id)
        .await
        .expect("run backup task");
    for _ in 0..40 {
        let rows = client
            .ops()
            .list_backup_history(Some(backup_task.id), 10)
            .await
            .expect("poll backup history");
        if rows
            .iter()
            .any(|r| r.id == backup_run.id && matches!(r.status.as_str(), "SUCCESS" | "FAILED"))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let all_backup_history = client
        .ops()
        .list_backup_history(None, 50)
        .await
        .expect("global backup history via GET /api/backups/history");
    assert!(
        all_backup_history.iter().any(|r| r.id == backup_run.id),
        "list_backup_history(None, limit) must return history directly from /api/backups/history"
    );
    client
        .ops()
        .delete_backup_task(backup_task.id)
        .await
        .expect("delete backup task");

    // ── 5. [M-04] list_history status/actor/offset pushdown & zero 403 spam for non-admin ──
    let _ = client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "SELECT * FROM table_that_does_not_exist_track2a".into(),
            ..Default::default()
        })
        .await
        .expect_err("expected failing query");

    let failed_history = client
        .sql()
        .list_history(SqlHistoryQuery {
            connection_id: Some(dev_conn.id),
            status: Some("FAILED".into()),
            actor: Some("contract_admin".into()),
            limit: Some(20),
            ..Default::default()
        })
        .await
        .expect("filtered failed history");
    assert!(!failed_history.is_empty());
    assert!(
        failed_history
            .iter()
            .all(|h| h.status.eq_ignore_ascii_case("FAILED") && h.actor == "contract_admin")
    );

    // Create a non-admin user with Query permission and verify list_history/history_stats
    // never probe scope=all (zero new AUTHORIZATION_DENIED audit entries).
    let viewer = client
        .admin()
        .create_user(UserInput {
            username: "history_viewer".into(),
            display_name: "History Viewer".into(),
            password: Some("ViewerPass#2026!".into()),
            role: "OPERATOR".into(),
            enabled: true,
        })
        .await
        .expect("create viewer user");
    client
        .admin()
        .save_connection_policy(
            dev_conn.id,
            AccessPolicy {
                access_mode: "RESTRICTED".into(),
                owner_user_id: None,
                grants: vec![zql_core::Grant {
                    grantee_type: "USER".into(),
                    grantee_id: viewer.id,
                    permissions: vec![ConnectionPermission::Query],
                }],
            },
        )
        .await
        .expect("grant viewer query");

    let viewer_client = HttpWorkbenchClient::with_base_url(harness.server.base_url());
    viewer_client
        .auth()
        .login("history_viewer".into(), "ViewerPass#2026!".into())
        .await
        .expect("viewer login");
    viewer_client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "SELECT id FROM items LIMIT 1".into(),
            ..Default::default()
        })
        .await
        .expect("viewer query");

    let denied_before = client
        .admin()
        .query_audit_logs(AuditLogQuery {
            action: Some("AUTHORIZATION_DENIED".into()),
            actor: Some("history_viewer".into()),
            limit: Some(100),
            ..Default::default()
        })
        .await
        .expect("audit before")
        .len();

    let viewer_hist = viewer_client
        .sql()
        .list_history(SqlHistoryQuery {
            connection_id: Some(dev_conn.id),
            limit: Some(20),
            ..Default::default()
        })
        .await
        .expect("viewer single-conn history");
    assert!(!viewer_hist.is_empty());
    assert!(viewer_hist.iter().all(|h| h.actor == "history_viewer"));

    let viewer_all_hist = viewer_client
        .sql()
        .list_history(SqlHistoryQuery {
            connection_id: None,
            limit: Some(20),
            ..Default::default()
        })
        .await
        .expect("viewer multi-conn history");
    assert!(!viewer_all_hist.is_empty());

    let viewer_stats = viewer_client
        .sql()
        .history_stats(Some(dev_conn.id))
        .await
        .expect("viewer history stats");
    assert!(viewer_stats.total_count >= 1);

    let denied_after = client
        .admin()
        .query_audit_logs(AuditLogQuery {
            action: Some("AUTHORIZATION_DENIED".into()),
            actor: Some("history_viewer".into()),
            limit: Some(100),
            ..Default::default()
        })
        .await
        .expect("audit after")
        .len();
    assert_eq!(
        denied_before, denied_after,
        "non-admin history calls must not probe scope=all and generate 403 audit logs"
    );

    // ── 6. [H-06] Optimistic lock *_checked & trigger targetTable passthrough ──
    let items_detail = client
        .metadata()
        .object_detail(dev_conn.id, Some("main".into()), "items".into())
        .await
        .expect("items detail");
    let stale_table_err = client
        .metadata()
        .preview_table_lifecycle_checked(
            dev_conn.id,
            TableLifecycleAction::Rename {
                schema_name: Some("main".into()),
                table_name: "items".into(),
                new_table_name: "items_renamed".into(),
            },
            Some("definitely-stale-version".into()),
        )
        .await
        .expect_err("stale structureVersion must return 409 StaleTableDesign");
    assert_eq!(stale_table_err.status, 409);
    assert_eq!(stale_table_err.code, ErrorCode::StaleTableDesign);

    let fresh_table_preview = client
        .metadata()
        .preview_table_lifecycle_checked(
            dev_conn.id,
            TableLifecycleAction::Rename {
                schema_name: Some("main".into()),
                table_name: "items".into(),
                new_table_name: "items_renamed".into(),
            },
            Some(items_detail.structure_version.clone()),
        )
        .await
        .expect("fresh structureVersion rename preview");
    assert!(!fresh_table_preview.statements.is_empty());

    client
        .sql()
        .execute(SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: "CREATE TRIGGER trg_items_ins AFTER INSERT ON items BEGIN SELECT 1; END".into(),
            ..Default::default()
        })
        .await
        .expect("create trigger");
    let stale_trigger_err = client
        .metadata()
        .preview_schema_object_lifecycle_checked(
            dev_conn.id,
            SchemaObjectLifecycleRequest {
                kind: SchemaObjectKind::Trigger,
                operation: SchemaObjectOperation::Drop,
                schema_name: Some("main".into()),
                name: "trg_items_ins".into(),
                ddl: None,
                production_confirmation: None,
            },
            Some("items".into()),
            Some("stale-trigger-version".into()),
        )
        .await
        .expect_err("stale trigger structureVersion must return 409 StaleTableDesign");
    assert_eq!(stale_trigger_err.status, 409);
    assert_eq!(stale_trigger_err.code, ErrorCode::StaleTableDesign);

    let trigger_drop_preview = client
        .metadata()
        .preview_schema_object_lifecycle(
            dev_conn.id,
            SchemaObjectLifecycleRequest {
                kind: SchemaObjectKind::Trigger,
                operation: SchemaObjectOperation::Drop,
                schema_name: Some("main".into()),
                name: "trg_items_ins".into(),
                ddl: None,
                production_confirmation: None,
            },
            Some("items".into()),
        )
        .await
        .expect("trigger drop preview with targetTable");
    assert!(!trigger_drop_preview.statements.is_empty());

    // ── 7. [H-05] preflight_restore_with_options + start_restore_with_mode 409 retry ──
    let upload = client
        .ops()
        .upload_restore_file(
            FileSource::Bytes {
                file_name: "restore_track2a.sql".into(),
                bytes: b"CREATE TABLE restored_track2a (id INTEGER PRIMARY KEY);\nINSERT INTO restored_track2a VALUES (1);".to_vec(),
            },
            Some("sqlite".into()),
        )
        .await
        .expect("upload restore file");
    let native_opts = RestoreNativeOptions {
        file_format: Some("SQL".into()),
        schema_name: Some("main".into()),
        use_native_tool: false,
        ..Default::default()
    };
    let preflight = client
        .ops()
        .preflight_restore_with_options(
            RestorePreflightRequest {
                source_kind: "UPLOAD".into(),
                source_id: upload.id,
                target_connection_id: prod_conn.id,
                source_db_type: Some("sqlite".into()),
                file_format: Some("SQL".into()),
                namespace_mapping: None,
                conflict_mode: Some(RestoreConflictMode::Safe),
            },
            Some(native_opts.clone()),
        )
        .await
        .expect("preflight restore with options");
    assert!(preflight.valid);
    assert!(!preflight.plan_token.is_empty());

    // First start without PROD confirmation must return 409 and preserve cached plan + sourceDbType
    let prod_restore_err = client
        .ops()
        .start_restore_with_mode(
            RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: upload.id,
                source_name: upload.original_name.clone(),
                source_file_path: String::new(),
                target_connection_id: prod_conn.id,
                conflict_mode: "SAFE".into(),
                namespace_mapping: None,
                production_confirmation: None,
                actor: None,
            },
            Some(native_opts.clone()),
            false,
            true,
        )
        .await
        .expect_err("prod restore without confirmation must return 409");
    assert_eq!(prod_restore_err.status, 409);
    assert_eq!(
        prod_restore_err.code,
        ErrorCode::ProductionConfirmationRequired
    );

    // Retry WITH confirmation succeeds using cached plan_token (binding hash matches schemaName)
    let started_restore = client
        .ops()
        .start_restore_with_mode(
            RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: upload.id,
                source_name: upload.original_name.clone(),
                source_file_path: String::new(),
                target_connection_id: prod_conn.id,
                conflict_mode: "SAFE".into(),
                namespace_mapping: None,
                production_confirmation: Some("prod-track2a".into()),
                actor: None,
            },
            Some(native_opts),
            false,
            true,
        )
        .await
        .expect("retry start_restore_with_mode after 409 must succeed with cached plan");
    assert!(started_restore.id > 0);

    // Explicit logout must NOT trigger on_auth_expired, whereas a subsequent 401 DOES
    let hits_before_logout = expired_hits.load(Ordering::SeqCst);
    client.auth().logout().await.expect("admin logout");
    assert_eq!(expired_hits.load(Ordering::SeqCst), hits_before_logout);
    let post_logout_err = client
        .connections()
        .list()
        .await
        .expect_err("call after logout must return 401");
    assert_eq!(post_logout_err.status, 401);
    assert_eq!(expired_hits.load(Ordering::SeqCst), hits_before_logout + 1);

    harness.server.shutdown().await;
}
