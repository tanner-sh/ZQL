//! End-to-end live SQLite integration tests for all 9 operational domains in `zql-ops`.

#[path = "ops_integration/backup_tx.rs"]
mod backup_tx;
#[path = "ops_integration/data_safety.rs"]
mod data_safety;
#[path = "ops_integration/network_storage.rs"]
mod network_storage;
#[path = "ops_integration/runtime_regressions.rs"]
mod runtime_regressions;
#[path = "ops_integration/transfer_migration.rs"]
mod transfer_migration;

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ConnectionRequest, DbType, Environment, ErrorCode, ExportFormat, ImportConflictMode,
    ScriptEofAction, ScriptTransactionMode,
};
use zql_ops::{
    AppServices, CommandWindowRequest, DataDiffRequest, DataSearchRequest, DataTransferRequest,
    DirectMigrationRequest, ExportArtifactRequest, ImportArtifactRequest, MigrationAssessRequest,
    MigrationConflictMode, MigrationOptions, OperationKind, PackageSchema, RestoreStartRequest,
    ScheduledQueryCreateRequest, SchemaDiffRequest, SqlFileSubmitRequest, StreamingSqlFileReader,
    VerificationLevel, ZqlPackageReader, ZqlPackageWriter, ZqlbCell, ZqlbPartReader,
    ZqlbPartWriter, accumulate_rows_digest, has_precompressed_magic, is_valid_sql_decimal,
    preview_cron_schedule, should_compress_payload,
};
use zql_store::{AppHome, AuditLogQuery, BackupTaskRequest, CryptoService, Store};

pub(crate) fn sqlite_conn_req(
    name: &str,
    path: &std::path::Path,
    env: Environment,
    readonly: bool,
) -> ConnectionRequest {
    ConnectionRequest {
        name: name.to_string(),
        db_type: DbType::Sqlite,
        jdbc_url: format!("jdbc:sqlite:{}", path.display()),
        username: String::new(),
        password: None,
        environment: env,
        readonly,
        driver_mode: zql_core::DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: Some("main".to_string()),
        init_sql: None,
        description: None,
        ssh: None,
    }
}

pub(crate) async fn poll_until<F, Fut>(timeout_ms: u64, step_ms: u64, mut cond: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if cond().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(step_ms)).await;
    }
}

struct TestEnv {
    root: PathBuf,
    services: Arc<AppServices>,
}

impl TestEnv {
    fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zql-ops-{prefix}-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&root);
        let crypto = Arc::new(CryptoService::new("ops-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open test store"));
        let services = AppServices::from_store(store);
        Self { root, services }
    }

    fn create_sqlite_conn(&self, name: &str, env: Environment, readonly: bool) -> (i64, PathBuf) {
        let db_path = self.root.join(format!("{name}.db"));
        let conn = self
            .services
            .store
            .create_connection(&sqlite_conn_req(name, &db_path, env, readonly))
            .expect("create sqlite connection");
        (conn.id, db_path)
    }

    async fn exec(&self, conn_id: i64, sql: &str) {
        self.exec_result(conn_id, sql).await.expect("exec sql");
    }

    async fn exec_result(&self, conn_id: i64, sql: &str) -> zql_core::ZqlResult<i64> {
        let pooled = self
            .services
            .engine
            .pools
            .borrow(conn_id)
            .await
            .expect("borrow pool");
        pooled
            .session()
            .execute_update(sql, &[], 30, CancellationToken::new())
            .await
    }

    async fn query(&self, conn_id: i64, sql: &str) -> Vec<Vec<CellValue>> {
        let pooled = self
            .services
            .engine
            .pools
            .borrow(conn_id)
            .await
            .expect("borrow pool");
        pooled
            .session()
            .execute_query(sql, &[], 5000, 30, CancellationToken::new())
            .await
            .expect("query sql")
            .rows
            .into_vec_rows()
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn backup_verify_and_restore_lifecycle() {
    let env = TestEnv::new("backup-restore");
    let (src_id, _) = env.create_sqlite_conn("src_db", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("dst_db", Environment::Dev, false);

    env.exec(
        src_id,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, note TEXT)",
    )
    .await;
    env.exec(
        src_id,
        "INSERT INTO users (id, name, note) VALUES (1, 'Alice', 'hello'), (2, 'Bob', NULL)",
    )
    .await;

    let task = env
        .services
        .ops
        .backup
        .create_task(
            &BackupTaskRequest {
                name: "nightly-users".into(),
                connection_id: src_id,
                scope: "DATABASE".into(),
                schema_name: Some("main".into()),
                table_name: None,
                table_names: vec![],
                backup_method: "LOGICAL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: Some("0 2 * * *".into()),
                schedule_zone: Some("Asia/Shanghai".into()),
                retention_count: Some(5),
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: true,
            },
            "tester",
        )
        .expect("create backup task");

    let hist = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .expect("run logical backup");
    assert_eq!(hist.status, "SUCCESS");
    let latest = env.services.store.get_backup_task(task.id).unwrap();
    assert_eq!(latest.last_status.as_deref(), Some("SUCCESS"));
    assert_eq!(latest.last_file_path, hist.file_path);
    assert_eq!(
        env.services.store.get_backup_history(hist.id).unwrap(),
        hist
    );
    assert!(
        hist.checksum_sha256
            .as_deref()
            .is_some_and(|c| c.len() == 64)
    );
    let backup_path = hist.file_path.clone().expect("backup file path");
    assert!(std::path::Path::new(&backup_path).exists());

    // Valid SHA-256 verification includes file-level disclaimer (does not claim restoreability) across all 3 locales
    for &locale in zql_core::i18n::Locale::ALL {
        let verify_ok = zql_ops::i18n::with_locale_async(
            locale,
            env.services.ops.backup.verify_history(&hist, "tester"),
        )
        .await
        .expect("verify backup");
        assert!(verify_ok.valid);
        assert_eq!(
            verify_ok.expected_checksum.as_deref(),
            Some(verify_ok.actual_checksum.as_str())
        );
        assert_eq!(
            verify_ok.message,
            zql_ops::i18n::backup_restore::BackupRestoreMsg::BackupVerifyPassed.get(locale)
        );
        if locale == zql_core::i18n::Locale::En {
            assert!(!zql_core::i18n::contains_cjk(&verify_ok.message));
            assert!(
                verify_ok
                    .tail_hint
                    .as_deref()
                    .is_some_and(|h| !zql_core::i18n::contains_cjk(h))
            );
        }
    }

    // Restore clean backup into fresh target database
    let bytes = std::fs::read(&backup_path).expect("read backup file");
    let upload = env
        .services
        .ops
        .restore
        .register_upload("nightly.sql", &bytes, Some("sqlite"), None)
        .expect("register upload");
    let preflight = env
        .services
        .ops
        .restore
        .preflight(
            std::path::Path::new(&upload.file_path),
            dst_id,
            Some("sqlite"),
        )
        .expect("preflight");
    assert!(preflight.valid);
    assert!(preflight.statement_count >= 2);

    let restore_job = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: upload.id,
            source_name: upload.original_name.clone(),
            source_file_path: upload.file_path.clone(),
            target_connection_id: dst_id,
            conflict_mode: "RECREATE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute restore");
    assert_eq!(restore_job.status, "SUCCESS");

    let restored_rows = env
        .query(dst_id, "SELECT id, name, note FROM users ORDER BY id")
        .await;
    assert_eq!(restored_rows.len(), 2);
    assert_eq!(restored_rows[0][1], CellValue::String("Alice".into()));
    assert_eq!(restored_rows[1][2], CellValue::Null);

    // Tamper with backup file -> SHA-256 verification must fail
    std::fs::write(&backup_path, b"-- tampered backup content\n").expect("tamper file");
    let verify_bad = env
        .services
        .ops
        .backup
        .verify_history(&hist, "tester")
        .await
        .expect("verify tampered");
    assert!(!verify_bad.valid);
    assert_ne!(
        verify_bad.expected_checksum.as_deref(),
        Some(verify_bad.actual_checksum.as_str())
    );
}

