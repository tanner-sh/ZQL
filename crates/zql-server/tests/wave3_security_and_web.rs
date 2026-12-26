use reqwest::Client;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;
use zql_core::{ConnectionPermission, ConnectionRequest, DbType, Environment, McpAccessLevel};
use zql_ops::{AppServices, OperationKind};
use zql_server::{
    AuthMode, LoginRateLimiter, ServerMode, TrustedProxies, ZqlServer, ZqlServerConfig,
    ZqlServerOptions, bootstrap_initial_admin,
};
use zql_store::{AppHome, CryptoService, Store};

#[allow(deprecated)]
fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn temp_home(prefix: &str) -> (AppHome, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-w3-{prefix}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    (AppHome::new(dir.clone()), dir)
}

fn temp_sqlite_url(dir: &std::path::Path, name: &str) -> String {
    format!(
        "jdbc:sqlite:{}",
        dir.join(format!("{name}.sqlite")).display()
    )
}

fn ephemeral_loopback() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
}

fn sqlite_conn_req(name: &str, url: String, env: Environment, readonly: bool) -> ConnectionRequest {
    ConnectionRequest {
        name: name.into(),
        db_type: DbType::Sqlite,
        jdbc_url: url,
        username: String::new(),
        password: None,
        environment: env,
        readonly,
        driver_mode: zql_core::DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: None,
    }
}

async fn login_with_headers(
    client: &Client,
    base: &str,
    username: &str,
    password: &str,
    extra_headers: &[(&str, &str)],
) -> reqwest::Response {
    let mut req = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({"username": username, "password": password}));
    for (k, v) in extra_headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap()
}

