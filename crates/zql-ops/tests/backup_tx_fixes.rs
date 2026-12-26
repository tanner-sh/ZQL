//! Permanent regression tests for backup, restore, scheduled query, SQL file commit handoff,
//! connection pool cancellation safety, and locale-neutral audit details
//! (issues #02, #03, #06, #11, #25, #26, #27, #28).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::i18n::{Locale, contains_cjk};
use zql_core::{
    CellValue, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode, ExportFormat,
    ScriptEofAction, ScriptTransactionMode,
};
use zql_ops::{
    AppServices, RestoreStartRequest, ScheduledQueryCreateRequest, SqlFileSubmitRequest,
};
use zql_store::{
    AppHome, AuditChainStatus, AuditLogQuery, BackupHistoryRecord, BackupTaskRequest,
    CryptoService, StorageProfileRequest, Store,
};

static RETENTION_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct EnvVarGuard {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}

impl EnvVarGuard {
    fn set(key: &'static str, val: Option<&str>) -> Self {
        let prev = std::env::var_os(key);
        // SAFETY: serialized via `RETENTION_ENV_LOCK` within this dedicated integration test binary.
        unsafe {
            match val {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        Self { key, prev }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        // SAFETY: serialized via `RETENTION_ENV_LOCK` within this dedicated integration test binary.
        unsafe {
            match &self.prev {
                Some(v) => std::env::set_var(self.key, v),
                None => std::env::remove_var(self.key),
            }
        }
    }
}

struct TestEnv {
    root: PathBuf,
    services: Arc<AppServices>,
}

impl TestEnv {
    fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zql-fix-{prefix}-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&root);
        let crypto = Arc::new(CryptoService::new("backup-tx-fixes-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open test store"));
        let services = AppServices::from_store(store);
        Self { root, services }
    }