#[tokio::test]
async fn sql_file_streaming_and_command_window_modes() {
    let env = TestEnv::new("sql-file");
    let (conn_id, _) = env.create_sqlite_conn("script_db", Environment::Dev, false);

    // Write UTF-8 BOM SQL file
    let script_path = env.root.join("init.sql");
    let mut content = vec![0xEF, 0xBB, 0xBF];
    content.extend_from_slice(
        b"CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT);\nINSERT INTO items VALUES (1, 'one');\nINSERT INTO items VALUES (2, 'two');\n",
    );
    std::fs::write(&script_path, content).expect("write sql file");

    let exec_rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "init.sql".into(),
            file_path: script_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute sql file");
    assert_eq!(exec_rec.status, "SUCCESS");
    assert_eq!(exec_rec.statement_done, 3);
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(2)
    );

    // SCRIPT tx + ROLLBACK on EOF must roll back inserted row
    let rb_path = env.root.join("rollback.sql");
    std::fs::write(&rb_path, "INSERT INTO items VALUES (3, 'temp');\n").expect("write rb file");
    let rb_rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "rollback.sql".into(),
            file_path: rb_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Script,
            end_of_file_action: ScriptEofAction::Rollback,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute rollback file");
    assert_eq!(rb_rec.status, "SUCCESS");
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(2)
    );

    // Command Window: STOP mode stops on error
    let stop_view = env
        .services
        .ops
        .sql_file
        .run_command_window(&CommandWindowRequest {
            connection_id: conn_id,
            script: "INSERT INTO items VALUES (10, 'ok');\nINSERT INTO missing_tbl VALUES (1);\nINSERT INTO items VALUES (11, 'skipped');".into(),
            delimiter: None,
            on_error: "STOP".into(),
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("command window stop");
    assert_eq!(stop_view.execution.status, "FAILED");
    assert_eq!(stop_view.job.failed_count, 1);
    assert_eq!(stop_view.logs.len(), 2);
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items WHERE id = 11")
            .await[0][0],
        CellValue::Int(0)
    );

    // Command Window: CONTINUE mode continues after error
    let cont_view = env
        .services
        .ops
        .sql_file
        .run_command_window(&CommandWindowRequest {
            connection_id: conn_id,
            script:
                "INSERT INTO missing_tbl VALUES (1);\nINSERT INTO items VALUES (12, 'continued');"
                    .into(),
            delimiter: None,
            on_error: "CONTINUE".into(),
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("command window continue");
    assert_eq!(cont_view.logs.len(), 2);
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items WHERE id = 12")
            .await[0][0],
        CellValue::Int(1)
    );
}

#[tokio::test]
async fn scheduled_query_guards_export_and_pruning() {
    let env = TestEnv::new("sched-query");
    let (dev_id, _) = env.create_sqlite_conn("dev_q", Environment::Dev, false);
    let (prod_id, _) = env.create_sqlite_conn("prod_q", Environment::Prod, false);

    env.exec(
        dev_id,
        "CREATE TABLE metrics (id INTEGER PRIMARY KEY, val TEXT)",
    )
    .await;
    env.exec(
        dev_id,
        "INSERT INTO metrics VALUES (1, 'alpha'), (2, 'beta')",
    )
    .await;

    // Non-SELECT rejected
    let dml_err = env
        .services
        .ops
        .scheduled_query
        .create(&ScheduledQueryCreateRequest {
            connection_id: dev_id,
            name: "bad-dml".into(),
            sql_text: "DELETE FROM metrics".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: None,
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .expect_err("DML must be rejected");
    assert_eq!(dml_err.code, ErrorCode::ReadonlyQueryRequired);

    // PROD without confirmation rejected
    let prod_err = env
        .services
        .ops
        .scheduled_query
        .create(&ScheduledQueryCreateRequest {
            connection_id: prod_id,
            name: "prod-export".into(),
            sql_text: "SELECT 1".into(),
            export_format: ExportFormat::Json,
            cron: "0 * * * *".into(),
            schedule_zone: None,
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .expect_err("PROD without confirmation must be rejected");
    assert_eq!(prod_err.code, ErrorCode::ProductionConfirmationRequired);

    // Valid DEV task + run + auto-pruning (>30 files)
    let task = env
        .services
        .ops
        .scheduled_query
        .create(&ScheduledQueryCreateRequest {
            connection_id: dev_id,
            name: "metrics-csv".into(),
            sql_text: "SELECT id, val FROM metrics ORDER BY id".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .expect("create scheduled query");

    let export_dir = env.services.ops.scheduled_query.task_export_dir(task.id);
    std::fs::create_dir_all(&export_dir).expect("create export dir");
    for i in 0..35 {
        let p = export_dir.join(format!("old_{i:02}.csv"));
        std::fs::write(p, "old\n").expect("seed old export");
    }

    let run = env
        .services
        .ops
        .scheduled_query
        .run_now(&task, "tester")
        .await
        .expect("run scheduled query");
    assert_eq!(run.status, "SUCCESS");
    assert!(
        run.file_path
            .as_deref()
            .is_some_and(|p| std::path::Path::new(p).exists())
    );

    let latest = env.services.store.get_scheduled_query(task.id).unwrap();
    assert_eq!(latest.last_status.as_deref(), Some("SUCCESS"));
    assert_eq!(latest.last_file, run.file_name);
    assert_eq!(latest.last_run_at.as_deref(), Some(run.started_at.as_str()));
    let remaining = std::fs::read_dir(&export_dir)
        .expect("read export dir")
        .count();
    assert!(
        remaining <= 30,
        "auto-pruning should keep at most 30 export files, found {remaining}"
    );
    std::fs::remove_dir_all(&export_dir).unwrap();
    std::fs::write(&export_dir, "blocked").unwrap();
    let failed = env
        .services
        .ops
        .scheduled_query
        .run_now(&task, "tester")
        .await
        .unwrap();
    assert_eq!(failed.status, "FAILED");
    let latest = env.services.store.get_scheduled_query(task.id).unwrap();
    assert_eq!(latest.last_status.as_deref(), Some("FAILED"));
    assert_eq!(latest.last_file, run.file_name);
}

#[tokio::test]
async fn schema_diff_and_snapshots_dedup_and_drift() {
    let env = TestEnv::new("diff-snap");
    let (src_id, _) = env.create_sqlite_conn("schema_src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("schema_dst", Environment::Dev, false);

    env.exec(
        src_id,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, email TEXT)",
    )
    .await;
    env.exec(src_id, "CREATE TABLE only_in_src (id INTEGER PRIMARY KEY)")
        .await;

    env.exec(
        dst_id,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)",
    )
    .await;
    env.exec(dst_id, "CREATE TABLE only_in_dst (id INTEGER PRIMARY KEY)")
        .await;

    let diff = env
        .services
        .ops
        .schema_diff
        .compare(&SchemaDiffRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            actor: Some("tester".into()),
        })
        .await
        .expect("schema diff");
    assert_eq!(diff.added_tables, 1);
    assert_eq!(diff.removed_tables, 1);
    assert_eq!(diff.modified_tables, 1);
    assert!(!diff.migration_script.is_empty());

    // Snapshot deduplication on unchanged schema
    let (snap1, _) = env
        .services
        .ops
        .snapshots
        .capture(src_id, "main", Some("v1"), "tester")
        .await
        .expect("capture snap 1");
    assert!(!snap1.deduplicated);

    let (snap2, _) = env
        .services
        .ops
        .snapshots
        .capture(src_id, "main", Some("v1-dup"), "tester")
        .await
        .expect("capture snap 2");
    assert!(snap2.deduplicated);
    assert_eq!(snap1.snapshot.id, snap2.snapshot.id);

    // Mutate schema -> drift detects change, emits NO rollback DDL
    env.exec(src_id, "ALTER TABLE users ADD COLUMN phone TEXT")
        .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(src_id)
        .await;

    let drift = env
        .services
        .ops
        .snapshots
        .drift(src_id, snap1.snapshot.id, "tester")
        .await
        .expect("compute drift");
    assert_eq!(drift.diff.modified_tables, 1);
    assert!(
        drift.diff.migration_script.trim().is_empty(),
        "schema drift must NOT emit destructive rollback DDL"
    );
    assert!(!drift.audit_notice.is_empty());
}

#[tokio::test]
async fn data_diff_pk_hash_binary_skip_and_no_delete_default() {
    let env = TestEnv::new("data-diff");
    let (src_id, _) = env.create_sqlite_conn("dd_src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("dd_dst", Environment::Dev, false);

    let ddl =
        "CREATE TABLE accounts (id INTEGER PRIMARY KEY, name TEXT, balance INTEGER, avatar BLOB)";
    env.exec(src_id, ddl).await;
    env.exec(dst_id, ddl).await;

    env.exec(src_id, "INSERT INTO accounts VALUES (1, 'Alice', 100, X'0102'), (2, 'Bob', 250, X'0304'), (3, 'Charlie', 300, NULL)")
        .await;
    env.exec(dst_id, "INSERT INTO accounts VALUES (1, 'Alice', 100, X'0102'), (2, 'Bob', 200, X'0304'), (4, 'Dave', 400, NULL)")
        .await;

    let res = env
        .services
        .ops
        .data_diff
        .compare_data(&DataDiffRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            source_table: "accounts".into(),
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            target_table: "accounts".into(),
            include_delete: false,
            max_rows: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("data diff");

    assert_eq!(res.identical_count, 1);
    assert_eq!(res.modified_count, 1);
    assert_eq!(res.source_only_count, 1);
    assert_eq!(res.target_only_count, 1);
    assert!(
        res.skipped_columns
            .iter()
            .any(|c| c.eq_ignore_ascii_case("avatar"))
    );
    assert!(!res.warnings.is_empty());
    assert!(res.sync_script.contains("INSERT INTO"));
    assert!(res.sync_script.contains("UPDATE "));
    assert!(
        !res.sync_script.contains("DELETE FROM"),
        "DELETE must not be generated when include_delete=false"
    );
}

#[tokio::test]
async fn schema_export_fk_topological_order_and_data_search_limits() {
    let env = TestEnv::new("export-search");
    let (conn_id, _) = env.create_sqlite_conn("topo_db", Environment::Dev, false);

    env.exec(
        conn_id,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, username TEXT)",
    )
    .await;
    env.exec(
        conn_id,
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id), memo TEXT)",
    )
    .await;
    env.exec(conn_id, "INSERT INTO users VALUES (1, 'needle_user')")
        .await;
    env.exec(conn_id, "INSERT INTO orders VALUES (10, 1, 'needle_order')")
        .await;

    // Topological FK export: users must precede orders
    let export = env
        .services
        .ops
        .schema_export
        .export_schema_ddl(conn_id, Some("main"), None, "tester")
        .await
        .expect("schema export");
    assert!(export.cycles.is_empty());
    let users_pos = export
        .items
        .iter()
        .position(|i| i.name.eq_ignore_ascii_case("users"))
        .expect("users in export");
    let orders_pos = export
        .items
        .iter()
        .position(|i| i.name.eq_ignore_ascii_case("orders"))
        .expect("orders in export");
    assert!(users_pos < orders_pos, "users must appear before orders");

    // Full-schema Data Search: finds both tables and produces ready-to-run drill_down_sql
    let full_search = env
        .services
        .ops
        .data_search
        .search(&DataSearchRequest {
            connection_id: conn_id,
            schema_name: Some("main".into()),
            keyword: "needle".into(),
            max_tables: Some(50),
            max_rows_per_table: Some(10),
            time_budget_secs: Some(30),
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("full search");
    assert!(full_search.complete);
    assert_eq!(full_search.hits.len(), 2);
    assert!(
        full_search
            .hits
            .iter()
            .all(|h| h.drill_down_sql.contains("SELECT"))
    );

    // Hard limit enforcement: max_tables=1 must set complete=false and populate stop_reason
    let limited_search = env
        .services
        .ops
        .data_search
        .search(&DataSearchRequest {
            connection_id: conn_id,
            schema_name: Some("main".into()),
            keyword: "needle".into(),
            max_tables: Some(1),
            max_rows_per_table: Some(10),
            time_budget_secs: Some(30),
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("limited search");
    assert!(!limited_search.complete);
    assert!(limited_search.stop_reason.is_some());

    // Default unlimited search (None / Some(0)): returns >20 rows per table without truncation
    for i in 2..=30 {
        env.exec(
            conn_id,
            &format!("INSERT INTO users VALUES ({i}, 'needle_user_{i}')"),
        )
        .await;
    }
    let unlimited = env
        .services
        .ops
        .data_search
        .search(&DataSearchRequest {
            connection_id: conn_id,
            schema_name: Some("main".into()),
            keyword: "needle".into(),
            max_tables: None,
            max_rows_per_table: Some(0),
            time_budget_secs: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("unlimited search");
    assert!(unlimited.complete);
    assert!(unlimited.stop_reason.is_none());
    let users_hit = unlimited
        .hits
        .iter()
        .find(|h| h.table_name.eq_ignore_ascii_case("users"))
        .expect("users hit");
    assert_eq!(users_hit.sample_rows.len(), 30);
    assert!(!users_hit.truncated_rows);

    // Manual cancellation via CancellationToken stops cleanly without error
    for &locale in zql_core::i18n::Locale::ALL {
        let cancel = zql_ops::CancellationToken::new();
        cancel.cancel();
        let cancelled = zql_ops::i18n::with_locale_async(
            locale,
            env.services.ops.data_search.search_with_cancel(
                &DataSearchRequest {
                    connection_id: conn_id,
                    schema_name: Some("main".into()),
                    keyword: "needle".into(),
                    max_tables: None,
                    max_rows_per_table: None,
                    time_budget_secs: None,
                    production_confirmation: None,
                    actor: Some("tester".into()),
                },
                false,
                cancel,
            ),
        )
        .await
        .expect("cancelled search returns partial response");
        assert!(!cancelled.complete);
        assert_eq!(cancelled.scanned_tables, 0);
        let expected = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::diff_transfer::format_search_stopped_manually(0, cancelled.total_tables)
        });
        assert_eq!(cancelled.stop_reason.as_deref(), Some(expected.as_str()));
        if locale == zql_core::i18n::Locale::En {
            assert!(!zql_core::i18n::contains_cjk(&expected));
        }
    }
}

#[tokio::test]
async fn data_transfer_preserves_null_vs_empty_and_audits_both_ends() {
    let env = TestEnv::new("transfer");
    let (src_id, _) = env.create_sqlite_conn("tx_src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("tx_dst", Environment::Dev, false);

    let ddl = "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT)";
    env.exec(src_id, ddl).await;
    env.exec(dst_id, ddl).await;
    env.exec(
        src_id,
        "INSERT INTO notes VALUES (1, NULL), (2, ''), (3, 'hello')",
    )
    .await;

    let res = env
        .services
        .ops
        .data_transfer
        .transfer(&DataTransferRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            source_table: Some("notes".into()),
            source_sql: None,
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            target_table: "notes".into(),
            conflict_mode: ImportConflictMode::Insert,
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("data transfer");
    assert_eq!(res.rows_transferred, 3);

    let dst_rows = env
        .query(dst_id, "SELECT id, body FROM notes ORDER BY id")
        .await;
    assert_eq!(dst_rows[0][1], CellValue::Null, "NULL must remain NULL");
    assert_eq!(
        dst_rows[1][1],
        CellValue::from(""),
        "empty string must remain empty string"
    );
    assert_eq!(dst_rows[2][1], CellValue::String("hello".into()));

    // Verify dual audit logs (source DATA_TRANSFER_READ + target DATA_TRANSFER_PREPARE)
    let logs = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            limit: Some(50),
            ..Default::default()
        })
        .expect("query audit");
    assert!(
        logs.iter()
            .any(|l| l.connection_id == Some(src_id) && l.action == "DATA_TRANSFER_READ")
    );
    assert!(
        logs.iter()
            .any(|l| l.connection_id == Some(dst_id) && l.action == "DATA_TRANSFER_PREPARE")
    );
}

#[tokio::test]
async fn zqlpkg_binary_format_and_heterogeneous_migration_full_lifecycle() {
    // 1. Unit check: ZQLB binary v1 roundtrip across all 13 typed cell tags + smart GZIP skip
    let sample_row = vec![
        ZqlbCell::Null,
        ZqlbCell::Int64(-9_223_372_036_854_775_000),
        ZqlbCell::Double(123.456_789),
        ZqlbCell::Decimal("1234567890.9876".into()),
        ZqlbCell::Bool(true),
        ZqlbCell::String("A".repeat(1024)), // triggers GZIP
        ZqlbCell::Bytes(vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]), // JPEG magic -> raw
        ZqlbCell::Date("2026-12-20".into()),
        ZqlbCell::Time("12:34:56".into()),
        ZqlbCell::DateTime("2026-12-20T12:34:56Z".into()),
        ZqlbCell::Json(r#"{"k":"v"}"#.into()),
        ZqlbCell::StreamBlob(vec![42u8; 70_000]),
        ZqlbCell::StreamClob("clob-data-".repeat(8_000)),
    ];

    let mut part_writer =
        ZqlbPartWriter::new(Vec::<u8>::new(), sample_row.len() as u32).expect("create part writer");
    part_writer.write_row(&sample_row).expect("write row");
    let (buf, rows_written, _) = part_writer.finish().expect("finish part");
    assert_eq!(rows_written, 1);

    let mut part_reader = ZqlbPartReader::new(Cursor::new(buf)).expect("create part reader");
    assert_eq!(part_reader.column_count(), 13);
    let read_back = part_reader.next_row().expect("read row").expect("some row");
    assert_eq!(read_back, sample_row);
    assert!(part_reader.next_row().expect("eof").is_none());

    // Smart GZIP checks
    assert!(!should_compress_payload(b"short payload"));
    assert!(should_compress_payload(&vec![b'x'; 1024]));
    let mut fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0];
    fake_jpeg.resize(2048, 0xAA);
    assert!(has_precompressed_magic(&fake_jpeg));
    assert!(!should_compress_payload(&fake_jpeg));

    // Cron preview helper
    let next_5 =
        preview_cron_schedule("0 2 * * *", Some("Asia/Shanghai"), 5).expect("preview cron");
    assert_eq!(next_5.len(), 5);

    // 2. Full live SQLite Direct migration + Export .zqlpkg + Import .zqlpkg + L3_FULL_HASH + Markdown
    let env = TestEnv::new("migration");
    let (src_id, _) = env.create_sqlite_conn("mig_src", Environment::Dev, false);
    let (direct_dst_id, _) = env.create_sqlite_conn("mig_direct_dst", Environment::Dev, false);
    let (pkg_dst_id, _) = env.create_sqlite_conn("mig_pkg_dst", Environment::Dev, false);

    assert_eq!(env.services.ops.migration.supported_dialects().len(), 11);

    env.exec(
        src_id,
        "CREATE TABLE parents (id INTEGER PRIMARY KEY, title TEXT NOT NULL, note TEXT)",
    )
    .await;
    env.exec(
        src_id,
        "CREATE TABLE children (id INTEGER PRIMARY KEY, parent_id INTEGER REFERENCES parents(id), payload TEXT)",
    )
    .await;
    env.exec(
        src_id,
        "INSERT INTO parents VALUES (1, 'P1', NULL), (2, 'P2', '')",
    )
    .await;
    env.exec(
        src_id,
        "INSERT INTO children VALUES (10, 1, 'C1'), (11, 2, 'C2')",
    )
    .await;

    // Assess topological order & column type override
    let mut overrides = BTreeMap::new();
    overrides.insert("parents.title".to_string(), "TEXT".to_string());
    let assessment = env
        .services
        .ops
        .migration
        .assess(&MigrationAssessRequest {
            source_connection_id: Some(src_id),
            source_artifact_id: None,
            source_schema: Some("main".into()),
            target_connection_id: Some(direct_dst_id),
            target_db_type: None,
            target_schema: Some("main".into()),
            tables: vec![],
            options: MigrationOptions {
                column_type_overrides: overrides,
                ..Default::default()
            },
        })
        .await
        .expect("assess migration");
    assert!(assessment.ready);
    assert_eq!(assessment.execution_order, vec!["parents", "children"]);

    // Direct online migration with L3_FULL_HASH verification
    let direct = env
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: direct_dst_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions {
                concurrency: Some(4),
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("direct migration");
    assert_eq!(direct.job.status, "COMPLETED");
    assert_eq!(direct.job.phase.as_deref(), Some("DONE"));
    assert_eq!(direct.job.migrated_rows, 4);
    assert_eq!(direct.job.verify_status.as_deref(), Some("PASSED"));
    assert!(direct.verification.as_ref().is_some_and(|v| v.passed));

    for (locale, heading) in [
        (zql_core::i18n::Locale::ZhCn, "数据迁移报告"),
        (zql_core::i18n::Locale::ZhTw, "資料遷移報告"),
        (zql_core::i18n::Locale::En, "Data Migration Report"),
    ] {
        let md = zql_core::i18n::with_locale(locale, || {
            env.services
                .ops
                .migration
                .generate_markdown_report(direct.job.id)
                .expect("markdown report")
        });
        assert!(md.contains(heading), "locale={locale}: {md}");
        assert!(md.contains("L3_FULL_HASH"));
        assert!(md.contains("parents"));
        if locale == zql_core::i18n::Locale::En {
            // Note: stored table verification message from direct migration run was recorded under default locale;
            // verify the report headers/labels themselves contain the English heading and table headers.
            assert!(md.contains("## Table Migration Details"));
            assert!(md.contains("## Verification Details (L3_FULL_HASH)"));
        }
    }

    // Export to .zqlpkg archive -> verify checksums -> import into fresh target with L3_FULL_HASH
    let exported = env
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: Some("test-export".into()),
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .expect("export artifact");
    let artifact = exported.artifact.expect("artifact record");
    assert_eq!(artifact.table_count, 2);
    assert_eq!(artifact.total_rows, 4);

    let mut pkg_reader =
        ZqlPackageReader::open(std::path::Path::new(&artifact.file_path)).expect("open zqlpkg");
    pkg_reader
        .verify_checksums()
        .expect("verify zqlpkg checksums");

    let imported = env
        .services
        .ops
        .migration
        .import_from_artifact(ImportArtifactRequest {
            artifact_id: artifact.id,
            target_connection_id: pkg_dst_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions {
                concurrency: Some(2),
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("import artifact");
    assert_eq!(imported.job.status, "COMPLETED");
    assert_eq!(imported.job.phase.as_deref(), Some("DONE"));
    assert_eq!(imported.job.migrated_rows, 4);
    assert_eq!(imported.job.verify_status.as_deref(), Some("PASSED"));

    let imported_parents = env
        .query(
            pkg_dst_id,
            "SELECT id, title, note FROM parents ORDER BY id",
        )
        .await;
    assert_eq!(imported_parents[0][2], CellValue::Null);
    assert_eq!(imported_parents[1][2], CellValue::from(""));
}

#[tokio::test]
async fn coordinator_raii_guard_never_leaks_on_drop() {
    let env = TestEnv::new("raii-guard");
    let coord = &env.services.ops.coordinator;

    {
        let _guard = coord
            .register_guarded(
                "backup:leak-test",
                OperationKind::Backup,
                Some(42),
                "test",
                10,
            )
            .await
            .expect("register guarded");
        assert!(coord.has_active_tasks().await);
        // Same connection second backup must be blocked while guard is alive
        let dup = coord
            .register_guarded(
                "backup:leak-test-2",
                OperationKind::Backup,
                Some(42),
                "dup",
                10,
            )
            .await;
        assert!(dup.is_err());
        // Drop `_guard` without calling `finish()` (simulating early `?` error)
    }

    assert!(!coord.has_active_tasks().await);
    // Subsequent backup on connection 42 must succeed cleanly
    let guard2 = coord
        .register_guarded(
            "backup:after-drop",
            OperationKind::Backup,
            Some(42),
            "ok",
            10,
        )
        .await
        .expect("re-register after drop");
    guard2.finish();
    assert!(!coord.has_active_tasks().await);
}

#[tokio::test]
async fn sql_file_streaming_splitter_unscoped_trailing_and_utf16le() {
    let env = TestEnv::new("sql-streaming-fixes");
    let (conn_id, _) = env.create_sqlite_conn("stream_db", Environment::Dev, false);

    env.exec(
        conn_id,
        "CREATE TABLE docs (id INTEGER PRIMARY KEY, body TEXT)",
    )
    .await;
    env.exec(conn_id, "INSERT INTO docs VALUES (1, 'keep_me')")
        .await;

    // 1. Trailing unscoped DELETE without semicolon must be blocked pre-flight with 409 UnscopedMutationConfirmationRequired
    let danger_path = env.root.join("danger_no_semi.sql");
    std::fs::write(&danger_path, "DELETE FROM docs").expect("write danger sql");
    let danger_err = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "danger_no_semi.sql".into(),
            file_path: danger_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("unscoped trailing DELETE must return 409 preflight error");
    assert_eq!(danger_err.status, 409);
    assert_eq!(
        danger_err.code,
        ErrorCode::UnscopedMutationConfirmationRequired
    );
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM docs").await[0][0],
        CellValue::Int(1),
        "trailing unscoped DELETE must not execute"
    );

    // 2. Multi-line string literal with `;` + trailing `-- comment` after `;`
    let complex_path = env.root.join("complex.sql");
    std::fs::write(
        &complex_path,
        "INSERT INTO docs VALUES (2, 'line1;\nline2;'); -- trailing comment\nINSERT INTO docs VALUES (3, 'ok');\n",
    )
    .expect("write complex sql");
    let complex_rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "complex.sql".into(),
            file_path: complex_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute complex sql");
    assert_eq!(complex_rec.status, "SUCCESS");
    assert_eq!(complex_rec.statement_done, 2);

    // 3. UTF-16LE BOM file streams & executes cleanly
    let utf16_path = env.root.join("utf16le.sql");
    let text = "INSERT INTO docs VALUES (4, 'utf16_ok');\n";
    let mut bytes = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(&utf16_path, bytes).expect("write utf16le");
    let u16_rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "utf16le.sql".into(),
            file_path: utf16_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute utf16le");
    assert_eq!(u16_rec.status, "SUCCESS");
    assert_eq!(u16_rec.detected_charset, "UTF-16LE");
    assert_eq!(
        env.query(conn_id, "SELECT body FROM docs WHERE id = 4")
            .await[0][0],
        CellValue::String("utf16_ok".into())
    );

    // 4. PG $$...$$ body & Oracle BEGIN..END; stay intact in StreamingSqlFileReader
    let pg_path = env.root.join("pg_dollar.sql");
    std::fs::write(
        &pg_path,
        "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\nSELECT 1;",
    )
    .expect("write pg sql");
    let (mut pg_reader, _) =
        StreamingSqlFileReader::open(&pg_path, DbType::PostgreSql, None).expect("open pg");
    let s1 = pg_reader.next_statement().expect("s1").expect("some s1");
    let s2 = pg_reader.next_statement().expect("s2").expect("some s2");
    assert!(s1.sql.contains("RETURN 1;"));
    assert_eq!(s2.sql, "SELECT 1");
    assert!(pg_reader.next_statement().expect("eof").is_none());

    let ora_path = env.root.join("ora_plsql.sql");
    std::fs::write(
        &ora_path,
        "BEGIN\n  NULL;\n  NULL;\nEND;\n/\nSELECT 1 FROM DUAL;",
    )
    .expect("write ora sql");
    let (mut ora_reader, _) =
        StreamingSqlFileReader::open(&ora_path, DbType::Oracle, None).expect("open ora");
    let o1 = ora_reader.next_statement().expect("o1").expect("some o1");
    let o2 = ora_reader.next_statement().expect("o2").expect("some o2");
    assert!(o1.sql.contains("BEGIN") && o1.sql.contains("END;"));
    assert_eq!(o2.sql, "SELECT 1 FROM DUAL");
}

#[tokio::test]
async fn restore_transactional_rollback_and_namespace_mapping() {
    let env = TestEnv::new("restore-tx");
    let (dst_id, _) = env.create_sqlite_conn("restore_dst", Environment::Dev, false);

    // Dump with valid CREATE+INSERT followed by invalid SQL -> SQLite tx must roll back everything
    let bad_dump = b"CREATE TABLE t_tx (id INTEGER PRIMARY KEY);\nINSERT INTO t_tx VALUES (1);\nINVALID SYNTAX HERE;\n";
    let up = env
        .services
        .ops
        .restore
        .register_upload("bad.sql", bad_dump, Some("sqlite"), None)
        .expect("register bad dump");
    let job = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: up.id,
            source_name: up.original_name.clone(),
            source_file_path: up.file_path.clone(),
            target_connection_id: dst_id,
            conflict_mode: "FAIL".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute failing restore");
    assert_eq!(job.status, "FAILED");
    let tables = env
        .query(
            dst_id,
            "SELECT name FROM sqlite_master WHERE type='table' AND name='t_tx'",
        )
        .await;
    assert!(
        tables.is_empty(),
        "transactional restore must roll back partial DDL/DML"
    );
    assert!(!env.services.ops.has_active_tasks().await);

    // Namespace mapping rewrites `"legacy".` -> `"main".` cleanly
    let ns_dump = b"CREATE TABLE \"legacy\".mapped_tbl (id INTEGER PRIMARY KEY);\nINSERT INTO \"legacy\".mapped_tbl VALUES (7);\n";
    let up2 = env
        .services
        .ops
        .restore
        .register_upload("mapped.sql", ns_dump, Some("sqlite"), None)
        .expect("register ns dump");
    let job2 = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: up2.id,
            source_name: up2.original_name.clone(),
            source_file_path: up2.file_path.clone(),
            target_connection_id: dst_id,
            conflict_mode: "FAIL".into(),
            namespace_mapping: Some("legacy=main".into()),
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute mapped restore");
    assert_eq!(job2.status, "SUCCESS");
    assert_eq!(
        env.query(dst_id, "SELECT id FROM mapped_tbl").await[0][0],
        CellValue::Int(7)
    );
}

#[tokio::test]
async fn migration_exact_prod_confirm_decimal_injection_and_cross_dialect_l3_hash() {
    // 1. Decimal validator rejects SQL injection payloads
    assert!(is_valid_sql_decimal("-12345.6789"));
    assert!(is_valid_sql_decimal("1.5e-3"));
    assert!(!is_valid_sql_decimal("1; DROP TABLE users--"));
    assert!(!is_valid_sql_decimal("1 OR 1=1"));
    assert!(!is_valid_sql_decimal(""));

    // 2. Cross-dialect L3 canonicalization matches equivalent numeric/bool/decimal types regardless of row order
    let rows_a = vec![
        vec![
            CellValue::Bool(true),
            CellValue::Float(12.5),
            CellValue::Int(100),
            CellValue::String("007".into()),
            CellValue::Null,
        ],
        vec![
            CellValue::Bool(false),
            CellValue::Int(0),
            CellValue::String("".into()),
            CellValue::String("abc".into()),
            CellValue::Int(1),
        ],
    ];
    let rows_b = vec![
        vec![
            CellValue::Int(0),
            CellValue::String("-0.00".into()),
            CellValue::String("".into()),
            CellValue::String("abc".into()),
            CellValue::String("1.0".into()),
        ],
        vec![
            CellValue::Int(1),
            CellValue::String("12.5000".into()),
            CellValue::String("100.00".into()),
            CellValue::String("007".into()),
            CellValue::Null,
        ],
    ];
    assert_eq!(
        accumulate_rows_digest(&rows_a),
        accumulate_rows_digest(&rows_b),
        "cross-dialect equivalent rows must yield identical order-independent L3 digest"
    );
    // NULL vs "" and "007" vs 7 must remain distinct
    assert_ne!(
        accumulate_rows_digest(&[vec![CellValue::Null]]),
        accumulate_rows_digest(&[vec![CellValue::from("")]])
    );
    assert_ne!(
        accumulate_rows_digest(&[vec![CellValue::String("007".into())]]),
        accumulate_rows_digest(&[vec![CellValue::Int(7)]])
    );

    // 3. PROD exact-name confirmation enforcement + tampered Decimal rejection during import
    let env = TestEnv::new("mig-security");
    let (src_id, _) = env.create_sqlite_conn("mig_sec_src", Environment::Dev, false);
    let (prod_id, _) = env.create_sqlite_conn("prod-core-db", Environment::Prod, false);
    let (dev_dst_id, _) = env.create_sqlite_conn("mig_sec_dst", Environment::Dev, false);

    env.exec(
        src_id,
        "CREATE TABLE t1 (id INTEGER PRIMARY KEY, amt NUMERIC)",
    )
    .await;
    env.exec(src_id, "INSERT INTO t1 VALUES (1, 10.5)").await;

    // Even with production_confirmed=true, missing exact connection name MUST fail!
    let err = env
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: prod_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions {
                production_confirmed: true,
                production_confirmation: Some("wrong-name".into()),
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect_err("wrong prod name must fail");
    assert_eq!(err.code, ErrorCode::ProductionConfirmationRequired);

    // Exact connection name succeeds
    let ok_res = env
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: prod_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions {
                production_confirmed: true,
                production_confirmation: Some("prod-core-db".into()),
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("exact prod confirmation succeeds");
    assert_eq!(ok_res.job.status, "COMPLETED");
    assert_eq!(ok_res.job.verify_status.as_deref(), Some("PASSED"));

    // Craft a `.zqlpkg` with an injected ZqlbCell::Decimal -> import must reject it cleanly
    let bad_pkg_path = env.root.join("injected.zqlpkg");
    let detail = env
        .services
        .engine
        .metadata
        .object_detail(src_id, Some("main"), "t1")
        .await
        .expect("detail");
    let mut pkg_w =
        ZqlPackageWriter::create(&bad_pkg_path, DbType::Sqlite, None, Some("main".into()))
            .expect("create bad pkg");
    pkg_w
        .write_schema(&PackageSchema {
            source_db_type: DbType::Sqlite,
            source_schema: Some("main".into()),
            tables: vec![detail],
        })
        .expect("write schema");
    pkg_w
        .write_table_rows(
            "t_0001",
            Some("main".into()),
            "t1",
            &["id".into(), "amt".into()],
            &[vec![
                ZqlbCell::Int64(1),
                ZqlbCell::Decimal("1); DROP TABLE t1;--".into()),
            ]],
        )
        .expect("write injected row");
    let manifest = pkg_w.finish().expect("finish bad pkg");
    let art = env
        .services
        .store
        .insert_migration_artifact(&zql_store::MigrationArtifactRecord {
            id: 0,
            name: "injected.zqlpkg".into(),
            file_path: bad_pkg_path.to_string_lossy().to_string(),
            storage_profile_id: None,
            remote_path: None,
            file_size: std::fs::metadata(&bad_pkg_path).unwrap().len() as i64,
            checksum: zql_ops::migration::package::hex_sha256(
                &std::fs::read(&bad_pkg_path).unwrap(),
            ),
            source_db_type: "sqlite".into(),
            source_version: None,
            source_schema: Some("main".into()),
            format_version: 1,
            table_count: 1,
            total_rows: 1,
            total_bytes: 10,
            manifest_json: serde_json::to_string(&manifest).unwrap(),
            owner_user_id: None,
            created_at: String::new(),
            expires_at: None,
        })
        .expect("insert bad artifact");

    let imp = env
        .services
        .ops
        .migration
        .import_from_artifact(ImportArtifactRequest {
            artifact_id: art.id,
            target_connection_id: dev_dst_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions {
                verification_level: VerificationLevel::None,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("run import");
    assert_eq!(imp.job.status, "FAILED");
    assert_eq!(imp.job.failed_items, 1);
    assert_eq!(imp.items[0].status, "FAILED");
    let expected_dec_err =
        zql_ops::i18n::migration::format_invalid_decimal_literal("1); DROP TABLE t1;--");
    assert_eq!(
        imp.items[0].error_message.as_deref(),
        Some(expected_dec_err.as_str()),
        "expected decimal validation error, got {:?}",
        imp.items[0].error_message
    );
    for &locale in zql_core::i18n::Locale::ALL {
        let loc_imp = zql_ops::i18n::with_locale_async(
            locale,
            env.services
                .ops
                .migration
                .import_from_artifact(ImportArtifactRequest {
                    artifact_id: art.id,
                    target_connection_id: dev_dst_id,
                    target_schema: Some("main".into()),
                    tables: vec![],
                    conflict_mode: MigrationConflictMode::Recreate,
                    options: MigrationOptions {
                        verification_level: VerificationLevel::None,
                        ..Default::default()
                    },
                    actor: "tester".into(),
                }),
        )
        .await
        .expect("run import");
        assert_eq!(loc_imp.job.status, "FAILED");
        let exp = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::migration::format_invalid_decimal_literal("1); DROP TABLE t1;--")
        });
        assert_eq!(
            loc_imp.items[0].error_message.as_deref(),
            Some(exp.as_str())
        );
        if locale == zql_core::i18n::Locale::En {
            assert!(!zql_core::i18n::contains_cjk(&exp));
        }
    }
    // Table t1 must still exist (injected DROP TABLE did not execute!)
    assert_eq!(
        env.query(dev_dst_id, "SELECT COUNT(*) FROM t1").await[0][0],
        CellValue::Int(0)
    );
}

#[tokio::test]
async fn qa_regressions_bug11_bug15_bug25_sql_file_migration_and_zqlb_limits() {
    use flate2::{Compression, write::GzEncoder};
    use std::io::{Cursor, Write};
    use zql_core::{ConnectionRequest, ScriptTransactionMode};
    use zql_ops::migration::package::{
        CODEC_GZIP, MAX_ZQLB_CELL_BYTES, ROW_EOF, ROW_PRESENT, TAG_BYTES, ZQLB_FORMAT_VERSION,
        ZQLB_MAGIC, ZqlbPartReader,
    };
    use zql_ops::{SqlFileSubmitRequest, StreamingSqlFileReader};
    use zql_store::StorageProfileRequest;

    let env = TestEnv::new("qa_ops_reg");
    let (prod_src_id, _) = env.create_sqlite_conn("prod-src-db", Environment::Prod, false);
    let (dev_dst_id, _) = env.create_sqlite_conn("dev-dst-db", Environment::Dev, false);

    env.exec(
        prod_src_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)",
    )
    .await;
    env.exec(
        prod_src_id,
        "INSERT INTO items VALUES (1, 'alpha'), (2, 'beta')",
    )
    .await;

    // BUG-11c: StreamingSqlFileReader handles Chinese comments without UTF-8 boundary panic
    let utf8_sql_path = env.root.join("cn_comment.sql");
    std::fs::write(&utf8_sql_path, "-- a中文注释测试\nSELECT 1;\n").unwrap();
    let (mut reader, _) =
        StreamingSqlFileReader::open(&utf8_sql_path, DbType::MySql, None).unwrap();
    let first = reader.next_statement().unwrap().unwrap();
    assert_eq!(first.sql, "SELECT 1");

    // BUG-15a: prod source connection requires confirmation in start_direct_migration AND export_to_artifact
    let err_direct = env
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: prod_src_id,
            source_schema: Some("main".into()),
            target_connection_id: dev_dst_id,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Recreate,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err_direct.code, ErrorCode::ProductionConfirmationRequired);

    let err_export = env
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: prod_src_id,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: Some("prod_export".into()),
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(err_export.code, ErrorCode::ProductionConfirmationRequired);

    // BUG-15b: export_to_artifact to LOCAL storage profile succeeds using flat filename
    let local_dir = env.root.join("local_mig_store");
    std::fs::create_dir_all(&local_dir).unwrap();
    let sp = env
        .services
        .store
        .create_storage_profile(&StorageProfileRequest {
            name: "local-mig".into(),
            storage_type: "LOCAL".into(),
            host: "localhost".into(),
            port: None,
            base_path: Some(local_dir.to_string_lossy().to_string()),
            username: None,
            password: None,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            private_key: None,
            private_key_passphrase: None,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
        })
        .unwrap();
    let exp_ok = env
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: prod_src_id,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: Some("prod_export".into()),
            storage_profile_id: Some(sp.id),
            remote_path: None,
            options: MigrationOptions {
                production_confirmation: Some("prod-src-db".into()),
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("export to LOCAL storage must succeed");
    assert_eq!(exp_ok.job.status, "COMPLETED");
    assert!(local_dir.join("prod_export.zqlpkg").exists());

    // BUG-25: sql_file AUTOCOMMIT pre-checks unscoped mutations BEFORE running earlier statements
    env.exec(dev_dst_id, "CREATE TABLE t_guard (id INTEGER PRIMARY KEY)")
        .await;
    let guard_sql_path = env.root.join("unscoped_autocommit.sql");
    std::fs::write(
        &guard_sql_path,
        "INSERT INTO t_guard VALUES (1);\nDELETE FROM t_guard;\n",
    )
    .unwrap();
    let err_unscoped = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: dev_dst_id,
            file_name: "unscoped_autocommit.sql".into(),
            file_path: guard_sql_path.to_string_lossy().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: Default::default(),
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("tester".into()),
        })
        .await
        .unwrap_err();
    assert_eq!(
        err_unscoped.code,
        ErrorCode::UnscopedMutationConfirmationRequired
    );
    // Crucial: the earlier INSERT must NOT have executed!
    assert_eq!(
        env.query(dev_dst_id, "SELECT COUNT(*) FROM t_guard").await[0][0],
        CellValue::Int(0)
    );

    // BUG-25: sql_file connection failure marks record FAILED with finished_at (not stuck RUNNING)
    let bad_conn = env
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "unreachable-oracle".into(),
            db_type: DbType::Oracle,
            jdbc_url: "jdbc:oracle:thin:@//127.0.0.1:1521/ORCL".into(),
            username: "u".into(),
            password: None,
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();
    let safe_sql_path = env.root.join("safe.sql");
    std::fs::write(&safe_sql_path, "SELECT 1;\n").unwrap();
    assert!(
        env.services
            .ops
            .sql_file
            .execute_file(&SqlFileSubmitRequest {
                schema_name: None,
                connection_id: bad_conn.id,
                file_name: "safe.sql".into(),
                file_path: safe_sql_path.to_string_lossy().to_string(),
                delimiter: None,
                transaction_mode: ScriptTransactionMode::Script,
                end_of_file_action: Default::default(),
                production_confirmation: None,
                unscoped_mutation_confirmed: true,
                actor: Some("tester".into()),
            })
            .await
            .is_err()
    );
    let recs = env
        .services
        .store
        .list_sql_file_executions(Some(bad_conn.id), 10)
        .unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0].status, "FAILED");
    assert!(recs[0].finished_at.is_some());

    // BUG-25: ZQLB rejects oversized length prefix without allocating and rejects GZIP bombs
    let mut corrupt_len = Vec::new();
    corrupt_len.extend_from_slice(ZQLB_MAGIC);
    corrupt_len.push(ZQLB_FORMAT_VERSION);
    corrupt_len.extend_from_slice(&1u32.to_be_bytes());
    corrupt_len.push(ROW_PRESENT);
    corrupt_len.push(TAG_BYTES);
    corrupt_len.push(0u8); // CODEC_RAW
    corrupt_len.extend_from_slice(&(256 * 1024 * 1024u32).to_be_bytes()); // 256 MiB fake frame
    let mut r1 = ZqlbPartReader::new(Cursor::new(corrupt_len)).unwrap();
    assert!(r1.next_row().is_err());

    // GZIP bomb: small compressed payload expanding beyond MAX_ZQLB_CELL_BYTES (65 MiB of zeros -> ~65 KiB gzipped)
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    let zeros = vec![0u8; 1024 * 1024];
    for _ in 0..((MAX_ZQLB_CELL_BYTES / (1024 * 1024)) + 2) {
        enc.write_all(&zeros).unwrap();
    }
    let bomb_gz = enc.finish().unwrap();
    let mut bomb_frame = Vec::new();
    bomb_frame.extend_from_slice(ZQLB_MAGIC);
    bomb_frame.push(ZQLB_FORMAT_VERSION);
    bomb_frame.extend_from_slice(&1u32.to_be_bytes());
    bomb_frame.push(ROW_PRESENT);
    bomb_frame.push(TAG_BYTES);
    bomb_frame.push(CODEC_GZIP);
    bomb_frame.extend_from_slice(&(bomb_gz.len() as u32).to_be_bytes());
    bomb_frame.extend_from_slice(&bomb_gz);
    bomb_frame.push(ROW_EOF);
    for &locale in zql_core::i18n::Locale::ALL {
        let bomb_err = zql_core::i18n::with_locale(locale, || {
            let mut r2 = ZqlbPartReader::new(Cursor::new(&bomb_frame)).unwrap();
            r2.next_row().unwrap_err()
        });
        assert_eq!(bomb_err.status, 400);
        assert_eq!(bomb_err.code, ErrorCode::BadRequest);
        let expected = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::migration::format_zqlb_gzip_bomb(MAX_ZQLB_CELL_BYTES)
        });
        assert_eq!(bomb_err.message, expected);
        if locale == zql_core::i18n::Locale::En {
            assert!(!zql_core::i18n::contains_cjk(&bomb_err.message));
        }
    }
}

#[tokio::test]
async fn f08_sqlite_trigger_execute_script_and_f06_clickhouse_restore_preflight() {
    let env = TestEnv::new("f08-f06");
    let (sqlite_id, _) = env.create_sqlite_conn("sqlite_trg", Environment::Dev, false);

    // F-08: SQLite CREATE TRIGGER ... BEGIN ... END; via execute_script must succeed without splitting body
    let script_sql = "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, updated_count INTEGER DEFAULT 0);\n\
                      CREATE TRIGGER trg_users_touch AFTER UPDATE ON users \
                      BEGIN \
                        UPDATE users SET updated_count = CASE WHEN NEW.updated_count >= 0 THEN NEW.updated_count + 1 ELSE 1 END WHERE id = NEW.id; \
                      END;\n\
                      INSERT INTO users (id, name) VALUES (1, 'Alice');";
    let res = env
        .services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: sqlite_id,
            script: script_sql.into(),
            schema_name: None,
            delimiter: None,
            transaction_mode: ScriptTransactionMode::default(),
            end_of_file_action: ScriptEofAction::Commit,
            max_rows: None,
            timeout_secs: Some(15),
            execution_id: None,
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute_script with SQLite trigger should succeed");
    assert_eq!(res.status, "SUCCESS", "script results: {:?}", res.results);
    assert_eq!(res.results.len(), 3);

    // F-06: ClickHouse restore preflight warns explicitly about lack of manual transactions
    let ch_conn = env
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "ch-dev".into(),
            db_type: DbType::ClickHouse,
            jdbc_url: "jdbc:clickhouse://127.0.0.1:8123/default".into(),
            username: "default".into(),
            password: None,
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: Some("default".into()),
            init_sql: None,
            description: None,
            ssh: None,
        })
        .expect("create clickhouse conn");
    let sql_path = env.root.join("ch_backup.sql");
    std::fs::write(
        &sql_path,
        "CREATE TABLE t (id Int32) ENGINE = MergeTree() ORDER BY id;\nINSERT INTO t VALUES (1);\n",
    )
    .unwrap();
    for &locale in zql_core::i18n::Locale::ALL {
        let preflight = zql_core::i18n::with_locale(locale, || {
            env.services
                .ops
                .restore
                .preflight(&sql_path, ch_conn.id, Some("clickhouse"))
                .expect("clickhouse preflight")
        });
        assert!(preflight.valid);
        assert!(preflight.ddl_commits_implicitly);
        assert_eq!(preflight.statement_count, 2);
        let expected_warn = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::backup_restore::format_restore_no_transactions_warning(
                DbType::ClickHouse.label(),
            )
        });
        assert!(
            preflight.warnings.contains(&expected_warn),
            "expected non-transactional warning ({locale}), got: {:?}",
            preflight.warnings
        );
        if locale == zql_core::i18n::Locale::En {
            assert!(
                preflight
                    .warnings
                    .iter()
                    .all(|w| !zql_core::i18n::contains_cjk(w))
            );
        }
    }
}

#[tokio::test]
async fn wave2_startup_recovery_cleanup_and_config_archive_options() {
    let env = TestEnv::new("wave2-recovery");
    let (conn_id, _) = env.create_sqlite_conn("rec_db", Environment::Dev, false);

    // 1. Seed lingering RUNNING backup history + staging file + .part file + .restore-cache + expired restore_upload
    let backups_dir = env.services.store.home().backups_dir();
    let exports_dir = env.services.store.home().exports_dir();
    std::fs::create_dir_all(&backups_dir).unwrap();
    std::fs::create_dir_all(&exports_dir).unwrap();

    let staging_path = backups_dir.join("half_backup.sql");
    std::fs::write(&staging_path, "-- incomplete").unwrap();
    let part_path = exports_dir.join(".export_tmp.csv.part");
    std::fs::write(&part_path, "a,b\n1,2").unwrap();
    let cache_dir = env.services.ops.restore.restore_cache_dir();
    std::fs::create_dir_all(&cache_dir).unwrap();
    let cached_file = cache_dir.join("history_99_abcd.sql");
    std::fs::write(&cached_file, "SELECT 1;").unwrap();

    let task = env
        .services
        .ops
        .backup
        .create_task(
            &BackupTaskRequest {
                name: "rec_backup".into(),
                connection_id: conn_id,
                scope: "DATABASE".into(),
                schema_name: Some("main".into()),
                table_name: None,
                table_names: vec![],
                backup_method: "SQL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: None,
                schedule_zone: Some("UTC".into()),
                retention_count: Some(5),
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: true,
            },
            "tester",
        )
        .unwrap();

    env.services
        .store
        .insert_backup_history(&zql_store::BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: conn_id,
            status: "RUNNING".into(),
            message: None,
            file_path: Some(staging_path.display().to_string()),
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: None,
            upload_status: Some("UPLOADING".into()),
            file_size: None,
            checksum_sha256: None,
            cancel_requested: false,
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
        })
        .unwrap();

    // Insert an expired restore_upload record + file
    let expired_upload = env
        .services
        .ops
        .restore
        .register_upload("old.sql", b"SELECT 1;", Some("sqlite"), None)
        .unwrap();
    let past = (chrono::Utc::now() - chrono::Duration::hours(48)).to_rfc3339();
    env.services
        .store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE restore_upload SET expires_at = ?1 WHERE id = ?2",
                rusqlite::params![past, expired_upload.id],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();

    // Insert an expired (10-day-old) FAILED upload staging file
    let old_failed_staging = backups_dir.join("failed_old_staging.sql");
    std::fs::write(&old_failed_staging, "-- failed upload").unwrap();
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339();
    env.services
        .store
        .insert_backup_history(&zql_store::BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: conn_id,
            status: "SUCCESS".into(),
            message: Some("upload failed".into()),
            file_path: None,
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: Some(old_failed_staging.display().to_string()),
            upload_status: Some("FAILED".into()),
            file_size: Some(16),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: old_ts.clone(),
            finished_at: Some(old_ts),
        })
        .unwrap();

    let report = env
        .services
        .recover_interrupted_jobs()
        .expect("recover interrupted jobs");
    assert_eq!(report.backup_histories, 1);
    assert!(report.has_recovered());
    assert!(
        !staging_path.exists(),
        "residual backup file must be removed"
    );
    assert!(!part_path.exists(), "residual .part file must be removed");
    assert!(
        !cached_file.exists(),
        "restore cache must be swept on startup"
    );
    assert!(
        !std::path::Path::new(&expired_upload.file_path).exists(),
        "expired restore upload file must be deleted"
    );
    assert!(
        !old_failed_staging.exists(),
        "expired failed upload staging file must be deleted"
    );

    // 2. Periodic cleanup succeeds cleanly on clean home
    let periodic = env
        .services
        .cleanup_expired_staging_and_uploads()
        .expect("periodic cleanup");
    assert_eq!(periodic.total_removed, 0);

    // 3. AppServices config archive with options (Rename strategy)
    let archive = env
        .services
        .export_config_archive_with_options(
            "StrongPassphrase!1234",
            &zql_ops::ConfigArchiveExportOptions {
                connection_ids: Some(vec![conn_id]),
                include_mcp: false,
                actor: Some("tester".into()),
            },
        )
        .expect("export archive with options");
    let summary = env
        .services
        .import_config_archive_with_options(
            &archive,
            "StrongPassphrase!1234",
            &zql_ops::ConfigArchiveImportOptions {
                conflict_strategy: zql_ops::ConfigArchiveConflictStrategy::Rename,
                include_mcp: false,
                actor: Some("tester".into()),
            },
        )
        .await
        .expect("import archive with rename strategy");
    assert_eq!(summary.renamed, 1);
}

