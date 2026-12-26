//! Permanent regression tests for transfer, migration, and data diff fixes
//! covering review items #01, #05, #08, #13, #16, #17, #18 (transfer), #19, #21, #22, #23, and #30.

use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode, ImportConflictMode,
};
use zql_ops::migration::package::{
    MAX_PART_BYTES, MAX_PART_ROWS, MAX_ZQLB_CELL_BYTES, MAX_ZQLB_COLUMNS,
};
use zql_ops::{
    AppServices, DataDiffRequest, DataTransferRequest, DirectMigrationRequest,
    ExportArtifactRequest, ImportArtifactRequest, MigrationAssessRequest, MigrationConflictMode,
    MigrationOptions, PackageSchema, RowDigestAccumulator, VerificationLevel, ZqlPackageReader,
    ZqlPackageWriter, ZqlbCell, ZqlbPartWriter,
};
use zql_store::{AppHome, CryptoService, Store};

struct TestEnv {
    root: PathBuf,
    services: Arc<AppServices>,
}

impl TestEnv {
    fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "zql-transfer-mig-fix-{prefix}-{}",
            uuid::Uuid::new_v4()
        ));
        let home = AppHome::new(&root);
        let crypto = Arc::new(CryptoService::new("transfer-migration-fix-test-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open test store"));
        let services = AppServices::from_store(store);
        Self { root, services }
    }

    fn create_sqlite_conn(&self, name: &str, env: Environment, readonly: bool) -> (i64, PathBuf) {
        let db_path = self.root.join(format!("{name}.db"));
        let conn = self
            .services
            .store
            .create_connection(&ConnectionRequest {
                name: name.to_string(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: env,
                readonly,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".to_string()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .expect("create sqlite connection");
        (conn.id, db_path)
    }

    async fn exec(&self, conn_id: i64, sql: &str) {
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
            .expect("exec sql");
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

fn sqlite_conn_req(name: &str, path: &std::path::Path) -> ConnectionRequest {
    ConnectionRequest {
        name: name.into(),
        db_type: DbType::Sqlite,
        jdbc_url: format!("jdbc:sqlite:{}", path.display()),
        username: String::new(),
        password: None,
        environment: Environment::Dev,
        readonly: false,
        driver_mode: DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: Some("main".to_string()),
        init_sql: None,
        description: None,
        ssh: None,
    }
}

fn transfer_req(src: i64, dst: i64, mode: ImportConflictMode) -> DataTransferRequest {
    DataTransferRequest {
        source_connection_id: src,
        source_schema: Some("main".into()),
        source_table: Some("items".into()),
        source_sql: None,
        target_connection_id: dst,
        target_schema: Some("main".into()),
        target_table: "dest".into(),
        conflict_mode: mode,
        source_production_confirmation: None,
        target_production_confirmation: None,
        actor: Some("tester".into()),
    }
}

// ============================================================================
// #01: Transfer registers both endpoints before waiting and rejects profile changes
// ============================================================================

#[tokio::test]
async fn fix_01_direct_transfer_registers_before_wait_and_rejects_target_swap() {
    let e = TestEnv::new("fix01-direct");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    let (alt, alt_path) = e.create_sqlite_conn("alternate", Environment::Dev, false);
    e.services.store.update_remote_pool_settings(1).unwrap();
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(d, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(alt, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1)").await;

    let held = e.services.engine.pools.borrow(s).await.unwrap();
    let services = e.services.clone();
    let job = tokio::spawn(async move {
        services
            .ops
            .data_transfer
            .transfer(&transfer_req(s, d, ImportConflictMode::Insert))
            .await
    });

    let mut waiting = false;
    for _ in 0..150 {
        waiting = e
            .services
            .engine
            .pools
            .overview()
            .await
            .pools
            .iter()
            .any(|p| p.waiting > 0);
        if waiting {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(waiting, "transfer should be waiting on source pool");
    // Both source and target MUST already be tracked in coordinator while waiting on metadata/pool.
    assert!(
        e.services
            .ops
            .coordinator
            .has_active_tasks_for_connection(d)
            .await,
        "target connection must be registered as active before async metadata/pool wait"
    );
    assert!(
        e.services
            .ops
            .coordinator
            .has_active_tasks_for_connection(s)
            .await,
        "source connection must be registered as active before async metadata/pool wait"
    );

    // Even if an internal caller mutates target connection bypassing coordinator check,
    // transfer MUST detect the snapshot change before writing a single row.
    e.services
        .engine
        .update_connection_checked(d, &sqlite_conn_req("dst", &alt_path), "tester")
        .await
        .unwrap();
    drop(held);

    let err = job
        .await
        .unwrap()
        .expect_err("transfer must fail after target profile changed");
    assert_eq!(err.code, ErrorCode::ConnectionOperationFailed);
    assert_eq!(
        e.query(alt, "SELECT COUNT(*) FROM dest").await[0][0],
        CellValue::Int(0),
        "alternate target must remain completely empty"
    );
    // Re-check original dst file directly via rusqlite to ensure it also received 0 rows.
    let orig_dst_path = e.root.join("dst.db");
    let orig_conn = rusqlite::Connection::open(orig_dst_path).unwrap();
    let orig_cnt: i64 = orig_conn
        .query_row("SELECT COUNT(*) FROM dest", [], |r| r.get(0))
        .unwrap();
    assert_eq!(orig_cnt, 0, "original target must also remain empty");
}

#[tokio::test]
async fn fix_01_prepare_transfer_registers_before_wait_and_rejects_target_swap() {
    let e = TestEnv::new("fix01-prepare");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    let (_, alt_path) = e.create_sqlite_conn("alternate", Environment::Dev, false);
    e.services.store.update_remote_pool_settings(1).unwrap();
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(d, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1)").await;

    let held = e.services.engine.pools.borrow(s).await.unwrap();
    let services = e.services.clone();
    let job = tokio::spawn(async move {
        services
            .ops
            .data_transfer
            .prepare_transfer(&transfer_req(s, d, ImportConflictMode::Insert))
            .await
    });

    let mut waiting = false;
    for _ in 0..150 {
        waiting = e
            .services
            .engine
            .pools
            .overview()
            .await
            .pools
            .iter()
            .any(|p| p.waiting > 0);
        if waiting {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(waiting);
    assert!(
        e.services
            .ops
            .coordinator
            .has_active_tasks_for_connection(d)
            .await,
        "prepare_transfer must register target before waiting"
    );

    e.services
        .engine
        .update_connection_checked(d, &sqlite_conn_req("dst", &alt_path), "tester")
        .await
        .unwrap();
    drop(held);

    let err = job
        .await
        .unwrap()
        .expect_err("prepare_transfer must fail after target profile changed");
    assert_eq!(err.code, ErrorCode::ConnectionOperationFailed);
    let sql_dir = e.services.store.home().sql_files_dir();
    let residual: Vec<_> = std::fs::read_dir(&sql_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    assert!(
        residual.is_empty(),
        "failed prepare_transfer must not leave staged files behind: {residual:?}"
    );
}

// ============================================================================
// #05: Migration creates SQLite unique index with explicit/omitted schema and blocks COMPLETED on failure
// ============================================================================

#[tokio::test]
async fn fix_05_migration_creates_unique_index_with_and_without_explicit_schema() {
    for target_schema in [Some("main".to_string()), None] {
        let e = TestEnv::new("fix05-ok");
        let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
        let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
        e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY, code TEXT)")
            .await;
        e.exec(s, "CREATE UNIQUE INDEX items_by_code ON items(code)")
            .await;
        e.exec(s, "INSERT INTO items VALUES (1, 'a')").await;

        let summary = e
            .services
            .ops
            .migration
            .start_direct_migration(DirectMigrationRequest {
                source_connection_id: s,
                source_schema: Some("main".into()),
                target_connection_id: d,
                target_schema: target_schema.clone(),
                tables: vec![],
                conflict_mode: MigrationConflictMode::Fail,
                options: MigrationOptions {
                    create_indexes: true,
                    verification_level: VerificationLevel::L3FullHash,
                    ..Default::default()
                },
                actor: "tester".into(),
            })
            .await
            .unwrap();
        assert_eq!(summary.job.status, "COMPLETED");
        assert_eq!(summary.job.verify_status.as_deref(), Some("PASSED"));

        let idx_count = e
            .query(
                d,
                "SELECT count(*) FROM sqlite_master WHERE type='index' AND tbl_name='items' AND sql LIKE 'CREATE UNIQUE%'",
            )
            .await;
        assert_eq!(
            idx_count[0][0],
            CellValue::Int(1),
            "unique index missing for target_schema={target_schema:?}"
        );

        // Verify uniqueness constraint is actually enforced on target
        let dup_err = e.exec_result(d, "INSERT INTO items VALUES (2, 'a')").await;
        assert!(
            dup_err.is_err(),
            "duplicate insert must be rejected by migrated unique index"
        );
    }
}

#[tokio::test]
async fn fix_05_unique_index_creation_failure_blocks_completed_and_records_non_unique_warning() {
    let e = TestEnv::new("fix05-fail");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(
        s,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, code TEXT, tag TEXT)",
    )
    .await;
    e.exec(s, "CREATE UNIQUE INDEX items_by_code ON items(code)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1, 'a', 'x')").await;

    // Occupy the exact schema-global index name in target DB so CREATE UNIQUE INDEX fails!
    e.exec(d, "CREATE TABLE blocker (code TEXT)").await;
    e.exec(d, "CREATE INDEX idx_items_items_by_code ON blocker(code)")
        .await;

    let summary = e
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: s,
            source_schema: Some("main".into()),
            target_connection_id: d,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                create_indexes: true,
                verification_level: VerificationLevel::L1Count,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();

    assert_ne!(
        summary.job.status, "COMPLETED",
        "unique index failure must block COMPLETED status"
    );
    assert_eq!(summary.job.status, "FAILED");
    assert_eq!(summary.items[0].status, "FAILED");
    assert!(
        summary.items[0]
            .error_message
            .as_deref()
            .is_some_and(|m| m.contains("idx_items_items_by_code")),
        "error message should identify the failed unique index: {:?}",
        summary.items[0].error_message
    );

    // Non-unique index failure must NOT be silently swallowed: it must be recorded in item warnings.
    let e2 = TestEnv::new("fix05-non-unique-warn");
    let (s2, _) = e2.create_sqlite_conn("src", Environment::Dev, false);
    let (d2, _) = e2.create_sqlite_conn("dst", Environment::Dev, false);
    e2.exec(s2, "CREATE TABLE items (id INTEGER PRIMARY KEY, tag TEXT)")
        .await;
    e2.exec(s2, "CREATE INDEX items_by_tag ON items(tag)").await;
    e2.exec(s2, "INSERT INTO items VALUES (1, 'x')").await;
    e2.exec(d2, "CREATE TABLE blocker (tag TEXT)").await;
    e2.exec(d2, "CREATE INDEX idx_items_items_by_tag ON blocker(tag)")
        .await;

    let summary2 = e2
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: s2,
            source_schema: Some("main".into()),
            target_connection_id: d2,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                create_indexes: true,
                verification_level: VerificationLevel::L1Count,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    let warnings_json = summary2.items[0]
        .warnings_json
        .as_deref()
        .expect("non-unique index failure must be recorded in warnings_json");
    assert!(
        warnings_json.contains("idx_items_items_by_tag"),
        "warnings_json must record the failed non-unique index: {warnings_json}"
    );
}

// ============================================================================
// #08 + #17: Duplicate/ambiguous column mapping rejection & target metadata spelling
// ============================================================================

#[tokio::test]
async fn fix_08_duplicate_destination_mapping_rejected_in_direct_and_staged_transfer() {
    let e = TestEnv::new("fix08");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (a INTEGER, b INTEGER)").await;
    e.exec(s, "INSERT INTO items VALUES (1, 2)").await;
    e.exec(d, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;

    for sql in [
        "SELECT a AS id, b AS id FROM items",
        "SELECT a AS id, b AS ID FROM items",
    ] {
        let mut req = transfer_req(s, d, ImportConflictMode::Insert);
        req.source_table = None;
        req.source_sql = Some(sql.into());

        let direct_err = e
            .services
            .ops
            .data_transfer
            .transfer(&req)
            .await
            .expect_err("direct transfer must reject duplicate target mapping");
        assert_eq!(direct_err.code, ErrorCode::BadRequest);
        assert_eq!(
            e.query(d, "SELECT COUNT(*) FROM dest").await[0][0],
            CellValue::Int(0)
        );

        let staged_err = e
            .services
            .ops
            .data_transfer
            .prepare_transfer(&req)
            .await
            .expect_err("staged transfer must reject duplicate target mapping");
        assert_eq!(staged_err.code, ErrorCode::BadRequest);
    }
}

#[tokio::test]
async fn fix_17_transfer_preserves_target_column_spelling_in_direct_and_staged_sql() {
    let e = TestEnv::new("fix17");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1, 'alpha')").await;
    // Target table uses uppercase column names (mirrors H2 / Oracle / DM metadata casing)
    e.exec(d, "CREATE TABLE DEST (ID INTEGER PRIMARY KEY, NAME TEXT)")
        .await;

    let mut req = transfer_req(s, d, ImportConflictMode::Upsert);
    req.target_table = "DEST".into();

    let staged = e
        .services
        .ops
        .data_transfer
        .prepare_transfer(&req)
        .await
        .unwrap();
    assert_eq!(staged.matched_columns, vec!["ID", "NAME"]);
    let script = std::fs::read_to_string(&staged.file_path).unwrap();
    assert!(
        script.contains(r#"("ID", "NAME")"#),
        "staged SQL must quote target metadata spelling: {script}"
    );
    assert!(
        script.contains(r#"ON CONFLICT ("ID") DO UPDATE SET "NAME" = EXCLUDED."NAME""#),
        "conflict clause must also use target metadata spelling: {script}"
    );

    let direct = e.services.ops.data_transfer.transfer(&req).await.unwrap();
    assert_eq!(direct.matched_columns, vec!["ID", "NAME"]);
    assert_eq!(direct.rows_transferred, 1);
    assert_eq!(
        e.query(d, "SELECT ID, NAME FROM DEST").await,
        vec![vec![CellValue::Int(1), CellValue::from("alpha")]]
    );
}

// ============================================================================
// #13: Package writer enforces reader caps & rolls over by uncompressed bytes
// ============================================================================

#[tokio::test]
async fn fix_13_package_writer_rejects_over_64mib_cell_and_accepts_exact_boundary() {
    let e = TestEnv::new("fix13-boundary");
    let (s_over, _) = e.create_sqlite_conn("over", Environment::Dev, false);
    e.exec(
        s_over,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT)",
    )
    .await;
    e.exec(
        s_over,
        &format!(
            "INSERT INTO items VALUES (1, printf('%.*c', {}, 'A'))",
            MAX_ZQLB_CELL_BYTES + 1
        ),
    )
    .await;

    let err = e
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: s_over,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: None,
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .expect_err("64 MiB + 1 cell must fail before publishing artifact");
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(
        err.message.contains("items")
            && err.message.contains("body")
            && err.message.contains(&MAX_ZQLB_CELL_BYTES.to_string()),
        "error must report table, column, and limit: {}",
        err.message
    );
    assert!(
        e.services
            .ops
            .migration
            .list_artifacts(10)
            .unwrap()
            .is_empty(),
        "failed export must not publish any artifact record"
    );

    // Exact 64 MiB boundary MUST succeed, pass verify_checksums, and read back cleanly.
    let (s_exact, _) = e.create_sqlite_conn("exact", Environment::Dev, false);
    e.exec(
        s_exact,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT)",
    )
    .await;
    e.exec(
        s_exact,
        &format!(
            "INSERT INTO items VALUES (1, printf('%.*c', {}, 'B'))",
            MAX_ZQLB_CELL_BYTES
        ),
    )
    .await;
    let ok = e
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: s_exact,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: None,
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(ok.job.status, "COMPLETED");
    let art = ok.artifact.unwrap();
    let mut reader = ZqlPackageReader::open(std::path::Path::new(&art.file_path)).unwrap();
    reader.verify_checksums().unwrap();
    let rows = reader.read_table_rows("t_0001").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0][1].raw_payload_len(), MAX_ZQLB_CELL_BYTES);
}

#[test]
fn fix_13_package_writer_enforces_column_limit_and_rolls_over_compressible_parts_by_decompressed_size()
 {
    // Column count 0 and > MAX_ZQLB_COLUMNS must be rejected at write time.
    assert!(ZqlbPartWriter::new(Vec::<u8>::new(), 0).is_err());
    assert!(ZqlbPartWriter::new(Vec::<u8>::new(), MAX_ZQLB_COLUMNS + 1).is_err());

    // Highly compressible rows: compressed bytes stay tiny (< 10 KiB), while uncompressed bytes
    // exceed the configured decompressed part budget (128 KiB), forcing multi-part rollover.
    let dir = std::env::temp_dir().join(format!("zql-fix13-rollover-{}", uuid::Uuid::new_v4()));
    let pkg_path = dir.join("compressible.zqlpkg");
    let mut writer =
        ZqlPackageWriter::create(&pkg_path, DbType::Sqlite, None, Some("main".into())).unwrap();
    writer
        .write_schema(&PackageSchema {
            source_db_type: DbType::Sqlite,
            source_schema: Some("main".into()),
            tables: vec![],
        })
        .unwrap();

    let payload = "X".repeat(48 * 1024); // 48 KiB highly compressible text per row
    let mut stream = writer
        .begin_table_stream(
            "t_0001",
            Some("main".into()),
            "docs",
            vec!["id".into(), "body".into()],
            MAX_PART_ROWS,
            MAX_PART_BYTES,
        )
        .unwrap()
        .with_max_part_decompressed_bytes(100 * 1024);
    for i in 1..=6i64 {
        stream
            .write_row(&[ZqlbCell::Int64(i), ZqlbCell::String(payload.clone())])
            .unwrap();
    }
    let meta = stream.finish().unwrap();
    let manifest = writer.finish().unwrap();
    assert!(
        meta.part_count >= 3,
        "compressible rows must roll over into multiple parts by decompressed budget, got {} parts (compressed data_bytes={})",
        meta.part_count,
        meta.data_bytes
    );
    assert!(
        meta.data_bytes < 16 * 1024,
        "sanity check: compressed data stayed tiny ({} bytes)",
        meta.data_bytes
    );
    assert_eq!(manifest.total_rows, 6);

    let mut reader = ZqlPackageReader::open(&pkg_path).unwrap();
    reader.verify_checksums().unwrap();
    let rows = reader.read_table_rows("t_0001").unwrap();
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[5][0], ZqlbCell::Int64(6));
    let _ = std::fs::remove_dir_all(&dir);
}

// ============================================================================
// #16: Large table prepare_transfer with mismatched columns returns promptly without hanging
// ============================================================================

#[tokio::test]
async fn fix_16_staging_bad_mapping_returns_promptly_and_cleans_up() {
    let e = TestEnv::new("fix16");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (a INTEGER PRIMARY KEY)")
        .await;
    e.exec(d, "CREATE TABLE dest (b INTEGER PRIMARY KEY)").await;
    e.exec(
        s,
        "WITH RECURSIVE x(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM x WHERE n<7000) INSERT INTO items SELECT n FROM x",
    )
    .await;

    let req = transfer_req(s, d, ImportConflictMode::Insert);
    let op = &e.services.ops.data_transfer;
    let limit = tokio::time::Duration::from_secs(2);
    let direct = tokio::time::timeout(limit, op.transfer(&req))
        .await
        .expect("direct transfer must not hang")
        .unwrap_err();
    let staged = tokio::time::timeout(limit, op.prepare_transfer(&req))
        .await
        .expect("staged transfer must not hang on bad mapping")
        .unwrap_err();
    assert_eq!(staged.code, direct.code);
    assert_eq!(staged.code, ErrorCode::BadRequest);

    // Ensure no leaked staging files and no stuck active tasks or sessions
    let sql_dir = e.services.store.home().sql_files_dir();
    let leftover: Vec<_> = std::fs::read_dir(&sql_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    assert!(leftover.is_empty(), "leftover staging files: {leftover:?}");
    assert!(!e.services.has_active_tasks().await);
}

// ============================================================================
// #18 (transfer path): Conflict SKIP counts actual written & skipped rows
// ============================================================================

#[tokio::test]
async fn fix_18_transfer_skip_counts_actual_written_and_skipped_rows() {
    let e = TestEnv::new("fix18");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(d, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1), (2)").await;
    e.exec(d, "INSERT INTO dest VALUES (1)").await;

    let res = e
        .services
        .ops
        .data_transfer
        .transfer(&transfer_req(s, d, ImportConflictMode::Skip))
        .await
        .unwrap();
    assert_eq!(
        e.query(d, "SELECT COUNT(*) FROM dest").await[0][0],
        CellValue::Int(2)
    );
    assert_eq!(res.rows_transferred, 1);
    assert_eq!(res.rows_read, 2);
    assert_eq!(res.rows_skipped, 1);
    assert!(res.count_exact);

    // Same-SQLite connection path also reports exact counts
    e.exec(s, "CREATE TABLE dest_local (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(s, "INSERT INTO dest_local VALUES (1)").await;
    let mut same_req = transfer_req(s, s, ImportConflictMode::Skip);
    same_req.target_table = "dest_local".into();
    let res_same = e
        .services
        .ops
        .data_transfer
        .transfer(&same_req)
        .await
        .unwrap();
    assert_eq!(res_same.rows_transferred, 1);
    assert_eq!(res_same.rows_read, 2);
    assert_eq!(res_same.rows_skipped, 1);
    assert!(res_same.count_exact);
}

// ============================================================================
// #19: Same-SQLite transfer wraps user source_sql with LIMIT/OFFSET cleanly across 1 & multiple pages
// ============================================================================

#[tokio::test]
async fn fix_19_same_sqlite_transfer_handles_limited_and_offset_and_multipage_queries() {
    let e = TestEnv::new("fix19");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(
        s,
        "WITH RECURSIVE x(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM x WHERE n<1300) INSERT INTO items SELECT n FROM x",
    )
    .await;

    // Case 1: Single-page query with LIMIT 1
    e.exec(s, "CREATE TABLE dst1 (id INTEGER PRIMARY KEY)")
        .await;
    let mut req1 = transfer_req(s, s, ImportConflictMode::Insert);
    req1.source_table = None;
    req1.source_sql = Some("SELECT id FROM items ORDER BY id LIMIT 1".into());
    req1.target_table = "dst1".into();
    let res1 = e.services.ops.data_transfer.transfer(&req1).await.unwrap();
    assert_eq!(res1.rows_transferred, 1);
    assert_eq!(
        e.query(s, "SELECT id FROM dst1").await,
        vec![vec![CellValue::Int(1)]]
    );

    // Case 2: Multi-page query (> 1000 rows) with ORDER BY + LIMIT + OFFSET
    e.exec(s, "CREATE TABLE dst2 (id INTEGER PRIMARY KEY)")
        .await;
    let mut req2 = transfer_req(s, s, ImportConflictMode::Insert);
    req2.source_table = None;
    req2.source_sql = Some("SELECT id FROM items ORDER BY id LIMIT 1150 OFFSET 50".into());
    req2.target_table = "dst2".into();
    let res2 = e.services.ops.data_transfer.transfer(&req2).await.unwrap();
    assert_eq!(res2.rows_transferred, 1150);
    assert_eq!(
        e.query(s, "SELECT COUNT(*), MIN(id), MAX(id) FROM dst2")
            .await,
        vec![vec![
            CellValue::Int(1150),
            CellValue::Int(51),
            CellValue::Int(1200)
        ]]
    );
}

// ============================================================================
// #21: Heterogeneous PK diff warns & suppresses conflicting sync SQL while preserving leading zeros
// ============================================================================

#[tokio::test]
async fn fix_21_heterogeneous_pk_suppresses_conflicting_script_and_preserves_leading_zeros() {
    let e = TestEnv::new("fix21");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(s, "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT)")
        .await;
    e.exec(d, "CREATE TABLE items (id TEXT PRIMARY KEY, name TEXT)")
        .await;
    e.exec(s, "INSERT INTO items VALUES (1, 'a')").await;
    e.exec(d, "INSERT INTO items VALUES ('1', 'a')").await;

    let res = e
        .services
        .ops
        .data_diff
        .compare_data(&DataDiffRequest {
            source_connection_id: s,
            source_schema: Some("main".into()),
            source_table: "items".into(),
            target_connection_id: d,
            target_schema: Some("main".into()),
            target_table: "items".into(),
            include_delete: true,
            max_rows: None,
            actor: Some("tester".into()),
        })
        .await
        .unwrap();
    assert!(
        res.sync_script.is_empty(),
        "incompatible PK types must not generate conflicting INSERT/DELETE script: {}",
        res.sync_script
    );
    assert!(
        !res.warnings.is_empty(),
        "incompatible PK types must emit a clear warning"
    );

    // Homogeneous TEXT PKs with meaningful leading zeros MUST remain distinct and produce valid sync SQL
    e.exec(s, "CREATE TABLE codes (code TEXT PRIMARY KEY, val TEXT)")
        .await;
    e.exec(d, "CREATE TABLE codes (code TEXT PRIMARY KEY, val TEXT)")
        .await;
    e.exec(s, "INSERT INTO codes VALUES ('001', 'zero'), ('1', 'one')")
        .await;
    e.exec(d, "INSERT INTO codes VALUES ('1', 'one')").await;

    let res_text = e
        .services
        .ops
        .data_diff
        .compare_data(&DataDiffRequest {
            source_connection_id: s,
            source_schema: Some("main".into()),
            source_table: "codes".into(),
            target_connection_id: d,
            target_schema: Some("main".into()),
            target_table: "codes".into(),
            include_delete: true,
            max_rows: None,
            actor: Some("tester".into()),
        })
        .await
        .unwrap();
    assert_eq!(res_text.identical_count, 1);
    assert_eq!(res_text.source_only_count, 1);
    assert_eq!(res_text.target_only_count, 0);
    assert!(
        res_text.sync_script.contains("'001'"),
        "leading-zero TEXT key must be preserved verbatim: {}",
        res_text.sync_script
    );
}

// ============================================================================
// #22: Migration package BLOB L3/L2 verification & cross-dialect binary digest parity
// ============================================================================

#[tokio::test]
async fn fix_22_package_l3_verifies_blobs_empty_blob_null_and_encoded_looking_text() {
    let e = TestEnv::new("fix22");
    let (s, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (d, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(
        s,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, payload BLOB, note TEXT)",
    )
    .await;
    e.exec(
        s,
        "INSERT INTO items VALUES \
         (1, X'ABCD', '0xabcd'), \
         (2, X'', 'base64:q80='), \
         (3, NULL, '\\xabcd')",
    )
    .await;

    let m = &e.services.ops.migration;
    let exported = m
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: s,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: None,
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap();
    let art = exported.artifact.unwrap();

    let imported = m
        .import_from_artifact(ImportArtifactRequest {
            artifact_id: art.id,
            target_connection_id: d,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(imported.job.status, "COMPLETED");
    assert_eq!(imported.job.verify_status.as_deref(), Some("PASSED"));
    assert_eq!(
        e.query(
            s,
            "SELECT id, typeof(payload), hex(payload), note FROM items ORDER BY id"
        )
        .await,
        e.query(
            d,
            "SELECT id, typeof(payload), hex(payload), note FROM items ORDER BY id"
        )
        .await
    );

    // Changing a single byte in the target BLOB MUST cause L3 verification to FAIL
    e.exec(d, "UPDATE items SET payload = X'ABCE' WHERE id = 1")
        .await;
    let reverify = m
        .verify_job(imported.job.id, VerificationLevel::L3FullHash)
        .await
        .unwrap();
    assert!(
        !reverify.passed,
        "1-byte BLOB mutation must fail L3 verification"
    );

    // Also verify L2Sampled detects mismatch and passes when restored
    e.exec(d, "UPDATE items SET payload = X'ABCD' WHERE id = 1")
        .await;
    let reverify_l2 = m
        .verify_job(imported.job.id, VerificationLevel::L2Sampled)
        .await
        .unwrap();
    assert!(reverify_l2.passed);
}

#[test]
fn fix_22_canonical_binary_digest_matches_across_pg_hex_sqlite_hex_and_zqlb_bytes() {
    let mask = [false, true, false];

    // Package ZqlbCell bytes
    let mut pkg_acc = RowDigestAccumulator::new();
    pkg_acc.add_zqlb_row(
        &[
            ZqlbCell::Int64(1),
            ZqlbCell::Bytes(vec![0xAB, 0xCD]),
            ZqlbCell::String("0xabcd".into()),
        ],
        &mask,
    );
    pkg_acc.add_zqlb_row(
        &[
            ZqlbCell::Int64(2),
            ZqlbCell::Bytes(vec![]),
            ZqlbCell::String("base64:q80=".into()),
        ],
        &mask,
    );
    pkg_acc.add_zqlb_row(
        &[
            ZqlbCell::Int64(3),
            ZqlbCell::Null,
            ZqlbCell::String("\\xabcd".into()),
        ],
        &mask,
    );

    // SQLite / MySQL / MSSQL / JDBC representation ("0x...")
    let mut hex0x_acc = RowDigestAccumulator::new();
    hex0x_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(1),
            CellValue::from("0xabcd"),
            CellValue::from("0xabcd"),
        ],
        &mask,
    );
    hex0x_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(2),
            CellValue::from("0x"),
            CellValue::from("base64:q80="),
        ],
        &mask,
    );
    hex0x_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(3),
            CellValue::Null,
            CellValue::from("\\xabcd"),
        ],
        &mask,
    );

    // PostgreSQL bytea representation ("\\x...")
    let mut pg_acc = RowDigestAccumulator::new();
    pg_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(1),
            CellValue::from("\\xabcd"),
            CellValue::from("0xabcd"),
        ],
        &mask,
    );
    pg_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(2),
            CellValue::from("\\x"),
            CellValue::from("base64:q80="),
        ],
        &mask,
    );
    pg_acc.add_row_with_binary_mask(
        &[
            CellValue::Int(3),
            CellValue::Null,
            CellValue::from("\\xabcd"),
        ],
        &mask,
    );

    assert_eq!(pkg_acc.finish(), hex0x_acc.finish());
    assert_eq!(hex0x_acc.finish(), pg_acc.finish());

    // Plain text column containing "0xabcd" MUST NOT match "base64:q80=" (no mis-decoding on text cols!)
    let mut txt_hex = RowDigestAccumulator::new();
    txt_hex.add_row_with_binary_mask(
        &[CellValue::Int(1), CellValue::from("0xabcd")],
        &[false, false],
    );
    let mut txt_b64 = RowDigestAccumulator::new();
    txt_b64.add_row_with_binary_mask(
        &[CellValue::Int(1), CellValue::from("base64:q80=")],
        &[false, false],
    );
    assert_ne!(txt_hex.finish(), txt_b64.finish());

    // Empty BLOB MUST remain distinct from NULL
    let mut empty_blob = RowDigestAccumulator::new();
    empty_blob.add_row_with_binary_mask(&[CellValue::from("0x")], &[true]);
    let mut null_blob = RowDigestAccumulator::new();
    null_blob.add_row_with_binary_mask(&[CellValue::Null], &[true]);
    assert_ne!(empty_blob.finish(), null_blob.finish());
}

