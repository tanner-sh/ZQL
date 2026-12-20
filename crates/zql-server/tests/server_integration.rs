use zql_core::{ConnectionRequest, DbType, Environment, McpAccessLevel};
use zql_ops::AppServices;
use zql_server::{AuthMode, CliEndpointFile, ZqlServer, ZqlServerConfig, ServerMode};
use zql_store::{AppHome, Store};
use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

#[allow(deprecated)]
fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn temp_home(prefix: &str) -> (AppHome, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-server-test-{prefix}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    (AppHome::new(dir.clone()), dir)
}

fn temp_sqlite_url(dir: &std::path::Path, name: &str) -> String {
    let db_path = dir.join(format!("{name}.sqlite"));
    format!("jdbc:sqlite:{}", db_path.display())
}

fn ephemeral_loopback() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
}

async fn mcp_call(
    client: &Client,
    url: &str,
    api_key: &str,
    session_id: Option<&str>,
    origin: Option<&str>,
    body: Value,
) -> reqwest::Response {
    let mut req = client
        .post(format!("{url}/mcp"))
        .header("Authorization", format!("Bearer {api_key}"))
        .json(&body);
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    if let Some(org) = origin {
        req = req.header("Origin", org);
    }
    req.send().await.unwrap()
}

#[tokio::test]
async fn lifecycle_writes_and_removes_cli_endpoint_file() {
    init_tls();
    let (home, dir) = temp_home("lifecycle");
    let store = Arc::new(Store::open_with_crypto(
        home.clone(),
        Arc::new(zql_store::CryptoService::new("test-master-key-lifecycle")),
    )
    .unwrap());
    let services = AppServices::from_store(store);

    let handle = ZqlServer::start(services, ephemeral_loopback()).await.unwrap();
    let ep_path = home.cli_endpoint_path();
    assert!(ep_path.exists(), "cli-endpoint.json must exist on startup");

    let parsed: CliEndpointFile =
        serde_json::from_str(&std::fs::read_to_string(&ep_path).unwrap()).unwrap();
    assert_eq!(parsed.port, handle.port());
    assert_eq!(parsed.url, handle.base_url());
    assert_eq!(parsed.pid, std::process::id());

    let client = Client::new();
    let info: Value = client
        .get(format!("{}/api/system/info", handle.base_url()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(info["product"], "ZQL");
    assert_eq!(info["apiVersion"], 1);
    assert_eq!(info["mode"], "desktop");
    assert_eq!(info["authMode"], "DISABLED");

    handle.shutdown().await;
    assert!(!ep_path.exists(), "cli-endpoint.json must be removed on shutdown");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn mcp_all_20_tools_auth_origin_access_levels_and_null_preservation() {
    init_tls();
    let (home, dir) = temp_home("mcp");
    let store = Arc::new(Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-master-key-mcp")),
    )
    .unwrap());
    let services = AppServices::from_store(store.clone());

    let dev_conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "dev-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "dev"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    let prod_conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "prod-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "prod"),
                username: String::new(),
                password: None,
                environment: Environment::Prod,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    // Seed dev SQLite DB with table + view + row containing NULL
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, note TEXT);\n\
                     INSERT INTO users VALUES (1, 'Alice', NULL), (2, 'Bob', 'vip');\n\
                     CREATE VIEW v_users AS SELECT id, name FROM users;"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // Create two MCP agents: read-only (no prod, no conn mgmt) and full (with conn mgmt)
    let ro_agent = store
        .create_mcp_agent(
            "agent-ro",
            false,
            false,
            &[
                (dev_conn.id, McpAccessLevel::ReadOnly),
                (prod_conn.id, McpAccessLevel::ReadOnly),
            ],
        )
        .unwrap();
    let full_agent = store
        .create_mcp_agent(
            "agent-full",
            false,
            true,
            &[(dev_conn.id, McpAccessLevel::Full)],
        )
        .unwrap();
    store.add_mcp_allowed_origin("https://claude.local").unwrap();

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let url = handle.base_url().to_string();
    let client = Client::new();

    // 1. Missing/invalid Bearer key -> 401
    let unauth = client
        .post(format!("{url}/mcp"))
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 2. Disallowed Origin -> 403; Allowed Origin -> 200
    let bad_origin = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        None,
        Some("https://evil.example"),
        json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
    )
    .await;
    assert_eq!(bad_origin.status(), 403);

    assert!(ro_agent.api_key.starts_with("zql_mcp_"));
    let init_resp = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        None,
        Some("https://claude.local"),
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    )
    .await;
    assert_eq!(init_resp.status(), 200);
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(!sid.is_empty());
    let init_body: Value = init_resp.json().await.unwrap();
    assert_eq!(init_body["result"]["serverInfo"]["name"], "ZQL");

    // 3. notifications/initialized -> 202
    let notif = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    assert_eq!(notif.status(), 202);

    // 4. tools/list returns exact 20 tools
    let list_body: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await
    .json()
    .await
    .unwrap();
    let tools = list_body["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20, "MCP server must expose exact 20 tools");
    let names: HashSet<&str> = tools
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "db_list_connections",
        "db_list_namespaces",
        "db_search_objects",
        "db_describe_object",
        "db_get_object_ddl",
        "db_browse_table",
        "db_query",
        "db_explain",
        "db_export_query",
        "db_list_schema_objects",
        "db_get_schema_object",
        "db_execute",
        "db_execute_script",
        "db_list_script_tasks",
        "db_script_status",
        "db_cancel_script",
        "db_test_connection",
        "db_create_connection",
        "db_update_connection",
        "db_delete_connection",
    ] {
        assert!(names.contains(expected), "Missing MCP tool {expected}");
    }

    // 5. db_query preserves explicit NULLs in structuredContent and JSON text
    let q_body: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "db_query",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "query": "SELECT id, name, note FROM users ORDER BY id"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(q_body["result"]["isError"], false);
    let structured = &q_body["result"]["structuredContent"];
    assert_eq!(structured["rowCount"], 2);
    assert_eq!(structured["rows"][0][2], Value::Null);
    assert!(
        structured.as_object().unwrap().contains_key("truncationReason"),
        "Null field truncationReason must be preserved in MCP JSON"
    );
    assert_eq!(structured["truncationReason"], Value::Null);
    let text_json: Value =
        serde_json::from_str(q_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(text_json.as_object().unwrap().contains_key("truncationReason"));
    assert_eq!(text_json["rows"][0][2], Value::Null);

    // 6. ReadOnly agent blocked from db_execute (write) with [CONNECTION_ACCESS_DENIED]
    let denied_write: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "db_execute",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "statement": "INSERT INTO users VALUES (3, 'Eve', NULL)"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(denied_write["result"]["isError"], true);
    let err_txt = denied_write["result"]["content"][0]["text"].as_str().unwrap();
    assert!(err_txt.starts_with("[CONNECTION_ACCESS_DENIED]"), "got: {err_txt}");

    // 7. Agent without allow_production blocked on Prod connection with [PRODUCTION_ACCESS_DENIED]
    let denied_prod: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "db_query",
                "arguments": {
                    "connectionId": prod_conn.id,
                    "query": "SELECT 1"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(denied_prod["result"]["isError"], true);
    assert!(
        denied_prod["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[PRODUCTION_ACCESS_DENIED]")
    );

    // 8. Full agent: db_execute + unscoped guard + db_execute_script + db_script_status long-poll
    let unscoped: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "db_execute",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "statement": "DELETE FROM users"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(unscoped["result"]["isError"], true);
    assert!(
        unscoped["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[UNSCOPED_MUTATION_CONFIRMATION_REQUIRED]")
    );

    let insert_ok: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "db_execute",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "statement": "INSERT INTO users VALUES (3, 'Carol', 'ops')"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(insert_ok["result"]["isError"], false);
    assert_eq!(insert_ok["result"]["structuredContent"]["affectedRows"], 1);

    // Background script submit + long-poll status
    let script_sub: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "script": "INSERT INTO users VALUES (4, 'Dave', NULL); INSERT INTO users VALUES (5, 'Erin', 'qa');",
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
    assert_eq!(script_sub["result"]["isError"], false);
    let task_id = script_sub["result"]["structuredContent"]["taskId"].as_i64().unwrap();

    let script_stat: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "db_script_status",
                "arguments": { "taskId": task_id, "waitSeconds": 5 }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(script_stat["result"]["structuredContent"]["status"], "SUCCESS");
    assert_eq!(script_stat["result"]["structuredContent"]["statementDone"], 2);

    // 9. Connection management tools: ro_agent denied; full_agent creates, tests, updates, deletes
    let mgmt_denied: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "db_create_connection",
                "arguments": {
                    "name": "temp-db",
                    "dbType": "sqlite",
                    "jdbcUrl": temp_sqlite_url(&dir, "temp")
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert!(
        mgmt_denied["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[CONNECTION_MANAGEMENT_DENIED]")
    );

    let created_conn: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "db_create_connection",
                "arguments": {
                    "name": "temp-db",
                    "dbType": "sqlite",
                    "jdbcUrl": temp_sqlite_url(&dir, "temp"),
                    "readonly": true
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(created_conn["result"]["isError"], false);
    let new_cid = created_conn["result"]["structuredContent"]["connectionId"].as_i64().unwrap();

    let del_wrong: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "db_delete_connection",
                "arguments": { "connectionId": new_cid, "confirmName": "wrong" }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert!(
        del_wrong["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[DELETE_CONFIRMATION_REQUIRED]")
    );

    let del_ok: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "db_delete_connection",
                "arguments": { "connectionId": new_cid, "confirmName": "temp-db" }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(del_ok["result"]["structuredContent"]["deleted"], true);

    // 10. Metadata & export tools: db_describe_object + db_export_query (csv & xlsx)
    let desc: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "db_describe_object",
                "arguments": { "connectionId": dev_conn.id, "objectName": "users" }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(desc["result"]["structuredContent"]["columns"].as_array().unwrap().len(), 3);

    let exp: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "db_export_query",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "query": "SELECT id, name FROM users ORDER BY id",
                    "format": "csv"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(exp["result"]["structuredContent"]["encoding"], "utf-8");
    assert!(
        exp["result"]["structuredContent"]["content"]
            .as_str()
            .unwrap()
            .contains("Alice")
    );

    // 11. DELETE /mcp terminates session; subsequent call with old Mcp-Session-Id -> 404
    let del_sess = client
        .delete(format!("{url}/mcp"))
        .header("Authorization", format!("Bearer {}", ro_agent.api_key))
        .header("Mcp-Session-Id", &sid)
        .send()
        .await
        .unwrap();
    assert_eq!(del_sess.status(), 204);

    let expired = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({"jsonrpc":"2.0","id":16,"method":"ping"}),
    )
    .await;
    assert_eq!(expired.status(), 404);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn mcp_remaining_tools_disabled_gate_and_rest_cli_aux_endpoints() {
    init_tls();
    let (home, dir) = temp_home("aux");
    let store = Arc::new(Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-master-key-aux")),
    )
    .unwrap());
    let services = AppServices::from_store(store.clone());

    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "aux-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "aux"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn.id,
            script: "CREATE TABLE items (id INTEGER PRIMARY KEY, sku TEXT);\n\
                     INSERT INTO items VALUES (1, 'X1'), (2, 'X2');\n\
                     CREATE VIEW v_items AS SELECT id, sku FROM items;"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let agent = store
        .create_mcp_agent("agent-aux", false, true, &[(conn.id, McpAccessLevel::Full)])
        .unwrap();

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // Test remaining MCP tools: list_connections, list_namespaces, search_objects, get_object_ddl,
    // browse_table, explain, list_schema_objects, get_schema_object, test_connection, update_connection
    for (id, name, arguments) in [
        (1, "db_list_connections", json!({})),
        (2, "db_list_namespaces", json!({ "connectionId": conn.id })),
        (3, "db_search_objects", json!({ "connectionId": conn.id, "keyword": "item" })),
        (4, "db_get_object_ddl", json!({ "connectionId": conn.id, "objectName": "items" })),
        (5, "db_browse_table", json!({ "connectionId": conn.id, "tableName": "items", "pageSize": 1 })),
        (6, "db_explain", json!({ "connectionId": conn.id, "query": "SELECT * FROM items" })),
        (7, "db_list_schema_objects", json!({ "connectionId": conn.id, "kind": "VIEW" })),
        (8, "db_get_schema_object", json!({ "connectionId": conn.id, "objectKey": "VIEW:main:v_items" })),
        (9, "db_list_script_tasks", json!({ "connectionId": conn.id })),
        (10, "db_test_connection", json!({ "connectionId": conn.id })),
        (11, "db_update_connection", json!({ "connectionId": conn.id, "description": "updated via mcp" })),
    ] {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            None,
            None,
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            resp["result"]["isError"], false,
            "MCP tool {name} failed: {resp}"
        );
    }

    // Disabling MCP settings gates /mcp with HTTP 503
    let mut settings = store.get_mcp_settings().unwrap();
    settings.enabled = false;
    store.update_mcp_settings(&settings).unwrap();
    let disabled_resp = mcp_call(
        &client,
        &base,
        &agent.api_key,
        None,
        None,
        json!({"jsonrpc":"2.0","id":99,"method":"ping"}),
    )
    .await;
    assert_eq!(disabled_resp.status(), 503);

    // Auxiliary REST endpoints used by zql-cli
    let test_res: Value = client
        .post(format!("{base}/api/connections/{}/test", conn.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(test_res["ok"], true);

    let srv_info: Value = client
        .get(format!("{base}/api/connections/{}/server-info", conn.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(srv_info["dbType"], "sqlite");

    let explain: Value = client
        .post(format!("{base}/api/sql/explain"))
        .json(&json!({"connectionId": conn.id, "sql": "SELECT * FROM items"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(explain["resultSet"], true);

    let fmt: Value = client
        .post(format!("{base}/api/sql/format"))
        .json(&json!({"sql": "select id,sku from items where id=1", "dbType": "sqlite"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(fmt["sql"].as_str().unwrap().contains("SELECT"));

    let script_task: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": conn.id,
            "sql": "INSERT INTO items VALUES (3, 'X3');"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tid = script_task["id"].as_i64().unwrap();
    let status_resp = client
        .get(format!("{base}/api/sql-file-executions/{tid}"))
        .send()
        .await
        .unwrap();
    assert_eq!(status_resp.status(), 200);

    let ops: Value = client
        .get(format!("{base}/api/restores/operations/active"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ops.get("total").is_some());

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rest_api_endpoints_match_zql_cli_wire_contract_and_pat_scoping() {
    init_tls();
    let (home, dir) = temp_home("rest");
    let store = Arc::new(Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-master-key-rest")),
    )
    .unwrap());
    let services = AppServices::from_store(store.clone());

    let conn1 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "app-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "app"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    let conn2 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "secret-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "secret"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn1.id,
            script: "CREATE TABLE orders (id INTEGER PRIMARY KEY, item TEXT, amount INT);\n\
                     INSERT INTO orders VALUES (1, 'Book', 25), (2, 'Pen', 5);"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // Create local user + scoped PAT (only conn1 allowed)
    let user = store
        .create_local_user("alice", "Alice", "StrongPass#2026", "ADMIN")
        .unwrap();
    let pat = store
        .create_access_token(user.id, "cli-ci", "SELECTED", &[conn1.id], None)
        .unwrap();
    assert!(pat.plaintext.starts_with("zql_pat_"));

    let handle = ZqlServer::start_with_config(
        services,
        ephemeral_loopback(),
        ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            write_cli_endpoint: false,
        },
    )
    .await
    .unwrap();
    let base = handle.base_url();
    let client = Client::new();

    // Unauthenticated /api/connections -> 401
    let r = client.get(format!("{base}/api/connections")).send().await.unwrap();
    assert_eq!(r.status(), 401);

    // Login via session cookie works
    let login_res = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({"username":"alice","password":"StrongPass#2026"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login_res.status(), 200);
    let set_cookie = login_res
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("zql_session="));

    // PAT auth: whoami reports PAT + LISTED scope
    let who: Value = client
        .get(format!("{base}/api/auth/whoami"))
        .header("Authorization", format!("Bearer {}", pat.plaintext))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(who["authenticated"], true);
    assert_eq!(who["authType"], "PAT");
    assert_eq!(who["connectionScope"], "LISTED");
    assert_eq!(who["allowedConnectionIds"], json!([conn1.id]));

    // PAT sees only conn1 in /api/connections and gets 403 on conn2
    let conns: Value = client
        .get(format!("{base}/api/connections"))
        .header("Authorization", format!("Bearer {}", pat.plaintext))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conns.as_array().unwrap().len(), 1);
    assert_eq!(conns[0]["id"], conn1.id);

    let forbidden_conn2 = client
        .get(format!("{base}/api/connections/{}", conn2.id))
        .header("Authorization", format!("Bearer {}", pat.plaintext))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_conn2.status(), 403);

    // PAT strictly blocked from admin & token management endpoints
    let blocked_tokens = client
        .get(format!("{base}/api/tokens"))
        .header("Authorization", format!("Bearer {}", pat.plaintext))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_tokens.status(), 403);
    let blocked_admin = client
        .get(format!("{base}/api/admin/users"))
        .header("Authorization", format!("Bearer {}", pat.plaintext))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_admin.status(), 403);

    // SQL query + explain + format + metadata + tx + export (all 6 formats)
    let auth_hdr = format!("Bearer {}", pat.plaintext);
    let q_res: Value = client
        .post(format!("{base}/api/sql/query"))
        .header("Authorization", &auth_hdr)
        .json(&json!({"connectionId": conn1.id, "sql": "SELECT id, item, amount FROM orders ORDER BY id"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(q_res["resultSet"], true);
    assert_eq!(q_res["rows"].as_array().unwrap().len(), 2);

    // Manual transaction lifecycle: begin -> active -> execute -> commit
    let tx: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .header("Authorization", &auth_hdr)
        .json(&json!({"connectionId": conn1.id}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx_id = tx["id"].as_str().unwrap();

    let tx_exec: Value = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/execute"))
        .header("Authorization", &auth_hdr)
        .json(&json!({"sql": "INSERT INTO orders VALUES (3, 'Notebook', 12)"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tx_exec["status"], "SUCCESS");

    let tx_commit = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/commit"))
        .header("Authorization", &auth_hdr)
        .send()
        .await
        .unwrap();
    assert_eq!(tx_commit.status(), 200);

    // Metadata overview + detail + ddl + search
    let meta: Value = client
        .get(format!("{base}/api/metadata/{}", conn1.id))
        .header("Authorization", &auth_hdr)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(meta["objects"].as_array().unwrap().iter().any(|o| o["name"] == "orders"));

    let ddl: Value = client
        .get(format!("{base}/api/metadata/{}/objects/ddl?objectName=orders", conn1.id))
        .header("Authorization", &auth_hdr)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ddl["ddl"].as_str().unwrap().to_ascii_uppercase().contains("CREATE TABLE"));

    // All 6 export formats return HTTP 200 with non-empty payloads
    for fmt in ["csv", "json", "sql", "xml", "markdown", "xlsx"] {
        let exp = client
            .post(format!("{base}/api/sql/export"))
            .header("Authorization", &auth_hdr)
            .json(&json!({
                "connectionId": conn1.id,
                "sql": "SELECT id, item, amount FROM orders ORDER BY id",
                "format": fmt,
                "targetTable": "orders"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(exp.status(), 200, "export format {fmt} failed");
        assert!(!exp.bytes().await.unwrap().is_empty());
    }

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn security_audit_regressions_all_8_fixes() {
    init_tls();
    let (home, dir) = temp_home("sec-reg");
    let store = Arc::new(Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-master-key-sec-reg")),
    )
    .unwrap());
    let services = AppServices::from_store(store.clone());

    let conn1 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "conn-one".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "c1"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: Some("tier1,core".into()),
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    let conn2 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "conn-two".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "c2"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn1.id,
            script: "CREATE TABLE t (id INT); INSERT INTO t VALUES (1), (2), (3);".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let admin = store
        .create_local_user("rootadmin", "Admin", "AdminPass#2026", "ADMIN")
        .unwrap();
    let operator = store
        .create_local_user("opuser", "Operator", "OperPass#2026", "OPERATOR")
        .unwrap();

    let admin_pat = store
        .create_access_token(admin.id, "admin-pat", "ALL", &[], None)
        .unwrap();
    let op_pat_conn1_only = store
        .create_access_token(operator.id, "op-c1-only", "SELECTED", &[conn1.id], None)
        .unwrap();

    // Two MCP agents on conn1 (agent_a has prod + conn_mgmt)
    let agent_a = store
        .create_mcp_agent("agent-a", true, true, &[(conn1.id, McpAccessLevel::Full)])
        .unwrap();
    let agent_b = store
        .create_mcp_agent("agent-b", false, false, &[(conn1.id, McpAccessLevel::DataWrite)])
        .unwrap();

    let handle = ZqlServer::start_with_config(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            write_cli_endpoint: false,
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // Login as OPERATOR to get session cookie + CSRF token
    let op_login = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({"username":"opuser","password":"OperPass#2026"}))
        .send()
        .await
        .unwrap();
    assert_eq!(op_login.status(), 200);
    let op_cookie = op_login
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let op_body: Value = op_login.json().await.unwrap();
    let op_csrf = op_body["csrfToken"].as_str().unwrap().to_string();

    // Fix #1: OPERATOR cannot revoke ADMIN's PAT (403), but CAN revoke own PAT (200)
    let revoke_other = client
        .delete(format!("{base}/api/tokens/{}", admin_pat.token.id))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_other.status(), 403);

    // Fix #2: OPERATOR blocked from create/update/delete connection & evict_pool (403)
    let op_create_conn = client
        .post(format!("{base}/api/connections"))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .json(&json!({
            "name": "unauth-conn",
            "dbType": "sqlite",
            "jdbcUrl": "jdbc:sqlite::memory:",
            "username": "",
            "environment": "dev",
            "readonly": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(op_create_conn.status(), 403);

    let op_delete_conn = client
        .delete(format!("{base}/api/connections/{}", conn1.id))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(op_delete_conn.status(), 403);

    let op_evict_pool = client
        .delete(format!("{base}/api/connections/{}/pool", conn1.id))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(op_evict_pool.status(), 403);

    // Fix #3: Open TX on conn2 via operator session, then verify conn1-only PAT is blocked (403)
    let tx2: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .json(&json!({"connectionId": conn2.id}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx2_id = tx2["id"].as_str().unwrap();

    let pat_hdr = format!("Bearer {}", op_pat_conn1_only.plaintext);
    for (suffix, payload) in [
        ("execute", Some(json!({"sql": "SELECT 1"}))),
        ("commit", None),
        ("rollback", None),
    ] {
        let mut req = client
            .post(format!("{base}/api/sql/transactions/{tx2_id}/{suffix}"))
            .header("Authorization", &pat_hdr);
        if let Some(p) = payload {
            req = req.json(&p);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), 403, "PAT should be blocked on conn2 tx/{suffix}");
    }
    // Rollback tx2 via operator session cleanly
    let _ = client
        .post(format!("{base}/api/sql/transactions/{tx2_id}/rollback"))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .send()
        .await
        .unwrap();

    // Fix #3b: maxRows honored in post_tx_execute
    let tx1: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .header("Authorization", &pat_hdr)
        .json(&json!({"connectionId": conn1.id}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx1_id = tx1["id"].as_str().unwrap();
    let tx1_exec: Value = client
        .post(format!("{base}/api/sql/transactions/{tx1_id}/execute"))
        .header("Authorization", &pat_hdr)
        .json(&json!({"sql": "SELECT id FROM t ORDER BY id", "maxRows": 1}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tx1_exec["results"][0]["result"]["rows"].as_array().unwrap().len(), 1);
    assert_eq!(tx1_exec["results"][0]["result"]["hasMore"], true);
    let _ = client
        .post(format!("{base}/api/sql/transactions/{tx1_id}/rollback"))
        .header("Authorization", &pat_hdr)
        .send()
        .await
        .unwrap();

    // Fix #4: db_update_connection promoting dev -> prod requires productionConfirmation AND preserves tags
    let promote_missing_confirm: Value = mcp_call(
        &client,
        &base,
        &agent_a.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": conn1.id,
                    "environment": "prod"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(promote_missing_confirm["result"]["isError"], true);
    assert!(
        promote_missing_confirm["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[PRODUCTION_CONFIRMATION_REQUIRED]")
    );

    let promote_ok: Value = mcp_call(
        &client,
        &base,
        &agent_a.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": conn1.id,
                    "environment": "prod",
                    "productionConfirmation": "conn-one"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(promote_ok["result"]["isError"], false);
    let updated_conn1 = store.get_connection(conn1.id).unwrap();
    assert_eq!(updated_conn1.environment, Environment::Prod);
    assert_eq!(updated_conn1.tags, vec!["tier1", "core"]);

    // Fix #7: PARTIAL_SUCCESS script reports accurate non-zero failedCount
    let partial_sub: Value = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .header("Authorization", &pat_hdr)
        .header("X-Production-Confirmation", "conn-one")
        .json(&json!({
            "connectionId": conn1.id,
            "sql": "INSERT INTO t VALUES (10); INSERT INTO nonexistent_table VALUES (1);",
            "onError": "CONTINUE"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let partial_id = partial_sub["id"].as_i64().unwrap();
    let mut final_partial = partial_sub;
    for _ in 0..30 {
        if final_partial["status"] != "RUNNING" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        final_partial = client
            .get(format!("{base}/api/sql-file-executions/{partial_id}"))
            .header("Authorization", &pat_hdr)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
    }
    assert_eq!(final_partial["status"], "PARTIAL_SUCCESS");
    assert_eq!(final_partial["failedCount"], 1);

    // Fix #8: agent-b cannot cancel a script owned by agent-a
    let a_script: Value = mcp_call(
        &client,
        &base,
        &agent_a.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": conn1.id,
                    "script": "SELECT 1;",
                    "transactionMode": "AUTOCOMMIT",
                    "endOfFileAction": "COMMIT",
                    "productionConfirmation": "conn-one"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let a_task_id = a_script["result"]["structuredContent"]["taskId"].as_i64().unwrap();

    // Grant agent-b prod access? Even without prod or with prod, check owner_agent_id on conn2 (dev)!
    store
        .set_mcp_agent_connections(
            "agent-a",
            &[
                (conn1.id, McpAccessLevel::Full),
                (conn2.id, McpAccessLevel::Full),
            ],
        )
        .unwrap();
    store
        .set_mcp_agent_connections(
            "agent-b",
            &[
                (conn1.id, McpAccessLevel::DataWrite),
                (conn2.id, McpAccessLevel::DataWrite),
            ],
        )
        .unwrap();
    let a_script2: Value = mcp_call(
        &client,
        &base,
        &agent_a.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "db_execute_script",
                "arguments": {
                    "connectionId": conn2.id,
                    "script": "SELECT 1;",
                    "transactionMode": "AUTOCOMMIT",
                    "endOfFileAction": "COMMIT"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let a_task2_id = a_script2["result"]["structuredContent"]["taskId"].as_i64().unwrap();
    assert!(a_task_id > 0 && a_task2_id > 0);

    let b_cancel_a: Value = mcp_call(
        &client,
        &base,
        &agent_b.api_key,
        None,
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "db_cancel_script",
                "arguments": { "taskId": a_task2_id }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(b_cancel_a["result"]["isError"], true);
    assert!(
        b_cancel_a["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    for path in ["audit", "audit/export", "audit/chain", "audit/alerts/status", "mcp/config"] {
        let response = client.get(format!("{base}/api/{path}"))
            .header("Cookie", &op_cookie).send().await.unwrap();
        assert_eq!(response.status(), 403, "{path}");
    }
    store.set_connection_access_policy(conn1.id, "RESTRICTED", Some(admin.id)).unwrap();
    let path = format!("{base}/api/metadata/{}", conn1.id);
    assert_eq!(client.get(&path).header("Cookie", &op_cookie).send().await.unwrap().status(), 403);
    assert_eq!(client.get(&path).header("Authorization", &pat_hdr).send().await.unwrap().status(), 403);
    let restricted = client.get(format!("{base}/api/connections")).header("Cookie", &op_cookie)
        .send().await.unwrap().json::<Value>().await.unwrap();
    assert!(!restricted.as_array().unwrap().iter().any(|c| c["id"] == conn1.id));
    // Operator can revoke their own PAT (200)
    let revoke_own = client
        .delete(format!("{base}/api/tokens/{}", op_pat_conn1_only.token.id))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_own.status(), 200);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn metadata_overview_and_script_task_have_no_duplicate_aliased_json_fields() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CliMetadataObjectItem {
        #[allow(dead_code)]
        schema_name: Option<String>,
        name: String,
        #[serde(default, alias = "objectType")]
        r#type: String,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CliMetadataOverview {
        #[serde(default)]
        namespaces: Vec<String>,
        #[serde(default)]
        objects: Vec<CliMetadataObjectItem>,
    }

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct CliSqlFileTask {
        id: i64,
        status: String,
        #[serde(default, alias = "statementDone")]
        statement_current: i64,
    }

    init_tls();
    let (home, dir) = temp_home("no-dup-alias");
    let store = Arc::new(Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-master-key-no-dup")),
    )
    .unwrap());
    let services = AppServices::from_store(store);

    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "meta-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "meta"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn.id,
            script: "CREATE TABLE widgets (id INT PRIMARY KEY, name TEXT);".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let handle = ZqlServer::start(services, ephemeral_loopback()).await.unwrap();
    let base = handle.base_url();
    let client = Client::new();

    // GET /api/metadata/{conn_id} must deserialize cleanly into zql-cli's aliased MetadataObjectItemDto
    let meta_raw = client
        .get(format!("{base}/api/metadata/{}", conn.id))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let meta_json: Value = serde_json::from_str(&meta_raw).unwrap();
    assert!(
        meta_json["objects"][0]
            .as_object()
            .unwrap()
            .get("objectType")
            .is_none(),
        "must not emit duplicate objectType key alongside type"
    );
    let parsed_meta: CliMetadataOverview = serde_json::from_str(&meta_raw).unwrap();
    assert!(!parsed_meta.namespaces.is_empty());
    assert!(parsed_meta.objects.iter().any(|o| o.name == "widgets" && o.r#type == "TABLE"));

    // POST /api/sql-file-executions/scripts must deserialize cleanly into zql-cli's aliased SqlFileTaskDto
    let task_raw = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({"connectionId": conn.id, "sql": "SELECT 1;"}))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let task_json: Value = serde_json::from_str(&task_raw).unwrap();
    assert!(
        task_json.as_object().unwrap().get("statementDone").is_none(),
        "must not emit duplicate statementDone key alongside statementCurrent"
    );
    let parsed_task: CliSqlFileTask = serde_json::from_str(&task_raw).unwrap();
    assert!(parsed_task.id > 0);
    assert!(!parsed_task.status.is_empty());
    assert!(parsed_task.statement_current >= 0);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn legacy_restore_table_edit_and_scope_contracts() {
    init_tls();
    let (home, dir) = temp_home("legacy-contract");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-legacy-contract")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "contract-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "contract"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url();
    let client = Client::new();
    let post = |path: &str, body: &Value| client.post(format!("{base}/api/{path}")).json(body);
    let upload: Value = client.post(format!(
        "{base}/api/restores/uploads?filename=orders.sql&fileFormat=SQL&sourceDbType=SQLITE"
    )).header("Content-Type","application/octet-stream")
        .body("CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO orders VALUES (1,NULL),(2,'two'),(3,'three');")
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert!(upload.get("filePath").is_none());
    let mut plan = json!({"source":{"kind":"UPLOAD","id":upload["id"]},
        "targetConnectionId":conn.id,"sourceDbType":"SQLITE","fileFormat":"SQL",
        "conflictMode":"SAFE","namespaceMapping":{}});
    assert_eq!(post("restores", &plan).send().await.unwrap().status(), 409);
    let pre: Value = post("restores/preflight", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pre["valid"], true);
    plan["planToken"] = pre["planToken"].clone();
    let mut changed = plan.clone();
    changed["namespaceMapping"] = json!({"main":"other"});
    assert_eq!(
        post("restores", &changed).send().await.unwrap().status(),
        409
    );
    let job: Value = post("restores", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let job = await_restore(&client, base, &job).await;
    assert_eq!(job["status"], "SUCCESS", "{job}");
    assert_eq!(post("restores", &plan).send().await.unwrap().status(), 409);
    assert!(job.get("sourceFilePath").is_none());
    let mut query = json!({"connectionId":conn.id,"tableName":"orders","pageSize":1,
        "filters":[{"column":"id","operator":"GT","value":"1"}],"sorts":[],"filterLogic":"AND"});
    let page: Value = post("data/table/query", &query)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["rows"][0]["id"], 2, "{page}");
    assert_eq!(page["navigationMode"], "KEYSET");
    query["cursor"] = page["nextCursor"].clone();
    let next: Value = post("data/table/query", &query)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next["rows"][0]["id"], 3);
    let mut change = json!({"connectionId":conn.id,"tableName":"orders","changes":[{"type":"UPDATE",
        "keyToken":page["rowKeyTokens"][0],"values":{"note":null},"originalValues":{"note":"two"}}]});
    let preview: Value = post("data/preview", &change)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview["sql"].as_array().unwrap().len(), 1);
    let result: Value = post("data/commit", &change)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["affectedRows"], 1);
    assert_eq!(
        post("data/commit", &change).send().await.unwrap().status(),
        409
    );
    let row: Value = post("data/conflict-row", &change)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(row["found"], true);
    assert_eq!(row["values"].get("note"), Some(&Value::Null));
    change["changes"][0]["keyToken"] = json!("bad-token");
    assert!(
        post("data/commit", &change)
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );

    let mut task = json!({"connectionId":conn.id,"name":"orders","sql":"SELECT id FROM orders ORDER BY id",
        "exportFormat":"CSV","cron":"0 * * * *","scheduleZone":"UTC","enabled":true});
    let created: Value = post("scheduled-queries", &task)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["task"]["id"].as_i64().unwrap();
    assert!(created["nextRunAt"].is_string());
    let url = format!("{base}/api/scheduled-queries/{id}");
    task["name"] = json!("orders-edited");
    let updated: Value = client
        .put(&url)
        .json(&task)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["task"]["name"], task["name"]);
    let paused: Value = client
        .patch(format!("{url}/enabled?enabled=false"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paused["nextRunAt"], Value::Null);
    let run: Value = client
        .post(format!("{url}/run"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(run["task"]["lastStatus"], "SUCCESS", "{run}");
    let run_id = run["run"]["id"].as_i64().unwrap();
    let file = client
        .get(format!("{url}/runs/{run_id}/download"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(file.contains("id") && file.contains('3'));
    let audit: Value = client
        .get(format!("{base}/api/audit?page=0&pageSize=1"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(audit["items"].as_array().unwrap().len(), 1);
    assert_eq!(audit["hasMore"], true);
    let log_id = audit["items"][0]["id"].as_i64().unwrap();
    for suffix in [
        "facets".to_string(),
        format!("{log_id}/detail"),
        "chain".into(),
    ] {
        client
            .get(format!("{base}/api/audit/{suffix}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    let sql = json!({"connectionId":conn.id,"sql":"SELECT id,note FROM orders WHERE id > :n",
        "parameters":{"n":{"type":"INTEGER","value":"1"}},"sortColumn":"id","sortDirection":"desc","pageSize":1});
    let names: Value = post("sql/parameters", &sql)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(names, json!(["n"]));
    let page: Value = post("sql/query-page", &sql)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["rows"][0][0], 3, "{page}");
    assert_eq!(page["truncated"], true);
    let mut export = sql.clone();
    export["format"] = json!("csv");
    export["maxRows"] = json!(1);
    let file = post("sql/export-parameterized", &export)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(file.headers()["x-export-truncated"], "true");
    assert!(file.text().await.unwrap().contains('2'));
    post("sql/execute-parameterized", &sql)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let stats: Value = client
        .get(format!(
            "{base}/api/sql/history/stats?connectionId={}",
            conn.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(stats["summary"]["total"].as_u64().unwrap() > 0);
    assert!(stats["slowest"][0]["sql"].is_string());
    let snippet = json!({"sql":"SELECT :id","name":"find","parameters":[{"name":"id","type":"INTEGER","required":true}]});
    let saved: Value = post("sql-snippets", &snippet)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let path = format!("{base}/api/sql-snippets/{}", saved["id"]);
    let used: Value = client
        .post(format!("{path}/use"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(used["useCount"], 1);
    assert_eq!(used["parameters"], snippet["parameters"]);
    client
        .delete(path)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let session: Value = client
        .get(format!("{base}/api/sessions?connectionId={}", conn.id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(session["supported"], false);

    let exact: Value = post(
        "data/search",
        &json!({"connectionId":conn.id,"mode":"EQUALS","keyword":"thr","rowsPerTable":1}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(exact["matchedTables"], 0);
    let hits: Value = post(
        "data/search",
        &json!({"connectionId":conn.id,"keyword":"thr","rowsPerTable":1}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(hits["tables"][0]["columns"][0]["sample"], "three", "{hits}");
    let snapshots = format!("{base}/api/schema-snapshots");
    let capture = || client.post(format!("{snapshots}/capture?connectionId={}", conn.id));
    let baseline: Value = capture()
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let first_id = baseline["snapshot"]["id"].as_i64().unwrap();
    let repeated: Value = capture()
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(repeated["changed"], false);
    let ddl = json!({"connectionId":conn.id,"sql":"CREATE TABLE other (id INTEGER PRIMARY KEY, note TEXT)"});
    post("sql/execute", &ddl)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let captured: Value = capture()
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let second_id = captured["snapshot"]["id"].as_i64().unwrap();
    assert_ne!(first_id, second_id);
    let drift: Value = client
        .get(format!(
            "{snapshots}/{first_id}/drift?targetSnapshotId={second_id}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(drift["summary"]["onlyInSource"], 1, "{drift}");
    let target: Value = post(
        "schema-snapshots/targets",
        &json!({"connectionId":conn.id,"enabled":true,"cron":"0 * * * *"}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    client
        .delete(format!("{snapshots}/targets/{}", target["id"]))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut comparison = json!({"sourceConnectionId":conn.id,"sourceTable":"orders",
        "targetConnectionId":conn.id,"targetTable":"other","keyColumns":["id"]});
    let diff: Value = post("schema-diff/data", &comparison)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(diff["summary"]["onlyInSource"], 3);
    let transfer: Value = post("data/transfer", &comparison)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(transfer["rowsTransferred"], 3);
    let synced: Value = post("schema-diff/data", &comparison)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(synced["summary"]["identical"], 3);
    comparison["keyColumns"] = json!(["note"]);
    assert_eq!(
        post("schema-diff/data", &comparison)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let rel_url = format!("{base}/api/metadata/{}/table-relations", conn.id);
    let rel = json!({"leftTable":"orders","leftColumn":"id","rightTable":"other","rightColumn":"id","status":"CONFIRMED"});
    let decided: Value = client
        .put(&rel_url)
        .json(&rel)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(decided["decided"].as_array().unwrap().len(), 1);
    let removed: Value = client
        .delete(&rel_url)
        .json(&rel)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(removed["decided"], json!([]));

    let config_url = format!("{base}/api/mcp/config");
    let config: Value = client
        .get(&config_url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut update = json!({"allowedOrigins":["https://example.test"],"limits":config["limits"]});
    let saved: Value = client
        .put(&config_url)
        .json(&update)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["allowedOrigins"], update["allowedOrigins"]);
    update["limits"]["maxQueryRows"] = json!(-1);
    assert_eq!(
        client
            .put(&config_url)
            .json(&update)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let new_agent = json!({"agentId":"test-contract","grants":[{"connectionId":conn.id,"accessLevel":"READ_ONLY"}]});
    let created: Value = post("mcp/agents", &new_agent)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let agent = created["agent"]["id"].as_i64().unwrap();
    let first = created["credential"].as_str().unwrap();
    assert!(store.verify_mcp_agent_key(first).unwrap().is_some());
    let rotated: Value = client
        .post(format!("{base}/api/mcp/agents/{agent}/rotate-key"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(store.verify_mcp_agent_key(first).unwrap().is_none());
    let key = rotated["credential"].as_str().unwrap();
    assert!(store.verify_mcp_agent_key(key).unwrap().is_some());
    client
        .delete(format!("{base}/api/mcp/agents/{agent}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(store.verify_mcp_agent_key(key).unwrap().is_none());
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn backup_history_remote_materialization_and_restore() {
    init_tls();
    let (home, dir) = temp_home("remote-backup-contract");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("isolated-test")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let connection = |name: &str| {
        store
            .create_connection(&ConnectionRequest {
                name: name.into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, name),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap()
            .id
    };
    let src = connection("source");
    let dest = connection("target");
    services.engine.sql.execute_script(&zql_engine::SqlScriptRequest{
        connection_id:src,script:"CREATE TABLE samples (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO samples VALUES (1, 'hello');".into(),..Default::default()
    }).await.unwrap();
    let server = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = server.base_url();
    let client = Client::new();
    let post = |path: &str, v: &Value| client.post(format!("{base}/api/{path}")).json(v);
    let profile = json!({"name":"local-store","type":"LOCAL","host":"local","enabled":true,"basePath":dir.join("simulated-storage"),"nfsGroups":[1,2]});
    post("storage-profiles/test", &profile)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(store.list_storage_profiles().unwrap().is_empty());
    let saved: Value = post("storage-profiles", &profile)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["type"], "LOCAL");
    let mut spec = json!({"connectionId":src,"name":"daily","scope":"TABLES","tableNames":["samples"],"enabled":false,"backupMethod":"SQL","storageProfileId":saved["id"]});
    let task: Value = post("backups", &spec)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = task["id"].as_i64().unwrap();
    let url = format!("{base}/api/backups/{id}");
    spec["name"] = json!("new-backup");
    client
        .put(&url)
        .json(&spec)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    spec["toolPath"] = json!("/invalid");
    assert_eq!(
        client.put(&url).json(&spec).send().await.unwrap().status(),
        400
    );
    let run = client.post(format!("{url}/run")).send().await.unwrap();
    assert_eq!(run.status(), 202);
    let execution = run.json::<Value>().await.unwrap();
    let hid = execution["execution"]["id"].as_i64().unwrap();
    let history = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let row = store.get_backup_history(hid).unwrap();
            if row.status != "RUNNING" {
                break row;
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(history.status, "SUCCESS", "{history:?}");
    assert_eq!(history.upload_status.as_deref(), Some("UPLOADED"));
    assert!(history.file_path.is_none());
    let page: Value = client
        .get(format!("{url}/history?pageSize=1"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["items"][0]["id"], hid);
    assert_eq!(page["hasMore"], false);
    let verified: Value = client
        .post(format!("{url}/history/{hid}/verify"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(verified["valid"], true);
    let sql = client
        .get(format!("{url}/download"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(sql.contains("hello"));
    let mut plan = json!({"source":{"kind":"HISTORY","id":hid},"targetConnectionId":dest,
        "sourceDbType":"SQLITE","fileFormat":"SQL","conflictMode":"SAFE"});
    let pre: Value = post("restores/preflight", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    plan["planToken"] = pre["planToken"].clone();
    let result: Value = post("restores", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let result=await_restore(&client,base,&result).await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    let data: Value = post(
        "data/table/query",
        &json!({"connectionId":dest,"tableName":"samples"}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(data["rows"][0]["note"], "hello");
    assert!(
        !std::fs::read_dir(store.home().backups_dir())
            .unwrap()
            .any(|f| f
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".download-"))
    );
    std::fs::write(history.remote_path.unwrap(), "tampered").unwrap();
    assert_eq!(
        post("restores/preflight", &plan)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    server.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn admin_policy_group_token_and_disabled_user() {
    init_tls();
    let (home, dir) = temp_home("policy");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(zql_store::CryptoService::new("auth-test")))
            .unwrap(),
    );
    let admin = store
        .create_local_user("rootadmin", "Admin", "AdminPass#2026", "ADMIN")
        .unwrap();
    let conn = store
        .create_connection(&ConnectionRequest {
            name: "policy".into(),
            db_type: DbType::Sqlite,
            jdbc_url: temp_sqlite_url(&dir, "data"),
            username: String::new(),
            password: None,
            environment: Environment::Dev,
            readonly: false,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();
    let other = store.clone_connection(conn.id, Some("other")).unwrap();
    let handle = ZqlServer::start_with_config(
        AppServices::from_store(store.clone()),
        ephemeral_loopback(),
        ZqlServerConfig {
            mode: ServerMode::Web,
            auth_mode: AuthMode::Local,
            write_cli_endpoint: false,
        },
    )
    .await
    .unwrap();
    let base = handle.base_url();
    async fn login(base: &str, name: &str, pass: &str) -> Client {
        let response = Client::new()
            .post(format!("{base}/api/auth/login"))
            .json(&json!({"username":name,"password":pass}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "cookie",
            response.headers()["set-cookie"]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .parse()
                .unwrap(),
        );
        let payload = response.json::<Value>().await.unwrap();
        headers.insert(
            "x-csrf-token",
            payload["csrfToken"].as_str().unwrap().parse().unwrap(),
        );
        Client::builder().default_headers(headers).build().unwrap()
    }
    let root = login(base, "rootadmin", "AdminPass#2026").await;
    let users = format!("{base}/api/admin/users");
    assert_eq!(
        root.delete(format!("{users}/{}", admin.id))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let mut spec = json!({"username":"employee","displayName":"Employee","role":"OPERATOR","enabled":true,"password":"ExamplePass#123"});
    let user = root
        .post(&users)
        .json(&spec)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let uid = user["id"].as_i64().unwrap();
    let op = login(base, "employee", "ExamplePass#123").await;
    let group_url = format!("{base}/api/admin/access/groups");
    let group: Value = root
        .post(&group_url)
        .json(&json!({"name":"Analysts","memberUserIds":[uid]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let policy_url = format!("{base}/api/admin/access/connections/{}", conn.id);
    let mut policy = json!({"accessMode":"RESTRICTED","grants":[{"granteeType":"GROUP","granteeId":group["id"],"permissions":["QUERY","VIEW_METADATA"]}]});
    root.put(&policy_url)
        .json(&policy)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    policy["grants"][0]["granteeId"] = json!(-1);
    assert_eq!(
        root.put(&policy_url)
            .json(&policy)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let rights: Value = op
        .get(format!(
            "{base}/api/access/me?connectionIds={},{}",
            conn.id, other.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        rights[conn.id.to_string()],
        json!(["VIEW_METADATA", "QUERY"])
    );
    let sql = format!("{base}/api/sql/execute");
    assert_eq!(
        op.post(&sql)
            .json(&json!({"connectionId":conn.id,"sql":"CREATE TABLE secret(id INT)"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let tokens = format!("{base}/api/auth/tokens");
    let mut token = json!({"name":"selected","connectionScope":"SELECTED","connectionIds":[],"expiresInDays":1});
    assert_eq!(
        op.post(&tokens).json(&token).send().await.unwrap().status(),
        400
    );
    token["connectionIds"] = json!([conn.id, other.id]);
    let created: Value = op
        .post(&tokens)
        .json(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["tokenInfo"]["id"].as_str().unwrap();
    let key = created["token"].as_str().unwrap();
    let request = |cid| {
        Client::new()
            .get(format!("{base}/api/metadata/{cid}"))
            .bearer_auth(key)
    };
    assert_eq!(request(other.id).send().await.unwrap().status(), 200);
    op.put(format!("{tokens}/{id}/connections"))
        .json(&json!({"connectionScope":"SELECTED","connectionIds":[conn.id]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(request(other.id).send().await.unwrap().status(), 403);
    assert_eq!(request(conn.id).send().await.unwrap().status(), 200);
    root.delete(format!("{group_url}/{}", group["id"]))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(request(conn.id).send().await.unwrap().status(), 403);
    spec["enabled"] = json!(false);
    spec["password"] = Value::Null;
    root.put(format!("{users}/{uid}"))
        .json(&spec)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(request(conn.id).send().await.unwrap().status(), 401);
    assert_eq!(
        op.get(format!("{base}/api/connections"))
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn schema_ddl_round_trip_and_guardrails() {
    init_tls();
    let (home, dir) = temp_home("schema-ddl");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-schema-ddl")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "contract-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "contract"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url();
    let client = Client::new();
    let post = |path: &str, body: &Value| client.post(format!("{base}/api/{path}")).json(body);
    let api = format!("metadata/{}", conn.id);
    let ddl = |path: &str, body: &Value| post(&format!("{api}/{path}"), body);
    let get = |path: &str| client.get(format!("{base}/api/{api}/{path}"));
    let mut create = json!({"operation":"CREATE","tableName":"products","columns":[{"name":"id","type":"INTEGER","nullable":false}],"primaryKeys":["id"]});
    let preview: Value = ddl("tables/lifecycle/preview", &create)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(preview["sql"][0].as_str().unwrap().contains("CREATE TABLE"));
    assert_eq!(
        ddl("tables/lifecycle/execute", &create)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    create["confirmation"] = json!("products");
    let mut bad = create.clone();
    bad["columns"][0]["type"] = json!("INTEGER); DROP TABLE products; --");
    assert_eq!(
        ddl("tables/lifecycle/execute", &bad)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    ddl("tables/lifecycle/execute", &create)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let detail = "objects/detail?objectName=products";
    let old: Value = get(detail)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let change = json!({"tableName":"products","confirmation":"products","structureVersion":old["structureVersion"],"columns":[{"name":"id","type":"INTEGER","originalName":"id","nullable":false},{"name":"title","type":"VARCHAR","size":80,"nullable":true}],"primaryKeys":["id"]});
    for action in ["preview", "execute"] {
        let r = ddl(&format!("objects/design/{action}"), &change)
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{:?}", r.text().await);
    }
    assert_eq!(
        ddl("objects/design/execute", &change)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    let new: Value = get(detail)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(new["columns"].as_array().unwrap().len(), 2);
    let mut missing = change.clone();
    missing["structureVersion"] = new["structureVersion"].clone();
    missing["columns"].as_array_mut().unwrap().pop();
    assert_eq!(
        ddl("objects/design/execute", &missing)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    let mut view = json!({"operation":"CREATE","kind":"VIEW","objectName":"v_products","confirmation":"v_products","source":"CREATE VIEW v_products AS SELECT id FROM products; DROP TABLE products"});
    assert_eq!(
        ddl("schema-objects/lifecycle/execute", &view)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    view["source"] = json!("CREATE VIEW v_products AS SELECT id FROM products");
    ddl("schema-objects/lifecycle/execute", &view)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let views: Value = get("schema-objects?kind=VIEW")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let key = views["items"][0]["objectKey"].as_str().unwrap();
    let v: Value = get(&format!("schema-objects/detail?objectKey={key}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["object"]["name"], "v_products");
    let candidates: Value = get("schema-export/candidates?keyword=products")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        candidates["objects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "products")
    );
    let export: Value = ddl(
        "schema-export",
        &json!({"objects":[{"kind":"TABLE","name":"products"}]}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    assert!(export["script"].as_str().unwrap().contains("products"));
    let drop_view = json!({"operation":"DROP","kind":"VIEW","objectName":"v_products","objectKey":key,"schemaName":v["object"]["schemaName"],"confirmation":"main.v_products","structureVersion":v["structureVersion"]});
    ddl("schema-objects/lifecycle/execute", &drop_view)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut drop = json!({"operation":"DROP","tableName":"products","confirmation":"products","structureVersion":old["structureVersion"]});
    assert_eq!(
        ddl("tables/lifecycle/execute", &drop)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    drop["structureVersion"] = new["structureVersion"].clone();
    ddl("tables/lifecycle/execute", &drop)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn sql_upload_import_start_once_and_command_log() {
    init_tls();
    let (home, dir) = temp_home("sql-upload");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-sql-upload")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "contract-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "contract"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();
    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url();
    let client = Client::new();
    let url = format!("{base}/api/sql-file-executions");
    let upload = |path: &str, name: &str, body: Vec<u8>| {
        client
            .post(format!(
                "{url}/{path}?connectionId={}&fileName={name}&tableName=items",
                conn.id
            ))
            .header("content-type", "application/octet-stream")
            .body(body)
    };
    let submit = |id: i64| client.post(format!("{url}/{id}/start")).json(&json!({}));
    let workbook = zql_core::xlsx::write_xlsx(
        "items",
        &[zql_core::ResultColumn {
            key: "id".into(),
            label: "id".into(),
            type_name: None,
            nullable: false,
            source_table: None,
            source_column: None,
            editable: false,
        }],
        &[vec![zql_core::CellValue::Int(3)]],
    )
    .unwrap();
    for (path, name, body) in [
        (
            "uploads",
            "items.sql",
            b"CREATE TABLE items(id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1);".to_vec(),
        ),
        ("csv-imports", "items.csv", b"id\n2\n".to_vec()),
        ("xlsx-imports", "items.xlsx", workbook),
    ] {
        let rec: Value = upload(path, name, body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(rec.get("filePath").is_none());
        assert_eq!(rec["status"], "READY");
        let id = rec["id"].as_i64().unwrap();
        let (a, b) = tokio::join!(submit(id).send(), submit(id).send());
        let mut statuses = [a.unwrap().status().as_u16(), b.unwrap().status().as_u16()];
        statuses.sort();
        assert_eq!(statuses, [202, 409]);
        let mut done = false;
        for _ in 0..100 {
            let r: Value = client
                .get(format!("{url}/{id}/command-log?limit=1"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if r["job"]["status"] != "RUNNING" {
                assert_eq!(r["job"]["status"], "SUCCESS", "{r}");
                assert_eq!(r["entries"].as_array().unwrap().len(), 1);
                assert_eq!(r["hasMore"], path == "uploads");
                assert_eq!(r["command"]["logCount"], rec["statementTotal"]);
                done = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(done);
    }
    let list: Value = client
        .get(format!("{url}?page=0&pageSize=2"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert_eq!(list["hasMore"], true);
    let rec: Value = upload("uploads", "check.sql", b"SELECT * FROM items".to_vec())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = rec["id"].as_i64().unwrap();
    let file = store.get_sql_file_execution(id).unwrap();
    std::fs::write(&file.file_path, "DELETE FROM items").unwrap();
    assert_eq!(submit(id).send().await.unwrap().status(), 400);
    let cancelled: Value = client
        .post(format!("{url}/{id}/cancel"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancelled["status"], "CANCELLED");
    assert_eq!(submit(id).send().await.unwrap().status(), 409);
    let rows: Value = client
        .post(format!("{base}/api/sql/execute"))
        .json(&json!({"connectionId":conn.id,"sql":"SELECT id FROM items ORDER BY id"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rows["rows"].as_array().unwrap().len(), 3, "{rows}");
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

async fn await_restore(client: &Client, base: &str, job: &Value) -> Value {
    assert_eq!(job["status"], "RUNNING");
    let id = job["id"].as_i64().unwrap();
    for _ in 0..200 {
        let current: Value = client
            .get(format!("{base}/api/restores/{id}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        if current["status"] != "RUNNING" {
            return current;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("恢复超时 {id}");
}

#[tokio::test]
async fn cancel_running_restore_and_check_history() {
    init_tls();
    let (home, dir) = temp_home("restore-cancel");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-restore-cancel")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "contract-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "contract"),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            },
            "setup",
        )
        .unwrap();
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url();
    let client = Client::new();
    let post = |path: &str, body: &Value| client.post(format!("{base}/api/{path}")).json(body);
    let script = format!(
        "CREATE TABLE imports(id INTEGER);\n{}",
        "INSERT INTO imports VALUES (1);\n".repeat(3000)
    );
    let upload: Value = client
        .post(format!(
            "{base}/api/restores/uploads?filename=restore.sql&fileFormat=SQL&sourceDbType=SQLITE"
        ))
        .header("content-type", "application/octet-stream")
        .body(script)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut plan = json!({"source":{"kind":"UPLOAD","id":upload["id"]},"targetConnectionId":conn.id,"conflictMode":"SAFE","sourceDbType":"SQLITE","fileFormat":"SQL"});
    let pre: Value = post("restores/preflight", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    plan["planToken"] = pre["planToken"].clone();
    let pending: Value = post("restores", &plan)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = pending["id"].as_i64().unwrap();
    let cancel: Value = post(&format!("restores/{id}/cancel"), &json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel["cancelRequested"], true);
    let job = await_restore(&client, base, &pending).await;
    assert_eq!(job["status"], "CANCELLED", "{job}");
    let page: Value = client
        .get(format!("{base}/api/restores?page=0&pageSize=1"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["page"], 0);
    assert_eq!(page["items"][0]["id"], id);
    assert_eq!(page["items"][0]["status"], "CANCELLED");
    assert!(page["items"][0].get("sourceFilePath").is_none());
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn audit_alert_signature_matches_received_body() {
    init_tls();
    let (home, dir) = temp_home("audit-alert");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("audit-test-key")),
        )
        .unwrap(),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let router = axum::Router::new().route(
        "/hook",
        axum::routing::post(
            move |headers: axum::http::HeaderMap, body: axum::body::Bytes| {
                let tx = tx.clone();
                async move {
                    tx.send((headers, body)).await.unwrap();
                }
            },
        ),
    );
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    store.configure_alerts(
        true,
        zql_store::AuditWebhookConfig {
            url: format!("http://{addr}/hook"),
            hmac_secret: Some("local-signing-test".into()),
            ..Default::default()
        },
    );
    let handle = ZqlServer::start(AppServices::from_store(store), ephemeral_loopback())
        .await
        .unwrap();
    let client = Client::new();
    let base = format!("{}/api/audit/alerts", handle.base_url());
    let status: Value = client
        .get(format!("{base}/status"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["signed"], true);
    assert_eq!(status["enabled"], true);
    assert!(!status.to_string().contains("local-signing-test"));
    assert!(!status.to_string().contains("/hook"));
    for _ in 0..2 {
        client
            .post(format!("{base}/test"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let (headers, body) = tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let sig = zql_store::AuditWebhookService::sign_payload("local-signing-test", &body);
    assert_eq!(headers["x-mydatadev-signature-256"], sig);
    assert_eq!(headers["x-zql-signature"], sig);
    let event: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(event["action"], "AUDIT_ALERT_TEST");
    assert_eq!(event["type"], "mydatadev.audit");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv())
            .await
            .is_err()
    );
    server.abort();
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

// 由原版 ConfigArchiveCrypto.seal 生成，内容限合成的内存 SQLite 配置。
#[tokio::test]
async fn archive_java_fixture_roundtrip_skip_rename_and_authentication() {
    init_tls();
    let (home, dir) = temp_home("archive");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("archive-fixture-key")),
        )
        .unwrap(),
    );
    let handle = ZqlServer::start(AppServices::from_store(store.clone()), ephemeral_loopback())
        .await
        .unwrap();
    let client = Client::new();
    let base = format!("{}/api/admin/connections/archive", handle.base_url());
    let pass = "test-passphrase-12345";
    let import = |v: &Value, mode: &str| {
        client
            .post(format!("{base}/import"))
            .json(&json!({"archive":v,"passphrase":pass,"onConflict":mode}))
    };
    let source: Value =
        serde_json::from_str(include_str!("fixtures/mydatadev-archive.json")).unwrap();
    let imported: Value = import(&source, "SKIP")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imported["imported"], 1);
    let original = store.get_connection_by_name("java-db").unwrap().unwrap();
    assert_eq!(
        store
            .get_connection_secrets(original.id)
            .unwrap()
            .password
            .as_deref(),
        Some("fixture-only")
    );
    store
        .create_mcp_agent(
            "archive-agent",
            false,
            false,
            &[(original.id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();
    let exported: Value = client
        .post(format!("{base}/export"))
        .json(&json!({"passphrase":pass,"connectionIds":[original.id],"includeMcp":true}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(exported["format"], source["format"]);
    assert!(!exported.to_string().contains("fixture-only"));
    let skipped: Value = import(&exported, "SKIP")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(skipped["skipped"], 1);
    store.delete_mcp_agent("archive-agent").unwrap();
    let renamed: Value = import(&exported, "RENAME")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renamed["renamed"], 1);
    assert_eq!(renamed["importedNames"][0], "java-db（导入）");
    let second = store
        .get_connection_by_name("java-db（导入）")
        .unwrap()
        .unwrap();
    let grants = store.get_mcp_agent("archive-agent").unwrap().connections;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].connection_id, second.id);
    let mut damaged = exported.clone();
    damaged["iv"] = source["iv"].clone();
    assert_eq!(
        import(&damaged, "RENAME").send().await.unwrap().status(),
        400
    );
    assert_eq!(store.list_connections().unwrap().len(), 2);
    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn migration_plan_package_and_storage_round_trip() {
    init_tls();
    let (home, dir) = temp_home("migration-contract");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("isolated-test")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());
    let connection = |name: &str| {
        store
            .create_connection(&ConnectionRequest {
                name: name.into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, name),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap()
            .id
    };
    let src = connection("source");
    let dest = connection("target");
    services.engine.sql.execute_script(&zql_engine::SqlScriptRequest{
        connection_id:src,script:"CREATE TABLE samples (id INTEGER PRIMARY KEY, note TEXT); INSERT INTO samples VALUES (1, 'hello');".into(),..Default::default()
    }).await.unwrap();
    let server = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = server.base_url();
    let client = Client::new();
    let post = |path: &str, v: &Value| client.post(format!("{base}/api/{path}")).json(v);
    let profile = json!({"name":"local-store","type":"LOCAL","host":"local","enabled":true,"basePath":dir.join("simulated-storage"),"nfsGroups":[1,2]});
    post("storage-profiles/test", &profile)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(store.list_storage_profiles().unwrap().is_empty());
    let saved: Value = post("storage-profiles", &profile)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["type"], "LOCAL");
    let root = format!("{base}/api/migrations");
    let get = |path: &str| client.get(format!("{root}/{path}"));
    let direct = connection("direct");
    let mut artifact_id = 0i64;
    for mode in ["EXPORT_ARTIFACT", "IMPORT_ARTIFACT", "ONLINE_DIRECT"] {
        let mut assess = json!({"mode":mode,"options":{"selectedTables":["samples"],"conflictMode":"FAIL","verifyLevel":"L1","includeIndexes":true}});
        match mode {
            "EXPORT_ARTIFACT" => assess["sourceConnectionId"] = json!(src),
            "IMPORT_ARTIFACT" => {
                assess["sourceArtifactId"] = json!(artifact_id);
                assess["targetConnectionId"] = json!(dest);
            }
            _ => {
                assess["sourceConnectionId"] = json!(src);
                assess["targetConnectionId"] = json!(direct);
            }
        }
        let response = post("migrations/assess", &assess).send().await.unwrap();
        assert!(
            response.status().is_success(),
            "{}",
            response.text().await.unwrap()
        );
        let plan: Value = response.json().await.unwrap();
        assert_eq!(plan["summary"]["tableCount"], 1, "{plan}");
        let token = plan["planToken"].as_str().unwrap();
        let details: Value = get(&format!("plans/{token}/tables/samples"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(details["columnCount"], 2);
        let ddl = get(&format!("plans/{token}/ddl"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(
            ddl.contains("CREATE TABLE") && ddl.contains("samples"),
            "{ddl}"
        );
        let mut changed = json!({"planToken":token,"options":{"conflictMode":"RECREATE"}});
        assert_eq!(
            post("migrations/jobs", &changed)
                .send()
                .await
                .unwrap()
                .status(),
            409
        );
        changed["options"] = assess["options"].clone();
        let start = post("migrations/jobs", &changed).send().await.unwrap();
        assert_eq!(start.status(), 202, "{}", start.text().await.unwrap());
        let started: Value = start.json().await.unwrap();
        let job_id = started["id"].as_i64().unwrap();
        assert_eq!(started["status"], "RUNNING");
        assert_eq!(
            post("migrations/jobs", &changed)
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        let mut detail = Value::Null;
        for _ in 0..200 {
            detail = get(&format!("jobs/{job_id}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if detail["job"]["status"] != "RUNNING" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(detail["job"]["status"], "COMPLETED", "{detail}");
        assert_eq!(detail["items"][0]["migratedRows"], 1, "{detail}");
        if mode == "EXPORT_ARTIFACT" {
            let item = &detail["outputArtifact"];
            assert!(item.get("filePath").is_none());
            let id = item["id"].as_i64().unwrap();
            let bytes = get(&format!("artifacts/{id}/download"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .bytes()
                .await
                .unwrap();
            let upload = |body: Vec<u8>| {
                client
                    .post(format!("{root}/artifacts/upload?filename=copy.zqlpkg"))
                    .header("content-type", "application/octet-stream")
                    .body(body)
            };
            let invalid = upload(b"invalid".to_vec()).send().await.unwrap();
            assert!(
                invalid.status().is_client_error(),
                "{:?}",
                invalid.text().await
            );
            let copy: Value = upload(bytes.to_vec())
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(copy["checksumSha256"], item["checksumSha256"]);
            artifact_id = copy["id"].as_i64().unwrap();
            let storage = dir.join("simulated-storage");
            std::fs::create_dir_all(&storage).unwrap();
            let path = storage.join("remote.zqlpkg");
            std::fs::write(&path, &bytes).unwrap();
            let remote: Value = post(
                "migrations/artifacts/from-storage",
                &json!({"storageProfileId":saved["id"],"remotePath":"remote.zqlpkg"}),
            )
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
            assert_eq!(remote["checksumSha256"], item["checksumSha256"]);
            let remote_id = remote["id"].as_i64().unwrap();
            let reg = services.ops.migration.get_artifact(remote_id).unwrap();
            std::fs::write(reg.file_path, "corrupt").unwrap();
            assert_eq!(
                get(&format!("artifacts/{remote_id}/download"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
            assert_eq!(
                client
                    .delete(format!("{root}/artifacts/{remote_id}"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                204
            );
            assert!(path.exists());
            assert_eq!(
                get(&format!("artifacts/{remote_id}"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                404
            );
        }
    }
    for id in [dest, direct] {
        let rows: Value = post(
            "sql/execute",
            &json!({"connectionId":id,"sql":"SELECT note FROM samples"}),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
        assert!(rows["rows"].to_string().contains("hello"), "{rows}");
    }
    let jobs: Value = get("jobs?page=0&pageSize=2")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(jobs["hasMore"], true);

    services.engine.sql.execute_script(&zql_engine::SqlScriptRequest{
        connection_id:src,script:"WITH RECURSIVE n(x) AS (SELECT 2 UNION ALL SELECT x+1 FROM n WHERE x<30000) INSERT INTO samples SELECT x,'wait' FROM n".into(),..Default::default()
    }).await.unwrap();
    let plan: Value = post(
        "migrations/assess",
        &json!({"mode":"EXPORT_ARTIFACT","sourceConnectionId":src}),
    )
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .json()
    .await
    .unwrap();
    let started: Value = post("migrations/jobs", &json!({"planToken":plan["planToken"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = started["id"].as_i64().unwrap();
    let cancel: Value = post(&format!("migrations/jobs/{id}/cancel"), &json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel["cancelRequested"], true);
    for _ in 0..200 {
        if services.ops.migration.get_job(id).unwrap().status != "RUNNING" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let cancelled = services.ops.migration.get_job(id).unwrap();
    assert_eq!(cancelled.status, "CANCELLED");
    assert!(cancelled.output_artifact_id.is_none());
    server.shutdown().await;
    let _ = std::fs::remove_dir_all(dir);
}