#[tokio::test]
async fn wave2_restore_preflight_conflict_modes_cache_and_retention_pruning() {
    let env = TestEnv::new("wave2-restore-backup");
    let (src_id, _) = env.create_sqlite_conn("bk_src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("bk_dst", Environment::Dev, false);
    let (prod_id, _) = env.create_sqlite_conn("bk_prod", Environment::Prod, false);

    env.exec(
        src_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT)",
    )
    .await;
    env.exec(src_id, "INSERT INTO items VALUES (1, 'one'), (2, 'two')")
        .await;

    // Configure a LOCAL remote storage profile to exercise upload size verification, cache reuse & retention pruning
    let remote_dir = env.root.join("remote_store");
    std::fs::create_dir_all(&remote_dir).unwrap();
    let sp = env
        .services
        .store
        .create_storage_profile(&zql_store::StorageProfileRequest {
            name: "local-remote".into(),
            storage_type: "LOCAL".into(),
            host: String::new(),
            port: None,
            base_path: Some(remote_dir.display().to_string()),
            username: None,
            password: None,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            private_key: None,
            private_key_passphrase: None,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
        })
        .unwrap();

    let task = env
        .services
        .ops
        .backup
        .create_task(
            &BackupTaskRequest {
                name: "remote_bk".into(),
                connection_id: src_id,
                scope: "DATABASE".into(),
                schema_name: Some("main".into()),
                table_name: None,
                table_names: vec![],
                backup_method: "SQL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: None,
                schedule_zone: Some("UTC".into()),
                retention_count: Some(2),
                retention_days: None,
                storage_profile_id: Some(sp.id),
                remote_path: None,
                enabled: true,
            },
            "tester",
        )
        .unwrap();

    let h1 = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .unwrap();
    let h2 = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .unwrap();
    let h3 = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .unwrap();
    assert_eq!(h3.status, "SUCCESS");
    assert_eq!(h3.upload_status.as_deref(), Some("UPLOADED"));
    // Retention count=2 should have pruned h1 from BOTH remote_dir AND DB history!
    let remaining_hist = env
        .services
        .ops
        .backup
        .list_history(Some(task.id), 20)
        .unwrap();
    assert_eq!(
        remaining_hist.len(),
        2,
        "retention_count=2 must prune oldest DB history"
    );
    assert!(
        !std::path::Path::new(h1.remote_path.as_deref().unwrap()).exists(),
        "pruned remote backup file must be deleted"
    );
    assert!(std::path::Path::new(h2.remote_path.as_deref().unwrap()).exists());

    // Remote restore cache: first materialize downloads to .restore-cache, second reuses same path
    let cached1 = env
        .services
        .ops
        .restore
        .materialize_history_cached(&h3)
        .await
        .expect("materialize cached 1");
    assert!(cached1.starts_with(env.services.ops.restore.restore_cache_dir()));
    let mtime1 = std::fs::metadata(&cached1).unwrap().modified().unwrap();
    let cached2 = env
        .services
        .ops
        .restore
        .materialize_history_cached(&h3)
        .await
        .expect("materialize cached 2");
    assert_eq!(cached1, cached2);
    assert_eq!(
        std::fs::metadata(&cached2).unwrap().modified().unwrap(),
        mtime1
    );

    // Pre-create conflicting table on target DB with row 100
    env.exec(
        dst_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT)",
    )
    .await;
    env.exec(dst_id, "INSERT INTO items VALUES (100, 'existing')")
        .await;

    // Preflight inspect detects existing conflicting table
    let pf = env
        .services
        .ops
        .restore
        .preflight_inspect(
            &cached1,
            dst_id,
            Some("sqlite"),
            None,
            None,
            Some(zql_core::RestoreConflictMode::Append),
        )
        .await
        .expect("preflight inspect");
    assert_eq!(pf.target_tables, vec!["items"]);
    assert_eq!(pf.conflicting_tables, vec!["items"]);
    assert!(pf.warnings.iter().any(|w| w.contains("APPEND")));

    // Execute APPEND restore -> skips CREATE TABLE, appends rows 1 & 2 alongside existing 100, and cleans cache file!
    let append_job = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "BACKUP_HISTORY".into(),
            source_id: h3.id,
            source_name: "remote_bk.sql".into(),
            source_file_path: cached1.display().to_string(),
            target_connection_id: dst_id,
            conflict_mode: "APPEND".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("append restore");
    assert_eq!(append_job.status, "SUCCESS");
    assert!(
        !cached1.exists(),
        "restore cache entry must be removed after restore completes"
    );
    assert_eq!(
        env.query(dst_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(3)
    );

    // Re-materialize and test OVERWRITE mode: drops existing table (removing row 100) and restores clean rows 1 & 2
    let cached3 = env
        .services
        .ops
        .restore
        .materialize_history_cached(&h3)
        .await
        .unwrap();
    let overwrite_job = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "BACKUP_HISTORY".into(),
            source_id: h3.id,
            source_name: "remote_bk.sql".into(),
            source_file_path: cached3.display().to_string(),
            target_connection_id: dst_id,
            conflict_mode: "OVERWRITE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("overwrite restore");
    assert_eq!(overwrite_job.status, "SUCCESS");
    assert_eq!(
        env.query(dst_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(2)
    );

    // OVERWRITE on prod without confirmation must be blocked by ExecutionGuard
    let cached4 = env
        .services
        .ops
        .restore
        .materialize_history_cached(&h3)
        .await
        .unwrap();
    let prod_err = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "BACKUP_HISTORY".into(),
            source_id: h3.id,
            source_name: "remote_bk.sql".into(),
            source_file_path: cached4.display().to_string(),
            target_connection_id: prod_id,
            conflict_mode: "OVERWRITE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("prod overwrite without confirmation must fail");
    assert_eq!(prod_err.status, 409);
    assert_eq!(prod_err.code, ErrorCode::ProductionConfirmationRequired);
}

#[cfg(unix)]
#[tokio::test]
async fn wave2_native_restore_pg_and_oracle_parfile_no_password_in_argv() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new("wave2-native-restore");
    let pg_conn = env
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "pg-dev".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://127.0.0.1:5432/demo".into(),
            username: "pguser".into(),
            password: Some("PgSecret!99".into()),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: Some("public".into()),
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();

    let ora_conn = env
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "ora-dev".into(),
            db_type: DbType::Oracle,
            jdbc_url: "jdbc:oracle:thin:@//127.0.0.1:1521/ORCLPDB1".into(),
            username: "scott".into(),
            password: Some("OraTopSecret!42".into()),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: Some("SCOTT".into()),
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();

    // Mock pg_restore binary recording argv (P1-14: basename must be in allowlist)
    let pg_log = env.root.join("pg_restore_args.txt");
    let bad_pg = env.root.join("mock_pg_restore.sh");
    std::fs::write(&bad_pg, "#!/bin/sh\necho 'pg_restore 16.0'\n").unwrap();
    std::fs::set_permissions(&bad_pg, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mock_pg = env.root.join("pg_restore");
    std::fs::write(
        &mock_pg,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"pg_restore 16.0\"; exit 0; fi\nprintf '%s\\n' \"$@\" > \"{}\"\n",
            pg_log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mock_pg, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dump_path = env.root.join("sample.dump");
    std::fs::write(&dump_path, b"PGDMP\x01\x0e\x00mock-custom-dump").unwrap();
    assert_eq!(
        zql_ops::detect_restore_file_format(&dump_path, None),
        "PG_DUMP"
    );

    // P1-14: Disallowed executable basename must be rejected before spawning
    let bad_err = env
        .services
        .ops
        .restore
        .execute_restore_with_options(
            &RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: 1,
                source_name: "sample.dump".into(),
                source_file_path: dump_path.display().to_string(),
                target_connection_id: pg_conn.id,
                conflict_mode: "OVERWRITE".into(),
                namespace_mapping: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            },
            true,
            &zql_ops::RestoreNativeOptions {
                tool_path: Some(bad_pg.display().to_string()),
                ..Default::default()
            },
        )
        .await
        .expect_err("disallowed basename mock_pg_restore.sh must be rejected");
    assert_eq!(bad_err.status, 400);

    let pg_pf = env
        .services
        .ops
        .restore
        .preflight(&dump_path, pg_conn.id, Some("postgresql"))
        .unwrap();
    assert!(pg_pf.valid);
    assert!(pg_pf.requires_native_tool);
    assert_eq!(pg_pf.native_tool.as_deref(), Some("pg_restore"));

    let pg_job = env
        .services
        .ops
        .restore
        .execute_restore_with_options(
            &RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: 1,
                source_name: "sample.dump".into(),
                source_file_path: dump_path.display().to_string(),
                target_connection_id: pg_conn.id,
                conflict_mode: "OVERWRITE".into(),
                namespace_mapping: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            },
            true,
            &zql_ops::RestoreNativeOptions {
                tool_path: Some(mock_pg.display().to_string()),
                extra_args: Some("--no-owner".into()),
                ..Default::default()
            },
        )
        .await
        .expect("mock pg_restore");
    assert_eq!(pg_job.status, "SUCCESS");
    let recorded_pg = std::fs::read_to_string(&pg_log).unwrap();
    assert!(recorded_pg.contains("--single-transaction"));
    assert!(recorded_pg.contains("--clean"));
    assert!(recorded_pg.contains("--if-exists"));
    assert!(recorded_pg.contains("--no-owner"));
    assert!(
        !recorded_pg.contains("PgSecret!99"),
        "password must never appear in argv"
    );

    // Mock Oracle imp binary verifying parfile usage & zero password in argv
    let ora_log = env.root.join("ora_imp_args.txt");
    let ora_par_copy = env.root.join("ora_par_content.txt");
    let mock_imp = env.root.join("imp");
    std::fs::write(
        &mock_imp,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"help=y\" ]; then echo \"Import: Release 19.0\"; exit 0; fi\nprintf '%s\\n' \"$@\" > \"{}\"\nfor a in \"$@\"; do case \"$a\" in parfile=*) cp \"${{a#parfile=}}\" \"{}\" ;; esac; done\n",
            ora_log.display(),
            ora_par_copy.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mock_imp, std::fs::Permissions::from_mode(0o755)).unwrap();

    let dmp_path = env.root.join("sample.dmp");
    std::fs::write(&dmp_path, b"EXPORT:V19.00.00 mock-oracle-dmp").unwrap();
    let ora_job = env
        .services
        .ops
        .restore
        .execute_restore_with_options(
            &RestoreStartRequest {
                source_kind: "UPLOAD".into(),
                source_id: 2,
                source_name: "sample.dmp".into(),
                source_file_path: dmp_path.display().to_string(),
                target_connection_id: ora_conn.id,
                conflict_mode: "APPEND".into(),
                namespace_mapping: None,
                production_confirmation: None,
                actor: Some("tester".into()),
            },
            true,
            &zql_ops::RestoreNativeOptions {
                tool_path: Some(mock_imp.display().to_string()),
                ..Default::default()
            },
        )
        .await
        .expect("mock oracle imp");
    assert_eq!(ora_job.status, "SUCCESS");
    let recorded_ora = std::fs::read_to_string(&ora_log).unwrap();
    assert!(recorded_ora.contains("parfile="));
    assert!(recorded_ora.contains("ignore=y"));
    assert!(
        !recorded_ora.contains("OraTopSecret!42"),
        "Oracle password MUST NOT appear on process argv"
    );
    let par_contents = std::fs::read_to_string(&ora_par_copy).unwrap();
    assert!(par_contents.contains("userid=scott/OraTopSecret!42@//127.0.0.1:1521/ORCLPDB1"));
    // Verify the temporary parfile was deleted immediately after imp exited
    let par_line = recorded_ora
        .lines()
        .find_map(|l| l.strip_prefix("parfile="))
        .unwrap();
    assert!(
        !std::path::Path::new(par_line).exists(),
        "Oracle parfile must be deleted on exit"
    );
}

