use super::*;
use std::time::Duration;
use zql_store::StorageProfileRequest;

fn direct(source: i64, target: i64) -> DirectMigrationRequest {
    DirectMigrationRequest {
        source_connection_id: source,
        target_connection_id: target,
        source_schema: None,
        target_schema: None,
        tables: vec![],
        conflict_mode: MigrationConflictMode::Truncate,
        options: MigrationOptions {
            verification_level: VerificationLevel::L3FullHash,
            ..Default::default()
        },
        actor: "tester".into(),
    }
}

fn export(source: i64) -> ExportArtifactRequest {
    ExportArtifactRequest {
        source_connection_id: source,
        source_schema: None,
        tables: vec![],
        artifact_name: None,
        storage_profile_id: None,
        remote_path: None,
        options: MigrationOptions::default(),
        actor: "tester".into(),
    }
}

fn restore(target: i64, path: &std::path::Path) -> RestoreStartRequest {
    RestoreStartRequest {
        source_kind: "UPLOAD".into(),
        source_id: 1,
        source_name: "test.sql".into(),
        source_file_path: path.display().to_string(),
        target_connection_id: target,
        conflict_mode: "OVERWRITE".into(),
        namespace_mapping: None,
        production_confirmation: None,
        actor: Some("tester".into()),
    }
}