async fn login_session(
    client: &Client,
    base: &str,
    username: &str,
    password: &str,
) -> (String, String) {
    let resp = login_with_headers(client, base, username, password, &[]).await;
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

async fn mcp_call(
    client: &Client,
    base: &str,
    api_key: &str,
    session_id: Option<&str>,
    body: Value,
) -> reqwest::Response {
    let mut req = client
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {api_key}"))
        .header("User-Agent", "zql-test-mcp/1.0")
        .header("X-Request-ID", "req-mcp-audit-1")
        .json(&body);
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req.send().await.unwrap()
}

async fn mcp_init(client: &Client, base: &str, api_key: &str) -> String {
    let resp = mcp_call(
        client,
        base,
        api_key,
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

#[tokio::test]
async fn mcp_security_hardening_whitelist_autogrant_downgrade_isolation_and_protocol() {
    init_tls();
    let (home, dir) = temp_home("mcp-sec");
    let store = Arc::new(
        Store::open_with_crypto(home.clone(), Arc::new(CryptoService::new("w3-mcp-sec-key")))
            .unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let c_allowed = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "allowed-db",
                temp_sqlite_url(&dir, "allowed"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();
    let c_unauth = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "unauth-db",
                temp_sqlite_url(&dir, "unauth"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();
    let c_ro = services
        .engine
        .create_connection(
            &sqlite_conn_req("ro-db", temp_sqlite_url(&dir, "ro"), Environment::Dev, true),
            "setup",
        )
        .unwrap();
    let c_prod = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "prod-db",
                temp_sqlite_url(&dir, "prod"),
                Environment::Prod,
                false,
            ),
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: c_allowed.id,
            script:
                "CREATE TABLE t (id INTEGER PRIMARY KEY, val TEXT); INSERT INTO t VALUES (1, 'a');"
                    .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let agent1 = store
        .create_mcp_agent(
            "agent-one",
            true,
            true,
            &[
                (c_allowed.id, McpAccessLevel::Full),
                (c_ro.id, McpAccessLevel::ReadOnly),
                (c_prod.id, McpAccessLevel::Full),
            ],
        )
        .unwrap();
    let agent2 = store
        .create_mcp_agent(
            "agent-two",
            false,
            false,
            &[(c_allowed.id, McpAccessLevel::Full)],
        )
        .unwrap();

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    let sid1 = mcp_init(&client, &base, &agent1.api_key).await;
    let sid2 = mcp_init(&client, &base, &agent2.api_key).await;

    // 1. tools/list contains annotations + outputSchema for all 20 tools
    let list_body: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .json()
    .await
    .unwrap();
    let tools = list_body["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 20);
    for t in tools {
        assert!(t["annotations"]["readOnlyHint"].is_boolean(), "{t}");
        assert!(t["annotations"]["destructiveHint"].is_boolean(), "{t}");
        assert!(t["annotations"]["idempotentHint"].is_boolean(), "{t}");
        assert!(t["annotations"]["openWorldHint"].is_boolean(), "{t}");
        assert_eq!(t["outputSchema"]["type"], "object", "{t}");
    }

    // 2. GET /mcp SSE negotiation
    let bad_accept = client
        .get(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", agent1.api_key))
        .header("Mcp-Session-Id", &sid1)
        .header("Accept", "application/json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_accept.status(), 405);

    let mut sse_get = client
        .get(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", agent1.api_key))
        .header("Mcp-Session-Id", &sid1)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(sse_get.status(), 200);
    let chunk = tokio::time::timeout(Duration::from_secs(2), sse_get.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&chunk).contains("event: ready"));
    drop(sse_get);

    // 3. Unauthorized connection whitelist enforcement on test/update/delete
    for (tool, args) in [
        ("db_test_connection", json!({"connectionId": c_unauth.id})),
        (
            "db_update_connection",
            json!({"connectionId": c_unauth.id, "description": "hack"}),
        ),
        (
            "db_delete_connection",
            json!({"connectionId": c_unauth.id, "confirmName": "unauth-db"}),
        ),
    ] {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent1.api_key,
            Some(&sid1),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":args}}),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            resp["result"]["isError"], true,
            "{tool} must reject unauth conn"
        );
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[CONNECTION_ACCESS_DENIED]"),
            "{tool}: {resp}"
        );
    }

    // 4. db_create_connection blocks self-metadata DB URL & autoGrant only grants READ_ONLY
    let self_meta: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{
                "name":"db_create_connection",
                "arguments":{
                    "name":"evil-self",
                    "dbType":"sqlite",
                    "jdbcUrl": format!("jdbc:sqlite:{}", home.db_path().display())
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(self_meta["result"]["isError"], true);
    assert!(
        self_meta["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    let created_rw: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":4,"method":"tools/call",
            "params":{
                "name":"db_create_connection",
                "arguments":{
                    "name":"new-rw",
                    "dbType":"sqlite",
                    "jdbcUrl": temp_sqlite_url(&dir, "new_rw"),
                    "readonly": false,
                    "autoGrant": true
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(created_rw["result"]["isError"], false, "{created_rw}");
    let new_cid = created_rw["result"]["structuredContent"]["connectionId"]
        .as_i64()
        .unwrap();
    // Verify autoGrant granted READ_ONLY, NOT FULL
    let stored_agent1 = store.get_mcp_agent("agent-one").unwrap();
    let granted_level = stored_agent1
        .connections
        .iter()
        .find(|g| g.connection_id == new_cid)
        .map(|g| g.access_level);
    assert_eq!(granted_level, Some(McpAccessLevel::ReadOnly));

    // 5. db_update_connection forbids readonly/prod downgrade and requires password on URL/user change
    let ro_downgrade: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":5,"method":"tools/call",
            "params":{"name":"db_update_connection","arguments":{"connectionId":c_ro.id,"readonly":false}}
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(ro_downgrade["result"]["isError"], true);
    assert!(
        ro_downgrade["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    let prod_downgrade: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":6,"method":"tools/call",
            "params":{
                "name":"db_update_connection",
                "arguments":{"connectionId":c_prod.id,"environment":"dev","productionConfirmation":"prod-db"}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(prod_downgrade["result"]["isError"], true);
    assert!(
        prod_downgrade["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    let url_no_pw: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":7,"method":"tools/call",
            "params":{
                "name":"db_update_connection",
                "arguments":{"connectionId":c_allowed.id,"jdbcUrl": temp_sqlite_url(&dir, "other")}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(url_no_pw["result"]["isError"], true);
    assert!(
        url_no_pw["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[BAD_REQUEST]"),
        "{url_no_pw}"
    );

    // 6. db_execute_script accepts BATCH + returns explicit compilationErrors: null + agent ownership isolation
    let script_resp: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({
            "jsonrpc":"2.0","id":8,"method":"tools/call",
            "params":{
                "name":"db_execute_script",
                "arguments":{
                    "connectionId":c_allowed.id,
                    "script":"INSERT INTO t VALUES (2, 'b');",
                    "transactionMode":"BATCH",
                    "endOfFileAction":"COMMIT"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(script_resp["result"]["isError"], false, "{script_resp}");
    let sc = &script_resp["result"]["structuredContent"];
    assert!(sc.as_object().unwrap().contains_key("compilationErrors"));
    assert_eq!(sc["compilationErrors"], Value::Null);
    let task_id = sc["taskId"].as_i64().unwrap();

    // Wait for completion via owner agent1
    let stat1: Value = mcp_call(
        &client,
        &base,
        &agent1.api_key,
        Some(&sid1),
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"db_script_status","arguments":{"taskId":task_id,"waitSeconds":5}}}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(stat1["result"]["isError"], false);
    assert_eq!(stat1["result"]["structuredContent"]["status"], "SUCCESS");
    assert!(
        stat1["result"]["structuredContent"]
            .as_object()
            .unwrap()
            .contains_key("compilationErrors")
    );

    // Agent 2 CANNOT inspect agent 1's script task or see it in db_list_script_tasks
    let stat2: Value = mcp_call(
        &client,
        &base,
        &agent2.api_key,
        Some(&sid2),
        json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"db_script_status","arguments":{"taskId":task_id}}}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(stat2["result"]["isError"], true);
    assert!(
        stat2["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    let list2: Value = mcp_call(
        &client,
        &base,
        &agent2.api_key,
        Some(&sid2),
        json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"db_list_script_tasks","arguments":{"connectionId":c_allowed.id,"activeOnly":false}}}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(list2["result"]["structuredContent"]["total"], 0);

    // 7. MCP_TOOL_CALL audit logged with HTTP context (request_id, remote_address, user_agent)
    let audits = store
        .query_audit_logs(&zql_store::AuditLogQuery {
            action: Some("MCP_TOOL_CALL".into()),
            limit: Some(50),
            ..Default::default()
        })
        .unwrap();
    assert!(!audits.is_empty());
    assert!(
        audits
            .iter()
            .any(|a| a.request_id.as_deref() == Some("req-mcp-audit-1"))
    );
    assert!(
        audits
            .iter()
            .any(|a| a.remote_address.as_deref() == Some("127.0.0.1"))
    );
    assert!(
        audits
            .iter()
            .any(|a| a.user_agent.as_deref() == Some("zql-test-mcp/1.0"))
    );
    assert_eq!(
        store.verify_audit_chain().unwrap().status,
        zql_store::AuditChainStatus::Valid
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_security_middleware_login_rate_limit_session_fixation_rbac_connection_admin_and_audits()
 {
    init_tls();
    let (home, dir) = temp_home("web-sec");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-web-sec-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let admin = store
        .create_local_user("sec_admin", "Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let conn_admin_user = store
        .create_local_user("sec_cadmin", "ConnAdmin", "ConnAdmin#2026!", "OPERATOR")
        .unwrap();
    let _viewer = store
        .create_local_user("sec_viewer", "Viewer", "ViewerPass#2026!", "VIEWER")
        .unwrap();

    let managed_conn = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "managed-db",
                temp_sqlite_url(&dir, "managed"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();
    store
        .set_connection_access_policy(managed_conn.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    store
        .grant_connection_permission(
            managed_conn.id,
            "USER",
            conn_admin_user.id,
            ConnectionPermission::ConnectionAdmin,
        )
        .unwrap();

    // CORS wildcard rejected at startup in Web/Local mode
    let bad_cors = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            cors_allowed_origins: Some(vec!["*".into()]),
            ..Default::default()
        },
    )
    .await;
    assert!(
        bad_cors.is_err(),
        "wildcard CORS must be rejected in Web/Local mode"
    );

    let handle = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            cors_allowed_origins: Some(vec!["https://console.example.com".into()]),
            trusted_proxies: Some(TrustedProxies::from_spec("127.0.0.1")),
            cookie_secure: Some(true),
            login_limiter: Some(Arc::new(LoginRateLimiter::new(
                Duration::from_secs(300),
                10,
                2,
                1000,
            ))),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // 1. Embedded Web UI served on `/`
    let root_resp = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(root_resp.status(), 200);
    assert!(root_resp.headers().get("x-request-id").is_some());
    assert!(root_resp.text().await.unwrap().contains("ZQL Web"));

    // 2. Login with trusted proxy X-Forwarded-For + Secure cookie + session fixation destruction
    let login1 = login_with_headers(
        &client,
        &base,
        "sec_admin",
        "AdminPass#2026!",
        &[
            ("X-Forwarded-For", "198.51.100.42"),
            ("X-Request-ID", "req-login-1"),
            ("User-Agent", "ZqlBrowser/1.0"),
        ],
    )
    .await;
    assert_eq!(login1.status(), 200);
    assert_eq!(
        login1
            .headers()
            .get("x-request-id")
            .unwrap()
            .to_str()
            .unwrap(),
        "req-login-1"
    );
    let set_cookie_1 = login1
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        set_cookie_1.contains("; Secure"),
        "cookie must include Secure: {set_cookie_1}"
    );
    let old_cookie = set_cookie_1.split(';').next().unwrap().to_string();

    // Re-login carrying old cookie -> old cookie MUST be invalidated (anti-session-fixation)
    let login2 = login_with_headers(
        &client,
        &base,
        "sec_admin",
        "AdminPass#2026!",
        &[("Cookie", &old_cookie)],
    )
    .await;
    assert_eq!(login2.status(), 200);
    let new_cookie = login2
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let new_csrf = login2.json::<Value>().await.unwrap()["csrfToken"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(old_cookie, new_cookie);

    let old_whoami: Value = client
        .get(format!("{base}/api/auth/whoami"))
        .header("Cookie", &old_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        old_whoami["authenticated"], false,
        "old session must be destroyed"
    );

    // 3. Login brute-force rate limit returns 429 + Retry-After
    for _ in 0..2 {
        let fail = login_with_headers(&client, &base, "nobody_rate", "wrongpass1234", &[]).await;
        assert_eq!(fail.status(), 401);
    }
    let throttled = login_with_headers(&client, &base, "nobody_rate", "wrongpass1234", &[]).await;
    assert_eq!(throttled.status(), 429);
    assert!(throttled.headers().get("retry-after").is_some());

    // 4. ConnectionAdmin (non-global ADMIN) can update its RESTRICTED connection
    let (ca_cookie, ca_csrf) = login_session(&client, &base, "sec_cadmin", "ConnAdmin#2026!").await;
    let ca_update = client
        .put(format!("{base}/api/connections/{}", managed_conn.id))
        .header("Cookie", &ca_cookie)
        .header("X-CSRF-Token", &ca_csrf)
        .json(&json!({
            "name": "managed-db",
            "dbType": "sqlite",
            "jdbcUrl": managed_conn.jdbc_url,
            "username": "",
            "environment": "dev",
            "readonly": false,
            "description": "updated by connection admin"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ca_update.status(), 200);

    // 5. Viewer denied on admin endpoint & restricted connection -> writes AUTHORIZATION_DENIED & CONNECTION_ACCESS_DENIED
    let (v_cookie, _v_csrf) = login_session(&client, &base, "sec_viewer", "ViewerPass#2026!").await;
    assert_eq!(
        client
            .get(format!("{base}/api/admin/users"))
            .header("Cookie", &v_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(format!("{base}/api/connections/{}", managed_conn.id))
            .header("Cookie", &v_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 6. PAT creation writes ACCESS_TOKEN_CREATE, audit export returns BOM + headers + AUDIT_EXPORT, chain supports ?fromId
    let tok_resp = client
        .post(format!("{base}/api/tokens"))
        .header("Cookie", &new_cookie)
        .header("X-CSRF-Token", &new_csrf)
        .json(&json!({"name": "audit-pat", "expiresInDays": 7}))
        .send()
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), 200);

    let export_resp = client
        .get(format!("{base}/api/audit/export"))
        .header("Cookie", &new_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(export_resp.status(), 200);
    assert!(export_resp.headers().get("x-audit-export-rows").is_some());
    assert_eq!(
        export_resp
            .headers()
            .get("x-audit-export-capped")
            .unwrap()
            .to_str()
            .unwrap(),
        "false"
    );
    let csv_bytes = export_resp.bytes().await.unwrap();
    assert!(
        csv_bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "audit CSV must include UTF-8 BOM"
    );

    let chain_from: Value = client
        .get(format!("{base}/api/audit/chain?fromId=2"))
        .header("Cookie", &new_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(chain_from["status"], "valid");

    // 7. Logout writes AUTH_LOGOUT
    assert_eq!(
        client
            .post(format!("{base}/api/auth/logout"))
            .header("Cookie", &new_cookie)
            .header("X-CSRF-Token", &new_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    let all_audits = store
        .query_audit_logs(&zql_store::AuditLogQuery {
            limit: Some(200),
            ..Default::default()
        })
        .unwrap();
    let actions: std::collections::HashSet<&str> =
        all_audits.iter().map(|a| a.action.as_str()).collect();
    for expected in [
        "AUTH_LOGIN",
        "AUTH_LOGIN_FAILED",
        "AUTH_LOGOUT",
        "AUTHORIZATION_DENIED",
        "CONNECTION_ACCESS_DENIED",
        "ACCESS_TOKEN_CREATE",
        "AUDIT_EXPORT",
    ] {
        assert!(
            actions.contains(expected),
            "missing audit action {expected} in {actions:?}"
        );
    }
    let login_audit = all_audits
        .iter()
        .find(|a| a.request_id.as_deref() == Some("req-login-1"))
        .expect("login audit with req-login-1");
    assert_eq!(login_audit.remote_address.as_deref(), Some("198.51.100.42"));
    assert_eq!(login_audit.forwarded_for.as_deref(), Some("198.51.100.42"));
    assert_eq!(login_audit.user_agent.as_deref(), Some("ZqlBrowser/1.0"));
    assert_eq!(
        store.verify_audit_chain().unwrap().status,
        zql_store::AuditChainStatus::Valid
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn new_endpoints_archive_commands_metadata_split_pool_resize_utf16_sql_and_transfer_prepare()
{
    init_tls();
    let (home, dir) = temp_home("endpoints");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-endpoints-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let src = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "src-db",
                temp_sqlite_url(&dir, "src"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();
    let dst = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "dst-db",
                temp_sqlite_url(&dir, "dst"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();

    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: src.id,
            script: "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'one'), (2, 'two');".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: dst.id,
            script: "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT);".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // 1. Config archive export (`Cache-Control: no-store`, `includeMcp`) & import (`rename`)
    let exp_resp = client
        .post(format!("{base}/api/admin/connections/archive/export"))
        .json(&json!({"passphrase": "ArchivePass#2026!", "includeMcp": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), 200);
    assert_eq!(
        exp_resp
            .headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-store"
    );
    let archive: Value = exp_resp.json().await.unwrap();
    let imp_resp: Value = client
        .post(format!("{base}/api/admin/connections/archive/import"))
        .json(&json!({
            "archive": archive,
            "passphrase": "ArchivePass#2026!",
            "conflictStrategy": "rename",
            "includeMcp": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(imp_resp["renamed"], 2);

    // 2. Command Window endpoint `POST /api/sql-file-executions/commands`
    let cmd_resp: Value = client
        .post(format!("{base}/api/sql-file-executions/commands"))
        .json(&json!({
            "connectionId": src.id,
            "script": "SELECT COUNT(*) FROM items; INSERT INTO items VALUES (3, 'three');",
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
    assert_eq!(cmd_resp["status"], "SUCCESS");
    assert_eq!(cmd_resp["entries"].as_array().unwrap().len(), 2);

    // 3. Lightweight split metadata endpoints: structure, columns, relations
    let structure: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/structure?objectName=items",
            src.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(structure["name"], "items");
    assert_eq!(structure["primaryKeys"][0], "id");

    let columns: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/columns?objectName=items",
            src.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(columns["columns"].as_array().unwrap().len(), 2);

    let relations: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/relations?objectName=items",
            src.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(relations["foreignKeys"].is_array());
    assert!(relations["incomingForeignKeys"].is_array());

    // 4. PUT /api/settings/remote-pool updates live pool size
    let pool_put: Value = client
        .put(format!("{base}/api/settings/remote-pool"))
        .json(&json!({"maximumPoolSize": 17}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pool_put["maximumPoolSize"], 17);
    let pool_ov = services.engine.pool_overview().await;
    assert_eq!(pool_ov.maximum_pool_size, 17);

    // 5. UTF-16LE streaming SQL file upload + start via execute_existing
    let sql_text = "INSERT INTO items VALUES (4, 'utf16');";
    let mut utf16_bytes = vec![0xFFu8, 0xFEu8];
    for u in sql_text.encode_utf16() {
        utf16_bytes.extend_from_slice(&u.to_le_bytes());
    }
    let uploaded: Value = client
        .post(format!(
            "{base}/api/sql-file-executions/uploads?connectionId={}&fileName=u16.sql",
            src.id
        ))
        .header("content-type", "application/octet-stream")
        .body(utf16_bytes)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(uploaded["detectedCharset"], "UTF-16LE");
    let fid = uploaded["id"].as_i64().unwrap();
    assert_eq!(
        client
            .post(format!("{base}/api/sql-file-executions/{fid}/start"))
            .json(&json!({"transactionMode": "SCRIPT", "endOfFileAction": "COMMIT"}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    for _ in 0..100 {
        let st: Value = client
            .get(format!("{base}/api/sql-file-executions/{fid}"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if st["status"] != "RUNNING" {
            assert_eq!(st["status"], "SUCCESS", "{st}");
            assert!(st["transaction"]["commitCount"].as_i64().unwrap() >= 1);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 6. Data transfer two-stage prepare -> READY task
    let prepared: Value = client
        .post(format!("{base}/api/data/transfer/prepare"))
        .json(&json!({
            "sourceConnectionId": src.id,
            "sourceTable": "items",
            "targetConnectionId": dst.id,
            "targetTable": "items",
            "conflictMode": "SKIP"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prepared["rowsStaged"], 4);
    assert_eq!(prepared["execution"]["status"], "READY");

    // 7. Schema diff with includeDrops & tables options
    let diff: Value = client
        .post(format!("{base}/api/schema-diff"))
        .json(&json!({
            "sourceConnectionId": src.id,
            "targetConnectionId": dst.id,
            "includeDrops": false,
            "tables": ["items"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(diff["identicalTables"], 1);
    assert!(diff["warnings"].is_array());

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sse_hardening_backup_restore_permission_timeout_dedup_and_shutdown() {
    init_tls();
    let (home, dir) = temp_home("sse-hardening");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-sse-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let conn = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "sse-db",
                temp_sqlite_url(&dir, "sse"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();
    let _admin = store
        .create_local_user("sse_admin", "Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let _viewer = store
        .create_local_user("sse_viewer", "Viewer", "ViewerPass#2026!", "VIEWER")
        .unwrap();

    // Short SSE timeout (250ms) to deterministically test timeout event + reconnect hint
    let handle = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            sse_max_duration: Some(Duration::from_millis(250)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // 1. VIEWER lacks BackupRestore permission -> 403 on /api/restores/operations/*
    let (v_cookie, _) = login_session(&client, &base, "sse_viewer", "ViewerPass#2026!").await;
    assert_eq!(
        client
            .get(format!(
                "{base}/api/restores/operations/active?connectionId={}",
                conn.id
            ))
            .header("Cookie", &v_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(format!(
                "{base}/api/restores/operations/stream?connectionId={}",
                conn.id
            ))
            .header("Cookie", &v_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 2. ADMIN receives initial frame, deduplicated updates, and `event: timeout` on deadline
    let (a_cookie, _) = login_session(&client, &base, "sse_admin", "AdminPass#2026!").await;
    let resp = client
        .get(format!(
            "{base}/api/restores/operations/stream?connectionId={}",
            conn.id
        ))
        .header("Cookie", &a_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = tokio::time::timeout(Duration::from_secs(3), resp.text())
        .await
        .unwrap()
        .unwrap();
    assert!(body.contains("event: operations"), "{body}");
    assert!(body.contains("event: timeout"), "{body}");
    assert!(body.contains("\"reconnect\":true"), "{body}");

    handle.shutdown().await;

    // 3. Server shutdown immediately terminates active long-lived SSE streams without hanging
    let handle2 = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            sse_max_duration: Some(Duration::from_secs(1800)),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let base2 = handle2.base_url().to_string();
    let (a_cookie2, _) = login_session(&client, &base2, "sse_admin", "AdminPass#2026!").await;
    let op = services
        .ops
        .coordinator
        .register_guarded(
            "sse-op-1",
            OperationKind::Backup,
            Some(conn.id),
            "backup",
            10,
        )
        .await
        .unwrap();
    let mut long_sse = client
        .get(format!(
            "{base2}/api/restores/operations/stream?connectionId={}",
            conn.id
        ))
        .header("Cookie", &a_cookie2)
        .send()
        .await
        .unwrap();
    assert_eq!(long_sse.status(), 200);
    let first_chunk = long_sse.chunk().await.unwrap().unwrap();
    assert!(String::from_utf8_lossy(&first_chunk).contains("sse-op-1"));

    // Shutdown must complete promptly even while SSE client is still open
    tokio::time::timeout(Duration::from_secs(3), handle2.shutdown())
        .await
        .expect("server shutdown must close SSE streams promptly");
    op.finish();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn zql_web_bootstrap_static_dir_and_crypto_key_adopt_cli() {
    init_tls();
    let (home, dir) = temp_home("zql-web");
    let store = Arc::new(
        Store::open_with_crypto(
            home.clone(),
            Arc::new(CryptoService::new("adopt-test-key-123456")),
        )
        .unwrap(),
    );

    // 1. Bootstrap initial admin validates >= 12 chars and creates once
    assert!(bootstrap_initial_admin(&store, "admin", Some("short")).is_err());
    let created = bootstrap_initial_admin(&store, "rootadmin", Some("StrongWebPass#2026"))
        .unwrap()
        .expect("should create initial admin");
    assert_eq!(created.username, "rootadmin");
    assert_eq!(created.role, "ADMIN");
    // Second call is a no-op
    assert!(
        bootstrap_initial_admin(&store, "other", Some("StrongWebPass#2026"))
            .unwrap()
            .is_none()
    );

    // 2. Custom static-dir serving with immutable `/assets/*` cache & SPA fallback
    let static_dir = dir.join("static");
    std::fs::create_dir_all(static_dir.join("assets")).unwrap();
    std::fs::write(static_dir.join("index.html"), "<html>CUSTOM SPA</html>").unwrap();
    std::fs::write(static_dir.join("assets/app.js"), "console.log('zql');").unwrap();

    let services = AppServices::from_store(store.clone());
    let handle = ZqlServer::start_with_options(
        services,
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            static_dir: Some(static_dir),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    let spa = client
        .get(format!("{base}/workbench/sql"))
        .send()
        .await
        .unwrap();
    assert_eq!(spa.status(), 200);
    assert_eq!(spa.text().await.unwrap(), "<html>CUSTOM SPA</html>");

    let asset = client
        .get(format!("{base}/assets/app.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), 200);
    assert_eq!(
        asset
            .headers()
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(asset.text().await.unwrap(), "console.log('zql');");

    // Missing `/api/*` still returns 404 JSON, never HTML
    let missing_api = client
        .get(format!("{base}/api/does-not-exist"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_api.status(), 404);
    assert!(missing_api.text().await.unwrap().contains("NOT_FOUND"));

    handle.shutdown().await;
    drop(store);

    // 3. `zql-web crypto-key adopt` CLI subcommand test
    let bin = env!("CARGO_BIN_EXE_zql-web");
    let key_file = dir.join("adopted.key");
    let output = Command::new(bin)
        .args([
            "crypto-key",
            "adopt",
            "--home",
            dir.to_str().unwrap(),
            "--key",
            "adopt-test-key-123456",
            "--key-file",
            key_file.to_str().unwrap(),
        ])
        .env("ZQL_DISABLE_KEYCHAIN", "1")
        .output()
        .expect("run zql-web crypto-key adopt");
    assert!(
        output.status.success(),
        "zql-web crypto-key adopt failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["dbExists"], true);
    assert_eq!(report["dbVerified"], true);
    assert!(key_file.exists());

    let _ = std::fs::remove_dir_all(&dir);
}