#[tokio::test]
async fn wave2_snapshots_pruning_drift_direction_and_expanded_audit_actions() {
    let env = TestEnv::new("wave2-snap-drift");
    let (conn_id, _) = env.create_sqlite_conn("snap_db", Environment::Dev, false);

    env.exec(
        conn_id,
        "CREATE TABLE keep_tbl (id INTEGER PRIMARY KEY, val TEXT)",
    )
    .await;
    env.exec(conn_id, "CREATE TABLE dropped_tbl (id INTEGER PRIMARY KEY)")
        .await;

    // Configure retention keep_snapshots = 2
    let target = env
        .services
        .ops
        .snapshots
        .save_target(conn_id, "main", "0 * * * *", "UTC", true, 2, "tester")
        .unwrap();

    let (s1, _) = env
        .services
        .ops
        .snapshots
        .capture(conn_id, "main", Some("v1"), "tester")
        .await
        .unwrap();

    // Evolve schema: add table, drop table, alter table + log SQL_FILE_START audit event
    env.exec(
        conn_id,
        "CREATE TABLE added_tbl (id INTEGER PRIMARY KEY, note TEXT)",
    )
    .await;
    env.exec(conn_id, "DROP TABLE dropped_tbl").await;
    env.exec(
        conn_id,
        "ALTER TABLE keep_tbl ADD COLUMN extra INTEGER DEFAULT 0",
    )
    .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(conn_id)
        .await;

    let _ = env
        .services
        .store
        .append_audit_log(&zql_store::NewAuditEvent {
            actor: "dba".into(),
            action: "SQL_FILE_START".into(),
            connection_id: Some(conn_id),
            target: Some("migration.sql".into()),
            ..Default::default()
        });

    let drift = env
        .services
        .ops
        .snapshots
        .drift(conn_id, s1.snapshot.id, "tester")
        .await
        .unwrap();
    // Chronological baseline -> current: added_tbl is ADDED, dropped_tbl is REMOVED, keep_tbl is MODIFIED
    assert_eq!(drift.diff.added_tables, 1);
    assert_eq!(drift.diff.removed_tables, 1);
    assert_eq!(drift.diff.modified_tables, 1);
    assert!(
        drift
            .diff
            .items
            .iter()
            .any(|it| it.table_name == "added_tbl" && it.status == "ADDED")
    );
    assert!(
        drift
            .diff
            .items
            .iter()
            .any(|it| it.table_name == "dropped_tbl" && it.status == "REMOVED")
    );
    assert!(
        drift
            .audit_events
            .iter()
            .any(|e| e.action == "SQL_FILE_START"),
        "expanded drift audit actions must include SQL_FILE_START"
    );

    // Capture 2 more distinct schemas via run_target -> timeline must be pruned to keep_snapshots = 2
    let _ = env
        .services
        .ops
        .snapshots
        .run_target(&target, "scheduler")
        .await
        .unwrap();
    env.exec(conn_id, "CREATE TABLE third_tbl (id INTEGER PRIMARY KEY)")
        .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(conn_id)
        .await;
    let (_, _, _) = env
        .services
        .ops
        .snapshots
        .run_target(&target, "scheduler")
        .await
        .unwrap();

    let timeline = env
        .services
        .ops
        .snapshots
        .timeline(conn_id, Some("main"), 50)
        .unwrap();
    assert_eq!(
        timeline.len(),
        2,
        "keep_snapshots=2 must prune oldest snapshots after capture/run_target"
    );
}

