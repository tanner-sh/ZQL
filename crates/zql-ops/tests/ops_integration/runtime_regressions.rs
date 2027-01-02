use super::*;

#[tokio::test]
async fn archive_overwrite_refreshes_only_replaced_pool_and_metadata() {
    let env = TestEnv::new("archive-overwrite");
    let svc = &env.services;
    let (id, path) = env.create_sqlite_conn("target", Environment::Dev, false);
    let (other, _) = env.create_sqlite_conn("unrelated", Environment::Dev, false);
    rusqlite::Connection::open(path)
        .unwrap()
        .execute("CREATE TABLE archived(id INTEGER)", [])
        .unwrap();
    let pass = "test-archive-passphrase";
    let archive = svc.export_config_archive(pass, Some(&[id])).unwrap();
    svc.store
        .update_connection(
            id,
            &ConnectionRequest {
                name: "target".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", env.root.join("before.db").display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            },
        )
        .unwrap();
    env.exec(id, "CREATE TABLE before_import(id INTEGER)").await;
    env.exec(other, "CREATE TEMP TABLE untouched(id INTEGER)")
        .await;
    let metadata = &svc.engine.metadata;
    assert_eq!(
        metadata.list_all_objects(id, None).await.unwrap()[0].name,
        "before_import"
    );
    assert!(
        svc.import_config_archive(&archive, "wrong-passphrase", true)
            .await
            .is_err()
    );
    assert_eq!(svc.engine.pools.overview().await.active_pools, 2);
    assert_eq!(
        svc.import_config_archive(&archive, pass, true)
            .await
            .unwrap()
            .updated,
        1
    );
    assert_eq!(svc.engine.pools.overview().await.active_pools, 1);
    assert_eq!(
        metadata.list_all_objects(id, None).await.unwrap()[0].name,
        "archived"
    );
    env.exec(id, "INSERT INTO archived VALUES(1)").await;
    assert_eq!(
        env.query(id, "SELECT id FROM archived").await[0][0],
        CellValue::Int(1)
    );
    assert!(
        env.query(other, "SELECT id FROM untouched")
            .await
            .is_empty()
    );
}

fn managed_file(env: &TestEnv, id: i64, schema: &str) -> SqlFileSubmitRequest {
    SqlFileSubmitRequest {
        connection_id: id,
        schema_name: Some(schema.into()),
        file_name: "managed.sql".into(),
        file_path: env.root.join("managed.sql").display().to_string(),
        delimiter: None,
        transaction_mode: ScriptTransactionMode::Script,
        end_of_file_action: ScriptEofAction::Rollback,
        production_confirmation: None,
        unscoped_mutation_confirmed: false,
        actor: Some("tester".into()),
    }
}

#[tokio::test]
async fn managed_files_reject_embedded_commit_and_report_real_rollback_outcomes() {
    let env = TestEnv::new("managed-file");
    let (id, _) = env.create_sqlite_conn("files", Environment::Dev, false);
    env.exec(id, "CREATE TABLE items(id INTEGER PRIMARY KEY)")
        .await;
    let mut request = managed_file(&env, id, "main");
    let files = &env.services.ops.sql_file;
    std::fs::write(&request.file_path, "INSERT INTO items VALUES(1); COMMIT;").unwrap();
    for confirmed in [false, true] {
        request.unscoped_mutation_confirmed = confirmed;
        let err = files.execute_file(&request).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::TransactionStatementUnsupported);
    }
    std::fs::write(&request.file_path, "SAVEPOINT s; INSERT INTO items VALUES(1); ROLLBACK TO s; RELEASE s; INSERT INTO items VALUES(2);").unwrap();
    let rolled = files.execute_file(&request).await.unwrap();
    assert_eq!(rolled.status, "SUCCESS");
    assert_eq!(rolled.transaction_outcome.as_deref(), Some("ROLLED_BACK"));
    assert_eq!(rolled.rollback_count, 1);
    assert!(env.query(id, "SELECT id FROM items").await.is_empty());

    // SQLite 在唯一约束冲突时自动结束事务，随后的显式回滚应如实报告失败。
    std::fs::write(
        &request.file_path,
        "INSERT INTO items VALUES(3); INSERT OR ROLLBACK INTO items VALUES(3);",
    )
    .unwrap();
    for &locale in zql_core::i18n::Locale::ALL {
        let failed = zql_ops::i18n::with_locale_async(locale, files.execute_file(&request))
            .await
            .unwrap();
        assert_eq!(failed.status, "FAILED");
        assert_eq!(
            failed.transaction_outcome.as_deref(),
            Some("ROLLBACK_FAILED")
        );
        assert_eq!(failed.rollback_count, 0);
        let message = failed.message.unwrap();
        assert!(message.contains("UNIQUE"), "{message}");
        let expected_marker = match locale {
            zql_core::i18n::Locale::ZhCn => "事务回滚失败",
            zql_core::i18n::Locale::ZhTw => "交易回滾失敗",
            zql_core::i18n::Locale::En => "Transaction rollback failed",
        };
        assert!(
            message.contains(expected_marker),
            "locale={locale}, message={message}"
        );
        if locale == zql_core::i18n::Locale::En {
            assert!(!zql_core::i18n::contains_cjk(&message), "{message}");
        }
        // Clean up the inserted row so the next locale iteration reproduces the same constraint failure
        env.exec(id, "DELETE FROM items").await;
    }

    std::fs::write(&request.file_path, "INSERT INTO items VALUES(4);").unwrap();
    request.schema_name = Some("missing".into());
    request.end_of_file_action = ScriptEofAction::Commit;
    assert!(files.execute_file(&request).await.is_err());
    assert!(env.query(id, "SELECT id FROM items").await.is_empty());
}

