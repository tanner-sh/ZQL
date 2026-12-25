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
    let Some(jar) = std::env::var_os("ZQL_TEST_H2_JAR").map(PathBuf::from) else {
        return;
    };
    let env = TestEnv::new("h2-namespace");
    let store = &env.services.store;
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