#[tokio::test]
async fn wave2_schema_diff_options_data_diff_truncation_search_and_two_stage_transfer() {
    let env = TestEnv::new("wave2-diff-search-transfer");
    let (src_id, _) = env.create_sqlite_conn("w2_src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("w2_dst", Environment::Dev, false);

    // 1. Schema diff: default_value + PK + include_drops false vs true + table subset filter
    env.exec(
        src_id,
        "CREATE TABLE t_cfg (id INTEGER PRIMARY KEY, code TEXT DEFAULT 'A', name TEXT)",
    )
    .await;
    env.exec(src_id, "CREATE TABLE t_extra (id INTEGER PRIMARY KEY)")
        .await;
    env.exec(
        dst_id,
        "CREATE TABLE t_cfg (id INTEGER, code TEXT DEFAULT 'B', name TEXT, PRIMARY KEY (id, code))",
    )
    .await;
    env.exec(dst_id, "CREATE TABLE t_only_dst (id INTEGER PRIMARY KEY)")
        .await;

    let diff_safe = env
        .services
        .ops
        .schema_diff
        .compare(&SchemaDiffRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            actor: Some("tester".into()),
        })
        .await
        .unwrap();
    assert!(
        !diff_safe
            .migration_script
            .to_uppercase()
            .contains("DROP TABLE"),
        "default include_drops=false must not emit DROP TABLE: {}",
        diff_safe.migration_script
    );
    let cfg_item = diff_safe
        .items
        .iter()
        .find(|i| i.table_name == "t_cfg")
        .unwrap();
    assert_eq!(cfg_item.status, "MODIFIED");
    for &locale in zql_core::i18n::Locale::ALL {
        let loc_diff = zql_ops::i18n::with_locale_async(
            locale,
            env.services.ops.schema_diff.compare(&SchemaDiffRequest {
                source_connection_id: src_id,
                source_schema: Some("main".into()),
                target_connection_id: dst_id,
                target_schema: Some("main".into()),
                actor: Some("tester".into()),
            }),
        )
        .await
        .unwrap();
        let item = loc_diff
            .items
            .iter()
            .find(|i| i.table_name == "t_cfg")
            .unwrap();
        assert_eq!(item.status, "MODIFIED");
        assert!(!item.column_diffs.is_empty());
        assert!(!item.index_diffs.is_empty());
        let expected_pk = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::diff_transfer::format_diff_pk_changed("id, code", "id")
        });
        let expected_def = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::diff_transfer::format_diff_column_default_changed("code", "'B'", "'A'")
        });
        assert!(
            item.column_diffs.contains(&expected_def),
            "expected default_value diff ({locale}), got {:?}",
            item.column_diffs
        );
        assert!(
            item.index_diffs.contains(&expected_pk),
            "expected PK diff ({locale}), got {:?}",
            item.index_diffs
        );
        if locale == zql_core::i18n::Locale::En {
            assert!(
                item.column_diffs
                    .iter()
                    .all(|d| !zql_core::i18n::contains_cjk(d))
            );
            assert!(
                item.index_diffs
                    .iter()
                    .all(|d| !zql_core::i18n::contains_cjk(d))
            );
        }
    }

    let diff_with_drops = env
        .services
        .ops
        .schema_diff
        .compare_with_options(
            &SchemaDiffRequest {
                source_connection_id: src_id,
                source_schema: Some("main".into()),
                target_connection_id: dst_id,
                target_schema: Some("main".into()),
                actor: Some("tester".into()),
            },
            &zql_ops::SchemaDiffOptions {
                include_drops: true,
                tables: Some(vec!["t_only_dst".into()]),
            },
        )
        .await
        .unwrap();
    assert_eq!(diff_with_drops.items.len(), 1);
    assert!(
        diff_with_drops
            .migration_script
            .to_uppercase()
            .contains("DROP TABLE")
    );

    // 2. Data diff: unilateral columns on BOTH sides + MAX_DIFFERENCES (2000) truncation
    env.exec(
        src_id,
        "CREATE TABLE big_diff (id INTEGER PRIMARY KEY, v TEXT, src_only_col TEXT)",
    )
    .await;
    env.exec(
        dst_id,
        "CREATE TABLE big_diff (id INTEGER PRIMARY KEY, v TEXT, dst_only_col TEXT)",
    )
    .await;
    let mut inserts = String::from("BEGIN;");
    for i in 1..=2050 {
        inserts.push_str(&format!(
            "INSERT INTO big_diff VALUES ({i}, 'row_{i}', 's');"
        ));
    }
    inserts.push_str("COMMIT;");
    let bulk_path = env.root.join("bulk_2050.sql");
    std::fs::write(&bulk_path, &inserts).unwrap();
    env.services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: src_id,
            file_name: "bulk_2050.sql".into(),
            file_path: bulk_path.display().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .unwrap();

    let dd = env
        .services
        .ops
        .data_diff
        .compare_data(&DataDiffRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            source_table: "big_diff".into(),
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            target_table: "big_diff".into(),
            include_delete: false,
            max_rows: Some(5000),
            actor: Some("tester".into()),
        })
        .await
        .unwrap();
    assert!(dd.truncated);
    assert_eq!(dd.source_only_count, 2050);
    assert_eq!(dd.changes.len(), zql_ops::DATA_DIFF_MAX_DIFFERENCES);
    assert!(dd.warnings.iter().any(|w| w.contains("src_only_col")));
    assert!(dd.warnings.iter().any(|w| w.contains("dst_only_col")));
    assert!(
        dd.warnings
            .contains(&zql_ops::i18n::diff_transfer::format_data_diff_truncated(
                zql_ops::DATA_DIFF_MAX_DIFFERENCES
            ))
    );
    for &locale in &[zql_core::i18n::Locale::ZhTw, zql_core::i18n::Locale::En] {
        let loc_dd = zql_ops::i18n::with_locale_async(
            locale,
            env.services.ops.data_diff.compare_data(&DataDiffRequest {
                source_connection_id: src_id,
                source_schema: Some("main".into()),
                source_table: "big_diff".into(),
                target_connection_id: dst_id,
                target_schema: Some("main".into()),
                target_table: "big_diff".into(),
                include_delete: false,
                max_rows: Some(5000),
                actor: Some("tester".into()),
            }),
        )
        .await
        .unwrap();
        assert!(loc_dd.truncated);
        let expected_trunc = zql_core::i18n::with_locale(locale, || {
            zql_ops::i18n::diff_transfer::format_data_diff_truncated(
                zql_ops::DATA_DIFF_MAX_DIFFERENCES,
            )
        });
        assert!(loc_dd.warnings.contains(&expected_trunc));
        if locale == zql_core::i18n::Locale::En {
            assert!(
                loc_dd
                    .warnings
                    .iter()
                    .all(|w| !zql_core::i18n::contains_cjk(w))
            );
        }
    }

    // 3. Data search: keyword length cap, non-binary projection (no SELECT *), sample truncation
    let too_long_kw = "x".repeat(300);
    let kw_err = env
        .services
        .ops
        .data_search
        .search(&DataSearchRequest {
            connection_id: src_id,
            schema_name: Some("main".into()),
            keyword: too_long_kw,
            max_tables: None,
            max_rows_per_table: None,
            time_budget_secs: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("keyword > 256 chars must fail");
    assert_eq!(kw_err.status, 400);

    let long_body = format!("needle_{}", "a".repeat(300));
    env.exec(
        src_id,
        "CREATE TABLE docs_search (id INTEGER PRIMARY KEY, body TEXT, raw_bin BLOB)",
    )
    .await;
    env.exec(
        src_id,
        &format!("INSERT INTO docs_search VALUES (1, '{long_body}', X'DEADBEEF')"),
    )
    .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(src_id)
        .await;

    let search_res = env
        .services
        .ops
        .data_search
        .search(&DataSearchRequest {
            connection_id: src_id,
            schema_name: Some("main".into()),
            keyword: "needle_".into(),
            max_tables: Some(20),
            max_rows_per_table: Some(10),
            time_budget_secs: Some(10),
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .unwrap();
    let hit = search_res
        .hits
        .iter()
        .find(|h| h.table_name == "docs_search")
        .expect("docs_search hit");
    assert!(
        !hit.drill_down_sql.contains("SELECT *"),
        "drill_down_sql must project non-binary columns instead of SELECT *: {}",
        hit.drill_down_sql
    );
    assert!(!hit.columns.iter().any(|c| c == "raw_bin"));
    let body_idx = hit.columns.iter().position(|c| c == "body").unwrap();
    let sample_val = hit.sample_rows[0][body_idx].as_display_string();
    assert!(sample_val.ends_with('…'));
    assert!(sample_val.chars().count() <= 201);

    // 4. Two-stage streaming data transfer -> prepare_transfer + execute_existing
    env.exec(
        src_id,
        "CREATE TABLE tx_src (id INTEGER PRIMARY KEY, note TEXT)",
    )
    .await;
    env.exec(
        src_id,
        "INSERT INTO tx_src VALUES (1, NULL), (2, ''), (3, 'ok')",
    )
    .await;
    env.exec(
        dst_id,
        "CREATE TABLE tx_dst (id INTEGER PRIMARY KEY, note TEXT)",
    )
    .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(src_id)
        .await;
    env.services
        .engine
        .metadata
        .invalidate_connection(dst_id)
        .await;

    let prepared = env
        .services
        .ops
        .data_transfer
        .prepare_transfer(&DataTransferRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            source_table: Some("tx_src".into()),
            source_sql: None,
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            target_table: "tx_dst".into(),
            conflict_mode: ImportConflictMode::default(),
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("prepare two-stage transfer");
    assert_eq!(prepared.rows_staged, 3);
    assert_eq!(prepared.execution.status, "READY");
    assert!(std::path::Path::new(&prepared.file_path).is_file());

    let executed = env
        .services
        .ops
        .sql_file
        .execute_existing(prepared.execution.id, None, true, Some("tester"))
        .await
        .expect("execute staged transfer file");
    assert_eq!(executed.status, "SUCCESS");
    assert_eq!(executed.commit_count, 1);
    assert_eq!(executed.last_commit_index, Some(executed.statement_done));
    let dst_rows = env
        .query(dst_id, "SELECT id, note FROM tx_dst ORDER BY id")
        .await;
    assert_eq!(dst_rows.len(), 3);
    assert_eq!(dst_rows[0][1], CellValue::Null);
    assert_eq!(dst_rows[1][1], CellValue::from(""));
    assert_eq!(dst_rows[2][1], CellValue::String("ok".into()));
}

#[tokio::test]
async fn wave2_sql_file_script_counters_command_window_failed_count_and_scheduled_delete() {
    let env = TestEnv::new("wave2-sqlfile-sched");
    let (conn_id, _) = env.create_sqlite_conn("sf_sched", Environment::Dev, false);

    env.exec(conn_id, "CREATE TABLE kv (k INTEGER PRIMARY KEY, v TEXT)")
        .await;

    // 1. SQL file SCRIPT mode tracks transaction_control_count, opaque_count, last_commit_index
    let script_path = env.root.join("script_counters.sql");
    std::fs::write(
        &script_path,
        "SAVEPOINT sp1;\nINSERT INTO kv VALUES (1, 'a');\nRELEASE SAVEPOINT sp1;\nPRAGMA user_version = 7;\n",
    )
    .unwrap();
    let rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: conn_id,
            file_name: "script_counters.sql".into(),
            file_path: script_path.display().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Script,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("execute script with counters");
    assert_eq!(rec.status, "SUCCESS");
    assert_eq!(rec.transaction_control_count, 2);
    assert_eq!(rec.opaque_count, 1);
    assert_eq!(rec.last_commit_index, Some(4));

    // 2. Command window persists failed_count to sql_command_job table in SQLite
    let cw = env
        .services
        .ops
        .sql_file
        .run_command_window(&CommandWindowRequest {
            connection_id: conn_id,
            script: "INSERT INTO kv VALUES (2, 'ok');\nINSERT INTO missing_table VALUES (1);\nINSERT INTO kv VALUES (3, 'ok2');".into(),
            delimiter: None,
            on_error: "CONTINUE".into(),
            production_confirmation: None,
            unscoped_mutation_confirmed: true,
            actor: Some("tester".into()),
        })
        .await
        .expect("command window continue");
    assert_eq!(cw.job.failed_count, 1);
    let persisted_job = env
        .services
        .store
        .sql_command_job(cw.execution.id)
        .unwrap()
        .expect("sql_command_job persisted");
    assert_eq!(persisted_job.failed_count, 1);
    assert_eq!(persisted_job.first_failed_index, Some(1));

    // 3. Scheduled query: atomic .part publish + safe delete rejecting active task & cleaning export dir
    let task = env
        .services
        .ops
        .scheduled_query
        .create(&ScheduledQueryCreateRequest {
            connection_id: conn_id,
            name: "kv_export".into(),
            sql_text: "SELECT k, v FROM kv ORDER BY k".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .unwrap();
    let run = env
        .services
        .ops
        .scheduled_query
        .run_now(&task, "tester")
        .await
        .unwrap();
    assert_eq!(run.status, "SUCCESS");
    let export_dir = env.services.ops.scheduled_query.task_export_dir(task.id);
    assert!(export_dir.is_dir());
    // Ensure no .part files remain
    let has_part = std::fs::read_dir(&export_dir)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().ends_with(".part"));
    assert!(
        !has_part,
        "no .part temp files should remain after atomic rename"
    );

    // While task is registered as running in coordinator, delete must fail with 409
    let active_guard = env
        .services
        .ops
        .coordinator
        .register_guarded(
            format!("sched_query:{}", task.id),
            OperationKind::ScheduledQuery,
            Some(conn_id),
            &task.name,
            1,
        )
        .await
        .unwrap();
    let busy_err = env
        .services
        .ops
        .scheduled_query
        .delete(task.id, "tester")
        .expect_err("deleting active scheduled query must fail");
    assert_eq!(busy_err.status, 409);
    assert_eq!(busy_err.code, ErrorCode::ExportAlreadyRunning);
    active_guard.finish();

    // Once idle, delete removes DB task AND cleans up export directory
    env.services
        .ops
        .scheduled_query
        .delete(task.id, "tester")
        .expect("delete idle scheduled query");
    assert!(
        !export_dir.exists(),
        "export directory must be cleaned up on delete"
    );
}