// ============================================================================
// #23: MigrationOptions defaults stay consistent across omitted, {}, partial, and explicit false
// ============================================================================

#[test]
fn fix_23_migration_options_defaults_match_across_omitted_empty_and_partial_json() {
    // DirectMigrationRequest
    let omitted: DirectMigrationRequest = serde_json::from_value(serde_json::json!({
        "sourceConnectionId": 1,
        "targetConnectionId": 2,
        "conflictMode": MigrationConflictMode::Fail
    }))
    .unwrap();
    let empty_obj: DirectMigrationRequest = serde_json::from_value(serde_json::json!({
        "sourceConnectionId": 1,
        "targetConnectionId": 2,
        "conflictMode": MigrationConflictMode::Fail,
        "options": {}
    }))
    .unwrap();
    let partial: DirectMigrationRequest = serde_json::from_value(serde_json::json!({
        "sourceConnectionId": 1,
        "targetConnectionId": 2,
        "conflictMode": MigrationConflictMode::Fail,
        "options": { "concurrency": 2, "productionConfirmation": "prod-db" }
    }))
    .unwrap();
    let explicit_false: DirectMigrationRequest = serde_json::from_value(serde_json::json!({
        "sourceConnectionId": 1,
        "targetConnectionId": 2,
        "conflictMode": MigrationConflictMode::Fail,
        "options": { "createIndexes": false }
    }))
    .unwrap();

    assert!(omitted.options.create_indexes);
    assert_eq!(
        omitted.options.create_indexes,
        empty_obj.options.create_indexes
    );
    assert_eq!(omitted.options.concurrency, empty_obj.options.concurrency);
    assert!(partial.options.create_indexes);
    assert_eq!(partial.options.concurrency, Some(2));
    assert!(!explicit_false.options.create_indexes);

    // ImportArtifactRequest
    let imp_empty: ImportArtifactRequest = serde_json::from_value(serde_json::json!({
        "artifactId": 9,
        "targetConnectionId": 2,
        "conflictMode": MigrationConflictMode::Fail,
        "options": { "verificationLevel": "L3_FULL_HASH" }
    }))
    .unwrap();
    assert!(imp_empty.options.create_indexes);
    assert_eq!(imp_empty.options.concurrency, Some(4));

    // MigrationAssessRequest
    let assess_empty: MigrationAssessRequest = serde_json::from_value(serde_json::json!({
        "sourceConnectionId": 1,
        "targetConnectionId": 2,
        "options": {}
    }))
    .unwrap();
    assert!(assess_empty.options.create_indexes);
    assert_eq!(assess_empty.options.concurrency, Some(4));
}