    fn create_sqlite_conn(&self, name: &str, env: Environment, readonly: bool) -> (i64, PathBuf) {
        let db_path = self.root.join(format!("{name}.db"));
        let conn = self
            .services
            .store
            .create_connection(&sqlite_req(name, &db_path, env, readonly))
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
            .execute_query(sql, &[], 1000, 30, CancellationToken::new())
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

fn sqlite_req(name: &str, path: &Path, env: Environment, readonly: bool) -> ConnectionRequest {
    ConnectionRequest {
        name: name.to_string(),
        db_type: DbType::Sqlite,
        jdbc_url: format!("jdbc:sqlite:{}", path.display()),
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
    }
}

fn sample_backup_req(conn_id: i64, retention_count: Option<i32>) -> BackupTaskRequest {
    BackupTaskRequest {
        name: "nightly".into(),
        connection_id: conn_id,
        scope: "DATABASE".into(),
        schema_name: Some("main".into()),
        table_name: None,
        table_names: vec![],
        backup_method: "LOGICAL".into(),
        tool_path: None,
        extra_args: None,
        native_connect_name: None,
        cron: None,
        schedule_zone: None,
        retention_count,
        storage_profile_id: None,
        remote_path: None,
        enabled: true,
    }
}

#[tokio::test]
async fn fix_02_restore_rejects_embedded_commit_before_writes_and_overwrite_drops() {
    let env = TestEnv::new("fix02-restore");
    let (dst, _) = env.create_sqlite_conn("dst", Environment::Dev, false);
    env.exec(dst, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;

    let restore = &env.services.ops.restore;
    let bad_safe = restore
        .register_upload(
            "commit_mid.sql",
            b"INSERT INTO items VALUES(1);\nCOMMIT;\nINSERT INTO items VALUES(1);\n",
            Some("sqlite"),
            None,
        )
        .unwrap();
    let err = restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: bad_safe.id,
            source_name: bad_safe.original_name,
            source_file_path: bad_safe.file_path,
            target_connection_id: dst,
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("managed restore must reject embedded COMMIT");
    assert_eq!(err.code, ErrorCode::TransactionStatementUnsupported);
    assert_eq!(
        env.query(dst, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(0),
        "target table must remain completely untouched when restore rejects embedded COMMIT"
    );

    // Overwrite mode must also reject BEFORE dropping the existing table.
    env.exec(dst, "INSERT INTO items VALUES(42)").await;
    let bad_overwrite = restore
        .register_upload(
            "overwrite_commit.sql",
            b"CREATE TABLE items(id INTEGER PRIMARY KEY);\nINSERT INTO items VALUES(1);\nCOMMIT;\nINSERT INTO items VALUES(1);\n",
            Some("sqlite"),
            None,
        )
        .unwrap();
    let err_ow = restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: bad_overwrite.id,
            source_name: bad_overwrite.original_name,
            source_file_path: bad_overwrite.file_path,
            target_connection_id: dst,
            conflict_mode: "OVERWRITE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("OVERWRITE restore must reject embedded COMMIT before dropping tables");
    assert_eq!(err_ow.code, ErrorCode::TransactionStatementUnsupported);
    assert_eq!(
        env.query(dst, "SELECT id FROM items").await,
        vec![vec![CellValue::Int(42)]],
        "existing row must survive rejected OVERWRITE restore"
    );

    // Savepoints remain permitted inside managed restore transactions.
    let savepoint_ok = restore
        .register_upload(
            "savepoint.sql",
            b"SAVEPOINT sp1;\nINSERT INTO items VALUES(99);\nROLLBACK TO sp1;\nRELEASE sp1;\nINSERT INTO items VALUES(100);\n",
            Some("sqlite"),
            None,
        )
        .unwrap();
    let job = restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: savepoint_ok.id,
            source_name: savepoint_ok.original_name,
            source_file_path: savepoint_ok.file_path,
            target_connection_id: dst,
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("SAVEPOINT inside restore should succeed");
    assert_eq!(job.status, "SUCCESS");
    assert_eq!(
        env.query(dst, "SELECT id FROM items ORDER BY id").await,
        vec![vec![CellValue::Int(42)], vec![CellValue::Int(100)]]
    );
}

#[tokio::test]
async fn fix_03_per_task_retention_days_overrides_global_env_in_both_directions() {
    let _guard = RETENTION_ENV_LOCK.lock().await;
    let env = TestEnv::new("fix03-retention");
    let (src, _) = env.create_sqlite_conn("src", Environment::Dev, false);
    env.exec(src, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;

    let task = env
        .services
        .ops
        .backup
        .create_task(&sample_backup_req(src, None), "tester")
        .unwrap();

    // 1. Legacy JSON (30 days) overrides shorter global env (7 days), matching review_03.
    let _env_7 = EnvVarGuard::set("ZQL_BACKUP_RETENTION_DAYS", Some("7"));
    let legacy_map = BTreeMap::from([(task.id.to_string(), 30u32)]);
    let legacy_path = env
        .services
        .store
        .home()
        .data_dir()
        .join("backup-retention-days.json");
    std::fs::write(
        &legacy_path,
        serde_json::to_vec_pretty(&legacy_map).unwrap(),
    )
    .unwrap();

    let mut base_hist = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .unwrap();
    let old_14d_path = env
        .services
        .store
        .home()
        .backups_dir()
        .join("fourteen-days-old.sql");
    std::fs::copy(base_hist.file_path.as_ref().unwrap(), &old_14d_path).unwrap();
    base_hist.id = 0;
    base_hist.file_path = Some(old_14d_path.display().to_string());
    base_hist.started_at = (chrono::Utc::now() - chrono::Duration::days(14)).to_rfc3339();
    base_hist.finished_at = Some(base_hist.started_at.clone());
    let old_14d = env
        .services
        .store
        .insert_backup_history(&base_hist)
        .unwrap();

    let fresh = env
        .services
        .ops
        .backup
        .run_task(task.id, "scheduler")
        .await
        .unwrap();
    assert_eq!(fresh.status, "SUCCESS");
    assert!(
        old_14d_path.exists() && env.services.store.get_backup_history(old_14d.id).is_ok(),
        "per-task 30-day policy must protect 14-day backup from 7-day global env"
    );

    // 2. Authoritative SQLite `retention_days` (5 days) overrides longer global env (30 days).
    drop(_env_7);
    let _env_30 = EnvVarGuard::set("ZQL_BACKUP_RETENTION_DAYS", Some("30"));
    let updated = env
        .services
        .ops
        .backup
        .set_task_retention_days(task.id, Some(5))
        .unwrap();
    assert_eq!(updated.retention_days, Some(5));
    let (fresh2, pruned2) = env
        .services
        .ops
        .backup
        .run_task_with_prune_count(task.id, "desktop")
        .await
        .unwrap();
    assert_eq!(fresh2.status, "SUCCESS");
    assert_eq!(pruned2, 1);
    assert!(
        !old_14d_path.exists() && env.services.store.get_backup_history(old_14d.id).is_err(),
        "shorter per-task 5-day SQLite policy must prune 14-day backup even when global env is 30d"
    );

    // 3. Clearing SQLite `retention_days` removes legacy JSON entry and works when global env is unset.
    drop(_env_30);
    let _env_none = EnvVarGuard::set("ZQL_BACKUP_RETENTION_DAYS", None);
    let cleared = env
        .services
        .ops
        .backup
        .set_task_retention_days(task.id, None)
        .unwrap();
    assert_eq!(cleared.retention_days, None);
    assert_eq!(
        env.services.ops.backup.effective_retention_days(&cleared),
        None
    );
}

#[tokio::test]
async fn fix_26_retention_cursor_scans_past_first_thousand_and_preserves_counts() {
    let env = TestEnv::new("fix26-cursor");
    let (src, _) = env.create_sqlite_conn("src", Environment::Dev, false);
    env.exec(src, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;
    let task = env
        .services
        .ops
        .backup
        .create_task(&sample_backup_req(src, None), "tester")
        .unwrap();
    let mut seed = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .unwrap();

    // Insert 1 expired SUCCESS backup with a real file behind 1,005 FAILED records.
    let expired_path = env
        .services
        .store
        .home()
        .backups_dir()
        .join("old-past-1000.sql");
    std::fs::write(&expired_path, b"-- expired").unwrap();
    let mut expired = seed.clone();
    expired.id = 0;
    expired.started_at = "2000-01-01T10:00:00Z".into();
    expired.finished_at = Some(expired.started_at.clone());
    expired.file_path = Some(expired_path.display().to_string());
    let old_row = env.services.store.insert_backup_history(&expired).unwrap();

    seed.id = 0;
    seed.status = "FAILED".into();
    seed.file_path = None;
    for _ in 0..1005 {
        env.services.store.insert_backup_history(&seed).unwrap();
    }

    let pruned = env
        .services
        .ops
        .backup
        .prune_retention(task.id, None, Some(30))
        .await;
    assert_eq!(pruned, 1);
    assert!(!expired_path.exists());
    assert!(env.services.store.get_backup_history(old_row.id).is_err());

    // Verify keep_count accumulates recoverable SUCCESS rows across pages with RUNNING/FAILED mixed in.
    let mut success_rows = Vec::new();
    for idx in 0..4 {
        let p = env
            .services
            .store
            .home()
            .backups_dir()
            .join(format!("keep-{idx}.sql"));
        std::fs::write(&p, format!("-- backup {idx}")).unwrap();
        let rec = env
            .services
            .store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: task.id,
                connection_id: src,
                status: "SUCCESS".into(),
                message: Some("ok".into()),
                file_path: Some(p.display().to_string()),
                remote_path: None,
                storage_profile_id: None,
                staging_file_path: None,
                upload_status: None,
                file_size: Some(12),
                checksum_sha256: None,
                cancel_requested: false,
                started_at: chrono::Utc::now().to_rfc3339(),
                finished_at: Some(chrono::Utc::now().to_rfc3339()),
            })
            .unwrap();
        success_rows.push((rec.id, p));
    }
    // Insert a RUNNING record that must never be pruned or counted toward recoverable copies.
    let running = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src,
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
            started_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
        })
        .unwrap();

    // Keep newest 2 recoverable SUCCESS backups -> oldest 2 of the 4 (plus initial seed) are pruned.
    let pruned_count = env
        .services
        .ops
        .backup
        .prune_retention(task.id, Some(2), None)
        .await;
    assert!(pruned_count >= 2);
    assert!(env.services.store.get_backup_history(running.id).is_ok());
    assert!(!success_rows[0].1.exists());
    assert!(!success_rows[1].1.exists());
    assert!(success_rows[2].1.exists());
    assert!(success_rows[3].1.exists());
}

#[tokio::test]
async fn fix_27_retention_retains_history_on_retryable_delete_failure_and_prunes_on_not_found() {
    let env = TestEnv::new("fix27-delete");
    let (src, _) = env.create_sqlite_conn("src", Environment::Dev, false);
    let task = env
        .services
        .ops
        .backup
        .create_task(&sample_backup_req(src, None), "tester")
        .unwrap();

    let expired_ts = "2000-01-01T00:00:00Z".to_string();

    // 1. Missing storage profile -> cannot verify remote deletion -> retain history, pruned == 0.
    let missing_profile_row = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src,
            status: "SUCCESS".into(),
            message: Some("ok".into()),
            file_path: None,
            remote_path: Some("orphan.sql".into()),
            storage_profile_id: Some(999_999),
            staging_file_path: None,
            upload_status: Some("UPLOADED".into()),
            file_size: Some(10),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: expired_ts.clone(),
            finished_at: Some(expired_ts.clone()),
        })
        .unwrap();
    assert_eq!(
        env.services
            .ops
            .backup
            .prune_retention(task.id, None, Some(30))
            .await,
        0
    );
    assert!(
        env.services
            .store
            .get_backup_history(missing_profile_row.id)
            .is_ok(),
        "history must be retained when storage profile cannot be loaded"
    );

