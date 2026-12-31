use super::common::{
    TestEnv, ephemeral_loopback, loopback_client, mcp_call_with_lang as mcp_call, mcp_initialize,
    sqlite_conn_req,
};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use zql_core::i18n::{Locale, contains_cjk};
use zql_core::{CellValue, Environment, McpAccessLevel};
use zql_server::{AuthMode, ServerMode, ZqlServer, ZqlServerConfig};
use zql_store::AuditLogQuery;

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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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
        tokio::time::sleep(Duration::from_millis(5)).await;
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

// ---------------------------------------------------------------------------
// Server / MCP / Web UI contract gaps:
// 1) zql-web connection type selector includes oceanbase-mysql & oceanbase-oracle
// 2) MCP tools/list exposes db_update_connection.{ssh,clearPassword} & db_execute_script.schemaName
// 3) BackgroundScriptSpec + HTTP script submit + MCP db_execute_script enforce schemaName end-to-end
// ---------------------------------------------------------------------------

#[tokio::test]
async fn web_ui_exposes_oceanbase_dialects_and_accepts_oceanbase_connections() {
    let env = TestEnv::new("web-oceanbase");
    let handle = ZqlServer::start_with_config(
        env.services.clone(),
        ephemeral_loopback(),
        ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Disabled,
            write_cli_endpoint: false,
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();

    let html = client
        .get(format!("{base}/"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        html.contains(r#"<option value="oceanbase-mysql""#),
        "web UI missing oceanbase-mysql option"
    );
    assert!(
        html.contains(r#"<option value="oceanbase-oracle""#),
        "web UI missing oceanbase-oracle option"
    );
    for db_type in zql_core::DbType::ALL {
        let opt = format!(r#"value="{}""#, db_type.code());
        assert!(html.contains(&opt), "web UI missing dbType option {opt}");
    }

    // Creating OceanBase MySQL & OceanBase Oracle connections via HTTP API round-trips exact dbType values
    for (name, db_type) in [
        ("ob-mysql", "oceanbase-mysql"),
        ("ob-oracle", "oceanbase-oracle"),
    ] {
        let created: Value = client
            .post(format!("{base}/api/connections"))
            .json(&json!({
                "name": name,
                "dbType": db_type,
                "jdbcUrl": "jdbc:oceanbase://127.0.0.1:2881/demo",
                "username": "root@sys",
                "password": null,
                "environment": "dev",
                "readonly": false
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(created["dbType"], db_type);
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn mcp_schema_and_background_script_schema_name_work_end_to_end() {
    let env = TestEnv::new("script-schema");
    let (dev_id, _) = env.create_sqlite_conn("dev-db");
    env.exec(
        dev_id,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT)",
    )
    .await;

    let ro_path = env.root.join("ro.db");
    let mut ro_req = sqlite_conn_req(
        "ro-db",
        format!("jdbc:sqlite:{}", ro_path.display()),
        Environment::Dev,
        false,
    );
    let ro_conn = env.services.store.create_connection(&ro_req).unwrap();

    let prod_path = env.root.join("prod.db");
    let prod_conn = env
        .services
        .store
        .create_connection(&sqlite_conn_req(
            "prod-db",
            format!("jdbc:sqlite:{}", prod_path.display()),
            Environment::Prod,
            false,
        ))
        .unwrap();
    env.exec(
        prod_conn.id,
        "CREATE TABLE p_items (id INTEGER PRIMARY KEY)",
    )
    .await;

    let mut settings = env.services.store.get_mcp_settings().unwrap();
    settings.enabled = true;
    env.services.store.update_mcp_settings(&settings).unwrap();
    let agent = env
        .services
        .store
        .create_mcp_agent(
            "script-schema-agent",
            true,
            true,
            &[
                (dev_id, McpAccessLevel::Full),
                (ro_conn.id, McpAccessLevel::Full),
                (prod_conn.id, McpAccessLevel::Full),
            ],
        )
        .unwrap();
    // Flip `ro_conn` to readonly after grant so ExecutionGuard's [READONLY_CONNECTION] is exercised directly.
    ro_req.readonly = true;
    env.services
        .store
        .update_connection(ro_conn.id, &ro_req)
        .unwrap();

    let handle = ZqlServer::start(env.services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();
    let sid = mcp_initialize(&client, &base, &agent.api_key).await;

    // 1. MCP tools/list exposes db_update_connection.{ssh,clearPassword} and db_execute_script.schemaName
    let list_resp: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    )
    .await
    .json()
    .await
    .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20);

    let update_tool = tools
        .iter()
        .find(|t| t["name"] == "db_update_connection")
        .expect("db_update_connection");
    assert_eq!(
        update_tool["inputSchema"]["required"],
        json!(["connectionId"])
    );
    assert_eq!(
        update_tool["inputSchema"]["properties"]["clearPassword"]["type"],
        "boolean"
    );
    let ssh_schema = &update_tool["inputSchema"]["properties"]["ssh"];
    assert_eq!(ssh_schema["type"], "object");
    assert_eq!(
        ssh_schema["properties"]["authMode"]["enum"],
        json!(["PASSWORD", "PRIVATE_KEY"])
    );
    for key in [
        "enabled",
        "host",
        "port",
        "username",
        "authMode",
        "password",
        "privateKey",
        "passphrase",
        "serverFingerprint",
        "skipHostKeyCheck",
    ] {
        assert!(
            ssh_schema["properties"]
                .as_object()
                .unwrap()
                .contains_key(key),
            "tools/list db_update_connection.ssh missing {key}"
        );
    }

    let script_tool = tools
        .iter()
        .find(|t| t["name"] == "db_execute_script")
        .expect("db_execute_script");
    assert_eq!(
        script_tool["inputSchema"]["properties"]["schemaName"]["type"],
        "string"
    );
    assert_eq!(
        script_tool["inputSchema"]["required"],
        json!([
            "connectionId",
            "script",
            "transactionMode",
            "endOfFileAction"
        ])
    );

    // Helper to poll HTTP background script status until terminal
    let poll_http_script = |task_id: i64| {
        let client = client.clone();
        let base = base.clone();
        async move {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let st: Value = client
                    .get(format!("{base}/api/sql-file-executions/{task_id}"))
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if st["status"] != "RUNNING" {
                    return st;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "HTTP script {task_id} timed out: {st}"
                );
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
    };

    // 2. HTTP POST /api/sql-file-executions/scripts with valid schemaName (" main " -> trimmed)
    let http_ok_sub: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": dev_id,
            "sql": "INSERT INTO items VALUES (1, 'http-main');",
            "schemaName": " main "
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(http_ok_sub["schemaName"], "main");
    let http_ok_done = poll_http_script(http_ok_sub["id"].as_i64().unwrap()).await;
    assert_eq!(http_ok_done["status"], "SUCCESS", "{http_ok_done}");

    // 3. HTTP POST /api/sql-file-executions/scripts with invalid schemaName -> fails in activate_namespace before running SQL
    let http_bad_sub: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": dev_id,
            "sql": "INSERT INTO items VALUES (2, 'should-not-insert');",
            "schemaName": "nonexistent_schema"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(http_bad_sub["schemaName"], "nonexistent_schema");
    let http_bad_done = poll_http_script(http_bad_sub["id"].as_i64().unwrap()).await;
    assert_eq!(http_bad_done["status"], "FAILED", "{http_bad_done}");
    assert_eq!(http_bad_done["successCount"], 0, "{http_bad_done}");
    assert!(
        http_bad_done["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty()),
        "{http_bad_done}"
    );

    // 4. HTTP POST /api/sql-file-executions/scripts omitting schemaName -> backward compatible
    let http_omitted_sub: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": dev_id,
            "sql": "INSERT INTO items VALUES (3, 'http-omitted');"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(http_omitted_sub["schemaName"].is_null());
    let http_omitted_done = poll_http_script(http_omitted_sub["id"].as_i64().unwrap()).await;
    assert_eq!(
        http_omitted_done["status"], "SUCCESS",
        "{http_omitted_done}"
    );

    // 5. HTTP SCRIPT transaction mode with schemaName + onError=CONTINUE MUST still stop on error and rollback
    let http_tx_err_sub: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": dev_id,
            "schemaName": "main",
            "transactionMode": "SCRIPT",
            "endOfFileAction": "COMMIT",
            "onError": "CONTINUE",
            "sql": "INSERT INTO items VALUES (10, 'rolled-back'); INSERT INTO items VALUES (1, 'dup-pk-fail'); INSERT INTO items VALUES (11, 'never-executed');"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let http_tx_err_done = poll_http_script(http_tx_err_sub["id"].as_i64().unwrap()).await;
    assert_eq!(http_tx_err_done["status"], "FAILED", "{http_tx_err_done}");
    assert_eq!(http_tx_err_done["successCount"], 1, "{http_tx_err_done}");
    assert_eq!(http_tx_err_done["unexecutedCount"], 1, "{http_tx_err_done}");
    assert_eq!(
        http_tx_err_done["transaction"]["outcome"], "ROLLED_BACK",
        "{http_tx_err_done}"
    );

    // 6. HTTP ExecutionGuard rejection paths WITH schemaName
    let http_ro = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": ro_conn.id,
            "schemaName": "main",
            "sql": "CREATE TABLE forbidden_ro(id INT);"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(http_ro.status(), StatusCode::FORBIDDEN);
    let http_ro_body: Value = http_ro.json().await.unwrap();
    assert_eq!(http_ro_body["code"], "READONLY_CONNECTION");

    let http_prod = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": prod_conn.id,
            "schemaName": "main",
            "sql": "INSERT INTO p_items VALUES (1);"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(http_prod.status(), StatusCode::CONFLICT);
    let http_prod_body: Value = http_prod.json().await.unwrap();
    assert_eq!(http_prod_body["code"], "PRODUCTION_CONFIRMATION_REQUIRED");

    let http_unscoped = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": dev_id,
            "schemaName": "main",
            "sql": "DELETE FROM items;"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(http_unscoped.status(), StatusCode::CONFLICT);
    let http_unscoped_body: Value = http_unscoped.json().await.unwrap();
    assert_eq!(
        http_unscoped_body["code"],
        "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED"
    );

    // 7. MCP db_execute_script with valid schemaName -> executes and preserves explicit null contract
    let mcp_ok_sub: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": dev_id,
                    "schemaName": "main",
                    "script": "INSERT INTO items VALUES (20, 'mcp-main');",
                    "transactionMode": "SCRIPT",
                    "endOfFileAction": "COMMIT"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(mcp_ok_sub["result"]["isError"], false, "{mcp_ok_sub}");
    let sc = mcp_ok_sub["result"]["structuredContent"]
        .as_object()
        .unwrap();
    for nullable_key in [
        "failedStartLine",
        "failedEndLine",
        "failedSql",
        "compilationErrors",
        "message",
        "finishedAt",
    ] {
        assert!(
            sc.contains_key(nullable_key),
            "db_execute_script must preserve explicit null key {nullable_key}: {mcp_ok_sub}"
        );
    }
    let mcp_ok_id = sc["taskId"].as_i64().unwrap();
    let mcp_ok_done: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "db_script_status",
                "arguments": {"taskId": mcp_ok_id, "waitSeconds": 5}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        mcp_ok_done["result"]["structuredContent"]["status"], "SUCCESS",
        "{mcp_ok_done}"
    );
    assert!(
        mcp_ok_done["result"]["structuredContent"]
            .as_object()
            .unwrap()
            .contains_key("compilationErrors")
    );
    assert_eq!(
        mcp_ok_done["result"]["structuredContent"]["compilationErrors"],
        Value::Null
    );

    // 8. MCP db_execute_script with invalid schemaName -> fails in activate_namespace with 0 statements executed
    let mcp_bad_sub: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": dev_id,
                    "schemaName": "nonexistent_mcp_schema",
                    "script": "INSERT INTO items VALUES (21, 'mcp-should-not-insert');",
                    "transactionMode": "SCRIPT",
                    "endOfFileAction": "COMMIT"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(mcp_bad_sub["result"]["isError"], false, "{mcp_bad_sub}");
    let mcp_bad_id = mcp_bad_sub["result"]["structuredContent"]["taskId"]
        .as_i64()
        .unwrap();
    let mcp_bad_done: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "db_script_status",
                "arguments": {"taskId": mcp_bad_id, "waitSeconds": 5}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        mcp_bad_done["result"]["structuredContent"]["status"], "FAILED",
        "{mcp_bad_done}"
    );
    assert_eq!(
        mcp_bad_done["result"]["structuredContent"]["statementDone"], 0,
        "{mcp_bad_done}"
    );

    // 9. MCP db_execute_script omitting schemaName -> backward compatible
    let mcp_omitted_sub: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": dev_id,
                    "script": "INSERT INTO items VALUES (22, 'mcp-omitted');",
                    "transactionMode": "BATCH",
                    "endOfFileAction": "COMMIT"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        mcp_omitted_sub["result"]["isError"], false,
        "{mcp_omitted_sub}"
    );
    let mcp_omitted_id = mcp_omitted_sub["result"]["structuredContent"]["taskId"]
        .as_i64()
        .unwrap();
    let mcp_omitted_done: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "db_script_status",
                "arguments": {"taskId": mcp_omitted_id, "waitSeconds": 5}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        mcp_omitted_done["result"]["structuredContent"]["status"], "SUCCESS",
        "{mcp_omitted_done}"
    );

    // 10. MCP SCRIPT & BATCH modes with schemaName MUST stop on error
    for (rpc_id, mode, first_id, third_id) in [(16, "SCRIPT", 30, 31), (18, "BATCH", 40, 41)] {
        let sub: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": "tools/call",
                "params": {
                    "name": "db_execute_script",
                    "arguments": {
                        "connectionId": dev_id,
                        "schemaName": "main",
                        "script": format!(
                            "INSERT INTO items VALUES ({first_id}, 'first-{mode}'); INSERT INTO items VALUES (1, 'dup-fail'); INSERT INTO items VALUES ({third_id}, 'never-{mode}');"
                        ),
                        "transactionMode": mode,
                        "endOfFileAction": "COMMIT"
                    }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(sub["result"]["isError"], false, "{sub}");
        let tid = sub["result"]["structuredContent"]["taskId"]
            .as_i64()
            .unwrap();
        let done: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": rpc_id + 1,
                "method": "tools/call",
                "params": {
                    "name": "db_script_status",
                    "arguments": {"taskId": tid, "waitSeconds": 5}
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            done["result"]["structuredContent"]["status"], "FAILED",
            "mode={mode}: {done}"
        );
        assert_eq!(
            done["result"]["structuredContent"]["statementDone"], 1,
            "mode={mode} must stop after error: {done}"
        );
    }

    // 11. MCP ExecutionGuard rejection paths WITH schemaName
    for (rpc_id, target_conn, sql, expected_prefix) in [
        (
            20,
            ro_conn.id,
            "CREATE TABLE mcp_ro_forbidden(id INT);",
            "[READONLY_CONNECTION]",
        ),
        (
            21,
            prod_conn.id,
            "INSERT INTO p_items VALUES (99);",
            "[PRODUCTION_CONFIRMATION_REQUIRED]",
        ),
        (
            22,
            dev_id,
            "DELETE FROM items;",
            "[UNSCOPED_MUTATION_CONFIRMATION_REQUIRED]",
        ),
    ] {
        let rejected: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": "tools/call",
                "params": {
                    "name": "db_execute_script",
                    "arguments": {
                        "connectionId": target_conn,
                        "schemaName": "main",
                        "script": sql,
                        "transactionMode": "SCRIPT",
                        "endOfFileAction": "COMMIT"
                    }
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            rejected["result"]["isError"], true,
            "expected {expected_prefix}, got {rejected}"
        );
        assert!(
            rejected["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with(expected_prefix),
            "expected {expected_prefix}, got {rejected}"
        );
    }

    // Verify exact committed rows in dev-db:
    // - 1 ('http-main'): succeeded with schemaName=" main "
    // - 2: NEVER inserted (invalid HTTP schemaName)
    // - 3 ('http-omitted'): succeeded with omitted schemaName
    // - 10, 11: rolled back / never executed (HTTP SCRIPT stop-on-error)
    // - 20 ('mcp-main'): succeeded with MCP schemaName="main"
    // - 21: NEVER inserted (invalid MCP schemaName)
    // - 22 ('mcp-omitted'): succeeded with omitted MCP schemaName
    // - 30, 31: rolled back / never executed (MCP SCRIPT stop-on-error)
    // - 40 ('first-BATCH'): committed before stmt 2 error, 41 NEVER executed (MCP BATCH stop-on-error)
    let rows = env.query(dev_id, "SELECT id FROM items ORDER BY id").await;
    let ids: Vec<i64> = rows
        .into_iter()
        .map(|r| match r[0] {
            CellValue::Int(n) => n,
            ref other => panic!("unexpected cell: {other:?}"),
        })
        .collect();
    assert_eq!(ids, vec![1, 3, 20, 22, 40]);

    handle.shutdown().await;
}
