use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;
use zql_core::{
    CellValue, ConnectionRequest, DbType, DriverMode, DriverRuntimeStatus, Environment, ErrorCode,
};
use zql_dialects::DialectRegistry;
use zql_engine::{
    EngineHub, SqlExecuteRequest, SqlScriptRequest, TestConnectionRequest,
    drivers::{
        ConnectParams,
        agent::AgentSession,
        registry::{
            DriverIsolationPolicy, find_java_bin, find_jdbc_agent_jar, isolate_drivers_root,
        },
    },
};
use zql_store::{AppHome, CryptoService, Store};

fn find_h2_jar_for_test() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("ZQL_TEST_H2_JAR") {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME")?;
    let h2_root = PathBuf::from(home)
        .join(".m2")
        .join("repository")
        .join("com")
        .join("h2database")
        .join("h2");
    if !h2_root.is_dir() {
        return None;
    }
    let mut candidates = Vec::new();
    if let Ok(versions) = std::fs::read_dir(&h2_root) {
        for v in versions.flatten() {
            let dir = v.path();
            if !dir.is_dir() {
                continue;
            }
            if let Ok(files) = std::fs::read_dir(&dir) {
                for f in files.flatten() {
                    let p = f.path();
                    if let Some(name) = p.file_name().and_then(|n| n.to_str())
                        && name.starts_with("h2-")
                        && name.ends_with(".jar")
                        && !name.contains("sources")
                        && !name.contains("javadoc")
                    {
                        candidates.push(p);
                    }
                }
            }
        }
    }
    candidates.sort();
    candidates.pop()
}

fn build_isolated_hub(tag: &str) -> (EngineHub, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-jdbc-e2e-{tag}-{}", Uuid::new_v4()));
    let home = AppHome::new(&dir);
    home.ensure_dirs().unwrap();
    let crypto = Arc::new(CryptoService::new("jdbc-agent-test-master-key"));
    let store = Arc::new(Store::open_with_crypto(home, crypto).unwrap());
    let dialects = Arc::new(DialectRegistry::new());
    (EngineHub::new(store, dialects), dir)
}