// ============================================================================
// #30 (transfer path): Non-streaming drivers (ClickHouse) use bounded paged queries instead of full-table load
// ============================================================================

#[tokio::test]
async fn fix_30_non_streaming_clickhouse_transfer_uses_paged_subquery_reads() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let captured_sql = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let captured_bg = captured_sql.clone();

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let cap = captured_bg.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body_part = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
                cap.lock().await.push(body_part.clone());

                let resp_body = if body_part.contains("system.columns") {
                    r#"{"meta":[{"name":"name","type":"String"},{"name":"type","type":"String"},{"name":"is_in_primary_key","type":"UInt8"},{"name":"default_expression","type":"String"},{"name":"comment","type":"String"}],"data":[["id","Int64",1,"",""],["val","String",0,"",""]]}"#.to_string()
                } else if body_part.contains("OFFSET 0") {
                    // Page 1: return full page of 1000 rows to force page 2 fetch
                    let rows: Vec<String> = (1..=1000).map(|i| format!("[{i},\"v{i}\"]")).collect();
                    format!(
                        r#"{{"meta":[{{"name":"id","type":"Int64"}},{{"name":"val","type":"String"}}],"data":[{}]}}"#,
                        rows.join(",")
                    )
                } else if body_part.contains("OFFSET 1000") {
                    // Page 2: final 5 rows (< 1000 -> stops pagination)
                    let rows: Vec<String> =
                        (1001..=1005).map(|i| format!("[{i},\"v{i}\"]")).collect();
                    format!(
                        r#"{{"meta":[{{"name":"id","type":"Int64"}},{{"name":"val","type":"String"}}],"data":[{}]}}"#,
                        rows.join(",")
                    )
                } else {
                    r#"{"meta":[],"data":[]}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            });
        }
    });

    let e = TestEnv::new("fix30-ch");
    let ch_src = e
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "ch-src".into(),
            db_type: DbType::ClickHouse,
            jdbc_url: format!("jdbc:clickhouse://127.0.0.1:{port}/default"),
            username: "default".into(),
            password: None,
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Native,
            group_name: None,
            tags: None,
            default_schema: Some("default".into()),
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap()
        .id;
    let (dst, _) = e.create_sqlite_conn("dst", Environment::Dev, false);
    e.exec(dst, "CREATE TABLE dest (id INTEGER PRIMARY KEY, val TEXT)")
        .await;

    // 1. Direct transfer with user SQL containing LIMIT: must wrap subquery + issue paged LIMIT 1000 OFFSET 0 / 1000
    let mut req = transfer_req(ch_src, dst, ImportConflictMode::Insert);
    req.source_schema = Some("default".into());
    req.source_table = None;
    req.source_sql = Some("SELECT id, val FROM events ORDER BY id LIMIT 1005".into());

    let res = e.services.ops.data_transfer.transfer(&req).await.unwrap();
    assert_eq!(res.rows_transferred, 1005);
    assert_eq!(
        e.query(dst, "SELECT COUNT(*), MIN(id), MAX(id) FROM dest")
            .await,
        vec![vec![
            CellValue::Int(1005),
            CellValue::Int(1),
            CellValue::Int(1005)
        ]]
    );

    // 2. Staged prepare_transfer also uses bounded pages for ClickHouse
    let staged = e
        .services
        .ops
        .data_transfer
        .prepare_transfer(&req)
        .await
        .unwrap();
    assert_eq!(staged.rows_staged, 1005);

    server.abort();

    let queries = captured_sql.lock().await;
    let data_queries: Vec<&String> = queries
        .iter()
        .filter(|q| q.contains("zql_transfer_src"))
        .collect();
    assert!(
        data_queries
            .iter()
            .any(|q| q.contains("LIMIT 1000 OFFSET 0")),
        "expected paged OFFSET 0 query on non-streaming ClickHouse source: {queries:?}"
    );
    assert!(
        data_queries
            .iter()
            .any(|q| q.contains("LIMIT 1000 OFFSET 1000")),
        "expected paged OFFSET 1000 query on non-streaming ClickHouse source: {queries:?}"
    );
    assert!(
        !queries
            .iter()
            .any(|q| q.contains("LIMIT 1005") && !q.contains("zql_transfer_src")),
        "must not execute unwrapped full-table query on non-streaming driver: {queries:?}"
    );
}

