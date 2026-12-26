use reqwest::Client;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;
use zql_core::{ConnectionPermission, ConnectionRequest, DbType, Environment, McpAccessLevel};
use zql_ops::{AppServices, OperationKind};
use zql_server::{AuthMode, CliEndpointFile, ServerMode, ZqlServer, ZqlServerConfig};
use zql_store::{AppHome, Store};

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

async fn mcp_initialize(client: &Client, url: &str, api_key: &str) -> String {
    let resp = mcp_call(
        client,
        url,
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

async fn login_session(
    client: &Client,
    base: &str,
    username: &str,
    password: &str,
) -> (String, String) {
    let resp = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({"username": username, "password": password}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "login failed for {username}");
    let cookie = resp
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let body: Value = resp.json().await.unwrap();
    let csrf = body["csrfToken"].as_str().unwrap().to_string();
    (cookie, csrf)
}

#[tokio::test]
async fn lifecycle_writes_and_removes_cli_endpoint_file() {
    init_tls();
    let (home, dir) = temp_home("lifecycle");
    let store = Arc::new(
        Store::open_with_crypto(
            home.clone(),
            Arc::new(zql_store::CryptoService::new("test-master-key-lifecycle")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store);

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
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
    assert!(
        !ep_path.exists(),
        "cli-endpoint.json must be removed on shutdown"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn mcp_all_20_tools_auth_origin_access_levels_and_null_preservation() {
    init_tls();
    let (home, dir) = temp_home("mcp");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-mcp")),
        )
        .unwrap(),
    );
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
                driver_mode: zql_core::DriverMode::Auto,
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
                driver_mode: zql_core::DriverMode::Auto,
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
    store
        .add_mcp_allowed_origin("https://claude.local")
        .unwrap();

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
    let names: HashSet<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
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
        structured
            .as_object()
            .unwrap()
            .contains_key("truncationReason"),
        "Null field truncationReason must be preserved in MCP JSON"
    );
    assert_eq!(structured["truncationReason"], Value::Null);
    let text_json: Value =
        serde_json::from_str(q_body["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert!(
        text_json
            .as_object()
            .unwrap()
            .contains_key("truncationReason")
    );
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
    let err_txt = denied_write["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        err_txt.starts_with("[CONNECTION_ACCESS_DENIED]"),
        "got: {err_txt}"
    );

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
    let full_sid = mcp_initialize(&client, &url, &full_agent.api_key).await;
    let unscoped: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        Some(&full_sid),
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
        Some(&full_sid),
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
        Some(&full_sid),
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
    let task_id = script_sub["result"]["structuredContent"]["taskId"]
        .as_i64()
        .unwrap();

    let script_stat: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        Some(&full_sid),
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
    assert_eq!(
        script_stat["result"]["structuredContent"]["status"],
        "SUCCESS"
    );
    assert_eq!(
        script_stat["result"]["structuredContent"]["statementDone"],
        2
    );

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
        Some(&full_sid),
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
    let new_cid = created_conn["result"]["structuredContent"]["connectionId"]
        .as_i64()
        .unwrap();

    let del_wrong: Value = mcp_call(
        &client,
        &url,
        &full_agent.api_key,
        Some(&full_sid),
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
        Some(&full_sid),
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
    assert_eq!(
        desc["result"]["structuredContent"]["columns"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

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
    assert_eq!(exp["result"]["structuredContent"]["truncated"], false);
    assert!(
        exp["result"]["structuredContent"]["rowLimit"]
            .as_u64()
            .unwrap()
            > 1
    );
    let clipped: Value = mcp_call(
        &client,
        &url,
        &ro_agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc":"2.0", "id":"limited-export", "method":"tools/call",
            "params":{"name":"db_export_query","arguments":{
                "connectionId":dev_conn.id, "query":"SELECT id FROM users ORDER BY id",
                "format":"csv", "maxRows":1
            }}
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let data = &clipped["result"]["structuredContent"];
    assert_eq!(data["rowCount"], 1);
    assert_eq!(data["rowLimit"], 1);
    assert_eq!(data["truncated"], true);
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
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-aux")),
        )
        .unwrap(),
    );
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
                driver_mode: zql_core::DriverMode::Auto,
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

    let aux_sid = mcp_initialize(&client, &base, &agent.api_key).await;

    // Test remaining MCP tools: list_connections, list_namespaces, search_objects, get_object_ddl,
    // browse_table, explain, list_schema_objects, get_schema_object, test_connection, update_connection
    for (id, name, arguments) in [
        (1, "db_list_connections", json!({})),
        (2, "db_list_namespaces", json!({ "connectionId": conn.id })),
        (
            3,
            "db_search_objects",
            json!({ "connectionId": conn.id, "keyword": "item" }),
        ),
        (
            4,
            "db_get_object_ddl",
            json!({ "connectionId": conn.id, "objectName": "items" }),
        ),
        (
            5,
            "db_browse_table",
            json!({ "connectionId": conn.id, "tableName": "items", "pageSize": 1 }),
        ),
        (
            6,
            "db_explain",
            json!({ "connectionId": conn.id, "query": "SELECT * FROM items" }),
        ),
        (
            7,
            "db_list_schema_objects",
            json!({ "connectionId": conn.id, "kind": "VIEW" }),
        ),
        (
            8,
            "db_get_schema_object",
            json!({ "connectionId": conn.id, "objectKey": "VIEW:main:v_items" }),
        ),
        (
            9,
            "db_list_script_tasks",
            json!({ "connectionId": conn.id }),
        ),
        (10, "db_test_connection", json!({ "connectionId": conn.id })),
        (
            11,
            "db_update_connection",
            json!({ "connectionId": conn.id, "description": "updated via mcp" }),
        ),
    ] {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&aux_sid),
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
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-rest")),
        )
        .unwrap(),
    );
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
                driver_mode: zql_core::DriverMode::Auto,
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
                driver_mode: zql_core::DriverMode::Auto,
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
    let r = client
        .get(format!("{base}/api/connections"))
        .send()
        .await
        .unwrap();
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
    assert!(
        meta["objects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["name"] == "orders")
    );

    let ddl: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/ddl?objectName=orders",
            conn1.id
        ))
        .header("Authorization", &auth_hdr)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        ddl["ddl"]
            .as_str()
            .unwrap()
            .to_ascii_uppercase()
            .contains("CREATE TABLE")
    );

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
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-sec-reg")),
        )
        .unwrap(),
    );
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
                driver_mode: zql_core::DriverMode::Auto,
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
                driver_mode: zql_core::DriverMode::Auto,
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
        .create_mcp_agent(
            "agent-b",
            false,
            false,
            &[(conn1.id, McpAccessLevel::DataWrite)],
        )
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
        assert_eq!(
            resp.status(),
            403,
            "PAT should be blocked on conn2 tx/{suffix}"
        );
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
    assert_eq!(
        tx1_exec["results"][0]["result"]["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(tx1_exec["results"][0]["result"]["hasMore"], true);
    let _ = client
        .post(format!("{base}/api/sql/transactions/{tx1_id}/rollback"))
        .header("Authorization", &pat_hdr)
        .send()
        .await
        .unwrap();

    // Fix #4: db_update_connection promoting dev -> prod requires productionConfirmation AND preserves tags
    let agent_a_sid = mcp_initialize(&client, &base, &agent_a.api_key).await;
    let agent_b_sid = mcp_initialize(&client, &base, &agent_b.api_key).await;
    let promote_missing_confirm: Value = mcp_call(
        &client,
        &base,
        &agent_a.api_key,
        Some(&agent_a_sid),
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
        Some(&agent_a_sid),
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
        Some(&agent_a_sid),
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
    let a_task_id = a_script["result"]["structuredContent"]["taskId"]
        .as_i64()
        .unwrap();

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
        Some(&agent_a_sid),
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
    let a_task2_id = a_script2["result"]["structuredContent"]["taskId"]
        .as_i64()
        .unwrap();
    assert!(a_task_id > 0 && a_task2_id > 0);

    let b_cancel_a: Value = mcp_call(
        &client,
        &base,
        &agent_b.api_key,
        Some(&agent_b_sid),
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

    for path in [
        "audit",
        "audit/export",
        "audit/chain",
        "audit/alerts/status",
        "mcp/config",
    ] {
        let response = client
            .get(format!("{base}/api/{path}"))
            .header("Cookie", &op_cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 403, "{path}");
    }
    store
        .set_connection_access_policy(conn1.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    let path = format!("{base}/api/metadata/{}", conn1.id);
    assert_eq!(
        client
            .get(&path)
            .header("Cookie", &op_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(&path)
            .header("Authorization", &pat_hdr)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let restricted = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &op_cookie)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(
        !restricted
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == conn1.id)
    );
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
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-no-dup")),
        )
        .unwrap(),
    );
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
                driver_mode: zql_core::DriverMode::Auto,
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

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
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
    assert!(
        parsed_meta
            .objects
            .iter()
            .any(|o| o.name == "widgets" && o.r#type == "TABLE")
    );

    let rejected = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": conn.id, "transactionMode":"SCRIPT", "endOfFileAction":"ROLLBACK",
            "sql":"INSERT INTO widgets VALUES(1, 'unexpected'); COMMIT;"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(rejected.status(), 400);
    let bad: Value = rejected.json().await.unwrap();
    assert_eq!(bad["code"], "TRANSACTION_STATEMENT_UNSUPPORTED");

    for (sql, status, outcome, count) in [
        (
            "INSERT INTO widgets VALUES(1,'ok');",
            "SUCCESS",
            "ROLLED_BACK",
            1,
        ),
        (
            "INSERT INTO widgets VALUES(1,'ok'); INSERT OR ROLLBACK INTO widgets VALUES(1,'dup'); INSERT INTO widgets VALUES(2,'after');",
            "FAILED",
            "ROLLBACK_FAILED",
            0,
        ),
    ] {
        let task: Value = client
            .post(format!("{base}/api/sql-file-executions/scripts"))
            .json(&json!({
                "connectionId": conn.id, "transactionMode":"SCRIPT", "endOfFileAction":"ROLLBACK",
                "sql":sql, "onError":"CONTINUE"
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let url = format!("{base}/api/sql-file-executions/{}", task["id"]);
        let done = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let record: Value = client
                    .get(&url)
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .await
                    .unwrap();
                if record["status"] != "RUNNING" {
                    break record;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(done["status"], status);
        assert_eq!(done["transaction"]["outcome"], outcome);
        assert_eq!(done["transaction"]["rollbackCount"], count);
        let result: Value = client
            .post(format!("{base}/api/sql/query"))
            .json(&json!({"connectionId": conn.id, "sql":"SELECT COUNT(*) FROM widgets"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(result["rows"][0][0], 0);
    }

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
        task_json
            .as_object()
            .unwrap()
            .get("statementDone")
            .is_none(),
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
                driver_mode: zql_core::DriverMode::Auto,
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
    let file = post("sql/export", &export)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(file.headers()["x-export-truncated"], "true");
    assert!(file.text().await.unwrap().contains('2'));
    post("sql/execute", &sql)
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
                driver_mode: zql_core::DriverMode::Auto,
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
    let result = await_restore(&client, base, &result).await;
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
            driver_mode: zql_core::DriverMode::Auto,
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
    let tokens = format!("{base}/api/tokens");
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
    let id = created["token"]["id"].as_str().unwrap();
    let key = created["plaintext"].as_str().unwrap();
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
                driver_mode: zql_core::DriverMode::Auto,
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
                driver_mode: zql_core::DriverMode::Auto,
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
            remarks: None,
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
                driver_mode: zql_core::DriverMode::Auto,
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
    store.configure_alerts_allow_private(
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
    assert_eq!(headers["x-zql-signature"], sig);
    let event: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(event["action"], "AUDIT_ALERT_TEST");
    assert_eq!(event["type"], "zql.audit");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv())
            .await
            .is_err()
    );
    server.abort();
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
                driver_mode: zql_core::DriverMode::Auto,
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

#[tokio::test]
async fn bug03_readonly_background_script_blocks_unknown_statements_over_http_and_mcp() {
    init_tls();
    let (home, dir) = temp_home("bug03-readonly-script");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-bug03")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let sqlite_url = temp_sqlite_url(&dir, "ro_sqlite");
    let rw_seed = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "seed-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: sqlite_url.clone(),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: rw_seed.id,
            script: "CREATE TABLE items (id INT PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'a');".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let mut ro_sqlite_req = ConnectionRequest {
        name: "ro-sqlite".into(),
        db_type: DbType::Sqlite,
        jdbc_url: sqlite_url,
        username: String::new(),
        password: None,
        environment: Environment::Dev,
        readonly: true,
        driver_mode: zql_core::DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: None,
    };
    let ro_sqlite = services
        .engine
        .create_connection(&ro_sqlite_req, "setup")
        .unwrap();

    // Readonly PostgreSQL profile (never dialed because pre-flight ExecutionGuard rejects first)
    let mut ro_pg_req = ConnectionRequest {
        name: "ro-pg".into(),
        db_type: DbType::PostgreSql,
        jdbc_url: "jdbc:postgresql://127.0.0.1:59999/never_dialed".into(),
        username: "ro".into(),
        password: None,
        environment: Environment::Dev,
        readonly: true,
        driver_mode: zql_core::DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: None,
    };
    let ro_pg = services
        .engine
        .create_connection(&ro_pg_req, "setup")
        .unwrap();

    // UI-17: store layer must reject granting Full/DataWrite to a readonly connection
    let ro_grant_err = store
        .create_mcp_agent(
            "agent-ro-rejected",
            false,
            false,
            &[
                (ro_sqlite.id, McpAccessLevel::Full),
                (ro_pg.id, McpAccessLevel::Full),
            ],
        )
        .unwrap_err();
    assert_eq!(ro_grant_err.status, 400);
    assert_eq!(ro_grant_err.code, zql_core::ErrorCode::BadRequest);

    // Defense-in-depth scenario: agent was granted Full before connections were toggled to readonly
    ro_sqlite_req.readonly = false;
    ro_pg_req.readonly = false;
    store
        .update_connection(ro_sqlite.id, &ro_sqlite_req)
        .unwrap();
    store.update_connection(ro_pg.id, &ro_pg_req).unwrap();

    let full_agent = store
        .create_mcp_agent(
            "agent-ro-test",
            false,
            false,
            &[
                (ro_sqlite.id, McpAccessLevel::Full),
                (ro_pg.id, McpAccessLevel::Full),
            ],
        )
        .unwrap();

    ro_sqlite_req.readonly = true;
    ro_pg_req.readonly = true;
    store
        .update_connection(ro_sqlite.id, &ro_sqlite_req)
        .unwrap();
    store.update_connection(ro_pg.id, &ro_pg_req).unwrap();

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();
    let sid = mcp_initialize(&client, &base, &full_agent.api_key).await;

    // HTTP background scripts must reject Unknown statements on readonly connections
    for (conn_id, sql, label) in [
        (
            ro_pg.id,
            "DO $$ BEGIN DELETE FROM items; END $$;",
            "PG DO block",
        ),
        (ro_pg.id, "CALL cleanup_items();", "PG CALL"),
        (
            ro_pg.id,
            "SELECT * FROM items FOR UPDATE;",
            "PG SELECT FOR UPDATE",
        ),
        (ro_sqlite.id, "PRAGMA user_version = 42;", "SQLite PRAGMA"),
    ] {
        let http_resp = client
            .post(format!("{base}/api/sql-file-executions/scripts"))
            .json(&json!({
                "connectionId": conn_id,
                "sql": sql
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(
            http_resp.status(),
            403,
            "HTTP script must reject {label} on readonly connection"
        );
        let err_json: Value = http_resp.json().await.unwrap();
        assert_eq!(err_json["code"], "READONLY_CONNECTION", "label={label}");

        // MCP db_execute_script must also reject with [READONLY_CONNECTION]
        let mcp_resp: Value = mcp_call(
            &client,
            &base,
            &full_agent.api_key,
            Some(&sid),
            None,
            json!({
                "jsonrpc": "2.0",
                "id": label,
                "method": "tools/call",
                "params": {
                    "name": "db_execute_script",
                    "arguments": {
                        "connectionId": conn_id,
                        "script": sql,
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
        assert_eq!(
            mcp_resp["result"]["isError"], true,
            "MCP db_execute_script must reject {label} on readonly connection"
        );
        let msg = mcp_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            msg.starts_with("[READONLY_CONNECTION]"),
            "MCP expected [READONLY_CONNECTION] for {label}, got: {msg}"
        );
    }

    // Pure SELECT script on readonly SQLite connection still succeeds (202 Accepted)
    let ro_ok = client
        .post(format!("{base}/api/sql-file-executions/scripts"))
        .json(&json!({
            "connectionId": ro_sqlite.id,
            "sql": "SELECT id, name FROM items;"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ro_ok.status(), 202);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug04_local_auth_enforces_rbac_viewer_and_restricted_connections() {
    init_tls();
    let (home, dir) = temp_home("bug04-rbac");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-bug04")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let open_conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "open-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "open"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();

    let restricted_conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "restricted-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "restricted"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();

    for cid in [open_conn.id, restricted_conn.id] {
        services
            .engine
            .sql
            .execute_script(&zql_engine::SqlScriptRequest {
                connection_id: cid,
                script: "CREATE TABLE records (id INT PRIMARY KEY, val TEXT); INSERT INTO records VALUES (1, 'init');".into(),
                ..Default::default()
            })
            .await
            .unwrap();
    }

    let admin = store
        .create_local_user("rbac_admin", "Admin", "AdminPass#2026", "ADMIN")
        .unwrap();
    let viewer = store
        .create_local_user("rbac_viewer", "Viewer", "ViewerPass#2026", "VIEWER")
        .unwrap();
    let op_ungranted = store
        .create_local_user("rbac_op_none", "OpNone", "OperPass#2026", "OPERATOR")
        .unwrap();
    let op_granted = store
        .create_local_user("rbac_op_grant", "OpGrant", "OperPass#2026", "OPERATOR")
        .unwrap();

    // Mark restricted_conn as RESTRICTED owned by admin; grant op_granted Query + DataWrite only
    store
        .set_connection_access_policy(restricted_conn.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    store
        .grant_connection_permission(
            restricted_conn.id,
            "USER",
            op_granted.id,
            ConnectionPermission::Query,
        )
        .unwrap();
    store
        .grant_connection_permission(
            restricted_conn.id,
            "USER",
            op_granted.id,
            ConnectionPermission::DataWrite,
        )
        .unwrap();
    let _ = op_ungranted;

    let viewer_pat = store
        .create_access_token(viewer.id, "viewer-pat", "ALL", &[], None)
        .unwrap();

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
    let base = handle.base_url().to_string();
    let client = Client::new();

    let (admin_cookie, admin_csrf) =
        login_session(&client, &base, "rbac_admin", "AdminPass#2026").await;
    let (viewer_cookie, viewer_csrf) =
        login_session(&client, &base, "rbac_viewer", "ViewerPass#2026").await;
    let (op_none_cookie, op_none_csrf) =
        login_session(&client, &base, "rbac_op_none", "OperPass#2026").await;
    let (op_grant_cookie, op_grant_csrf) =
        login_session(&client, &base, "rbac_op_grant", "OperPass#2026").await;

    // 1. GET /api/connections filters out RESTRICTED connections for unauthorized users
    let viewer_conns: Value = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(viewer_conns.as_array().unwrap().len(), 1);
    assert_eq!(viewer_conns[0]["id"], open_conn.id);

    let op_none_conns: Value = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &op_none_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(op_none_conns.as_array().unwrap().len(), 1);
    assert_eq!(op_none_conns[0]["id"], open_conn.id);

    let op_grant_conns: Value = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &op_grant_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(op_grant_conns.as_array().unwrap().len(), 2);

    let admin_conns: Value = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(admin_conns.as_array().unwrap().len(), 2);

    // 2. VIEWER on OPEN connection: read/metadata succeed, write/DDL/tx/export/backup return 403
    let v_query = client
        .post(format!("{base}/api/sql/query"))
        .header("Cookie", &viewer_cookie)
        .header("X-CSRF-Token", &viewer_csrf)
        .json(&json!({"connectionId": open_conn.id, "sql": "SELECT id, val FROM records"}))
        .send()
        .await
        .unwrap();
    assert_eq!(v_query.status(), 200);

    let v_meta = client
        .get(format!("{base}/api/metadata/{}", open_conn.id))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(v_meta.status(), 200);

    let v_select_exec = client
        .post(format!("{base}/api/sql/execute"))
        .header("Cookie", &viewer_cookie)
        .header("X-CSRF-Token", &viewer_csrf)
        .json(&json!({"connectionId": open_conn.id, "sql": "SELECT 1"}))
        .send()
        .await
        .unwrap();
    assert_eq!(v_select_exec.status(), 200);

    for (path, body, label) in [
        (
            "/api/sql/execute",
            json!({"connectionId": open_conn.id, "sql": "INSERT INTO records VALUES (2, 'bad')"}),
            "VIEWER INSERT",
        ),
        (
            "/api/sql/execute",
            json!({"connectionId": open_conn.id, "sql": "CREATE TABLE illegal_tbl (id INT)"}),
            "VIEWER CREATE TABLE",
        ),
        (
            "/api/sql/execute",
            json!({"connectionId": open_conn.id, "sql": "PRAGMA user_version = 7"}),
            "VIEWER PRAGMA",
        ),
        (
            "/api/sql/execute-script",
            json!({"connectionId": open_conn.id, "sql": "SELECT 1; DELETE FROM records WHERE id = 1;"}),
            "VIEWER execute-script DML",
        ),
        (
            "/api/sql-file-executions/scripts",
            json!({"connectionId": open_conn.id, "sql": "INSERT INTO records VALUES (9, 'bg');"}),
            "VIEWER bg script DML",
        ),
        (
            "/api/sql/transactions",
            json!({"connectionId": open_conn.id}),
            "VIEWER begin tx",
        ),
        (
            "/api/sql/export",
            json!({"connectionId": open_conn.id, "sql": "SELECT * FROM records", "format": "csv"}),
            "VIEWER sql export",
        ),
        (
            "/api/data/table/export",
            json!({"query": {"connectionId": open_conn.id, "tableName": "records"}, "format": "csv"}),
            "VIEWER table export",
        ),
    ] {
        let resp = client
            .post(format!("{base}{path}"))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "{label} must be 403");
        let err: Value = resp.json().await.unwrap();
        assert_eq!(err["code"], "CONNECTION_ACCESS_DENIED", "{label}");
    }

    let v_backup_list = client
        .get(format!("{base}/api/backups?connectionId={}", open_conn.id))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(v_backup_list.status(), 403);

    // VIEWER's PAT is ALSO bound by VIEWER RBAC (cannot write) AND blocked from admin/token endpoints
    let viewer_pat_hdr = format!("Bearer {}", viewer_pat.plaintext);
    let v_pat_write = client
        .post(format!("{base}/api/sql/execute"))
        .header("Authorization", &viewer_pat_hdr)
        .json(&json!({"connectionId": open_conn.id, "sql": "CREATE TABLE pat_bad (id INT)"}))
        .send()
        .await
        .unwrap();
    assert_eq!(v_pat_write.status(), 403);
    assert_eq!(
        client
            .get(format!("{base}/api/tokens"))
            .header("Authorization", &viewer_pat_hdr)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 3. Unauthorized VIEWER & OPERATOR on RESTRICTED connection: ALL endpoints return 403 CONNECTION_ACCESS_DENIED
    for (cookie, csrf, who) in [
        (&viewer_cookie, &viewer_csrf, "viewer"),
        (&op_none_cookie, &op_none_csrf, "ungranted-operator"),
    ] {
        for path in [
            format!("/api/connections/{}", restricted_conn.id),
            format!("/api/connections/{}/server-info", restricted_conn.id),
            format!("/api/connections/{}/capabilities", restricted_conn.id),
            format!("/api/metadata/{}", restricted_conn.id),
            format!("/api/metadata/{}/namespaces", restricted_conn.id),
            format!("/api/metadata/{}/objects", restricted_conn.id),
            format!(
                "/api/metadata/{}/objects/ddl?objectName=records",
                restricted_conn.id
            ),
            format!("/api/schema-snapshots?connectionId={}", restricted_conn.id),
        ] {
            let r = client
                .get(format!("{base}{path}"))
                .header("Cookie", cookie)
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), 403, "{who} GET {path} must be 403");
            let e: Value = r.json().await.unwrap();
            assert_eq!(e["code"], "CONNECTION_ACCESS_DENIED");
        }
        let r_query = client
            .post(format!("{base}/api/sql/query"))
            .header("Cookie", cookie)
            .header("X-CSRF-Token", csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "SELECT 1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(r_query.status(), 403, "{who} query restricted must be 403");
        let r_test = client
            .post(format!(
                "{base}/api/connections/{}/test",
                restricted_conn.id
            ))
            .header("Cookie", cookie)
            .header("X-CSRF-Token", csrf)
            .send()
            .await
            .unwrap();
        assert_eq!(r_test.status(), 403, "{who} test restricted must be 403");
    }

    // 4. Granted OPERATOR (Query + DataWrite on RESTRICTED): SELECT & INSERT succeed, CREATE TABLE & export denied
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .header("Cookie", &op_grant_cookie)
            .header("X-CSRF-Token", &op_grant_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "SELECT * FROM records"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .post(format!("{base}/api/sql/execute"))
            .header("Cookie", &op_grant_cookie)
            .header("X-CSRF-Token", &op_grant_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "INSERT INTO records VALUES (2, 'ok')"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .post(format!("{base}/api/sql/execute"))
            .header("Cookie", &op_grant_cookie)
            .header("X-CSRF-Token", &op_grant_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "CREATE TABLE denied_ddl (id INT)"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/sql/export"))
            .header("Cookie", &op_grant_cookie)
            .header("X-CSRF-Token", &op_grant_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "SELECT * FROM records", "format": "csv"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 5. ADMIN on RESTRICTED connection: DDL, query, and export all succeed
    assert_eq!(
        client
            .post(format!("{base}/api/sql/execute"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "CREATE TABLE admin_tbl (id INT)"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .post(format!("{base}/api/sql/export"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({"connectionId": restricted_conn.id, "sql": "SELECT * FROM records", "format": "csv"}))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug21_mcp_requires_session_header_on_all_non_initialize_requests() {
    init_tls();
    let (home, dir) = temp_home("bug21-mcp-session");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-bug21")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "sess-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "sess"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();

    let agent = store
        .create_mcp_agent(
            "agent-sess",
            false,
            false,
            &[(conn.id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // Omitting Mcp-Session-Id on ping, tools/list, tools/call, notifications/*, DELETE -> 404 SESSION_REQUIRED
    for body in [
        json!({"jsonrpc":"2.0","id":1,"method":"ping"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({
            "jsonrpc":"2.0",
            "id":3,
            "method":"tools/call",
            "params":{"name":"db_list_connections","arguments":{}}
        }),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}),
    ] {
        let resp = mcp_call(&client, &base, &agent.api_key, None, None, body.clone()).await;
        assert_eq!(
            resp.status(),
            404,
            "missing session must return 404 for {body}"
        );
        let err: Value = resp.json().await.unwrap();
        assert_eq!(err["code"], "SESSION_REQUIRED");
    }

    let del_no_sid = client
        .delete(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", agent.api_key))
        .send()
        .await
        .unwrap();
    assert_eq!(del_no_sid.status(), 404);
    let del_err: Value = del_no_sid.json().await.unwrap();
    assert_eq!(del_err["code"], "SESSION_REQUIRED");

    // Initialize -> valid session allows ping, notifications/initialized, tools/list, tools/call, notifications/cancelled, DELETE
    let sid = mcp_initialize(&client, &base, &agent.api_key).await;

    assert_eq!(
        mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        )
        .await
        .status(),
        202
    );
    assert_eq!(
        mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({"jsonrpc":"2.0","id":10,"method":"ping"}),
        )
        .await
        .status(),
        200
    );
    assert_eq!(
        mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({"jsonrpc":"2.0","id":11,"method":"tools/list"}),
        )
        .await
        .status(),
        200
    );
    let call_resp = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        None,
        json!({
            "jsonrpc":"2.0",
            "id":12,
            "method":"tools/call",
            "params":{"name":"db_list_connections","arguments":{}}
        }),
    )
    .await;
    assert_eq!(call_resp.status(), 200);
    let call_json: Value = call_resp.json().await.unwrap();
    assert_eq!(call_json["result"]["isError"], false);

    assert_eq!(
        mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            None,
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":12}}),
        )
        .await
        .status(),
        202
    );
    assert_eq!(
        client
            .delete(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {}", agent.api_key))
            .header("Mcp-Session-Id", &sid)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn bug22_csrf_active_ops_filtering_and_scoped_sql_cancel() {
    init_tls();
    let (home, dir) = temp_home("bug22-sec");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-bug22")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let conn1 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "c1-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "c1"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();
    let conn2 = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "c2-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "c2"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();

    for cid in [conn1.id, conn2.id] {
        services
            .engine
            .sql
            .execute_script(&zql_engine::SqlScriptRequest {
                connection_id: cid,
                script: "CREATE TABLE t (id INT PRIMARY KEY);".into(),
                ..Default::default()
            })
            .await
            .unwrap();
    }

    let admin = store
        .create_local_user("b22_admin", "Admin", "AdminPass#2026", "ADMIN")
        .unwrap();
    let pat_c1_only = store
        .create_access_token(admin.id, "pat-c1-only", "SELECTED", &[conn1.id], None)
        .unwrap();
    let pat_c2_only = store
        .create_access_token(admin.id, "pat-c2-only", "SELECTED", &[conn2.id], None)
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

    // 1. CSRF required on POST /api/schema-snapshots and POST /api/auth/logout
    let (cookie, csrf) = login_session(&client, &base, "b22_admin", "AdminPass#2026").await;

    let snap_no_csrf = client
        .post(format!("{base}/api/schema-snapshots"))
        .header("Cookie", &cookie)
        .json(&json!({"connectionId": conn1.id, "schemaName": "main", "label": "no-csrf"}))
        .send()
        .await
        .unwrap();
    assert_eq!(snap_no_csrf.status(), 403);

    let snap_with_csrf = client
        .post(format!("{base}/api/schema-snapshots"))
        .header("Cookie", &cookie)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({"connectionId": conn1.id, "schemaName": "main", "label": "with-csrf"}))
        .send()
        .await
        .unwrap();
    assert_eq!(snap_with_csrf.status(), 200);

    let logout_no_csrf = client
        .post(format!("{base}/api/auth/logout"))
        .header("Cookie", &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(logout_no_csrf.status(), 403);

    let logout_with_csrf = client
        .post(format!("{base}/api/auth/logout"))
        .header("Cookie", &cookie)
        .header("X-CSRF-Token", &csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(logout_with_csrf.status(), 200);

    // 2. Active operations REST + SSE filter out unauthorized connection tasks
    let op1 = services
        .ops
        .coordinator
        .register_guarded(
            "op-c1",
            OperationKind::Backup,
            Some(conn1.id),
            "c1 task",
            10,
        )
        .await
        .unwrap();
    let op2 = services
        .ops
        .coordinator
        .register_guarded(
            "op-c2",
            OperationKind::Backup,
            Some(conn2.id),
            "c2 task",
            10,
        )
        .await
        .unwrap();

    let pat1_hdr = format!("Bearer {}", pat_c1_only.plaintext);
    let pat2_hdr = format!("Bearer {}", pat_c2_only.plaintext);

    let active_for_pat1: Value = client
        .get(format!("{base}/api/restores/operations/active"))
        .header("Authorization", &pat1_hdr)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(active_for_pat1["total"], 1);
    assert_eq!(active_for_pat1["items"][0]["connectionId"], conn1.id);

    // SSE stream initial frame must also filter to conn1 only
    let mut sse_resp = client
        .get(format!("{base}/api/restores/operations/stream"))
        .header("Authorization", &pat1_hdr)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), 200);
    let first_chunk = tokio::time::timeout(std::time::Duration::from_secs(3), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(
        first_text.contains("op-c1"),
        "SSE must include allowed op-c1: {first_text}"
    );
    assert!(
        !first_text.contains("op-c2"),
        "SSE must NOT leak forbidden op-c2: {first_text}"
    );
    drop(sse_resp);
    op1.finish();
    op2.finish();

    // 3. POST /api/sql/cancel denies scoped PAT cancelling another connection's execution OR unknown execution
    let cancel_unknown = client
        .post(format!("{base}/api/sql/cancel"))
        .header("Authorization", &pat1_hdr)
        .json(&json!({"executionId": "unknown-exec-id"}))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_unknown.status(), 403);

    // Start a slow query on conn2 via pat_c2_only with a known execution_id
    let exec_id = format!("slow-c2-{}", Uuid::new_v4());
    let slow_client = client.clone();
    let slow_base = base.clone();
    let slow_pat2 = pat2_hdr.clone();
    let slow_exec_id = exec_id.clone();
    let slow_task = tokio::spawn(async move {
        slow_client
            .post(format!("{slow_base}/api/sql/query"))
            .header("Authorization", &slow_pat2)
            .json(&json!({
                "connectionId": conn2.id,
                "executionId": slow_exec_id,
                "sql": "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM cnt WHERE x < 50000000) SELECT SUM(x) FROM cnt"
            }))
            .send()
            .await
    });

    // Wait briefly until conn2's slow query has borrowed a session and is actively running
    let mut active = false;
    for _ in 0..80 {
        let ov = services.engine.pool_overview().await;
        if ov
            .pools
            .iter()
            .any(|p| p.connection_id == conn2.id && p.active > 0)
        {
            active = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(active, "slow query on conn2 should become active");

    // pat_c1_only (scoped to conn1 ONLY) MUST be rejected with 403 when cancelling conn2's execution
    let cross_cancel = client
        .post(format!("{base}/api/sql/cancel"))
        .header("Authorization", &pat1_hdr)
        .json(&json!({"executionId": &exec_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_cancel.status(), 403);
    let cross_cancel_path = client
        .post(format!("{base}/api/sql/executions/{exec_id}/cancel"))
        .header("Authorization", &pat1_hdr)
        .send()
        .await
        .unwrap();
    assert_eq!(cross_cancel_path.status(), 403);
    // Execution on conn2 must still be running (not killed by pat_c1_only)
    assert!(!slow_task.is_finished());

    // Authorized pat_c2_only CAN cancel conn2's execution (200 ok: true)
    let auth_cancel = client
        .post(format!("{base}/api/sql/cancel"))
        .header("Authorization", &pat2_hdr)
        .json(&json!({"executionId": &exec_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(auth_cancel.status(), 200);
    let auth_cancel_body: Value = auth_cancel.json().await.unwrap();
    assert_eq!(auth_cancel_body["ok"], true);

    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), slow_task).await;

    // Once execution completes, execution_id ownership mapping is cleaned up (scoped PAT gets 403)
    let post_cleanup_cancel = client
        .post(format!("{base}/api/sql/cancel"))
        .header("Authorization", &pat2_hdr)
        .json(&json!({"executionId": &exec_id}))
        .send()
        .await
        .unwrap();
    assert_eq!(post_cleanup_cancel.status(), 403);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p3_export_sets_accurate_x_export_truncated_header() {
    init_tls();
    let (home, dir) = temp_home("p3-export-trunc");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("test-master-key-p3-exp")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store);

    let conn = services
        .engine
        .create_connection(
            &ConnectionRequest {
                name: "exp-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: temp_sqlite_url(&dir, "exp"),
                username: String::new(),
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
            },
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn.id,
            script: "CREATE TABLE nums (id INT PRIMARY KEY, label TEXT);\n\
                     INSERT INTO nums VALUES (1,'a'),(2,'b'),(3,'c'),(4,'d'),(5,'e');"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // SQL export: 5 rows with maxRows=3 -> truncated=true
    let r_trunc = client
        .post(format!("{base}/api/sql/export"))
        .json(&json!({
            "connectionId": conn.id,
            "sql": "SELECT id, label FROM nums ORDER BY id",
            "format": "csv",
            "maxRows": 3
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_trunc.status(), 200);
    assert_eq!(
        r_trunc
            .headers()
            .get("x-export-truncated")
            .unwrap()
            .to_str()
            .unwrap(),
        "true"
    );

    // SQL export: 5 rows with maxRows=5 (exact match, no 6th row) -> truncated=false
    let r_exact = client
        .post(format!("{base}/api/sql/export"))
        .json(&json!({
            "connectionId": conn.id,
            "sql": "SELECT id, label FROM nums ORDER BY id",
            "format": "csv",
            "maxRows": 5
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_exact.status(), 200);
    assert_eq!(
        r_exact
            .headers()
            .get("x-export-truncated")
            .unwrap()
            .to_str()
            .unwrap(),
        "false"
    );

    // SQL export: 5 rows with maxRows=10 -> truncated=false
    let r_under = client
        .post(format!("{base}/api/sql/export"))
        .json(&json!({
            "connectionId": conn.id,
            "sql": "SELECT id, label FROM nums ORDER BY id",
            "format": "json",
            "maxRows": 10
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_under.status(), 200);
    assert_eq!(
        r_under
            .headers()
            .get("x-export-truncated")
            .unwrap()
            .to_str()
            .unwrap(),
        "false"
    );

    // Table export: 5 rows with maxRows=2 -> truncated=true; maxRows=5 -> truncated=false
    let t_trunc = client
        .post(format!("{base}/api/data/table/export"))
        .json(&json!({
            "query": { "connectionId": conn.id, "tableName": "nums" },
            "format": "csv",
            "maxRows": 2
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(t_trunc.status(), 200);
    assert_eq!(
        t_trunc
            .headers()
            .get("x-export-truncated")
            .unwrap()
            .to_str()
            .unwrap(),
        "true"
    );

    let t_exact = client
        .post(format!("{base}/api/data/table/export"))
        .json(&json!({
            "query": { "connectionId": conn.id, "tableName": "nums" },
            "format": "csv",
            "maxRows": 5
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(t_exact.status(), 200);
    assert_eq!(
        t_exact
            .headers()
            .get("x-export-truncated")
            .unwrap()
            .to_str()
            .unwrap(),
        "false"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn system_drivers_overview_and_connection_driver_mode_roundtrip() {
    init_tls();
    let (home, dir) = temp_home("drivers");
    let store = Arc::new(
        Store::open_with_crypto(
            home,
            Arc::new(zql_store::CryptoService::new("drivers-test-key")),
        )
        .unwrap(),
    );
    let services = AppServices::from_store(store);

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    let info: Value = client
        .get(format!("{base}/api/system/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(info["driverRuntime"].is_object());

    let drivers: Value = client
        .get(format!("{base}/api/system/drivers"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let jars = drivers["installedJdbcJars"].as_array().unwrap().len();
    assert_eq!(
        info["driverRuntime"],
        json!({
            "jdbcAgentReady": drivers["jdbcAgentReady"].as_bool().unwrap(),
            "installedJdbcJars": jars,
            "installedExternalAgents": drivers["installedExternalAgents"].as_array().unwrap().len(),
        })
    );

    client
        .post(format!("{base}/api/system/drivers/import"))
        .json(&json!({
            "dbType": "h2",
            "fileName": "h2-test.jar",
            "contentBase64": "UEsDBGgy"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let updated: Value = client
        .get(format!("{base}/api/system/info"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated["driverRuntime"]["installedJdbcJars"], jars + 1);

    let entries = drivers["entries"].as_array().unwrap();
    assert_eq!(entries.len(), DbType::ALL.len());
    assert!(
        entries.iter().any(|e| e["dbType"] == "postgresql"
            && e["tier"] == "native"
            && e["status"] == "ready")
    );
    assert!(
        entries
            .iter()
            .any(|e| e["dbType"] == "oracle" && e["tier"] == "sidecar-native")
    );
    assert!(
        entries
            .iter()
            .any(|e| e["dbType"] == "dm" && e["tier"] == "jdbc-agent")
    );

    let created: Value = client
        .post(format!("{base}/api/connections"))
        .json(&json!({
            "name": "mssql-compat",
            "dbType": "sqlserver",
            "jdbcUrl": "jdbc:sqlserver://localhost:1433;databaseName=legacy",
            "username": "sa",
            "password": "pw",
            "environment": "dev",
            "readonly": false,
            "driverMode": "jdbc-agent"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(created["driverMode"], "jdbc-agent");
    let conn_id = created["id"].as_i64().unwrap();

    let fetched: Value = client
        .get(format!("{base}/api/connections/{conn_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(fetched["driverMode"], "jdbc-agent");

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn contiguous_query_pages_and_partial_script_exit_codes() {
    init_tls();
    let (home, dir) = temp_home("cli-pages");
    let store = Store::open_with_crypto(
        home,
        Arc::new(zql_store::CryptoService::new("test-only-pages")),
    )
    .unwrap();
    let services = AppServices::from_store(Arc::new(store));
    let conn = services
        .store
        .create_connection(&ConnectionRequest {
            name: "pages".into(),
            db_type: DbType::Sqlite,
            jdbc_url: temp_sqlite_url(&dir, "pages"),
            username: String::new(),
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
    services.engine.sql.execute(&zql_engine::SqlExecuteRequest {
        connection_id: conn.id,
        sql: "CREATE TABLE nums AS WITH RECURSIVE s(id) AS (SELECT 1 UNION ALL SELECT id+1 FROM s WHERE id<10001) SELECT id FROM s".into(),
        ..Default::default()
    }, false).await.unwrap();
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url();
    let client = Client::new();
    let query = "SELECT id FROM nums ORDER BY id";
    for (size, effective) in [(None, 200), (Some(17), 17), (Some(10001), 10000)] {
        for page in 0..=1 {
            let result: Value = client
                .post(format!("{base}/api/sql/query"))
                .json(&json!({"connectionId":conn.id,"sql":query,"page":page,"pageSize":size}))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            let rows = result["rows"].as_array().unwrap();
            assert_eq!(rows.first().unwrap()[0], page * effective + 1);
            assert_eq!(rows.last().unwrap()[0], ((page + 1) * effective).min(10001));
            assert_eq!(result["offset"], page * effective);
        }
    }

    // 可选的跨进程回归。显式指定本轮构建的可执行文件，避免调用系统安装的其他版本。
    if let Some(binary) = std::env::var_os("ZQL_TEST_CLI_BIN") {
        let cli = |args: &[&str]| {
            let mut command = tokio::process::Command::new(&binary);
            command
                .env_remove("ZQL_TOKEN")
                .env("HOME", &dir)
                .env("ZQL_HOME", &dir)
                .args(["--server", base, "--format", "json"])
                .args(args);
            async move {
                tokio::time::timeout(
                    std::time::Duration::from_secs(15),
                    command.kill_on_drop(true).output(),
                )
                .await
                .unwrap()
                .unwrap()
            }
        };
        for (page, first) in [("0", 1), ("1", 201)] {
            let out = cli(&["sql", "query", "pages", "-c", query, "--page", page]).await;
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let data: Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(data["rows"][0][0], first);
            assert_eq!(data["rows"][199][0], first + 199);
        }
        let out = cli(&[
            "sql",
            "script",
            "submit",
            "pages",
            "-c",
            "SELECT 1; SELECT * FROM missing; SELECT 2;",
            "--on-error",
            "continue",
            "--wait",
            "--poll-interval-ms",
            "100",
        ])
        .await;
        assert_eq!(
            out.status.code(),
            Some(1),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let task: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(task["status"], "PARTIAL_SUCCESS");
        assert_eq!(task["failedCount"], 1);
        let status = cli(&["sql", "script", "status", &task["id"].to_string(), "--wait"]).await;
        assert_eq!(status.status.code(), Some(1));
        let second: Value = serde_json::from_slice(&status.stdout).unwrap();
        assert_eq!(second, task);
    }
    handle.shutdown().await;
    std::fs::remove_dir_all(dir).unwrap();
}