#[tokio::test]
async fn jdbc_agent_reports_actionable_501_when_vendor_jar_missing() {
    let (hub, dir) = build_isolated_hub("missing-jar");
    let drivers_dir = hub.store.home().drivers_dir();
    let Some(java_bin) = find_java_bin(&drivers_dir) else {
        eprintln!(
            "SKIPPED jdbc_agent_reports_actionable_501_when_vendor_jar_missing: Java 17+ runtime not found"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let Some(agent_jar) = find_jdbc_agent_jar(&drivers_dir) else {
        eprintln!(
            "SKIPPED jdbc_agent_reports_actionable_501_when_vendor_jar_missing: ZQL_JDBC_AGENT_JAR not configured"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };

    // Disable automatic Maven Central downloads so this test deterministically verifies
    // offline missing-driver diagnostics without touching the network.
    let _iso = isolate_drivers_root(
        &drivers_dir,
        DriverIsolationPolicy {
            isolate_from_host_env: false,
            disable_auto_download: true,
        },
    );

    let resp = hub
        .test_draft_connection(&TestConnectionRequest {
            db_type: DbType::Dameng,
            jdbc_url: "jdbc:dm://dm.internal:5236".into(),
            username: "SYSDBA".into(),
            password: None,
            driver_mode: DriverMode::Auto,
            ssh: None,
        })
        .await;
    assert!(!resp.ok);
    assert!(
        resp.message.contains(DbType::Dameng.label()),
        "msg={}",
        resp.message
    );
    assert!(
        resp.message.contains("dm.internal:5236"),
        "msg={}",
        resp.message
    );

    // Also verify the real JDBC Agent subprocess itself returns HTTP 501 when the
    // vendor driver JAR is absent from `--drivers-dir`.
    let agent_err = AgentSession::connect_jdbc(
        &java_bin,
        &agent_jar,
        &hub.store.home().jdbc_drivers_dir(),
        &[],
        &ConnectParams {
            db_type: DbType::Dameng,
            jdbc_url: "jdbc:dm://dm.internal:5236".into(),
            username: "SYSDBA".into(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::JdbcAgent,
            drivers_dir: Some(drivers_dir.clone()),
            readonly: true,
        },
    )
    .await
    .err()
    .expect("missing vendor JAR must fail with actionable 501");
    assert_eq!(agent_err.status, 501, "err={agent_err:?}");
    assert_eq!(agent_err.code, ErrorCode::ConnectionTestFailed);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard() {
    let (hub, dir) = build_isolated_hub("h2-e2e");
    let drivers_dir = hub.store.home().drivers_dir();
    let Some(_) = find_java_bin(&drivers_dir) else {
        eprintln!(
            "SKIPPED jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard: Java 17+ runtime not found"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let Some(_) = find_jdbc_agent_jar(&drivers_dir) else {
        eprintln!(
            "SKIPPED jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard: ZQL_JDBC_AGENT_JAR not configured"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let Some(h2_jar) = find_h2_jar_for_test() else {
        eprintln!(
            "SKIPPED jdbc_agent_real_h2_end_to_end_query_metadata_tx_and_guard: ZQL_TEST_H2_JAR not configured"
        );
        let _ = std::fs::remove_dir_all(&dir);
        return;
    };
    let _iso = isolate_drivers_root(
        &drivers_dir,
        DriverIsolationPolicy {
            isolate_from_host_env: false,
            disable_auto_download: true,
        },
    );

    // Place H2 driver JAR into the isolated `<ZQL_HOME>/drivers/jdbc/` directory
    let dest_jar = hub
        .store
        .home()
        .jdbc_drivers_dir()
        .join(Path::new(&h2_jar).file_name().unwrap());
    std::fs::copy(&h2_jar, &dest_jar).unwrap();

    // Driver overview should immediately recognize H2 as Ready via JDBC Agent
    let overview = hub.driver_overview();
    assert!(overview.jdbc_agent_ready);
    let h2_entry = overview
        .entries
        .iter()
        .find(|e| e.db_type == DbType::H2)
        .unwrap();
    assert_eq!(h2_entry.status, DriverRuntimeStatus::Ready);
    assert!(!h2_entry.matched_jdbc_jars.is_empty());

    let db_name = format!("zql_h2_{}", Uuid::new_v4().simple());
    let h2_url = format!("jdbc:h2:mem:{db_name};DB_CLOSE_DELAY=-1");

    let dev_conn = hub
        .create_connection(
            &ConnectionRequest {
                name: "h2-dev".into(),
                db_type: DbType::H2,
                jdbc_url: h2_url.clone(),
                username: "sa".into(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: Some("JDBC".into()),
                tags: Some("h2,agent".into()),
                default_schema: Some("PUBLIC".into()),
                init_sql: None,
                description: None,
                ssh: None,
            },
            "tester",
        )
        .unwrap();

    let ro_conn = hub
        .create_connection(
            &ConnectionRequest {
                name: "h2-ro".into(),
                db_type: DbType::H2,
                jdbc_url: h2_url.clone(),
                username: "sa".into(),
                password: None,
                environment: Environment::Dev,
                readonly: true,
                driver_mode: DriverMode::JdbcAgent,
                group_name: None,
                tags: None,
                default_schema: Some("PUBLIC".into()),
                init_sql: None,
                description: None,
                ssh: None,
            },
            "tester",
        )
        .unwrap();

    let prod_conn = hub
        .create_connection(
            &ConnectionRequest {
                name: "h2-prod".into(),
                db_type: DbType::H2,
                jdbc_url: h2_url,
                username: "sa".into(),
                password: None,
                environment: Environment::Prod,
                readonly: false,
                driver_mode: DriverMode::JdbcAgent,
                group_name: None,
                tags: None,
                default_schema: Some("PUBLIC".into()),
                init_sql: None,
                description: None,
                ssh: None,
            },
            "tester",
        )
        .unwrap();

    // 1. Connectivity & server_info via JDBC Agent
    let test_res = hub.test_saved_connection(dev_conn.id).await.unwrap();
    assert!(test_res.ok, "H2 JDBC test failed: {}", test_res.message);
    let info = test_res.server_info.unwrap();
    assert!(info.driver_name.starts_with("jdbc-agent"));
    assert!(info.product_name.to_ascii_uppercase().contains("H2"));

    // 2. DDL + DML + Foreign Key + Index via SqlService
    let script_res = hub
        .sql
        .execute_script(&SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "CREATE TABLE departments (id INT PRIMARY KEY, name VARCHAR(64) NOT NULL);\n\
                     CREATE TABLE employees (id INT PRIMARY KEY, dept_id INT NOT NULL, full_name VARCHAR(80), salary DECIMAL(12,2), CONSTRAINT fk_emp_dept FOREIGN KEY (dept_id) REFERENCES departments(id));\n\
                     CREATE INDEX idx_emp_dept ON employees(dept_id);\n\
                     INSERT INTO departments VALUES (1, '研发'), (2, '数据');\n\
                     INSERT INTO employees VALUES (101, 1, '张工', 12345.67), (102, 2, '李工', 23456.78);"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(script_res.status, "SUCCESS");

    // 显式 Schema 失败时不能在 PUBLIC 上执行同名表写入。
    let init = hub.sql.execute_script(&SqlScriptRequest {
        connection_id: dev_conn.id,
        script: "CREATE SCHEMA OTHER; CREATE TABLE OTHER.departments (id INT PRIMARY KEY, name VARCHAR(64));".into(),
        ..Default::default()
    }).await.unwrap();
    assert_eq!(init.status, "SUCCESS");
    let mut write = SqlExecuteRequest {
        connection_id: dev_conn.id,
        schema_name: Some("MISSING".into()),
        sql: "INSERT INTO departments VALUES (3, 'test')".into(),
        ..Default::default()
    };
    assert!(hub.sql.execute(&write, false).await.is_err());
    assert!(
        hub.sql
            .begin_transaction(dev_conn.id, write.schema_name.clone(), "tester", None)
            .await
            .is_err()
    );
    assert!(
        hub.sql
            .execute_script(&SqlScriptRequest {
                connection_id: dev_conn.id,
                schema_name: write.schema_name.clone(),
                script: write.sql.clone(),
                ..Default::default()
            })
            .await
            .is_err()
    );
    write.schema_name = Some("OTHER".into());
    assert_eq!(
        hub.sql.execute(&write, false).await.unwrap().affected_rows,
        1
    );
    let counts = hub.sql.execute(&SqlExecuteRequest {
        connection_id: dev_conn.id,
        sql: "SELECT (SELECT COUNT(*) FROM departments), (SELECT COUNT(*) FROM OTHER.departments)".into(),
        ..Default::default()
    }, true).await.unwrap();
    assert_eq!(counts.rows[0], vec![CellValue::Int(2), CellValue::Int(1)]);

    // 覆盖原预览阈值的前一位、等值和超一位，比较完整内容。
    for delta in [-1isize, 0, 1] {
        let chars = (262_144isize + delta) as usize;
        let bytes = (65_536isize + delta) as usize;
        let result = hub.sql.execute(&SqlExecuteRequest {
            connection_id: dev_conn.id,
            sql: format!("SELECT CAST(REPEAT('a', {chars}) AS CLOB), CAST(REPEAT('b', {bytes}) AS BLOB)"),
            ..Default::default()
        }, true).await.unwrap();
        assert!(result.rows[0][0] == CellValue::from("a".repeat(chars)));
        assert!(result.rows[0][1] == CellValue::from(format!("0x{}", "62".repeat(bytes))));
    }

    // 3. Parameterized query + exact DECIMAL string decoding
    let mut params = HashMap::new();
    params.insert("min_id".into(), CellValue::Int(101));
    let query_res = hub
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "SELECT id, full_name, salary FROM employees WHERE id >= :min_id ORDER BY id"
                    .into(),
                params: Some(params),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(query_res.rows.len(), 2);
    assert_eq!(query_res.rows[0][0], CellValue::Int(101));
    assert_eq!(query_res.rows[0][1], CellValue::String("张工".into()));
    assert_eq!(query_res.rows[0][2], CellValue::String("12345.67".into()));

    // 4. Metadata introspection (namespaces, tables, columns, PK, indexes, FKs, DDL)
    let namespaces = hub.metadata.list_namespaces(dev_conn.id).await.unwrap();
    assert!(namespaces.iter().any(|n| n.eq_ignore_ascii_case("PUBLIC")));
    let detail = hub
        .metadata
        .object_detail(dev_conn.id, Some("PUBLIC"), "EMPLOYEES")
        .await
        .unwrap();
    assert_eq!(detail.columns.len(), 4);
    assert_eq!(detail.primary_keys, vec!["ID"]);
    assert_eq!(detail.foreign_keys.len(), 1);
    assert_eq!(detail.foreign_keys[0].referenced_table, "DEPARTMENTS");
    assert!(
        detail
            .indexes
            .iter()
            .any(|idx| idx.name.eq_ignore_ascii_case("IDX_EMP_DEPT"))
    );
    let ddl = hub
        .metadata
        .object_ddl(dev_conn.id, Some("PUBLIC"), "EMPLOYEES")
        .await
        .unwrap();
    assert!(ddl.to_ascii_uppercase().contains("CREATE TABLE"));

    // 5. Manual transaction rollback isolates writes
    let tx = hub
        .sql
        .begin_transaction(dev_conn.id, Some("PUBLIC".into()), "tester", None)
        .await
        .unwrap();
    hub.sql
        .execute_in_transaction(
            &tx.id,
            "INSERT INTO departments VALUES (99, '临时部门')",
            "tester",
            false,
        )
        .await
        .unwrap();
    hub.sql
        .finish_transaction(&tx.id, false, "tester")
        .await
        .unwrap();
    let count_res = hub
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "SELECT COUNT(*) FROM departments WHERE id = 99".into(),
                ..Default::default()
            },
            true,
        )
        .await
        .unwrap();
    assert_eq!(count_res.rows[0][0], CellValue::Int(0));

    // 6. ExecutionGuard still strictly enforced for JDBC Agent connections
    let ro_err = hub
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: ro_conn.id,
                sql: "DELETE FROM departments WHERE id = 1".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(ro_err.code, ErrorCode::ReadonlyConnection);

    let prod_err = hub
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: prod_conn.id,
                sql: "SELECT 1".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(prod_err.code, ErrorCode::ProductionConfirmationRequired);
    assert_eq!(prod_err.confirmation_text.as_deref(), Some("h2-prod"));

    let unscoped_err = hub
        .sql
        .execute(
            &SqlExecuteRequest {
                connection_id: dev_conn.id,
                sql: "DELETE FROM departments".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(
        unscoped_err.code,
        ErrorCode::UnscopedMutationConfirmationRequired
    );

    let _ = std::fs::remove_dir_all(&dir);
}