#[tokio::test]
async fn scheduled_export_rejects_overflow_and_preserves_last_complete_file() {
    let env = TestEnv::new("export-limit");
    let (id, _) = env.create_sqlite_conn("export", Environment::Dev, false);
    env.exec(id, "CREATE TABLE nums AS WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n < 100000) SELECT n FROM seq").await;
    let service = &env.services.ops.scheduled_query;
    let task = service
        .create(&ScheduledQueryCreateRequest {
            connection_id: id,
            name: "export".into(),
            sql_text: "SELECT n FROM nums".into(),
            export_format: ExportFormat::Csv,
            cron: "0 * * * *".into(),
            schedule_zone: Some("UTC".into()),
            enabled: true,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .unwrap();
    let first = service.run_now(&task, "tester").await.unwrap();
    assert_eq!(first.status, "SUCCESS");
    let path = first.file_path.unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(String::from_utf8_lossy(&bytes).lines().count(), 100001);
    env.exec(id, "INSERT INTO nums VALUES(100001)").await;
    let overflow = service.run_now(&task, "tester").await.unwrap();
    assert_eq!(overflow.status, "FAILED");
    assert!(overflow.file_path.is_none());
    assert!(overflow.message.unwrap().contains("100000"));
    assert_eq!(
        std::fs::read_dir(service.task_export_dir(task.id))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[tokio::test]
async fn jdbc_h2_file_writes_only_to_selected_schema() {
    let Some(jar) = std::env::var_os("ZQL_TEST_H2_JAR")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    else {
        eprintln!(
            "SKIPPED jdbc_h2_file_writes_only_to_selected_schema: ZQL_TEST_H2_JAR not configured"
        );
        return;
    };
    let env = TestEnv::new("h2-namespace");
    let store = &env.services.store;
    let drivers_dir = store.home().drivers_dir();
    if zql_engine::drivers::registry::find_java_bin(&drivers_dir).is_none() {
        eprintln!(
            "SKIPPED jdbc_h2_file_writes_only_to_selected_schema: Java 17+ runtime not found"
        );
        return;
    }
    if zql_engine::drivers::registry::find_jdbc_agent_jar(&drivers_dir).is_none() {
        eprintln!(
            "SKIPPED jdbc_h2_file_writes_only_to_selected_schema: ZQL_JDBC_AGENT_JAR not configured"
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
    let id = store
        .create_connection(&ConnectionRequest {
            name: "h2-file".into(),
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
        .id;
    env.exec(id, "CREATE SCHEMA CHOSEN").await;
    env.exec(id, "CREATE TABLE PUBLIC.ITEMS(ID INT)").await;
    env.exec(id, "CREATE TABLE CHOSEN.ITEMS(ID INT)").await;
    let mut request = managed_file(&env, id, "CHOSEN");
    request.end_of_file_action = ScriptEofAction::Commit;
    std::fs::write(&request.file_path, "INSERT INTO ITEMS VALUES(42);").unwrap();
    let record = env
        .services
        .ops
        .sql_file
        .execute_file(&request)
        .await
        .unwrap();
    assert_eq!(record.status, "SUCCESS");
    assert_eq!(
        env.query(id, "SELECT ID FROM CHOSEN.ITEMS").await[0][0],
        CellValue::Int(42)
    );
    assert!(
        env.query(id, "SELECT ID FROM PUBLIC.ITEMS")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn direct_csv_json_conflicts_and_managed_sql_import() {
    use zql_engine::{ImportFormat, ImportRequest};
    let env = TestEnv::new("import-conflicts");
    let (id, _) = env.create_sqlite_conn("target", Environment::Dev, false);
    env.exec(id, "CREATE TABLE items(id INTEGER PRIMARY KEY, note TEXT)")
        .await;
    let mut request = ImportRequest {
        connection_id: id,
        schema_name: Some("main".into()),
        table_name: "items".into(),
        format: ImportFormat::Sql,
        conflict_mode: ImportConflictMode::Insert,
        payload: b"INSERT INTO items VALUES(1,'early'); COMMIT;".to_vec(),
        production_confirmation: None,
        actor: Some("tester".into()),
    };
    let import = &env.services.engine.import;
    let err = import.execute_import(&request).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::TransactionStatementUnsupported);
    request.payload = b"INSERT INTO items VALUES(1,'early');".to_vec();
    request.schema_name = Some("missing".into());
    assert!(import.execute_import(&request).await.is_err());
    request.schema_name = Some("main".into());
    assert!(env.query(id, "SELECT id FROM items").await.is_empty());
    for (format, bytes) in [
        (ImportFormat::Csv, b"id,note\n1,new\n2,other\n".as_slice()),
        (
            ImportFormat::Json,
            br#"[{"id":1,"note":"new"},{"id":2,"note":"other"}]"#.as_slice(),
        ),
    ] {
        request.format = format;
        request.payload = bytes.to_vec();
        for (mode, expected) in [
            (ImportConflictMode::Skip, "original"),
            (ImportConflictMode::Upsert, "new"),
        ] {
            env.exec(id, "DELETE FROM items WHERE id IN (1,2)").await;
            env.exec(id, "INSERT INTO items VALUES (1,'original')")
                .await;
            request.conflict_mode = mode;
            import.execute_import(&request).await.unwrap();
            assert_eq!(
                env.query(id, "SELECT note FROM items ORDER BY id").await,
                vec![
                    vec![CellValue::String(expected.into())],
                    vec![CellValue::String("other".into())]
                ]
            );
        }
    }
}

#[tokio::test]
async fn wave2b_paged_backup_fk_order_and_sqlite_pragma_select_in_restore_and_sql_file() {
    let env = TestEnv::new("wave2b-paged-backup-pragma");
    let (src_id, _) = env.create_sqlite_conn("paged-src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("paged-dst", Environment::Dev, false);

    // Create child table BEFORE parent (alphabetically `a_child` < `z_parent`) to test FK topological sort (P3-1)
    env.exec(
        src_id,
        "CREATE TABLE z_parent (id INTEGER PRIMARY KEY, label TEXT)",
    )
    .await;
    env.exec(
        src_id,
        "CREATE TABLE a_child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL REFERENCES z_parent(id), note TEXT)",
    )
    .await;
    // Insert 1,200 rows (> LOGICAL_BACKUP_PAGE_SIZE = 1,000) to verify multi-page backup streaming (P1-6)
    let mut parent_vals = Vec::with_capacity(1200);
    let mut child_vals = Vec::with_capacity(1200);
    for i in 1..=1200 {
        parent_vals.push(format!("({i}, 'p-{i}')"));
        child_vals.push(format!("({i}, {i}, 'c-{i}')"));
    }
    for chunk in parent_vals.chunks(200) {
        env.exec(
            src_id,
            &format!(
                "INSERT INTO z_parent (id, label) VALUES {}",
                chunk.join(",")
            ),
        )
        .await;
    }
    for chunk in child_vals.chunks(200) {
        env.exec(
            src_id,
            &format!(
                "INSERT INTO a_child (id, parent_id, note) VALUES {}",
                chunk.join(",")
            ),
        )
        .await;
    }

    let task = env
        .services
        .store
        .create_backup_task(&BackupTaskRequest {
            name: "paged-fk-task".into(),
            connection_id: src_id,
            scope: "SCHEMA".into(),
            schema_name: Some("main".into()),
            table_name: None,
            table_names: vec![],
            backup_method: "LOGICAL".into(),
            tool_path: None,
            extra_args: None,
            native_connect_name: None,
            cron: None,
            schedule_zone: None,
            retention_count: None,
            retention_days: None,
            storage_profile_id: None,
            remote_path: None,
            enabled: true,
        })
        .unwrap();

    let hist = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .expect("paged backup");
    assert_eq!(hist.status, "SUCCESS");
    let sql_path = hist.file_path.clone().expect("local backup file");
    let sql_content = std::fs::read_to_string(&sql_path).unwrap();
    let parent_pos = sql_content.find("CREATE TABLE z_parent").unwrap();
    let child_pos = sql_content.find("CREATE TABLE a_child").unwrap();
    assert!(
        parent_pos < child_pos,
        "FK topological order must emit parent DDL before child DDL"
    );

    // Prepend row-returning PRAGMAs and SELECT valid inside a SQLite transaction to verify P2-8
    let pragma_sql_path = env.root.join("restore_with_pragma.sql");
    std::fs::write(
        &pragma_sql_path,
        format!("PRAGMA foreign_keys;\nPRAGMA user_version;\nSELECT 1;\n{sql_content}"),
    )
    .unwrap();

    let restore_job = env
        .services
        .ops
        .restore
        .execute_restore(&RestoreStartRequest {
            source_kind: "UPLOAD".into(),
            source_id: 1,
            source_name: "restore_with_pragma.sql".into(),
            source_file_path: pragma_sql_path.display().to_string(),
            target_connection_id: dst_id,
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect("restore with PRAGMA + SELECT + 1200 FK rows");
    assert_eq!(restore_job.status, "SUCCESS");

    let count_parent = env.query(dst_id, "SELECT COUNT(*) FROM z_parent").await;
    let count_child = env.query(dst_id, "SELECT COUNT(*) FROM a_child").await;
    assert_eq!(count_parent[0][0], CellValue::Int(1200));
    assert_eq!(count_child[0][0], CellValue::Int(1200));

    // P2-8: execute_file and run_command_window handle PRAGMA & SELECT without ExecuteReturnedResults
    let sf_path = env.root.join("pragma_script.sql");
    std::fs::write(
        &sf_path,
        "PRAGMA journal_mode = WAL;\nSELECT 42;\nCREATE TABLE sf_ok (id INTEGER PRIMARY KEY);\nINSERT INTO sf_ok VALUES (7);\n",
    )
    .unwrap();
    let sf_rec = env
        .services
        .ops
        .sql_file
        .execute_file(&SqlFileSubmitRequest {
            schema_name: None,
            connection_id: dst_id,
            file_name: "pragma_script.sql".into(),
            file_path: sf_path.display().to_string(),
            delimiter: None,
            transaction_mode: ScriptTransactionMode::Autocommit,
            end_of_file_action: ScriptEofAction::Commit,
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("tester".into()),
        })
        .await
        .expect("sql_file with PRAGMA + SELECT");
    assert_eq!(sf_rec.status, "SUCCESS");
    assert_eq!(sf_rec.statement_done, 4);

    let cw_view = env
        .services
        .ops
        .sql_file
        .run_command_window(&CommandWindowRequest {
            connection_id: dst_id,
            script: "PRAGMA journal_mode = WAL;\nSELECT id FROM sf_ok;".into(),
            delimiter: None,
            on_error: "STOP".into(),
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("tester".into()),
        })
        .await
        .expect("command window with PRAGMA + SELECT");
    assert_eq!(cw_view.execution.status, "SUCCESS");
    assert_eq!(cw_view.job.failed_count, 0);
}

#[tokio::test]
async fn wave2b_data_search_single_pool_no_deadlock_and_hard_caps() {
    let env = TestEnv::new("wave2b-data-search-pool1");
    env.services.store.update_remote_pool_settings(1).unwrap();
    let (conn_id, _) = env.create_sqlite_conn("search-pool1", Environment::Dev, false);
    env.exec(
        conn_id,
        "CREATE TABLE big_hits (id INTEGER PRIMARY KEY, txt TEXT)",
    )
    .await;
    let mut vals = Vec::with_capacity(1100);
    for i in 1..=1100 {
        vals.push(format!("({i}, 'needle-match-{i}')"));
    }
    for chunk in vals.chunks(200) {
        env.exec(
            conn_id,
            &format!("INSERT INTO big_hits (id, txt) VALUES {}", chunk.join(",")),
        )
        .await;
    }

    // Clear metadata cache to force uncached `object_detail` with `max_pool_size == 1` (P1-8)
    env.services
        .engine
        .metadata
        .invalidate_connection(conn_id)
        .await;

    let res = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        env.services.ops.data_search.search(&DataSearchRequest {
            connection_id: conn_id,
            schema_name: Some("main".into()),
            keyword: "needle-match".into(),
            max_tables: None,
            max_rows_per_table: Some(0), // P1-8: 0 must fall back to HARD_MAX_SEARCH_ROWS_PER_TABLE (1000)
            time_budget_secs: None,
            production_confirmation: None,
            actor: Some("tester".into()),
        }),
    )
    .await
    .expect("data_search must not self-deadlock on max_pool_size == 1")
    .expect("search succeeds");

    assert_eq!(res.hits.len(), 1);
    assert_eq!(
        res.hits[0].sample_rows.len(),
        zql_ops::data_search::HARD_MAX_SEARCH_ROWS_PER_TABLE
    );
    assert!(res.hits[0].truncated_rows);
    assert!(!res.complete);
}

#[tokio::test]
async fn wave2b_migration_retry_runs_verification_and_data_transfer_blocks_sqlite_blob() {
    let env = TestEnv::new("wave2b-mig-retry-and-transfer");
    let (src_id, _) = env.create_sqlite_conn("mig-src", Environment::Dev, false);
    let (dst_id, _) = env.create_sqlite_conn("mig-dst", Environment::Dev, false);

    env.exec(
        src_id,
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, code TEXT)",
    )
    .await;
    env.exec(src_id, "INSERT INTO orders VALUES (1, 'A'), (2, 'B')")
        .await;

    // Pre-create conflicting table on target so initial Fail run marks `orders` FAILED
    env.exec(
        dst_id,
        "CREATE TABLE orders (id INTEGER PRIMARY KEY, code TEXT)",
    )
    .await;
    env.exec(dst_id, "INSERT INTO orders VALUES (99, 'OLD')")
        .await;

    let first = env
        .services
        .ops
        .migration
        .start_direct_migration(DirectMigrationRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            tables: vec!["orders".into()],
            conflict_mode: MigrationConflictMode::Fail,
            options: MigrationOptions {
                verification_level: VerificationLevel::L3FullHash,
                ..Default::default()
            },
            actor: "tester".into(),
        })
        .await
        .expect("initial migration finishes with FAILED item");
    assert_eq!(first.job.failed_items, 1);

    // Drop the conflicting target table and retry — P2-11 must copy with real detail AND verify
    env.exec(dst_id, "DROP TABLE orders").await;
    let retried = env
        .services
        .ops
        .migration
        .retry_with_confirmations(first.job.id, "tester", None, None)
        .await
        .expect("retry succeeds");
    assert_eq!(retried.job.status, "COMPLETED");
    let verification = retried
        .verification
        .expect("P2-11: retry_with_confirmations must run verify_before_finish");
    assert!(verification.passed);
    assert_eq!(retried.job.verify_status.as_deref(), Some("PASSED"));
    assert_eq!(
        env.query(dst_id, "SELECT COUNT(*) FROM orders").await[0][0],
        CellValue::Int(2)
    );

    // P2-13: DataTransferService rejects SQLite source BLOB column (previously bypassed when type_name == None)
    env.exec(
        src_id,
        "CREATE TABLE blob_src (id INTEGER PRIMARY KEY, raw BLOB)",
    )
    .await;
    env.exec(src_id, "INSERT INTO blob_src VALUES (1, X'DEADBEEF')")
        .await;
    env.exec(
        dst_id,
        "CREATE TABLE blob_dst (id INTEGER PRIMARY KEY, raw TEXT)",
    )
    .await;
    let blob_err = env
        .services
        .ops
        .data_transfer
        .transfer(&DataTransferRequest {
            source_connection_id: src_id,
            source_schema: Some("main".into()),
            source_table: Some("blob_src".into()),
            source_sql: None,
            target_connection_id: dst_id,
            target_schema: Some("main".into()),
            target_table: "blob_dst".into(),
            conflict_mode: ImportConflictMode::Insert,
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: Some("tester".into()),
        })
        .await
        .expect_err("P2-13: SQLite BLOB source column must be rejected");
    assert_eq!(blob_err.status, 400);
}

#[tokio::test]
async fn wave2b_backup_mount_reuse_retention_scope_url_sanitization_and_cancel_persistence() {
    use zql_store::{BackupHistoryRecord, StorageProfileRequest};

    let env = TestEnv::new("wave2b-backup-safety");
    let (src_id, _) = env.create_sqlite_conn("bak-src", Environment::Dev, false);
    env.exec(src_id, "CREATE TABLE t1 (id INTEGER PRIMARY KEY, v TEXT)")
        .await;
    env.exec(src_id, "INSERT INTO t1 VALUES (1, 'hello')").await;

    // P2-7: MountBackedStorage pointing at backups_dir must NOT delete the final backup file!
    let backups_dir = env.services.store.home().backups_dir();
    std::fs::create_dir_all(&backups_dir).unwrap();
    let sp = env
        .services
        .store
        .create_storage_profile(&StorageProfileRequest {
            name: "mount-overlap".into(),
            storage_type: "SMB".into(),
            base_path: Some(backups_dir.display().to_string()),
            enabled: true,
            ..Default::default()
        })
        .unwrap();

    let task = env
        .services
        .store
        .create_backup_task(&BackupTaskRequest {
            name: "mount-task".into(),
            connection_id: src_id,
            scope: "SCHEMA".into(),
            schema_name: Some("main".into()),
            table_name: None,
            table_names: vec![],
            backup_method: "LOGICAL".into(),
            tool_path: None,
            extra_args: None,
            native_connect_name: None,
            cron: None,
            schedule_zone: None,
            retention_count: Some(1),
            retention_days: None,
            storage_profile_id: Some(sp.id),
            remote_path: None,
            enabled: true,
        })
        .unwrap();

    let hist = env
        .services
        .ops
        .backup
        .run_task(task.id, "tester")
        .await
        .expect("backup to overlapping MountBackedStorage");
    assert_eq!(hist.status, "SUCCESS");
    let remote = hist.remote_path.as_deref().expect("remote_path recorded");
    assert!(
        std::path::Path::new(remote).is_file(),
        "P2-7: final backup file must survive when mount dir == backups_dir: {remote}"
    );

    // P2-15: prune_retention must refuse to delete a tampered file_path outside backups_dir
    let outside_dir = tempfile::tempdir().unwrap();
    let victim = outside_dir.path().join("do_not_delete.txt");
    std::fs::write(&victim, b"precious").unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    let _tampered = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src_id,
            status: "FAILED".into(),
            message: Some("old failure".into()),
            file_path: Some(victim.display().to_string()),
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: Some(victim.display().to_string()),
            upload_status: None,
            file_size: Some(8),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: now.clone(),
            finished_at: Some(now.clone()),
        })
        .unwrap();
    let _ = env
        .services
        .ops
        .backup
        .prune_retention(task.id, Some(1), Some(0))
        .await;
    assert!(
        victim.exists(),
        "P2-15: prune_retention must NOT delete files outside backups_dir"
    );

    // P-08: BackupService::cancel_run persists cancel_requested = true in SQLite
    let running = env
        .services
        .store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: src_id,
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
            started_at: now,
            finished_at: None,
        })
        .unwrap();
    env.services.ops.backup.cancel_run(&running).await;
    let after_cancel = env.services.store.get_backup_history(running.id).unwrap();
    assert!(
        after_cancel.cancel_requested,
        "P-08: cancel_run must persist cancel_requested = true"
    );

    // P2-14: Invalid URL with inline password is redacted in backup endpoint parse errors
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bad_pg = env
            .services
            .store
            .create_connection(&ConnectionRequest {
                name: "bad-url-pg".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql:broken?password=QuerySecret888&token=TokSecret999"
                    .into(),
                username: "admin".into(),
                password: Some("SecretField".into()),
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let fake_pg_dump = env.root.join("pg_dump");
        std::fs::write(&fake_pg_dump, "#!/bin/sh\necho 'pg_dump 16.0'\n").unwrap();
        std::fs::set_permissions(&fake_pg_dump, std::fs::Permissions::from_mode(0o755)).unwrap();

        let bad_task = env
            .services
            .store
            .create_backup_task(&BackupTaskRequest {
                name: "bad-url-task".into(),
                connection_id: bad_pg.id,
                scope: "DATABASE".into(),
                schema_name: None,
                table_name: None,
                table_names: vec![],
                backup_method: "PG_DUMP".into(),
                tool_path: Some(fake_pg_dump.display().to_string()),
                extra_args: None,
                native_connect_name: None,
                cron: None,
                schedule_zone: None,
                retention_count: None,
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: true,
            })
            .unwrap();
        let failed_hist = env
            .services
            .ops
            .backup
            .run_task(bad_task.id, "tester")
            .await
            .expect("run_task records failure in BackupHistoryRecord");
        assert_eq!(failed_hist.status, "FAILED");
        let msg = failed_hist.message.as_deref().unwrap_or("");
        assert!(
            msg.contains("***"),
            "P2-14: backup error must contain redacted URL placeholder, got: {msg}"
        );
        assert!(
            !msg.contains("QuerySecret888") && !msg.contains("TokSecret999"),
            "P2-14: backup error must redact secrets from URL, got: {msg}"
        );
    }

    // P-07: Concurrent snapshot captures on same (connection_id, schema) serialize cleanly
    let (r1, r2) = tokio::join!(
        env.services
            .ops
            .snapshots
            .capture(src_id, "main", None, "tester"),
        env.services
            .ops
            .snapshots
            .capture(src_id, "main", None, "tester"),
    );
    let (s1, _) = r1.expect("snapshot 1");
    let (s2, _) = r2.expect("snapshot 2");
    assert_eq!(
        s1.snapshot.id, s2.snapshot.id,
        "identical concurrent snapshots should deduplicate"
    );
    assert!(
        s1.deduplicated != s2.deduplicated,
        "exactly one concurrent capture should be deduplicated"
    );
}