#[tokio::test]
async fn same_database_rejected_before_destructive_ddl_including_retry() {
    let env = TestEnv::new("overlap");
    let (src, path) = env.create_sqlite_conn("source", Environment::Dev, false);
    let (alias, alias_path) = env.create_sqlite_conn("alias", Environment::Dev, false);
    let (dst, _) = env.create_sqlite_conn("target", Environment::Dev, false);
    env.exec(src, "CREATE TABLE t(id INTEGER)").await;
    env.exec(src, "INSERT INTO t VALUES(42)").await;
    std::fs::hard_link(&path, &alias_path).unwrap();
    let migration = &env.services.ops.migration;
    for target in [src, alias] {
        for mode in [
            MigrationConflictMode::Truncate,
            MigrationConflictMode::Recreate,
        ] {
            let mut req = direct(src, target);
            req.conflict_mode = mode;
            if target == alias {
                req.target_schema = Some("main".into());
            }
            for &locale in zql_core::i18n::Locale::ALL {
                let error = zql_ops::i18n::with_locale_async(
                    locale,
                    migration.start_direct_migration(req.clone()),
                )
                .await
                .unwrap_err();
                assert_eq!(error.status, 400);
                assert_eq!(error.code, ErrorCode::BadRequest);
                assert_eq!(
                    error.message,
                    zql_ops::i18n::migration::MigrationMsg::OverlappingTables.get(locale)
                );
                if locale == zql_core::i18n::Locale::En {
                    assert!(!zql_core::i18n::contains_cjk(&error.message));
                }
            }
            assert_eq!(
                env.query(src, "SELECT id FROM t").await,
                vec![vec![CellValue::Int(42)]]
            );
        }
    }
    assert!(migration.list_jobs(10).unwrap().is_empty());

    // 首次写入因列不匹配失败，随后目标重新指向源文件。重试仍须重新检查。
    env.exec(dst, "CREATE TABLE t(other INTEGER)").await;
    let failed = migration
        .start_direct_migration(direct(src, dst))
        .await
        .unwrap();
    assert_eq!(failed.job.failed_items, 1);
    env.services
        .store
        .with_conn(|conn| {
            conn.execute(
                "UPDATE migration_job SET target_connection_id=?1 WHERE id=?2",
                rusqlite::params![alias, failed.job.id],
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
    for &locale in zql_core::i18n::Locale::ALL {
        let error = zql_ops::i18n::with_locale_async(
            locale,
            migration.retry_failed(failed.job.id, "tester"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.status, 400);
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert_eq!(
            error.message,
            zql_ops::i18n::migration::MigrationMsg::OverlappingTables.get(locale)
        );
    }
    assert_eq!(
        env.query(src, "SELECT id FROM t").await,
        vec![vec![CellValue::Int(42)]]
    );
}

#[tokio::test]
async fn overwrite_parses_quoted_and_qualified_names_before_any_drop() {
    let env = TestEnv::new("overwrite");
    let (dst, _) = env.create_sqlite_conn("target", Environment::Dev, false);
    env.exec(dst, "CREATE TABLE orders(id INTEGER)").await;
    env.exec(dst, "INSERT INTO orders VALUES(42)").await;
    let sql = r#"CREATE TABLE "orders archive"(id INTEGER);
        CREATE TABLE main."orders.archive"(id INTEGER);
        CREATE TABLE "orders""archive"(id INTEGER);"#;
    for name in [
        r#""orders archive""#,
        r#""orders.archive""#,
        r#""orders""archive""#,
    ] {
        env.exec(dst, &format!("CREATE TABLE {name}(old INTEGER)"))
            .await;
    }
    let path = env.root.join("restore.sql");
    std::fs::write(&path, sql).unwrap();
    let service = &env.services.ops.restore;
    let pf = service
        .preflight_inspect(
            &path,
            dst,
            None,
            None,
            None,
            Some(zql_core::RestoreConflictMode::Overwrite),
        )
        .await
        .unwrap();
    assert_eq!(pf.conflicting_tables.len(), 3);
    assert!(!pf.conflicting_tables.contains(&"orders".to_string()));
    let req = restore(dst, &path);
    let job = service.execute_restore(&req).await.unwrap();
    assert_eq!(job.status, "SUCCESS", "{:?}", job.message);
    for name in [
        r#""orders archive""#,
        r#""orders.archive""#,
        r#""orders""archive""#,
    ] {
        assert!(
            env.query(dst, &format!("SELECT id FROM {name}"))
                .await
                .is_empty()
        );
    }
    std::fs::write(&path, "CREATE TABLE orders(id INTEGER); CREATE TABLE bad (").unwrap();
    assert!(service.execute_restore(&req).await.is_err());
    assert_eq!(
        env.query(dst, "SELECT id FROM orders").await,
        vec![vec![CellValue::Int(42)]]
    );
}

#[tokio::test]
async fn single_session_backup_preserves_blob_storage_and_last_recoverable_copy() {
    let env = TestEnv::new("blob-retention");
    let store = &env.services.store;
    store.update_remote_pool_settings(1).unwrap();
    let (src, _) = env.create_sqlite_conn("source", Environment::Dev, false);
    let (dst, _) = env.create_sqlite_conn("target", Environment::Dev, false);
    env.exec(src, "CREATE TABLE t(id INTEGER PRIMARY KEY, payload BLOB)")
        .await;
    env.exec(src, "INSERT INTO t(payload) VALUES(X''),(X'00FF'),('0x00ff'),(X'FE8081'),(NULL),('a'||char(0)||'z')").await;
    let inspect = "SELECT typeof(payload), hex(payload) FROM t ORDER BY id";
    let expected = env.query(src, inspect).await;
    let base = store.home().backups_dir();
    std::fs::create_dir_all(&base).unwrap();
    let mut storage = StorageProfileRequest {
        name: "local".into(),
        storage_type: "LOCAL".into(),
        base_path: Some(base.join(".").display().to_string()),
        enabled: true,
        ..Default::default()
    };
    let sp = store.create_storage_profile(&storage).unwrap();
    let backup = &env.services.ops.backup;
    let task = backup
        .create_task(
            &BackupTaskRequest {
                name: "keep-one".into(),
                connection_id: src,
                scope: "TABLE".into(),
                table_name: Some("t".into()),
                backup_method: "LOGICAL".into(),
                retention_count: Some(1),
                storage_profile_id: Some(sp.id),
                enabled: true,
                ..Default::default()
            },
            "tester",
        )
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), backup.run_task(task.id, "tester"))
        .await
        .expect("单连接池不应发生嵌套借用")
        .unwrap();
    assert_eq!(first.status, "SUCCESS", "{:?}", first.message);
    assert_eq!(first.upload_status.as_deref(), Some("UPLOADED"));
    let path = PathBuf::from(first.remote_path.as_ref().unwrap());
    assert!(path.is_file());

    let blocked = env.root.join("blocked");
    std::fs::write(&blocked, b"occupied").unwrap();
    storage.base_path = Some(blocked.display().to_string());
    store.update_storage_profile(sp.id, &storage).unwrap();
    let pending = backup.run_task(task.id, "tester").await.unwrap();
    assert_eq!(pending.upload_status.as_deref(), Some("FAILED"));
    storage.base_path = Some(base.display().to_string());
    store.update_storage_profile(sp.id, &storage).unwrap();
    let cancelled = backup.submit(task.id, "tester".into()).await.unwrap();
    assert!(backup.cancel_run(&cancelled).await);
    tokio::time::timeout(Duration::from_secs(5), async {
        while env.services.ops.coordinator.has_active_tasks().await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        store.get_backup_history(cancelled.id).unwrap().status,
        "CANCELLED"
    );
    env.exec(src, "DROP TABLE t").await;
    for _ in 0..2 {
        assert_eq!(
            backup.run_task(task.id, "tester").await.unwrap().status,
            "FAILED"
        );
    }
    assert_eq!(store.get_backup_history(first.id).unwrap(), first);
    assert!(backup.verify_history(&first, "tester").await.unwrap().valid);
    let job = env
        .services
        .ops
        .restore
        .execute_restore(&restore(dst, &path))
        .await
        .unwrap();
    assert_eq!(job.status, "SUCCESS", "{:?}", job.message);
    assert_eq!(env.query(dst, inspect).await, expected);
    let retried = backup.retry_upload(&pending, "tester").await.unwrap();
    assert_eq!(retried.upload_status.as_deref(), Some("UPLOADED"));
    assert!(
        backup
            .verify_history(&retried, "tester")
            .await
            .unwrap()
            .valid
    );
}

#[tokio::test]
async fn export_read_error_on_second_page_never_publishes_package() {
    let env = TestEnv::new("export-failed");
    let (src, _) = env.create_sqlite_conn("source", Environment::Dev, false);
    env.exec(src, "CREATE TABLE t(id INTEGER)").await;
    let migration = &env.services.ops.migration;
    migration
        .assess(&MigrationAssessRequest {
            source_connection_id: Some(src),
            source_artifact_id: None,
            source_schema: None,
            target_connection_id: None,
            target_db_type: None,
            target_schema: None,
            tables: vec![],
            options: MigrationOptions::default(),
        })
        .await
        .unwrap();
    // 外部 DDL 变更保留评估时的元数据，第二页才触发 SQLite 算术错误。
    env.exec(src, "DROP TABLE t").await;
    env.exec(
        src,
        "CREATE VIEW t AS WITH RECURSIVE seq(n) AS (
        SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<10001)
        SELECT CASE WHEN n=10001 THEN abs(-9223372036854775808) ELSE n END AS id FROM seq",
    )
    .await;
    assert_eq!(
        env.query(src, "SELECT * FROM t LIMIT 1 OFFSET 9999").await[0][0],
        CellValue::Int(10000)
    );
    let remote = env.root.join("remote");
    let storage = env
        .services
        .store
        .create_storage_profile(&StorageProfileRequest {
            name: "remote".into(),
            storage_type: "LOCAL".into(),
            base_path: Some(remote.display().to_string()),
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let mut req = export(src);
    req.storage_profile_id = Some(storage.id);
    assert!(migration.export_to_artifact(req).await.is_err());
    let job = migration.list_jobs(1).unwrap().remove(0);
    assert_eq!(job.status, "FAILED");
    assert_eq!(job.failed_items, 1);
    assert!(job.output_artifact_id.is_none());
    assert!(migration.list_artifacts(10).unwrap().is_empty());
    assert!(!remote.exists() || remote.read_dir().unwrap().next().is_none());
    assert!(
        env.services
            .store
            .home()
            .migrations_dir()
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn migration_production_source_and_target_confirmed_independently() {
    let env = TestEnv::new("migration-confirm");
    let (src, _) = env.create_sqlite_conn("prod-a", Environment::Prod, false);
    let (dst, _) = env.create_sqlite_conn("prod-b", Environment::Prod, false);
    let (dev, _) = env.create_sqlite_conn("dev", Environment::Dev, false);
    env.exec(src, "CREATE TABLE t(id INTEGER)").await;
    env.exec(src, "INSERT INTO t VALUES(1)").await;
    let service = &env.services.ops.migration;
    for (source, target) in [
        (None, Some("prod-b")),
        (Some("prod-a"), None),
        (Some("bad"), Some("prod-b")),
        (Some("prod-a"), Some("bad")),
    ] {
        let mut req = direct(src, dst);
        req.options.source_production_confirmation = source.map(str::to_owned);
        req.options.production_confirmation = target.map(str::to_owned);
        assert_eq!(
            service.start_direct_migration(req).await.unwrap_err().code,
            ErrorCode::ProductionConfirmationRequired
        );
    }
    for id in [dev, dst] {
        let mut req = direct(src, id);
        req.options.source_production_confirmation = Some("prod-a".into());
        if id == dst {
            req.options.production_confirmation = Some("prod-b".into());
        }
        let summary = service.start_direct_migration(req).await.unwrap();
        assert_eq!(summary.job.status, "COMPLETED");
        assert!(!summary.job.options_json.contains("prod-"));
    }
    let mut req = export(src);
    assert_eq!(
        service
            .export_to_artifact(req.clone())
            .await
            .unwrap_err()
            .code,
        ErrorCode::ProductionConfirmationRequired
    );
    req.options.source_production_confirmation = Some("prod-a".into());
    assert!(
        service
            .export_to_artifact(req)
            .await
            .unwrap()
            .artifact
            .is_some()
    );
}

#[tokio::test]
async fn cancel_during_l3_verification_finishes_coordinator_and_job_together() {
    let env = TestEnv::new("migration-cancel");
    let (src, _) = env.create_sqlite_conn("source", Environment::Dev, false);
    let (dst, _) = env.create_sqlite_conn("target", Environment::Dev, false);
    env.exec(src, "CREATE TABLE t(id INTEGER)").await;
    env.exec(
        src,
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n < 2000)
        INSERT INTO t SELECT n FROM seq",
    )
    .await;
    let migration = &env.services.ops.migration;
    let coordinator = &env.services.ops.coordinator;
    let monitor = async {
        loop {
            let snapshot = coordinator.snapshot(None).await;
            if snapshot
                .items
                .iter()
                .any(|item| item.phase.as_deref() == Some("VERIFY"))
            {
                assert_eq!(snapshot.migrations, 1);
                assert!(coordinator.has_active_tasks().await);
                let job = migration.list_jobs(1).unwrap().remove(0);
                assert_eq!(job.status, "RUNNING");
                assert_eq!(job.phase.as_deref(), Some("VERIFY"));
                assert!(job.finished_at.is_none());
                assert!(migration.cancel_job(job.id).await);
                break;
            }
            tokio::task::yield_now().await;
        }
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(migration.start_direct_migration(direct(src, dst)), monitor)
    })
    .await
    .unwrap();
    let summary = result.unwrap();
    assert_eq!(summary.job.status, "CANCELLED");
    assert_eq!(summary.job.phase.as_deref(), Some("DONE"));
    assert!(summary.job.verify_status.is_none());
    assert!(!coordinator.has_active_tasks().await);
}

#[cfg(unix)]
#[tokio::test]
async fn native_mysql_append_refuses_before_client_receives_ddl() {
    use std::os::unix::fs::PermissionsExt;
    let env = TestEnv::new("mysql-append");
    let conn = env
        .services
        .store
        .create_connection(&ConnectionRequest {
            name: "mysql-test".into(),
            db_type: DbType::MySql,
            jdbc_url: "jdbc:mysql://localhost:3306/demo".into(),
            username: "tester".into(),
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
    let path = env.root.join("dump.sql");
    let client = env.root.join("mysql");
    let log = env.root.join("client-input");
    std::fs::write(
        &path,
        "DROP TABLE t; CREATE TABLE t(id INTEGER); INSERT INTO t VALUES(1);",
    )
    .unwrap();
    std::fs::write(&client, format!("#!/bin/sh\ncat > '{}'\n", log.display())).unwrap();
    std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut req = restore(conn.id, &path);
    req.conflict_mode = "APPEND".into();
    let service = &env.services.ops.restore;
    for format in ["MYSQL", "SQL"] {
        let error = service
            .execute_restore_with_options(
                &req,
                false,
                &zql_ops::RestoreNativeOptions {
                    tool_path: Some(client.display().to_string()),
                    use_native_tool: true,
                    file_format: Some(format.into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        assert!(error.message.contains("APPEND"));
        assert!(!log.exists());
    }
}

#[tokio::test]
async fn jdbc_h2_logical_backup_roundtrip_lob_boundaries_and_scoped_overwrite() {
    let Some(jar) = std::env::var_os("ZQL_TEST_H2_JAR")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    else {
        eprintln!(
            "SKIPPED jdbc_h2_logical_backup_roundtrip_lob_boundaries_and_scoped_overwrite: ZQL_TEST_H2_JAR not configured"
        );
        return;
    };
    let env = TestEnv::new("h2-logical");
    let store = &env.services.store;
    let drivers_dir = store.home().drivers_dir();
    if zql_engine::drivers::registry::find_java_bin(&drivers_dir).is_none() {
        eprintln!(
            "SKIPPED jdbc_h2_logical_backup_roundtrip_lob_boundaries_and_scoped_overwrite: Java 17+ runtime not found"
        );
        return;
    }
    if zql_engine::drivers::registry::find_jdbc_agent_jar(&drivers_dir).is_none() {
        eprintln!(
            "SKIPPED jdbc_h2_logical_backup_roundtrip_lob_boundaries_and_scoped_overwrite: ZQL_JDBC_AGENT_JAR not configured"
        );
        return;
    }
    let _iso = zql_engine::drivers::registry::isolate_drivers_root(
        &drivers_dir,
        zql_engine::drivers::registry::DriverIsolationPolicy {
            isolate_from_host_env: false,
            disable_auto_download: true,
        },
    );
    std::fs::copy(
        &jar,
        store
            .home()
            .jdbc_drivers_dir()
            .join(jar.file_name().unwrap()),
    )
    .unwrap();
    let create = |name: &str| {
        store
            .create_connection(&ConnectionRequest {
                name: name.into(),
                db_type: DbType::H2,
                jdbc_url: format!(
                    "jdbc:h2:mem:{};DB_CLOSE_DELAY=-1",
                    uuid::Uuid::new_v4().simple()
                ),
                username: "sa".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("PUBLIC".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap()
            .id
    };
    let src = create("source");
    let dst = create("target");
    env.exec(src, "CREATE TABLE LOBS (ID INT, C CLOB, B BLOB)")
        .await;
    for (index, delta) in [-1, 0, 1].into_iter().enumerate() {
        env.exec(
            src,
            &format!(
                "INSERT INTO LOBS VALUES ({index}, REPEAT('a', {}), CAST(REPEAT('b', {}) AS BLOB))",
                262144 + delta,
                65536 + delta
            ),
        )
        .await;
    }
    let inspect = "SELECT C,B FROM LOBS ORDER BY ID";
    let expected = env.query(src, inspect).await;
    for (index, row) in expected.iter().enumerate() {
        assert!(row[0] == CellValue::from("a".repeat(262143 + index)));
        assert!(row[1] == CellValue::from(format!("0x{}", "62".repeat(65535 + index))));
    }
    let backup = &env.services.ops.backup;
    let task = backup
        .create_task(
            &BackupTaskRequest {
                name: "h2-logical".into(),
                connection_id: src,
                scope: "TABLE".into(),
                schema_name: Some("PUBLIC".into()),
                table_name: Some("LOBS".into()),
                backup_method: "LOGICAL".into(),
                enabled: true,
                ..Default::default()
            },
            "tester",
        )
        .unwrap();
    let result = backup.run_task(task.id, "tester").await.unwrap();
    assert_eq!(result.status, "SUCCESS", "{:?}", result.message);
    let mut req = restore(
        dst,
        std::path::Path::new(result.file_path.as_ref().unwrap()),
    );
    req.conflict_mode = "SAFE".into();
    let service = &env.services.ops.restore;
    let job = service.execute_restore(&req).await.unwrap();
    assert_eq!(job.status, "SUCCESS", "{:?}", job.message);
    assert!(env.query(dst, inspect).await == expected);
    env.exec(dst, "CREATE SCHEMA OTHER").await;
    env.exec(dst, "CREATE TABLE OTHER.LOBS (OLD_ID INTEGER)")
        .await;
    let sql = env.root.join("schema.sql");
    std::fs::write(&sql, r#"CREATE TABLE "OTHER"."LOBS" (ID INTEGER);"#).unwrap();
    let job = service.execute_restore(&restore(dst, &sql)).await.unwrap();
    assert_eq!(job.status, "SUCCESS", "{:?}", job.message);
    assert!(env.query(dst, "SELECT ID FROM OTHER.LOBS").await.is_empty());
    assert!(env.query(dst, inspect).await == expected);

    // 同一库内带引号的大小写不同表允许迁移，不能误把源表视为目标。
    env.exec(dst, "CREATE TABLE ITEMS (ID INTEGER)").await;
    env.exec(dst, "INSERT INTO ITEMS VALUES (7)").await;
    env.services
        .engine
        .metadata
        .invalidate_connection(dst)
        .await;
    let mut req = direct(dst, dst);
    req.tables = vec!["ITEMS".into()];
    req.options.identifier_case_policy = zql_ops::IdentifierCasePolicy::Lower;
    let job = env
        .services
        .ops
        .migration
        .start_direct_migration(req)
        .await
        .unwrap();
    assert_eq!(job.job.status, "COMPLETED", "{:?}", job.items);
    assert_eq!(
        env.query(dst, "SELECT ID FROM ITEMS").await[0][0],
        CellValue::Int(7)
    );
    assert_eq!(
        env.query(dst, r#"SELECT "id" FROM "items""#).await[0][0],
        CellValue::Int(7)
    );
}