// ============================================================================
// Round 2 regressions: #22 (mixed BLOB/TEXT fidelity), #05 (special unique indexes),
// #07 (generated columns in migration), #08 (same-SQLite duplicate alias & colon names)
// ============================================================================

#[tokio::test]
async fn fix_22_sqlite_mixed_blob_text_artifact_and_direct_migration_preserve_storage_class_and_l3()
{
    let e = TestEnv::new("fix22-mixed-blob");
    let (src, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (dst_art, _) = e.create_sqlite_conn("dst-art", Environment::Dev, false);
    let (dst_dir, _) = e.create_sqlite_conn("dst-dir", Environment::Dev, false);

    e.exec(
        src,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, payload BLOB)",
    )
    .await;
    e.exec(
        src,
        "INSERT INTO items VALUES \
            (1, '0xABCD'), \
            (2, X'ABCD'), \
            (3, X''), \
            (4, ''), \
            (5, NULL), \
            (6, 'base64:q80='), \
            (7, '\\xabcd')",
    )
    .await;

    let expected = e
        .query(
            src,
            "SELECT id, typeof(payload), hex(payload) FROM items ORDER BY id",
        )
        .await;

    // 1. Artifact export -> import + L3
    let exported = e
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: src,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: None,
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap();
    let artifact = exported.artifact.unwrap();
    let imported = e
        .services
        .ops
        .migration
        .import_from_artifact(ImportArtifactRequest {
            artifact_id: artifact.id,
            target_connection_id: dst_art,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(imported.job.status, "COMPLETED");
    assert_eq!(imported.job.verify_status.as_deref(), Some("PASSED"));
    assert_eq!(
        e.query(
            dst_art,
            "SELECT id, typeof(payload), hex(payload) FROM items ORDER BY id",
        )
        .await,
        expected,
        "artifact import must preserve exact SQLite storage classes and bytes"
    );

    // Tampering row 1 on target from TEXT '0xABCD' to BLOB X'ABCD' MUST cause L3 to FAIL
    e.exec(dst_art, "UPDATE items SET payload = X'ABCD' WHERE id = 1")
        .await;
    let reverify = e
        .services
        .ops
        .migration
        .verify_job(imported.job.id, VerificationLevel::L3FullHash)
        .await
        .unwrap();
    assert!(
        !reverify.passed,
        "L3 must detect storage class mismatch between TEXT '0xABCD' and BLOB X'ABCD'"
    );

    // 2. Direct online migration + L3
    let direct = e
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src,
            source_schema: Some("main".into()),
            target_connection_id: dst_dir,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(direct.job.status, "COMPLETED");
    assert_eq!(direct.job.verify_status.as_deref(), Some("PASSED"));
    assert_eq!(
        e.query(
            dst_dir,
            "SELECT id, typeof(payload), hex(payload) FROM items ORDER BY id",
        )
        .await,
        expected,
        "direct migration must preserve exact SQLite storage classes and bytes"
    );
}

#[tokio::test]
async fn fix_05_special_unique_indexes_preserved_same_dialect_and_blocked_cross_dialect() {
    for schema in [Some("main".to_string()), None] {
        let e = TestEnv::new("fix05-special");
        let (src, _) = e.create_sqlite_conn("src", Environment::Dev, false);
        let (dst, _) = e.create_sqlite_conn("dst", Environment::Dev, false);

        e.exec(
            src,
            "CREATE TABLE items (id INTEGER PRIMARY KEY, code TEXT)",
        )
        .await;
        e.exec(src, "CREATE UNIQUE INDEX primary_email ON items(code)")
            .await;
        e.exec(src, "CREATE UNIQUE INDEX expr_code ON items(lower(code))")
            .await;
        e.exec(
            src,
            "CREATE TABLE scoped (id INTEGER PRIMARY KEY, code TEXT)",
        )
        .await;
        e.exec(
            src,
            "CREATE UNIQUE INDEX by_pos_code ON scoped(code) WHERE id > 0",
        )
        .await;
        e.exec(src, "INSERT INTO items VALUES (1, 'Abc')").await;
        e.exec(
            src,
            "INSERT INTO scoped VALUES (-1, 'dup'), (-2, 'dup'), (1, 'pos')",
        )
        .await;

        let direct = e
            .services
            .ops
            .migration
            .start_direct_migration(DirectMigrationRequest {
                source_connection_id: src,
                source_schema: schema.clone(),
                target_connection_id: dst,
                target_schema: schema.clone(),
                tables: vec![],
                conflict_mode: MigrationConflictMode::Fail,
                options: MigrationOptions {
                    create_indexes: true,
                    verification_level: VerificationLevel::L3FullHash,
                    ..Default::default()
                },
                actor: "tester".into(),
            })
            .await
            .unwrap();
        assert_eq!(direct.job.status, "COMPLETED");
        assert_eq!(direct.job.verify_status.as_deref(), Some("PASSED"));

        // Verify both primary_email and lower(code) exist & enforce uniqueness on target
        let items_idxs = e
            .query(
                dst,
                "SELECT sql FROM sqlite_master WHERE type='index' AND tbl_name='items' AND sql LIKE 'CREATE UNIQUE%'",
            )
            .await;
        assert_eq!(items_idxs.len(), 2, "got: {items_idxs:?}");
        assert!(
            items_idxs.iter().any(|r| r[0]
                .as_display_string()
                .to_ascii_lowercase()
                .contains("lower(code)")),
            "missing expression unique index: {items_idxs:?}"
        );
        assert!(
            e.exec_result(dst, "INSERT INTO items VALUES (2, 'abc')")
                .await
                .is_err(),
            "expression unique index lower(code) must reject case-insensitive duplicate"
        );

        // Verify partial unique index preserves WHERE id > 0 (allows duplicates for id <= 0, rejects for id > 0)
        let scoped_idxs = e
            .query(
                dst,
                "SELECT sql FROM sqlite_master WHERE type='index' AND tbl_name='scoped' AND sql LIKE 'CREATE UNIQUE%'",
            )
            .await;
        assert_eq!(scoped_idxs.len(), 1, "got: {scoped_idxs:?}");
        assert!(
            scoped_idxs[0][0]
                .as_display_string()
                .to_ascii_lowercase()
                .replace(' ', "")
                .contains("whereid>0"),
            "partial index lost WHERE predicate: {scoped_idxs:?}"
        );
        e.exec(dst, "INSERT INTO scoped VALUES (-3, 'dup')").await;
        assert!(
            e.exec_result(dst, "INSERT INTO scoped VALUES (2, 'pos')")
                .await
                .is_err(),
            "partial unique index must reject duplicate for id > 0"
        );

        // Cross-dialect assessment to MySQL MUST block unique partial/expression indexes rather than silently dropping/widening
        let assess = e
            .services
            .ops
            .migration
            .assess(&MigrationAssessRequest {
                source_connection_id: Some(src),
                source_artifact_id: None,
                source_schema: schema.clone(),
                target_connection_id: None,
                target_db_type: Some(DbType::MySql),
                target_schema: Some("app".into()),
                tables: vec![],
                options: MigrationOptions {
                    create_indexes: true,
                    ..Default::default()
                },
            })
            .await
            .unwrap();
        assert!(
            !assess.ready,
            "cross-dialect migration with unsupported unique expression/partial indexes must not be ready"
        );
        assert!(
            assess.tables.iter().all(|t| !t.blocking_issues.is_empty()),
            "both tables must report blocking issues: {:?}",
            assess.tables
        );
    }
}

#[tokio::test]
async fn fix_07_generated_columns_preserved_in_direct_and_artifact_migration_and_blocked_cross_dialect()
 {
    let e = TestEnv::new("fix07-generated");
    let (src, _) = e.create_sqlite_conn("src", Environment::Dev, false);
    let (dst_dir, _) = e.create_sqlite_conn("dst-dir", Environment::Dev, false);
    let (dst_art, _) = e.create_sqlite_conn("dst-art", Environment::Dev, false);

    e.exec(
        src,
        "CREATE TABLE items (\
            id INTEGER PRIMARY KEY, \
            code TEXT, \
            calc_v INT GENERATED ALWAYS AS (id + 10) VIRTUAL, \
            calc_s INT GENERATED ALWAYS AS (id * 2) STORED NOT NULL\
        )",
    )
    .await;
    e.exec(src, "INSERT INTO items(id, code) VALUES (1, 'a')")
        .await;

    // 1. Direct online migration preserves generated definitions and computes new & updated rows
    let direct = e
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src,
            source_schema: Some("main".into()),
            target_connection_id: dst_dir,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                create_indexes: true,
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(direct.job.status, "COMPLETED");
    assert_eq!(direct.job.verify_status.as_deref(), Some("PASSED"));

    e.exec(dst_dir, "INSERT INTO items(id, code) VALUES (2, 'b')")
        .await;
    assert_eq!(
        e.query(dst_dir, "SELECT calc_v, calc_s FROM items WHERE id = 2")
            .await,
        vec![vec![CellValue::Int(12), CellValue::Int(4)]]
    );
    e.exec(dst_dir, "UPDATE items SET id = 5 WHERE id = 1")
        .await;
    assert_eq!(
        e.query(dst_dir, "SELECT calc_v, calc_s FROM items WHERE id = 5")
            .await,
        vec![vec![CellValue::Int(15), CellValue::Int(10)]]
    );

    // 2. Artifact export -> import also preserves generated columns
    let exported = e
        .services
        .ops
        .migration
        .export_to_artifact(ExportArtifactRequest {
            source_connection_id: src,
            source_schema: Some("main".into()),
            tables: vec![],
            artifact_name: None,
            storage_profile_id: None,
            remote_path: None,
            options: MigrationOptions::default(),
            actor: "tester".into(),
        })
        .await
        .unwrap();
    let artifact = exported.artifact.unwrap();
    let imported = e
        .services
        .ops
        .migration
        .import_from_artifact(ImportArtifactRequest {
            artifact_id: artifact.id,
            target_connection_id: dst_art,
            target_schema: Some("main".into()),
            tables: vec![],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                create_indexes: true,
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .unwrap();
    assert_eq!(imported.job.status, "COMPLETED");
    assert_eq!(imported.job.verify_status.as_deref(), Some("PASSED"));
    e.exec(dst_art, "INSERT INTO items(id, code) VALUES (3, 'c')")
        .await;
    assert_eq!(
        e.query(dst_art, "SELECT calc_v, calc_s FROM items WHERE id = 3")
            .await,
        vec![vec![CellValue::Int(13), CellValue::Int(6)]]
    );

    // 3. Cross-dialect assessment MUST block rather than silently downgrading generated columns
    let cross = e
        .services
        .ops
        .migration
        .assess(&MigrationAssessRequest {
            source_connection_id: Some(src),
            source_artifact_id: None,
            source_schema: Some("main".into()),
            target_connection_id: None,
            target_db_type: Some(DbType::PostgreSql),
            target_schema: Some("public".into()),
            tables: vec![],
            options: MigrationOptions::default(),
        })
        .await
        .unwrap();
    assert!(!cross.ready);
    assert!(
        !cross.tables[0].blocking_issues.is_empty(),
        "cross-dialect generated columns must report blocking issues"
    );
}

#[tokio::test]
async fn fix_08_sqlite_same_db_transfer_rejects_duplicate_aliases_and_allows_colon_columns() {
    let e = TestEnv::new("fix08-same-sqlite");
    let (db, _) = e.create_sqlite_conn("same", Environment::Dev, false);

    e.exec(db, "CREATE TABLE items (a INTEGER, b INTEGER)")
        .await;
    e.exec(db, "INSERT INTO items VALUES (1, 2), (3, 4)").await;
    e.exec(db, "CREATE TABLE dest (id INTEGER PRIMARY KEY)")
        .await;
    e.exec(
        db,
        r#"CREATE TABLE colon_dest ("id" INTEGER PRIMARY KEY, "a:1" INTEGER)"#,
    )
    .await;
    e.exec(
        db,
        r#"CREATE TABLE id_colon_dest ("id" INTEGER PRIMARY KEY, "id:1" INTEGER)"#,
    )
    .await;

    // 1. Duplicate alias in same-DB SQLite transfer MUST be rejected before any write
    for sql in [
        "SELECT a AS id, b AS id FROM items",
        "SELECT a AS id, b AS id FROM items LIMIT 1",
    ] {
        let mut req = transfer_req(db, db, ImportConflictMode::Insert);
        req.source_table = None;
        req.source_sql = Some(sql.into());
        let err = e
            .services
            .ops
            .data_transfer
            .transfer(&req)
            .await
            .expect_err("duplicate aliases must be rejected on same-db SQLite transfer");
        assert_eq!(err.code, ErrorCode::BadRequest);
        assert!(
            e.query(db, "SELECT id FROM dest").await.is_empty(),
            "target must remain empty after duplicate alias rejection"
        );
    }

    // 2. Legitimate colon-containing column aliases MUST NOT be falsely flagged
    let mut colon_req = transfer_req(db, db, ImportConflictMode::Insert);
    colon_req.source_table = None;
    colon_req.source_sql =
        Some(r#"SELECT a AS "id", b AS "a:1" FROM items ORDER BY a LIMIT 2"#.into());
    colon_req.target_table = "colon_dest".into();
    let res = e
        .services
        .ops
        .data_transfer
        .transfer(&colon_req)
        .await
        .unwrap();
    assert_eq!(res.rows_transferred, 2);
    assert_eq!(
        e.query(db, r#"SELECT "id", "a:1" FROM colon_dest ORDER BY "id""#)
            .await,
        vec![
            vec![CellValue::Int(1), CellValue::Int(2)],
            vec![CellValue::Int(3), CellValue::Int(4)],
        ]
    );

    // 3. Legitimate `"id"` + `"id:1"` pair MUST also transfer cleanly without confusion
    let mut id_colon_req = transfer_req(db, db, ImportConflictMode::Insert);
    id_colon_req.source_table = None;
    id_colon_req.source_sql =
        Some(r#"SELECT a AS "id", b AS "id:1" FROM items ORDER BY a LIMIT 1"#.into());
    id_colon_req.target_table = "id_colon_dest".into();
    let res2 = e
        .services
        .ops
        .data_transfer
        .transfer(&id_colon_req)
        .await
        .unwrap();
    assert_eq!(res2.rows_transferred, 1);
    assert_eq!(
        e.query(db, r#"SELECT "id", "id:1" FROM id_colon_dest"#)
            .await,
        vec![vec![CellValue::Int(1), CellValue::Int(2)]]
    );
}