    // 2. Mount-backed SMB profile whose mount directory is offline (501) -> retryable, retain history.
    let mount_path = env.root.join("nas-mount");
    let sp = env
        .services
        .store
        .create_storage_profile(&StorageProfileRequest {
            name: "offline-nas".into(),
            storage_type: "SMB".into(),
            host: "nas.local".into(),
            base_path: Some(mount_path.display().to_string()),
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let mounted_row = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src,
            status: "SUCCESS".into(),
            message: Some("ok".into()),
            file_path: None,
            remote_path: Some("backup-nas.sql".into()),
            storage_profile_id: Some(sp.id),
            staging_file_path: None,
            upload_status: Some("UPLOADED".into()),
            file_size: Some(10),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: expired_ts.clone(),
            finished_at: Some(expired_ts.clone()),
        })
        .unwrap();

    assert_eq!(
        env.services
            .ops
            .backup
            .prune_retention(task.id, None, Some(30))
            .await,
        0,
        "offline mount directory (501) must NOT be treated as NotFound"
    );
    assert!(
        env.services
            .store
            .get_backup_history(mounted_row.id)
            .is_ok()
    );

    // Bring mount online with the remote file present -> retry deletes both file and history.
    std::fs::create_dir_all(&mount_path).unwrap();
    let remote_file = mount_path.join("backup-nas.sql");
    std::fs::write(&remote_file, b"-- remote backup").unwrap();
    assert_eq!(
        env.services
            .ops
            .backup
            .prune_retention(task.id, None, Some(30))
            .await,
        1
    );
    assert!(!remote_file.exists());
    assert!(
        env.services
            .store
            .get_backup_history(mounted_row.id)
            .is_err()
    );

