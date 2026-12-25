use super::*;
use std::time::Duration;
use zql_core::{CellValue, Environment, ErrorCode, ScriptEofAction, ScriptTransactionMode};

fn fixture() -> (EngineHub, ConnectionRequest) {
    let store = Arc::new(Store::open_in_memory("execution-regression").unwrap());
    let hub = EngineHub::new(store, Arc::new(DialectRegistry::new()));
    let request = ConnectionRequest {
        name: "sandbox".into(),
        db_type: DbType::Sqlite,
        jdbc_url: "jdbc:sqlite::memory:".into(),
        username: String::new(),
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
    };
    (hub, request)
}

fn sql(id: i64, text: &str) -> SqlExecuteRequest {
    SqlExecuteRequest {
        connection_id: id,
        sql: text.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn single_permit_editability_requires_real_columns_and_primary_keys() {
    let (hub, request) = fixture();
    hub.store.update_remote_pool_settings(1).unwrap();
    let id = hub.create_connection(&request, "desktop").unwrap().id;
    hub.sql
        .execute(
            &sql(
                id,
                "CREATE TABLE edit (id INTEGER PRIMARY KEY, label TEXT, data BLOB)",
            ),
            false,
        )
        .await
        .unwrap();
    hub.sql
        .execute(&sql(id, "INSERT INTO edit VALUES (1, 'test', NULL)"), false)
        .await
        .unwrap();
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        hub.sql.execute(&sql(id, "SELECT * FROM edit"), false),
    )
    .await
    .expect("查询不得嵌套借用唯一连接")
    .unwrap();
    assert!(result.editable && result.row_locators[0].is_some());
    assert_eq!(
        result
            .columns
            .iter()
            .map(|c| c.editable)
            .collect::<Vec<_>>(),
        [false, true, false]
    );
    let mixed = hub
        .sql
        .execute(
            &sql(id, "SELECT e.id, e.label, 1 + 2 AS calculated FROM edit e"),
            false,
        )
        .await
        .unwrap();
    assert!(mixed.editable);
    assert_eq!(mixed.columns[1].source_column.as_deref(), Some("label"));
    assert!(!mixed.columns[2].editable && mixed.columns[2].source_column.is_none());
    for query in [
        "SELECT id + 1 AS id, label FROM edit",
        "SELECT id AS other_id, label FROM edit",
        "SELECT id, label AS id FROM edit",
        "SELECT a.id, b.label FROM edit a JOIN edit b ON a.id=b.id",
        "WITH edit AS (SELECT 1 AS id, 'x' AS label) SELECT id,label FROM edit",
    ] {
        let result = hub.sql.execute(&sql(id, query), false).await.unwrap();
        assert!(
            !result.editable && result.row_locators.iter().all(Option::is_none),
            "{query}"
        );
    }
}

#[tokio::test]
async fn managed_script_refuses_boundaries_before_mutation_and_supports_savepoints() {
    let (hub, mut request) = fixture();
    let path = std::env::temp_dir().join(format!("zql-script-{}.db", uuid::Uuid::new_v4()));
    request.jdbc_url = format!("jdbc:sqlite:{}", path.display());
    let id = hub.create_connection(&request, "desktop").unwrap().id;
    let independent = rusqlite::Connection::open(&path).unwrap();
    independent
        .execute_batch("CREATE TABLE t(v INTEGER)")
        .unwrap();
    let mut script = SqlScriptRequest {
        connection_id: id,
        transaction_mode: ScriptTransactionMode::Script,
        end_of_file_action: ScriptEofAction::Rollback,
        ..Default::default()
    };
    for command in [
        "COMMIT",
        "END",
        "ROLLBACK",
        "BEGIN IMMEDIATE",
        "/* c */ COMMIT TRANSACTION",
    ] {
        script.script = format!("INSERT INTO t VALUES (1); {command};");
        let err = hub.sql.execute_script(&script).await.unwrap_err();
        assert_eq!(err.code, ErrorCode::TransactionStatementUnsupported);
    }
    script.script = "SAVEPOINT s; INSERT INTO t VALUES (2); ROLLBACK TO s; RELEASE s; INSERT INTO t VALUES (3);".into();
    let result = hub.sql.execute_script(&script).await.unwrap();
    assert_eq!(result.status, "SUCCESS");
    assert_eq!(result.transaction_outcome.as_deref(), Some("ROLLED_BACK"));
    assert_eq!(
        independent
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(independent);
    drop(hub);
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn pooled_statement_cannot_leak_transaction_to_another_caller() {
    for size in [1, 3] {
        let (hub, request) = fixture();
        hub.store.update_remote_pool_settings(size).unwrap();
        let id = hub.create_connection(&request, "desktop").unwrap().id;
        hub.sql
            .execute(&sql(id, "CREATE TABLE t(v INTEGER)"), false)
            .await
            .unwrap();
        for control in [
            "BEGIN",
            "BEGIN TRANSACTION",
            "SAVEPOINT temp1",
            "SELECT 1; BEGIN",
        ] {
            assert_eq!(
                hub.sql
                    .execute(&sql(id, control), false)
                    .await
                    .unwrap_err()
                    .code,
                ErrorCode::TransactionStatementUnsupported
            );
        }
        let mut insert = sql(id, "INSERT INTO t VALUES (1)");
        insert.actor = Some("second".into());
        hub.sql.execute(&insert, false).await.unwrap();
        assert!(hub.sql.execute(&sql(id, "ROLLBACK"), false).await.is_err());
        let count = hub
            .sql
            .execute(&sql(id, "SELECT COUNT(*) FROM t"), false)
            .await
            .unwrap();
        assert_eq!(count.rows[0][0], CellValue::Int(1));
    }
}

#[tokio::test]
async fn configuration_changes_only_allow_rolling_the_old_transaction_back() {
    for change in ["readonly", "prod", "target", "delete"] {
        let (hub, mut request) = fixture();
        let id = hub.create_connection(&request, "desktop").unwrap().id;
        let tx = hub
            .sql
            .begin_transaction(id, None, "desktop", None)
            .await
            .unwrap();
        match change {
            "readonly" => request.readonly = true,
            "prod" => request.environment = Environment::Prod,
            "target" => request.jdbc_url = "jdbc:sqlite:file::memory:".into(),
            _ => hub.delete_connection(id, true, "desktop").await.unwrap(),
        }
        if change != "delete" {
            hub.update_connection(id, &request, "desktop")
                .await
                .unwrap();
        }
        let denied = hub
            .sql
            .execute_in_transaction(&tx.id, "INSERT INTO t VALUES (1)", "desktop", false)
            .await
            .unwrap_err();
        assert_eq!(
            denied.code,
            match change {
                "readonly" => ErrorCode::ReadonlyConnection,
                "delete" => ErrorCode::NotFound,
                _ => ErrorCode::ConnectionOperationFailed,
            }
        );
        assert!(
            hub.sql
                .finish_transaction(&tx.id, true, "desktop")
                .await
                .is_err()
        );
        hub.sql
            .finish_transaction(&tx.id, false, "desktop")
            .await
            .unwrap();
        assert!(hub.sql.active_transaction(id, "desktop").await.is_none());
    }
}

#[tokio::test]
async fn initialization_preflights_all_statements_before_opening_sessions() {
    for (readonly, environment, expected) in [
        (true, Environment::Dev, ErrorCode::ReadonlyConnection),
        (
            false,
            Environment::Prod,
            ErrorCode::ProductionConfirmationRequired,
        ),
        (
            false,
            Environment::Dev,
            ErrorCode::UnscopedMutationConfirmationRequired,
        ),
    ] {
        let (hub, mut request) = fixture();
        request.readonly = readonly;
        request.environment = environment;
        request.init_sql = Some("PRAGMA foreign_keys = ON; DELETE FROM t;".into());
        let id = hub.create_connection(&request, "desktop").unwrap().id;
        for _ in 0..2 {
            assert_eq!(hub.pools.borrow(id).await.err().unwrap().code, expected);
        }
        assert_eq!(
            hub.pools.open_dedicated(id).await.err().unwrap().code,
            expected
        );
        request.init_sql = Some("PRAGMA foreign_keys = ON; PRAGMA temp_store=MEMORY;".into());
        hub.update_connection(id, &request, "desktop")
            .await
            .unwrap();
        assert!(hub.pools.borrow(id).await.is_ok());
    }
}

#[tokio::test]
async fn stale_borrow_and_cache_rebuild_do_not_block_other_pools() {
    let (hub, mut request) = fixture();
    hub.store.update_remote_pool_settings(1).unwrap();
    let id = hub.create_connection(&request, "desktop").unwrap().id;
    let first = hub.pools.borrow(id).await.unwrap();
    let waiting = hub.pools.borrow(id);
    tokio::pin!(waiting);
    assert!(futures::poll!(&mut waiting).is_pending());
    request.readonly = true;
    // 直接更新 Store，模拟归档覆盖未走 EngineHub::update_connection 的情况。
    hub.store.update_connection(id, &request).unwrap();
    drop(first);
    assert_eq!(
        waiting.await.err().unwrap().code,
        ErrorCode::ConnectionOperationFailed
    );
    request.name = "other".into();
    let other = hub.create_connection(&request, "desktop").unwrap().id;
    tokio::time::timeout(Duration::from_secs(2), async {
        hub.pools.borrow(id).await.unwrap();
        hub.pools.borrow(other).await.unwrap();
    })
    .await
    .expect("失效池重建应释放原读锁");
}

#[tokio::test]
async fn desktop_cancellation_ids_cover_transactions_pages_and_explain() {
    let (hub, request) = fixture();
    hub.store.update_remote_pool_settings(1).unwrap();
    let id = hub.create_connection(&request, "desktop").unwrap().id;
    let tx = hub
        .sql
        .begin_transaction(id, None, "desktop", None)
        .await
        .unwrap();
    let wait_for_registration = || async {
        while hub.sql.execution_registry().active_count() == 0 {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let execute = hub.sql.execute_in_transaction_cancellable(
            &tx.id,
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000000) SELECT sum(n) FROM seq;",
            "desktop", false, Some("editor-tx"),
        );
        let (result, ()) = tokio::join!(execute, async {
            wait_for_registration().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert!(!hub.sql.cancel(&tx.id).await);
            let busy = hub.sql.finish_transaction(&tx.id, true, "desktop").await.unwrap_err();
            assert_eq!(busy.code, ErrorCode::TransactionBusy);
            assert!(hub.sql.cancel("editor-tx").await);
        });
        let result = result.unwrap();
        assert_eq!(result.status, "FAILED");
        assert_eq!(
            result.results[0].error.as_deref(),
            Some(crate::i18n::DriverMsg::SqlCancelled.text())
        );
        assert!(!hub.sql.cancel("editor-tx").await);
        hub.sql.finish_transaction(&tx.id, false, "desktop").await.unwrap();

        // 占用唯一连接，核对注册后排队的请求在得到连接时仍响应同一个取消令牌。
        for key in ["editor-page", "editor-explain"] {
            let held = hub.pools.borrow(id).await.unwrap();
            let execute = async {
                if key == "editor-page" {
                    hub.sql.query_page(&SqlPageRequest {
                        connection_id: id, schema_name: None, sql: "SELECT 1".into(),
                        offset: 0, page_size: 1, query: Default::default(), params: None,
                        execution_id: Some(key.into()), production_confirmation: None, actor: None,
                    }).await.unwrap_err()
                } else {
                    let mut req = sql(id,"SELECT 1");
                    req.execution_id = Some(key.into());
                    hub.sql.explain(&req).await.unwrap_err()
                }
            };
            let (err, ()) = tokio::join!(execute, async {
                wait_for_registration().await;
                assert!(hub.sql.cancel(key).await);
                drop(held);
            });
            assert_eq!(err.code, ErrorCode::SqlCancelled);
            assert_eq!(hub.sql.execution_registry().active_count(), 0);
        }
    }).await.expect("取消后仍有执行或事务未结束");
}
