//! Permanent regression tests for server, MCP, script counting, and Web UI fixes
//! (#11 HTTP SQL file late cancel, #14 MCP cursor after clipping, #15 MCP text char budget,
//! #24 script statement counts, #31 Web UI stale-response & truncation guards).

use reqwest::Client;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use zql_core::i18n::{Locale, contains_cjk};
use zql_core::{CellValue, ConnectionRequest, DbType, Environment, McpAccessLevel};
use zql_ops::AppServices;
use zql_server::ZqlServer;
use zql_store::{AppHome, AuditLogQuery, CryptoService, Store};

fn loopback_client() -> Client {
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let _ = provider.install_default();
    Client::builder().no_proxy().build().unwrap()
}

fn ephemeral_loopback() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
}

struct TestEnv {
    root: PathBuf,
    services: Arc<AppServices>,
}

impl TestEnv {
    fn new(prefix: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("zql-srv-fix-{prefix}-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&root);
        let crypto = Arc::new(CryptoService::new("server-infra-fix-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open test store"));
        let services = AppServices::from_store(store);
        Self { root, services }
    }

    fn create_sqlite_conn(&self, name: &str) -> (i64, PathBuf) {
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
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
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
        let pooled = self.services.engine.pools.borrow(conn_id).await.unwrap();
        pooled
            .session()
            .execute_update(sql, &[], 30, CancellationToken::new())
            .await
            .unwrap();
    }

    async fn query(&self, conn_id: i64, sql: &str) -> Vec<Vec<CellValue>> {
        let pooled = self.services.engine.pools.borrow(conn_id).await.unwrap();
        pooled
            .session()
            .execute_query(sql, &[], 1000, 30, CancellationToken::new())
            .await
            .unwrap()
            .rows
            .into_vec_rows()
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn mcp_call(
    client: &Client,
    base: &str,
    api_key: &str,
    session_id: Option<&str>,
    lang: Option<&str>,
    body: Value,
) -> reqwest::Response {
    let mut req = client
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&body);
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    if let Some(l) = lang {
        req = req.header("X-Zql-Lang", l);
    }
    req.send().await.unwrap()
}

async fn mcp_initialize(client: &Client, base: &str, api_key: &str) -> String {
    let resp = mcp_call(
        client,
        base,
        api_key,
        None,
        None,
        json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{}}),
    )
    .await;
    assert_eq!(resp.status(), 200);
    resp.headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

// ---------------------------------------------------------------------------
// #11: HTTP SQL file & background script late cancel during COMMIT
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fix_11_http_sql_file_late_cancel_during_commit_preserves_committed_success_and_audit() {
    let env = TestEnv::new("fix11-http-file");
    let (conn_id, db_path) = env.create_sqlite_conn("db");
    env.exec(conn_id, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;

    // Hold a shared SQLite read transaction on another session to block COMMIT deterministically.
    let hold = env.services.engine.pools.borrow(conn_id).await.unwrap();
    hold.session().begin_transaction().await.unwrap();
    hold.session()
        .execute_query("SELECT * FROM items", &[], 1, 10, CancellationToken::new())
        .await
        .unwrap();

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();

    // Upload SQL file with explicit `schemaName=main` so `start_file` runs
    // `execute_claimed_file_with_schema` in `api/files.rs`.
    let upload: Value = client
        .post(format!(
            "{base}/api/sql-file-executions/uploads?connectionId={conn_id}&fileName=late_cancel.sql&schemaName=main"
        ))
        .body("INSERT INTO items VALUES (1);")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let exec_id = upload["id"].as_i64().unwrap();

    let start_resp = client
        .post(format!("{base}/api/sql-file-executions/{exec_id}/start"))
        .json(&json!({
            "schemaName": "main",
            "transactionMode": "SCRIPT",
            "endOfFileAction": "COMMIT"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), reqwest::StatusCode::ACCEPTED);

    // Wait until execution has written the uncommitted row and entered COMMITTING phase.
    let mut journal = db_path.as_os_str().to_os_string();
    journal.push("-journal");
    let mut entered_committing = false;
    for _ in 0..200 {
        if std::path::Path::new(&journal).exists()
            && let Ok(rec) = env.services.store.get_sql_file_execution(exec_id)
            && rec.phase.as_deref() == Some("COMMITTING")
        {
            entered_committing = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        entered_committing,
        "execution should have entered COMMITTING phase while blocked on SQLite read lock"
    );

    // Issue late cancellation while COMMIT is already in flight.
    let _cancel_resp: Value = client
        .post(format!("{base}/api/sql-file-executions/{exec_id}/cancel"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    // Release read lock so COMMIT finishes.
    hold.session().rollback_transaction().await.unwrap();
    drop(hold);

    let mut final_rec = Value::Null;
    for _ in 0..200 {
        final_rec = client
            .get(format!("{base}/api/sql-file-executions/{exec_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if !matches!(final_rec["status"].as_str(), Some("RUNNING" | "READY")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.shutdown().await;

    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(1),
        "committed row must exist"
    );
    assert_eq!(
        final_rec["transaction"]["outcome"], "COMMITTED",
        "rec={final_rec}"
    );
    assert_eq!(
        final_rec["status"], "SUCCESS",
        "committed file must NOT be marked CANCELLED: {final_rec}"
    );

    let audits = env
        .services
        .store
        .query_audit_logs(&AuditLogQuery {
            connection_id: Some(conn_id),
            ..Default::default()
        })
        .unwrap();
    assert!(
        audits.iter().any(|a| a.action == "SQL_FILE_SUCCESS"),
        "expected SQL_FILE_SUCCESS audit entry, got: {audits:?}"
    );
    assert!(
        !audits.iter().any(|a| a.action == "SQL_FILE_CANCELLED"),
        "committed file must NOT record SQL_FILE_CANCELLED audit: {audits:?}"
    );
}

#[tokio::test]
async fn fix_11_http_background_script_late_cancel_during_commit_preserves_success() {
    let env = TestEnv::new("fix11-http-script");
    let (conn_id, db_path) = env.create_sqlite_conn("db");
    env.exec(conn_id, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;

    let hold = env.services.engine.pools.borrow(conn_id).await.unwrap();
    hold.session().begin_transaction().await.unwrap();
    hold.session()
        .execute_query("SELECT * FROM items", &[], 1, 10, CancellationToken::new())
        .await
        .unwrap();

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();

    let submitted: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": conn_id,
            "sql": "INSERT INTO items VALUES (1);",
            "transactionMode": "SCRIPT",
            "endOfFileAction": "COMMIT"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let script_id = submitted["id"].as_i64().unwrap();

    let mut journal = db_path.as_os_str().to_os_string();
    journal.push("-journal");
    let mut entered_committing = false;
    for _ in 0..200 {
        if std::path::Path::new(&journal).exists()
            && let Ok(rec) = env.services.store.get_sql_file_execution(script_id)
            && rec.phase.as_deref() == Some("COMMITTING")
        {
            entered_committing = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        entered_committing,
        "background script should enter COMMITTING before late cancel"
    );

    let _ = client
        .post(format!("{base}/api/sql-file-executions/{script_id}/cancel"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    hold.session().rollback_transaction().await.unwrap();
    drop(hold);

    let mut final_rec = Value::Null;
    for _ in 0..200 {
        final_rec = client
            .get(format!("{base}/api/sql-file-executions/{script_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if !matches!(final_rec["status"].as_str(), Some("RUNNING" | "READY")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    handle.shutdown().await;

    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(1)
    );
    assert_eq!(final_rec["transaction"]["outcome"], "COMMITTED");
    assert_eq!(final_rec["status"], "SUCCESS", "rec={final_rec}");
}

// ---------------------------------------------------------------------------
// #14 & #15: MCP pagination after clipping + Unicode char accounting + row 0 budget
// ---------------------------------------------------------------------------

async fn browse_all_forward(
    client: &Client,
    base: &str,
    api_key: &str,
    sid: &str,
    conn_id: i64,
    page_size: usize,
    sorts: Option<Value>,
) -> Vec<Value> {
    let mut cursor = Value::Null;
    let mut all_rows = Vec::new();
    for i in 1..=10 {
        let mut arguments = json!({
            "connectionId": conn_id,
            "tableName": "items",
            "pageSize": page_size,
            "cursor": cursor
        });
        if let Some(ref s) = sorts {
            arguments["sorts"] = s.clone();
        }
        let resp: Value = mcp_call(
            client,
            base,
            api_key,
            Some(sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": i,
                "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": arguments
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "resp={resp}");
        let sc = &resp["result"]["structuredContent"];
        assert!(sc.as_object().unwrap().contains_key("nextCursor"));
        assert!(sc.as_object().unwrap().contains_key("prevCursor"));
        assert!(sc.as_object().unwrap().contains_key("truncationReason"));
        all_rows.extend_from_slice(sc["rows"].as_array().unwrap());
        cursor = sc["nextCursor"].clone();
        if cursor.is_null() {
            assert_eq!(sc["hasMore"], false);
            break;
        }
        assert_eq!(sc["hasMore"], true);
    }
    all_rows
}

#[tokio::test]
async fn fix_14_mcp_browse_forward_backward_last_page_and_impossible_budget() {
    let env = TestEnv::new("fix14-mcp");
    let (conn_id, _) = env.create_sqlite_conn("src");
    env.exec(
        conn_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT)",
    )
    .await;
    env.exec(
        conn_id,
        "INSERT INTO items VALUES (1,'abc'), (2,'def'), (3,'ghi'), (4,'jkl'), (5,'mno'), (6,'pqr')",
    )
    .await;

    let store = &env.services.store;
    let agent = store
        .create_mcp_agent(
            "mcp-p14",
            false,
            false,
            &[(conn_id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();
    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let sid = mcp_initialize(&client, &base, &agent.api_key).await;

    // 1. Forward clipping (`max_result_cells = 4`, 2 cols -> max 2 rows per page, `pageSize = 3`):
    //    must deliver [1, 2, 3, 4, 5, 6] without skipping row 3 or row 6.
    let mut cfg = store.get_mcp_settings().unwrap();
    cfg.max_result_cells = 4;
    cfg.max_result_text_chars = 100;
    cfg.max_cell_text_chars = 100;
    store.update_mcp_settings(&cfg).unwrap();

    let rows = browse_all_forward(&client, &base, &agent.api_key, &sid, conn_id, 3, None).await;
    let ids: Vec<i64> = rows.iter().map(|r| r[0].as_i64().unwrap()).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5, 6]);

    // 2. Last-page clipping (`max_result_cells = 2`, 1 row per page, `pageSize = 3`):
    //    even on engine's final page [5, 6] (where engine has_more=false), MCP clipping to [5]
    //    must still emit hasMore=true and a valid nextCursor that yields [6].
    cfg.max_result_cells = 2;
    store.update_mcp_settings(&cfg).unwrap();
    let rows_one_by_one =
        browse_all_forward(&client, &base, &agent.api_key, &sid, conn_id, 3, None).await;
    let ids_one: Vec<i64> = rows_one_by_one
        .iter()
        .map(|r| r[0].as_i64().unwrap())
        .collect();
    assert_eq!(ids_one, vec![1, 2, 3, 4, 5, 6]);

    // 3. Offset-based (custom sort, non-keyset) clipping: no loss or duplication.
    cfg.max_result_cells = 4;
    store.update_mcp_settings(&cfg).unwrap();
    let desc_rows = browse_all_forward(
        &client,
        &base,
        &agent.api_key,
        &sid,
        conn_id,
        3,
        Some(json!([{"column": "val", "direction": "DESC"}])),
    )
    .await;
    let desc_ids: Vec<i64> = desc_rows.iter().map(|r| r[0].as_i64().unwrap()).collect();
    assert_eq!(desc_ids, vec![6, 5, 4, 3, 2, 1]);

    // 4. Backward traversal via `prevCursor` under clipping (`max_result_cells = 4`, `pageSize = 3`):
    //    first walk forward to last page [5, 6], then step backwards via `prevCursor` -> must see
    //    [3, 4] then [1, 2] without skipping row 4.
    let mut forward_cursor = Value::Null;
    let mut last_page_sc = Value::Null;
    for i in 1..=6 {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0", "id": 100 + i, "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": { "connectionId": conn_id, "tableName": "items", "pageSize": 3, "cursor": forward_cursor }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        let sc = resp["result"]["structuredContent"].clone();
        forward_cursor = sc["nextCursor"].clone();
        last_page_sc = sc;
        if forward_cursor.is_null() {
            break;
        }
    }
    let last_ids: Vec<i64> = last_page_sc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[0].as_i64().unwrap())
        .collect();
    assert_eq!(last_ids, vec![5, 6]);

    let mut backward_pages: Vec<Vec<i64>> = vec![last_ids];
    let mut prev_cursor = last_page_sc["prevCursor"].clone();
    for i in 1..=6 {
        if prev_cursor.is_null() {
            break;
        }
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0", "id": 200 + i, "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": { "connectionId": conn_id, "tableName": "items", "pageSize": 3, "cursor": prev_cursor }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        let sc = &resp["result"]["structuredContent"];
        let page_ids: Vec<i64> = sc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r[0].as_i64().unwrap())
            .collect();
        backward_pages.push(page_ids);
        prev_cursor = sc["prevCursor"].clone();
    }
    assert_eq!(backward_pages, vec![vec![5, 6], vec![3, 4], vec![1, 2]]);

    // 5. Budget cannot fit even 1 row (`max_result_cells = 1` on 2-col table):
    //    must return empty rows, truncated=true, hasMore=false, nextCursor=null, and actionable
    //    trilingual `truncationReason` (English zero CJK).
    cfg.max_result_cells = 1;
    store.update_mcp_settings(&cfg).unwrap();
    for &loc in Locale::ALL {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            Some(loc.code()),
            json!({
                "jsonrpc": "2.0", "id": 300, "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": { "connectionId": conn_id, "tableName": "items", "pageSize": 3 }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        let sc = &resp["result"]["structuredContent"];
        assert_eq!(sc["rows"].as_array().unwrap().len(), 0);
        assert_eq!(sc["truncated"], true);
        assert_eq!(sc["hasMore"], false);
        assert_eq!(sc["nextCursor"], Value::Null);
        let reason = sc["truncationReason"].as_str().unwrap();
        assert!(!reason.is_empty());
        if loc == Locale::En {
            assert!(!contains_cjk(reason), "English reason leaked CJK: {reason}");
        }
    }

    // 6. Cell text truncation ONLY (no row omitted): nextCursor must advance normally without dup.
    cfg.max_result_cells = 100;
    cfg.max_result_text_chars = 100;
    cfg.max_cell_text_chars = 2;
    store.update_mcp_settings(&cfg).unwrap();
    let cell_clipped =
        browse_all_forward(&client, &base, &agent.api_key, &sid, conn_id, 2, None).await;
    let clipped_ids: Vec<i64> = cell_clipped
        .iter()
        .map(|r| r[0].as_i64().unwrap())
        .collect();
    assert_eq!(clipped_ids, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(cell_clipped[0][1], "ab");

    handle.shutdown().await;
}

#[tokio::test]
async fn fix_15_mcp_first_row_text_limit_and_unicode_char_accounting() {
    let env = TestEnv::new("fix15-mcp");
    let (conn_id, _) = env.create_sqlite_conn("src");
    env.exec(
        conn_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, val TEXT)",
    )
    .await;
    env.exec(
        conn_id,
        "INSERT INTO items VALUES (1,'abc'), (2,'def'), (3,'ghi'), (4,'jkl')",
    )
    .await;
    env.exec(
        conn_id,
        "CREATE TABLE cjk_items (id INTEGER PRIMARY KEY, val TEXT)",
    )
    .await;
    env.exec(
        conn_id,
        "INSERT INTO cjk_items VALUES (1,'你好世界'), (2,'测试文本😀')",
    )
    .await;
    env.exec(
        conn_id,
        "CREATE TABLE nums (a INTEGER PRIMARY KEY, b INTEGER)",
    )
    .await;
    env.exec(conn_id, "INSERT INTO nums VALUES (12345, 67890)")
        .await;

    let store = &env.services.store;
    let agent = store
        .create_mcp_agent(
            "mcp-p15",
            false,
            false,
            &[(conn_id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();
    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let sid = mcp_initialize(&client, &base, &agent.api_key).await;

    // 1. Exact review_15 scenario: max_result_text_chars = 3, max_cell_text_chars = 3, pageSize = 1.
    let mut cfg = store.get_mcp_settings().unwrap();
    cfg.max_result_cells = 100;
    cfg.max_result_text_chars = 3;
    cfg.max_cell_text_chars = 3;
    store.update_mcp_settings(&cfg).unwrap();

    let rows = browse_all_forward(&client, &base, &agent.api_key, &sid, conn_id, 1, None).await;
    assert_eq!(rows.len(), 4);
    for row in &rows {
        let n = row[0].to_string().chars().count() + row[1].as_str().unwrap().chars().count();
        assert!(n <= 3, "row exceeded 3-char budget: {row:?}, n={n}");
    }

    // Also verify first page explicitly reports truncated=true and non-null truncationReason.
    let first_resp: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        Some("en"),
        json!({
            "jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": {
                "name": "db_browse_table",
                "arguments": { "connectionId": conn_id, "tableName": "items", "pageSize": 1 }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let sc = &first_resp["result"]["structuredContent"];
    assert_eq!(sc["truncated"], true);
    let reason = sc["truncationReason"].as_str().unwrap();
    assert!(!contains_cjk(reason), "English reason leaked CJK: {reason}");

    // 2. Chinese + emoji Unicode character accounting (NOT UTF-8 byte length):
    //    row 1 = "1" (1) + "你好世界" (4) = 5 chars (13 UTF-8 bytes)
    //    row 2 = "2" (1) + "测试文本😀" (5) = 6 chars (17 UTF-8 bytes)
    //    Total = 11 chars (30 UTF-8 bytes). With limit = 11 chars, BOTH rows must fit untruncated!
    cfg.max_result_text_chars = 11;
    cfg.max_cell_text_chars = 10;
    store.update_mcp_settings(&cfg).unwrap();
    let cjk_resp: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0", "id": 11, "method": "tools/call",
            "params": {
                "name": "db_query",
                "arguments": { "connectionId": conn_id, "query": "SELECT id, val FROM cjk_items ORDER BY id" }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let cjk_sc = &cjk_resp["result"]["structuredContent"];
    assert_eq!(
        cjk_sc["rows"].as_array().unwrap().len(),
        2,
        "cjk_sc={cjk_sc}"
    );
    assert_eq!(cjk_sc["truncated"], false);
    assert!(cjk_sc.as_object().unwrap().contains_key("truncationReason"));
    assert_eq!(cjk_sc["truncationReason"], Value::Null);
    assert_eq!(cjk_sc["rows"][1][1], "测试文本😀");

    // 3. When `db_query` clips trailing rows under `max_result_text_chars = 5`, `hasMore` must be true.
    cfg.max_result_text_chars = 5;
    cfg.max_cell_text_chars = 5;
    store.update_mcp_settings(&cfg).unwrap();
    let cjk_clipped: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0", "id": 12, "method": "tools/call",
            "params": {
                "name": "db_query",
                "arguments": { "connectionId": conn_id, "query": "SELECT id, val FROM cjk_items ORDER BY id" }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let cjk_clipped_sc = &cjk_clipped["result"]["structuredContent"];
    assert_eq!(cjk_clipped_sc["rows"].as_array().unwrap().len(), 1);
    assert_eq!(cjk_clipped_sc["hasMore"], true);
    assert_eq!(cjk_clipped_sc["truncated"], true);

    // 4. Non-text columns alone exceed `max_result_text_chars` -> omit cleanly without corrupting numbers.
    cfg.max_result_text_chars = 3;
    cfg.max_cell_text_chars = 3;
    store.update_mcp_settings(&cfg).unwrap();
    for &loc in Locale::ALL {
        let num_resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            Some(loc.code()),
            json!({
                "jsonrpc": "2.0", "id": 13, "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": { "connectionId": conn_id, "tableName": "nums", "pageSize": 1 }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        let nsc = &num_resp["result"]["structuredContent"];
        assert_eq!(nsc["rows"].as_array().unwrap().len(), 0);
        assert_eq!(nsc["truncated"], true);
        assert_eq!(nsc["hasMore"], false);
        assert_eq!(nsc["nextCursor"], Value::Null);
        let reason = nsc["truncationReason"].as_str().unwrap();
        assert!(!reason.is_empty());
        if loc == Locale::En {
            assert!(!contains_cjk(reason), "English reason leaked CJK: {reason}");
        }
    }

    handle.shutdown().await;
}

// ---------------------------------------------------------------------------
// #24: Script statement counts (STOP / CONTINUE / SCRIPT rollback / Command Window)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fix_24_script_counts_distinguish_failed_and_unexecuted_across_modes() {
    let env = TestEnv::new("fix24-script-counts");
    let (conn_id, _) = env.create_sqlite_conn("db");
    env.exec(conn_id, "CREATE TABLE items (id INTEGER PRIMARY KEY)")
        .await;

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let url = format!("{base}/api/sql-file-executions");

    // 1. STOP mode: 4 statements -> stmt 1 ok, stmt 2 fails, stmts 3 & 4 unexecuted.
    let rec: Value = client
        .post(format!("{url}/scripts"))
        .json(&json!({
            "connectionId": conn_id,
            "sql": "INSERT INTO items VALUES(1); INSERT INTO items VALUES(1); INSERT INTO items VALUES(2); INSERT INTO items VALUES(3);",
            "onError": "STOP"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let stop_id = rec["id"].as_i64().unwrap();
    let mut stop_final = rec;
    for _ in 0..100 {
        if stop_final["status"] != "RUNNING" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        stop_final = client
            .get(format!("{url}/{stop_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(stop_final["status"], "FAILED");
    assert_eq!(stop_final["statementTotal"], 4);
    assert_eq!(stop_final["statementCurrent"], 2);
    assert_eq!(stop_final["successCount"], 1);
    assert_eq!(stop_final["failedCount"], 1);
    assert_eq!(stop_final["unexecutedCount"], 2);
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items").await[0][0],
        CellValue::Int(1)
    );

    // `command-log` endpoint must report identical `failedCount` on `job` and `command`.
    let cmd_log: Value = client
        .get(format!("{url}/{stop_id}/command-log"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cmd_log["job"]["failedCount"], 1, "cmd_log={cmd_log}");
    assert_eq!(cmd_log["command"]["failedCount"], 1, "cmd_log={cmd_log}");
    assert_eq!(cmd_log["job"]["unexecutedCount"], 2, "cmd_log={cmd_log}");

    // 2. Command Window endpoint (`POST /api/sql-file-executions/commands`, STOP mode):
    //    `job.failedCount` and `command.failedCount` must both equal 1 (not 3).
    let cw: Value = client
        .post(format!("{url}/commands"))
        .json(&json!({
            "connectionId": conn_id,
            "script": "INSERT INTO items VALUES(10); INSERT INTO items VALUES(10); INSERT INTO items VALUES(11); INSERT INTO items VALUES(12);",
            "onError": "STOP"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cw["status"], "FAILED", "cw={cw}");
    assert_eq!(cw["job"]["successCount"], 1, "cw={cw}");
    assert_eq!(cw["job"]["failedCount"], 1, "cw={cw}");
    assert_eq!(cw["job"]["unexecutedCount"], 2, "cw={cw}");
    assert_eq!(cw["command"]["failedCount"], 1, "cw={cw}");

    // 3. CONTINUE mode: 4 statements -> 1 fails, 3 succeed, 0 unexecuted.
    let cont_sub: Value = client
        .post(format!("{url}/scripts"))
        .json(&json!({
            "connectionId": conn_id,
            "sql": "INSERT INTO items VALUES(20); INSERT INTO items VALUES(20); INSERT INTO items VALUES(21); INSERT INTO items VALUES(22);",
            "onError": "CONTINUE"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let cont_id = cont_sub["id"].as_i64().unwrap();
    let mut cont_final = cont_sub;
    for _ in 0..100 {
        if cont_final["status"] != "RUNNING" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        cont_final = client
            .get(format!("{url}/{cont_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(cont_final["status"], "PARTIAL_SUCCESS");
    assert_eq!(cont_final["statementTotal"], 4);
    assert_eq!(cont_final["statementCurrent"], 4);
    assert_eq!(cont_final["successCount"], 3);
    assert_eq!(cont_final["failedCount"], 1);
    assert_eq!(cont_final["unexecutedCount"], 0);

    // 4. Transactional SCRIPT mode rollback: 4 statements -> stmt 2 fails, rolled back cleanly.
    let tx_sub: Value = client
        .post(format!("{url}/scripts"))
        .json(&json!({
            "connectionId": conn_id,
            "sql": "INSERT INTO items VALUES(30); INSERT INTO items VALUES(30); INSERT INTO items VALUES(31); INSERT INTO items VALUES(32);",
            "transactionMode": "SCRIPT",
            "endOfFileAction": "COMMIT"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx_id = tx_sub["id"].as_i64().unwrap();
    let mut tx_final = tx_sub;
    for _ in 0..100 {
        if tx_final["status"] != "RUNNING" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        tx_final = client
            .get(format!("{url}/{tx_id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(tx_final["status"], "FAILED");
    assert_eq!(tx_final["transaction"]["outcome"], "ROLLED_BACK");
    assert_eq!(tx_final["failedCount"], 1);
    assert_eq!(tx_final["unexecutedCount"], 2);
    assert_eq!(
        env.query(conn_id, "SELECT COUNT(*) FROM items WHERE id >= 30")
            .await[0][0],
        CellValue::Int(0),
        "rolled back rows must not persist"
    );

    handle.shutdown().await;
}

// ---------------------------------------------------------------------------
// #31: Web UI stale response guard + 500-row truncation indicator
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fix_31_web_ui_guards_stale_sql_responses_and_surfaces_truncation() {
    let html = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/web_ui/index.html"),
    )
    .expect("read web_ui/index.html");

    // Verify stale-response protection (monotonic seq + AbortController + connection check + error clear)
    assert!(
        html.contains("sqlRequestSeq"),
        "missing monotonic request sequence"
    );
    assert!(
        html.contains("AbortController"),
        "missing AbortController for stale SQL cancellation"
    );
    assert!(
        html.contains("seq !== sqlRequestSeq"),
        "missing stale response sequence guard"
    );
    assert!(
        html.contains("Number(connSelect.value) !== connId"),
        "missing active connection guard"
    );
    assert!(
        html.contains("document.getElementById('sqlConn').onchange"),
        "missing connection switch reset"
    );
    assert!(
        html.contains("res.truncated || res.hasMore"),
        "missing truncation check in renderSqlTable"
    );
    assert!(
        html.contains("msgSqlTruncatedHint"),
        "missing trilingual truncation hint key"
    );

    // Verify English truncation hint contains zero CJK
    let en_start = html.find("'en': {").expect("en i18n block");
    let en_hint_pos = html[en_start..]
        .find("msgSqlTruncatedHint:")
        .expect("en msgSqlTruncatedHint")
        + en_start;
    let en_line = html[en_hint_pos..].lines().next().unwrap();
    assert!(
        !contains_cjk(en_line),
        "English Web UI hint leaked CJK: {en_line}"
    );

    // Verify server default query limit sets `truncated: true` and `hasMore: true` for >500 rows.
    let env = TestEnv::new("fix31-trunc");
    let (conn_id, _) = env.create_sqlite_conn("db");
    env.exec(conn_id, "CREATE TABLE nums (n INTEGER PRIMARY KEY)")
        .await;
    env.exec(
        conn_id,
        "WITH RECURSIVE c(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM c WHERE x<505) INSERT INTO nums SELECT x FROM c",
    )
    .await;

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let res: Value = client
        .post(format!("{base}/api/sql/query"))
        .json(&json!({ "connectionId": conn_id, "sql": "SELECT n FROM nums ORDER BY n" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    handle.shutdown().await;

    assert_eq!(res["rows"].as_array().unwrap().len(), 500);
    assert_eq!(res["truncated"], true);
    assert_eq!(res["hasMore"], true);
}

// ---------------------------------------------------------------------------
// #20 follow-up: MCP truncated cursor preserves SQLite BLOB PK storage class
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fix_20_mcp_truncated_browse_cursor_preserves_sqlite_blob_pk_type() {
    let env = TestEnv::new("fix20-mcp-blob-cursor");
    let (conn_id, _) = env.create_sqlite_conn("blob-cursor-db");
    env.exec(
        conn_id,
        "CREATE TABLE mcp_blob_pk (id BLOB PRIMARY KEY, tag TEXT)",
    )
    .await;
    // SQLite sorts TEXT before BLOB: '0x0001', '0x0002', X'0001', X'0002'
    env.exec(
        conn_id,
        "INSERT INTO mcp_blob_pk VALUES \
         ('0x0001', 'text-1'), \
         ('0x0002', 'text-2'), \
         (X'0001', 'blob-1'), \
         (X'0002', 'blob-2')",
    )
    .await;

    let store = &env.services.store;
    let agent = store
        .create_mcp_agent(
            "mcp-blob-pk",
            false,
            false,
            &[(conn_id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();
    // 2 cols * 1 row = 2 cells per page; request pageSize=4 so MCP clips every page and re-encodes cursors
    let mut cfg = store.get_mcp_settings().unwrap();
    cfg.max_result_cells = 2;
    cfg.max_result_text_chars = 1000;
    cfg.max_cell_text_chars = 1000;
    store.update_mcp_settings(&cfg).unwrap();

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let sid = mcp_initialize(&client, &base, &agent.api_key).await;

    // Forward walk across all 4 rows (TEXT -> TEXT -> BLOB -> BLOB) using clipped nextCursor
    let mut cursor = Value::Null;
    let mut forward_tags = Vec::new();
    let mut last_prev_cursor = Value::Null;
    for step in 1..=8 {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": step,
                "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": {
                        "connectionId": conn_id,
                        "tableName": "mcp_blob_pk",
                        "pageSize": 4,
                        "cursor": cursor
                    }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "step={step} resp={resp}");
        let sc = &resp["result"]["structuredContent"];
        let rows = sc["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "step={step} sc={sc}");
        forward_tags.push(rows[0][1].as_str().unwrap().to_string());
        last_prev_cursor = sc["prevCursor"].clone();
        cursor = sc["nextCursor"].clone();
        if cursor.is_null() {
            assert_eq!(sc["hasMore"], false);
            break;
        }
        assert_eq!(sc["hasMore"], true);
    }
    assert_eq!(
        forward_tags,
        vec!["text-1", "text-2", "blob-1", "blob-2"],
        "clipped forward cursor must distinguish TEXT and BLOB primary keys cleanly"
    );

    // Backward walk from the last page (`blob-2`) back to `text-1` via clipped prevCursor
    assert!(!last_prev_cursor.is_null());
    let mut back_cursor = last_prev_cursor;
    let mut backward_tags = Vec::new();
    for step in 100..=108 {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": step,
                "method": "tools/call",
                "params": {
                    "name": "db_browse_table",
                    "arguments": {
                        "connectionId": conn_id,
                        "tableName": "mcp_blob_pk",
                        "pageSize": 4,
                        "cursor": back_cursor
                    }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(resp["result"]["isError"], false, "step={step} resp={resp}");
        let sc = &resp["result"]["structuredContent"];
        let rows = sc["rows"].as_array().unwrap();
        if rows.is_empty() {
            break;
        }
        assert_eq!(rows.len(), 1, "step={step} sc={sc}");
        backward_tags.push(rows[0][1].as_str().unwrap().to_string());
        back_cursor = sc["prevCursor"].clone();
        if back_cursor.is_null() {
            break;
        }
    }
    assert_eq!(
        backward_tags,
        vec!["blob-1", "text-2", "text-1"],
        "clipped backward cursor must distinguish BLOB and TEXT primary keys cleanly"
    );

    handle.shutdown().await;
}