    // 3. When mount is online and remote file was already removed externally (404 NotFound) ->
    // retention cleanly prunes history idempotently.
    let already_gone_row = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src,
            status: "SUCCESS".into(),
            message: Some("ok".into()),
            file_path: None,
            remote_path: Some("already-deleted.sql".into()),
            storage_profile_id: Some(sp.id),
            staging_file_path: None,
            upload_status: Some("UPLOADED".into()),
            file_size: Some(10),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: expired_ts.clone(),
            finished_at: Some(expired_ts),
        })
        .unwrap();
    assert_eq!(
        env.services
            .ops
            .backup
            .prune_retention(task.id, None, Some(30))
            .await,
        1
    );
    assert!(
        env.services
            .store
            .get_backup_history(already_gone_row.id)
            .is_err()
    );
}

#[tokio::test]
async fn fix_06_scheduled_query_invalidates_confirmation_on_rename_redirect_or_env_change() {
    let env = TestEnv::new("fix06-sched");
    let (conn_id, path_a) = env.create_sqlite_conn("oldname", Environment::Prod, false);
    let path_b = env.root.join("other_prod.db");
    let q = &env.services.ops.scheduled_query;

    let task = q
        .create(&ScheduledQueryCreateRequest {
            connection_id: conn_id,
            name: "prod-export".into(),
            sql_text: "SELECT 1".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: Some("oldname".into()),
            actor: Some("tester".into()),
        })
        .unwrap();
    assert!(task.enabled && task.production_confirmed);

    // 1. Harmless metadata edit (description only) must NOT disrupt normal scheduled execution.
    let mut harmless = sqlite_req("oldname", &path_a, Environment::Prod, false);
    harmless.description = Some("updated note".into());
    env.services
        .engine
        .update_connection_checked(conn_id, &harmless, "tester")
        .await
        .unwrap();
    let still_ok = env.services.store.get_scheduled_query(task.id).unwrap();
    assert!(still_ok.enabled && still_ok.production_confirmed);
    let ok_run = q.run_now(&still_ok, "scheduler").await.unwrap();
    assert_eq!(ok_run.status, "SUCCESS");

    // 2. Rename connection -> task is immediately paused & old confirmation cleared; running fails with 409.
    let renamed = sqlite_req("newname", &path_a, Environment::Prod, false);
    env.services
        .engine
        .update_connection_checked(conn_id, &renamed, "tester")
        .await
        .unwrap();
    let loaded_after_rename = env.services.store.get_scheduled_query(task.id).unwrap();
    assert!(!loaded_after_rename.enabled);
    assert!(!loaded_after_rename.production_confirmed);
    let rename_err = q
        .run_now(&loaded_after_rename, "tester")
        .await
        .expect_err("renamed prod connection must require re-confirmation");
    assert_eq!(rename_err.code, ErrorCode::ProductionConfirmationRequired);
    assert_eq!(rename_err.confirmation_text.as_deref(), Some("newname"));

    // Even invoking with a stale pre-rename ScheduledQueryRecord must be rejected!
    let stale_err = q
        .run_now(&still_ok, "scheduler")
        .await
        .expect_err("stale in-memory task record must also fail fingerprint check");
    assert_eq!(stale_err.code, ErrorCode::ProductionConfirmationRequired);

    // 3. Re-confirming under the new name restores normal scheduling.
    let reconfirmed = q
        .save(
            Some(task.id),
            &ScheduledQueryCreateRequest {
                connection_id: conn_id,
                name: task.name.clone(),
                sql_text: task.sql_text.clone(),
                export_format: ExportFormat::Csv,
                cron: task.cron.clone(),
                schedule_zone: Some(task.schedule_zone.clone()),
                enabled: true,
                production_confirmation: Some("newname".into()),
                actor: Some("tester".into()),
            },
        )
        .unwrap();
    assert!(reconfirmed.enabled && reconfirmed.production_confirmed);
    assert_eq!(
        q.run_now(&reconfirmed, "scheduler").await.unwrap().status,
        "SUCCESS"
    );

    // 4. Redirecting `jdbc_url` while keeping the same name also pauses and invalidates confirmation.
    let redirected = sqlite_req("newname", &path_b, Environment::Prod, false);
    env.services
        .engine
        .update_connection_checked(conn_id, &redirected, "tester")
        .await
        .unwrap();
    let loaded_after_redirect = env.services.store.get_scheduled_query(task.id).unwrap();
    assert!(!loaded_after_redirect.enabled);
    assert!(!loaded_after_redirect.production_confirmed);
    let redirect_err = q
        .run_now(&reconfirmed, "scheduler")
        .await
        .expect_err("redirected prod jdbc_url must invalidate confirmation");
    assert_eq!(redirect_err.code, ErrorCode::ProductionConfirmationRequired);

    // 5. Environment promotion Dev -> Prod pauses previously enabled dev scheduled query.
    let (dev_id, dev_path) = env.create_sqlite_conn("promote-me", Environment::Dev, false);
    let dev_task = q
        .create(&ScheduledQueryCreateRequest {
            connection_id: dev_id,
            name: "dev-export".into(),
            sql_text: "SELECT 1".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .unwrap();
    assert!(dev_task.enabled);
    let promoted = sqlite_req("promote-me", &dev_path, Environment::Prod, false);
    env.services
        .engine
        .update_connection_checked(dev_id, &promoted, "tester")
        .await
        .unwrap();
    let after_promote = env.services.store.get_scheduled_query(dev_task.id).unwrap();
    assert!(!after_promote.enabled);
    let promote_err = q
        .run_now(&after_promote, "scheduler")
        .await
        .expect_err("promoted Dev->Prod task must require production confirmation");
    assert_eq!(promote_err.code, ErrorCode::ProductionConfirmationRequired);
}

#[tokio::test]
async fn fix_11_sql_file_commit_outcome_survives_late_cancel_and_audits_truthfully() {
    let env = TestEnv::new("fix11-cancel");
    let (conn_id, db_path) = env.create_sqlite_conn("db", Environment::Dev, false);
    env.exec(conn_id, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;

    // Hold a SQLite SHARED read lock so the script's COMMIT blocks deterministically.
    let hold = env.services.engine.pools.borrow(conn_id).await.unwrap();
    hold.session().begin_transaction().await.unwrap();
    hold.session()
        .execute_query("SELECT * FROM items", &[], 1, 10, CancellationToken::new())
        .await
        .unwrap();

    let file = env.root.join("ok.sql");
    std::fs::write(&file, "INSERT INTO items VALUES(1);").unwrap();
    let req = SqlFileSubmitRequest {
        connection_id: conn_id,
        schema_name: None,
        file_name: "ok.sql".into(),
        file_path: file.display().to_string(),
        delimiter: None,
        transaction_mode: ScriptTransactionMode::Script,
        end_of_file_action: ScriptEofAction::Commit,
        production_confirmation: None,
        unscoped_mutation_confirmed: false,
        actor: Some("tester".into()),
    };
    let services = env.services.clone();
    let job = tokio::spawn(async move { services.ops.sql_file.execute_file(&req).await.unwrap() });

    // Wait until SQLite enters COMMIT wait (`-journal` exists and phase reaches COMMITTING).
    let mut journal = db_path.as_os_str().to_os_string();
    journal.push("-journal");
    for _ in 0..150 {
        if Path::new(&journal).exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(Path::new(&journal).exists());
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let coord = &env.services.ops.coordinator;
    let active = coord.active_tasks_for_connection(conn_id).await;
    assert_eq!(active.len(), 1);
    assert!(coord.cancel(&active[0].id).await);

    hold.session().rollback_transaction().await.unwrap();
    drop(hold);

    let rec = job.await.unwrap();
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(1)
    );
    assert_eq!(rec.transaction_outcome.as_deref(), Some("COMMITTED"));
    assert_eq!(rec.status, "SUCCESS");

    // Audit action must reflect the real committed outcome (`SQL_FILE_SUCCESS`, never `SQL_FILE_CANCELLED`).
    let success_audits = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            action: Some("SQL_FILE_SUCCESS".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(success_audits.len(), 1);
    let cancel_audits = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            action: Some("SQL_FILE_CANCELLED".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(cancel_audits.is_empty());
}

#[tokio::test]
async fn fix_25_pool_wait_cancellation_keeps_waiting_zero() {
    let env = TestEnv::new("fix25-pool");
    let (conn_id, _) = env.create_sqlite_conn("db", Environment::Dev, false);
    env.services.store.update_remote_pool_settings(1).unwrap();
    let pools = &env.services.engine.pools;
    let held = pools.borrow(conn_id).await.unwrap();
    let timed_out =
        tokio::time::timeout(std::time::Duration::from_millis(70), pools.borrow(conn_id)).await;
    assert!(timed_out.is_err());
    drop(held);
    let overview = pools.overview().await;
    assert_eq!(overview.pools[0].waiting, 0);
}

#[tokio::test]
async fn fix_28_audit_details_are_locale_neutral_across_all_locales() {
    let env = TestEnv::new("fix28-audit");
    let (conn_id, _) = env.create_sqlite_conn("db", Environment::Dev, false);
    env.exec(conn_id, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;

    // 1. Scheduled query runs across ZhCn / ZhTw / En must produce identical ASCII audit detail.
    let q = &env.services.ops.scheduled_query;
    let task = q
        .create(&ScheduledQueryCreateRequest {
            connection_id: conn_id,
            name: "sample".into(),
            sql_text: "SELECT 1".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .unwrap();
    for &locale in Locale::ALL {
        let rec = zql_ops::i18n::with_locale_async(locale, q.run_now(&task, "tester"))
            .await
            .unwrap();
        assert_eq!(rec.status, "SUCCESS");
    }
    let sched_events = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            action: Some("SCHEDULED_QUERY_RUN".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sched_events.len(), 3);
    let d0 = sched_events[0].detail.as_deref().unwrap();
    assert_eq!(sched_events[1].detail.as_deref(), Some(d0));
    assert_eq!(sched_events[2].detail.as_deref(), Some(d0));
    assert!(
        !contains_cjk(d0),
        "audit detail must be locale-neutral ASCII: {d0}"
    );

    // 2. SQL file executions across ZhCn / ZhTw / En must also produce identical ASCII audit detail.
    let sql_path = env.root.join("noop.sql");
    std::fs::write(&sql_path, "SELECT 1;").unwrap();
    for &locale in Locale::ALL {
        let rec = zql_ops::i18n::with_locale_async(
            locale,
            env.services
                .ops
                .sql_file
                .execute_file(&SqlFileSubmitRequest {
                    connection_id: conn_id,
                    schema_name: None,
                    file_name: "noop.sql".into(),
                    file_path: sql_path.display().to_string(),
                    delimiter: None,
                    transaction_mode: ScriptTransactionMode::Script,
                    end_of_file_action: ScriptEofAction::Commit,
                    production_confirmation: None,
                    unscoped_mutation_confirmed: false,
                    actor: Some("tester".into()),
                }),
        )
        .await
        .unwrap();
        assert_eq!(rec.status, "SUCCESS");
    }
    let file_events = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            action: Some("SQL_FILE_SUCCESS".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(file_events.len(), 3);
    let fd0 = file_events[0].detail.as_deref().unwrap();
    assert_eq!(file_events[1].detail.as_deref(), Some(fd0));
    assert_eq!(file_events[2].detail.as_deref(), Some(fd0));
    assert!(
        !contains_cjk(fd0),
        "SQL file audit detail must be ASCII: {fd0}"
    );

    // 3. Audit SHA-256 hash chain must remain completely valid.
    let verify = env.services.store.verify_audit_chain().unwrap();
    assert_eq!(verify.status, AuditChainStatus::Valid);
}

#[tokio::test]
async fn fix_07_backup_and_restore_sqlite_table_with_generated_columns() {
    let env = TestEnv::new("fix07-gen-backup");
    let (src, _) = env.create_sqlite_conn("src", Environment::Dev, false);
    let (dst, _) = env.create_sqlite_conn("dst", Environment::Dev, false);

    env.exec(
        src,
        "CREATE TABLE gen_items ( \
            v_prefix TEXT GENERATED ALWAYS AS ('p-' || name) VIRTUAL, \
            id INTEGER PRIMARY KEY, \
            qty INTEGER NOT NULL, \
            doubled INTEGER GENERATED ALWAYS AS (qty * 2) STORED, \
            name TEXT NOT NULL \
        )",
    )
    .await;
    env.exec(
        src,
        "INSERT INTO gen_items (id, qty, name) VALUES (1, 5, 'alpha'), (2, 12, 'beta')",
    )
    .await;

    let backup_svc = &env.services.ops.backup;
    let task = backup_svc
        .create_task(&sample_backup_req(src, None), "tester")
        .unwrap();
    let hist = backup_svc.run_task(task.id, "tester").await.unwrap();
    assert_eq!(hist.status, "SUCCESS");

    let sql_path = hist.file_path.as_deref().expect("backup file path");
    let sql_text = std::fs::read_to_string(sql_path).expect("read backup sql");
    assert!(
        sql_text.contains("INSERT INTO"),
        "expected logical backup INSERT statements: {sql_text}"
    );
    assert!(
        !sql_text.contains("\"v_prefix\",") && !sql_text.contains(", \"doubled\""),
        "generated columns must be omitted from INSERT column list: {sql_text}"
    );

    let restore_svc = &env.services.ops.restore;
    let restore_job = restore_svc
        .execute_restore(&RestoreStartRequest {
            source_kind: "BACKUP".into(),
            source_id: hist.id,
            source_name: task.name.clone(),
            source_file_path: sql_path.to_string(),
            target_connection_id: dst,
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("restoring SQLite table with generated columns must succeed");
    assert_eq!(restore_job.status, "SUCCESS");

    let rows = env
        .query(
            dst,
            "SELECT id, name, qty, v_prefix, doubled FROM gen_items ORDER BY id",
        )
        .await;
    assert_eq!(
        rows,
        vec![
            vec![
                CellValue::Int(1),
                CellValue::String("alpha".into()),
                CellValue::Int(5),
                CellValue::String("p-alpha".into()),
                CellValue::Int(10),
            ],
            vec![
                CellValue::Int(2),
                CellValue::String("beta".into()),
                CellValue::Int(12),
                CellValue::String("p-beta".into()),
                CellValue::Int(24),
            ],
        ]
    );
}
