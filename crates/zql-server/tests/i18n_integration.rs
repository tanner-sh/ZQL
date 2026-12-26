//! Integration tests for request-level locale middleware, concurrency isolation,
//! `Accept-Language` resolution, MCP protocol contracts, audit chain stability,
//! embedded Web UI trilingual delivery, and `zql-web` `--lang`/`ZQL_LANG` CLI.

use axum::routing::get;
use axum::{Router, middleware};
use reqwest::Client;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;
use zql_core::i18n::{Locale, contains_cjk, current_locale};
use zql_core::{ConnectionRequest, DbType, Environment, McpAccessLevel};
use zql_ops::AppServices;
use zql_server::i18n::api::ApiMsg;
use zql_server::i18n::auth::AuthMsg;
use zql_server::i18n::mcp::McpMsg;
use zql_server::i18n::web::WebMsg;
use zql_server::{AuthMode, ServerMode, ServerState, ZqlServer, ZqlServerConfig, ZqlServerOptions};
use zql_store::{AppHome, AuditChainStatus, AuditLogQuery, CryptoService, Store};

#[allow(deprecated)]
fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn temp_home(prefix: &str) -> (AppHome, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-i18n-{prefix}-{}", Uuid::new_v4()));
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

/// 1. Concurrent requests across `.await` boundaries on a single-threaded Tokio runtime
///    must strictly keep their own `X-Zql-Lang` without any crosstalk.
#[tokio::test(flavor = "current_thread")]
async fn concurrent_requests_across_awaits_have_zero_locale_crosstalk() {
    init_tls();
    let (home, dir) = temp_home("concurrency");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("i18n-conc-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    // A: Direct middleware interleaving test with explicit async sleep across `.await`
    let state = ServerState::new(services.clone(), ServerMode::Web, AuthMode::Disabled);
    let router = Router::new()
        .route(
            "/echo-locale",
            get(|| async {
                let before = current_locale().code();
                tokio::task::yield_now().await;
                tokio::time::sleep(Duration::from_millis(12)).await;
                let middle = current_locale().code();
                tokio::task::yield_now().await;
                let after = current_locale().code();
                axum::Json(json!({
                    "before": before,
                    "middle": middle,
                    "after": after,
                    "msg": ApiMsg::TemplateReadOnlyName.text(),
                }))
            }),
        )
        .layer(middleware::from_fn_with_state(
            state.clone(),
            zql_server::i18n::locale_middleware,
        ))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(ephemeral_loopback())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let client = Client::new();
    let base = format!("http://{addr}");
    let locales = [Locale::ZhCn, Locale::ZhTw, Locale::En];
    let mut handles = Vec::new();
    for i in 0..30 {
        let loc = locales[i % 3];
        let c = client.clone();
        let url = format!("{base}/echo-locale");
        handles.push(tokio::spawn(async move {
            let body: Value = c
                .get(&url)
                .header("X-Zql-Lang", loc.code())
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(body["before"], loc.code(), "before mismatch on iter {i}");
            assert_eq!(body["middle"], loc.code(), "middle mismatch on iter {i}");
            assert_eq!(body["after"], loc.code(), "after mismatch on iter {i}");
            assert_eq!(
                body["msg"],
                ApiMsg::TemplateReadOnlyName.get(loc),
                "message mismatch on iter {i}"
            );
            if loc == Locale::En {
                assert!(!contains_cjk(body["msg"].as_str().unwrap()));
            }
        }));
    }
    for h in handles {
        h.await.unwrap();
    }
    srv.abort();

    // B: Real `ZqlServer` concurrent REST + SQL execution guard calls across `.await`
    let ro_conn = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "ro-conc",
                temp_sqlite_url(&dir, "ro"),
                Environment::Dev,
                true,
            ),
            "setup",
        )
        .unwrap();
    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let srv_base = handle.base_url().to_string();

    let mut api_tasks = Vec::new();
    for i in 0..24 {
        let loc = locales[i % 3];
        let c = client.clone();
        let url = format!("{srv_base}/api/sql/execute");
        let tpl_url = format!("{srv_base}/api/admin/access/templates");
        let cid = ro_conn.id;
        api_tasks.push(tokio::spawn(async move {
            // 1) Engine ExecutionGuard error across `.await`
            let resp = c
                .post(&url)
                .header("X-Zql-Lang", loc.code())
                .json(&json!({
                    "connectionId": cid,
                    "sql": "CREATE TABLE x (id INT)"
                }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 403);
            let err: Value = resp.json().await.unwrap();
            assert_eq!(err["code"], "READONLY_CONNECTION");
            let msg = err["message"].as_str().unwrap();
            match loc {
                Locale::ZhCn => assert!(msg.contains("只读"), "expected zh-CN, got {msg}"),
                Locale::ZhTw => assert!(msg.contains("唯讀"), "expected zh-TW, got {msg}"),
                Locale::En => {
                    assert!(!contains_cjk(msg), "English error leaked CJK: {msg}");
                    assert!(
                        msg.to_ascii_lowercase().contains("read-only"),
                        "expected en read-only, got {msg}"
                    );
                }
            }

            // 2) Access template labels
            let tpls: Value = c
                .get(&tpl_url)
                .header("X-Zql-Lang", loc.code())
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(
                tpls[0]["name"].as_str().unwrap(),
                ApiMsg::TemplateReadOnlyName.get(loc)
            );
        }));
    }
    for t in api_tasks {
        t.await.unwrap();
    }

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 2. `Accept-Language` q-weight parsing, tie-breaking, unmatched fallback to `en`,
///    `X-Zql-Lang` precedence, and `ServerMode::Web` default `en` behavior.
#[tokio::test]
async fn accept_language_weights_and_english_fallback_end_to_end() {
    init_tls();
    let (home, dir) = temp_home("accept-lang");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("i18n-al-key"))).unwrap(),
    );
    let services = AppServices::from_store(store);

    // Desktop mode (default_locale is ZhCn in test baseline)
    let desktop_handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let desktop_base = desktop_handle.base_url().to_string();
    let client = Client::new();

    // q-weight selects zh-TW (0.9) over en (0.8) and zh-CN (0.5)
    let r_tw: Value = client
        .get(format!("{desktop_base}/api/admin/access/templates"))
        .header("Accept-Language", "zh-CN;q=0.5, zh-TW;q=0.9, en;q=0.8")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        r_tw[0]["name"],
        ApiMsg::TemplateReadOnlyName.get(Locale::ZhTw)
    );

    // Unmatched non-zh/en Accept-Language falls back to English even in Desktop mode!
    let r_fr: Value = client
        .get(format!("{desktop_base}/api/admin/access/templates"))
        .header("Accept-Language", "fr-FR, de-DE;q=0.9, ja-JP;q=0.8")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        r_fr[0]["name"],
        ApiMsg::TemplateReadOnlyName.get(Locale::En)
    );
    assert!(!contains_cjk(r_fr[0]["name"].as_str().unwrap()));
    assert!(!contains_cjk(r_fr[0]["description"].as_str().unwrap()));

    // X-Zql-Lang overrides Accept-Language
    let r_override: Value = client
        .get(format!("{desktop_base}/api/admin/access/templates"))
        .header("Accept-Language", "zh-CN, zh;q=0.9")
        .header("X-Zql-Lang", "en")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        r_override[0]["name"],
        ApiMsg::TemplateReadOnlyName.get(Locale::En)
    );

    desktop_handle.shutdown().await;

    // Web mode with no explicit default_locale: no headers -> English fallback
    let web_handle = ZqlServer::start_with_options(
        services,
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Web,
                auth_mode: AuthMode::Local,
                write_cli_endpoint: false,
            },
            default_locale: Some(Locale::En),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let web_base = web_handle.base_url().to_string();

    // Unmatched API 404 in Web mode without headers -> English
    let missing_en: Value = client
        .get(format!("{web_base}/api/no-such-route"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(missing_en["code"], "NOT_FOUND");
    assert_eq!(
        missing_en["message"],
        WebMsg::ApiPathNotFound.get(Locale::En)
    );
    assert!(!contains_cjk(missing_en["message"].as_str().unwrap()));

    // Same 404 with X-Zql-Lang: zh-TW -> Traditional Chinese
    let missing_tw: Value = client
        .get(format!("{web_base}/api/no-such-route"))
        .header("X-Zql-Lang", "zh-TW")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        missing_tw["message"],
        WebMsg::ApiPathNotFound.get(Locale::ZhTw)
    );

    // Embedded Web UI served on `/` contains trilingual selector & X-Zql-Lang header
    let html = client
        .get(format!("{web_base}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(html.contains("id=\"langSelect\""));
    assert!(html.contains("id=\"loginLangSelect\""));
    assert!(html.contains("X-Zql-Lang"));

    web_handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 3. MCP contract regression:
///    - 20 tool definitions stay strictly English regardless of `X-Zql-Lang`;
///    - explicit `null` fields preserved;
///    - `[ERROR_CODE] <localized message>` and localized `truncationReason` across all 3 locales;
///    - PAT 403 block on admin/token endpoints across all 3 locales.
#[tokio::test]
async fn mcp_contract_english_tools_null_fields_localized_errors_and_pat_403() {
    init_tls();
    let (home, dir) = temp_home("mcp-i18n");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("i18n-mcp-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let conn = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "dev-mcp",
                temp_sqlite_url(&dir, "dev"),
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
            connection_id: conn.id,
            script: "CREATE TABLE items (id INTEGER PRIMARY KEY, label TEXT, note TEXT);\n\
                     INSERT INTO items VALUES (1, 'abcdefghij1234567890', NULL);"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // Configure small max_cell_text_chars so we can test localized truncationReason
    let mut settings = store.get_mcp_settings().unwrap();
    settings.max_cell_text_chars = 8;
    store.update_mcp_settings(&settings).unwrap();

    let ro_agent = store
        .create_mcp_agent(
            "agent-i18n",
            false,
            false,
            &[(conn.id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();

    // Local admin + PAT for 403 regression
    let admin = store
        .create_local_user("i18n_admin", "Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let pat = store
        .create_access_token(admin.id, "cli-pat", "ALL", &[], None)
        .unwrap();

    let handle = ZqlServer::start_with_config(
        services,
        ephemeral_loopback(),
        ZqlServerConfig {
            mode: ServerMode::Desktop,
            auth_mode: AuthMode::Local,
            write_cli_endpoint: false,
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // Initialize MCP session
    let init_resp = client
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", ro_agent.api_key))
        .json(&json!({"jsonrpc":"2.0","id":"init","method":"initialize","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(init_resp.status(), 200);
    let sid = init_resp
        .headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    // 1) `tools/list` returns identical 20 English tools under zh-CN, zh-TW, and en
    let mut baseline_tools: Option<Value> = None;
    for &loc in Locale::ALL {
        let resp: Value = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {}", ro_agent.api_key))
            .header("Mcp-Session-Id", &sid)
            .header("X-Zql-Lang", loc.code())
            .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let tools = &resp["result"]["tools"];
        assert_eq!(tools.as_array().unwrap().len(), 20);
        assert!(
            !contains_cjk(&tools.to_string()),
            "tools/list must stay strictly English under {}",
            loc.code()
        );
        if let Some(ref expected) = baseline_tools {
            assert_eq!(tools, expected, "tools/list must not vary by locale");
        } else {
            baseline_tools = Some(tools.clone());
        }
    }

    // 2) Explicit `null` preservation + localized `truncationReason`
    for &loc in Locale::ALL {
        let q: Value = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {}", ro_agent.api_key))
            .header("Mcp-Session-Id", &sid)
            .header("X-Zql-Lang", loc.code())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "db_query",
                    "arguments": {
                        "connectionId": conn.id,
                        "query": "SELECT id, label, note FROM items"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(q["result"]["isError"], false);
        let sc = &q["result"]["structuredContent"];
        assert_eq!(
            sc["rows"][0][2],
            Value::Null,
            "explicit null column must be preserved"
        );
        assert_eq!(sc["truncated"], true);
        let reason = sc["truncationReason"].as_str().unwrap();
        match loc {
            Locale::ZhCn => assert!(reason.contains("单元格"), "got {reason}"),
            Locale::ZhTw => assert!(reason.contains("儲存格"), "got {reason}"),
            Locale::En => {
                assert!(
                    !contains_cjk(reason),
                    "English truncationReason leaked CJK: {reason}"
                );
                assert!(reason.contains("truncated"), "got {reason}");
            }
        }

        // Also verify `truncationReason: null` key is explicitly serialized when not truncated
        let q_no_trunc: Value = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {}", ro_agent.api_key))
            .header("Mcp-Session-Id", &sid)
            .header("X-Zql-Lang", loc.code())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "db_query",
                    "arguments": {
                        "connectionId": conn.id,
                        "query": "SELECT id, note FROM items"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let sc2 = &q_no_trunc["result"]["structuredContent"];
        assert!(sc2.as_object().unwrap().contains_key("truncationReason"));
        assert_eq!(sc2["truncationReason"], Value::Null);
    }

    // 3) MCP error format `[ERROR_CODE] <localized message>` across all 3 locales
    for &loc in Locale::ALL {
        let denied: Value = client
            .post(format!("{base}/mcp"))
            .header("Authorization", format!("Bearer {}", ro_agent.api_key))
            .header("Mcp-Session-Id", &sid)
            .header("X-Zql-Lang", loc.code())
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "db_execute",
                    "arguments": {
                        "connectionId": conn.id,
                        "statement": "INSERT INTO items VALUES (2, 'b', NULL)"
                    }
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(denied["result"]["isError"], true);
        let text = denied["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("[CONNECTION_ACCESS_DENIED] "),
            "missing [ERROR_CODE] prefix: {text}"
        );
        match loc {
            Locale::ZhCn => assert!(text.contains("代理"), "got {text}"),
            Locale::ZhTw => assert!(text.contains("代理程式"), "got {text}"),
            Locale::En => assert!(!contains_cjk(text), "English MCP error leaked CJK: {text}"),
        }

        // Missing Bearer key HTTP error
        let no_key = client
            .post(format!("{base}/mcp"))
            .header("X-Zql-Lang", loc.code())
            .json(&json!({"jsonrpc":"2.0","id":5,"method":"ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(no_key.status(), 401);
        let no_key_body: Value = no_key.json().await.unwrap();
        assert_eq!(no_key_body["code"], "AUTH_REQUIRED");
        assert_eq!(
            no_key_body["message"].as_str().unwrap(),
            format!("[AUTH_REQUIRED] {}", McpMsg::MissingApiKey.get(loc))
        );
    }

    // 4) PAT 403 rejection on admin & token endpoints across all 3 locales
    for &loc in Locale::ALL {
        for path in ["/api/admin/users", "/api/tokens"] {
            let resp = client
                .get(format!("{base}{path}"))
                .header("Authorization", format!("Bearer {}", pat.plaintext))
                .header("X-Zql-Lang", loc.code())
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), 403, "PAT must be blocked on {path}");
            let body: Value = resp.json().await.unwrap();
            assert_eq!(body["code"], "ACCESS_DENIED");
            assert_eq!(body["message"], AuthMsg::PatAdminForbidden.get(loc));
            if loc == Locale::En {
                assert!(!contains_cjk(body["message"].as_str().unwrap()));
            }
        }
    }

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 4. Audit log `detail` MUST remain invariant across `X-Zql-Lang` (`zh-CN` / `zh-TW` / `en`)
///    and the 11-field SHA-256 audit hash chain MUST verify as `Valid`.
#[tokio::test]
async fn audit_log_detail_is_locale_invariant_and_hash_chain_verifies_valid() {
    init_tls();
    let (home, dir) = temp_home("audit-invariance");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("i18n-audit-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let admin = store
        .create_local_user("aud_admin", "Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let _viewer = store
        .create_local_user("aud_viewer", "Viewer", "ViewerPass#2026!", "VIEWER")
        .unwrap();
    let pat = store
        .create_access_token(admin.id, "pat-aud", "ALL", &[], None)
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
        login_session(&client, &base, "aud_admin", "AdminPass#2026!").await;
    let (viewer_cookie, _) = login_session(&client, &base, "aud_viewer", "ViewerPass#2026!").await;

    // Trigger identical audited events under zh-CN, zh-TW, and en
    for &loc in Locale::ALL {
        // PAT denied on admin endpoint
        let r_pat = client
            .get(format!("{base}/api/admin/users"))
            .header("Authorization", format!("Bearer {}", pat.plaintext))
            .header("X-Zql-Lang", loc.code())
            .header("X-Request-ID", format!("req-pat-{}", loc.code()))
            .send()
            .await
            .unwrap();
        assert_eq!(r_pat.status(), 403);
        let b_pat: Value = r_pat.json().await.unwrap();
        assert_eq!(b_pat["message"], AuthMsg::PatAdminForbidden.get(loc));

        // Viewer denied on admin endpoint
        let r_viewer = client
            .get(format!("{base}/api/admin/users"))
            .header("Cookie", &viewer_cookie)
            .header("X-Zql-Lang", loc.code())
            .header("X-Request-ID", format!("req-viewer-{}", loc.code()))
            .send()
            .await
            .unwrap();
        assert_eq!(r_viewer.status(), 403);
        let b_viewer: Value = r_viewer.json().await.unwrap();
        assert_eq!(b_viewer["message"], AuthMsg::AdminRequired.get(loc));

        // Admin test security alert
        let r_alert = client
            .post(format!("{base}/api/audit/alerts/test"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .header("X-Zql-Lang", loc.code())
            .header("X-Request-ID", format!("req-alert-{}", loc.code()))
            .send()
            .await
            .unwrap();
        assert_eq!(r_alert.status(), 200);
    }

    let logs = store
        .query_audit_logs(&AuditLogQuery {
            limit: Some(100),
            ..Default::default()
        })
        .unwrap();

    for (prefix, expected_detail) in [
        ("req-pat-", "reason=pat_forbidden"),
        ("req-viewer-", "reason=admin_required"),
        ("req-alert-", "reason=admin_test_alert"),
    ] {
        for &loc in Locale::ALL {
            let rid = format!("{prefix}{}", loc.code());
            let entry = logs
                .iter()
                .find(|e| e.request_id.as_deref() == Some(rid.as_str()))
                .unwrap_or_else(|| panic!("missing audit entry for {rid}"));
            assert_eq!(
                entry.detail.as_deref(),
                Some(expected_detail),
                "audit detail for {rid} must be language-invariant ASCII machine code"
            );
            assert!(
                !contains_cjk(entry.detail.as_deref().unwrap_or("")),
                "audit detail must not contain CJK: {:?}",
                entry.detail
            );
        }
    }

    // Verify full 11-field SHA-256 hash chain passes
    let verify = store.verify_audit_chain().unwrap();
    assert_eq!(verify.status, AuditChainStatus::Valid);
    assert!(verify.checked_count >= 9);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// 5. `zql-web` `--lang` and `ZQL_LANG` trilingual help & error output (defaulting to `en`).
#[test]
fn zql_web_cli_supports_trilingual_help_and_env_fallback() {
    let bin = env!("CARGO_BIN_EXE_zql-web");

    // Default (no --lang, no ZQL_LANG) -> English
    let out_default = Command::new(bin)
        .arg("--help")
        .env_remove("ZQL_LANG")
        .output()
        .expect("run zql-web --help");
    assert!(out_default.status.success());
    let help_en = String::from_utf8_lossy(&out_default.stdout);
    assert!(
        help_en.contains("ZQL standalone Web server"),
        "got: {help_en}"
    );
    assert!(
        !contains_cjk(&help_en),
        "English help leaked CJK: {help_en}"
    );

    // `--lang zh-CN --help`
    let out_cn = Command::new(bin)
        .args(["--lang", "zh-CN", "--help"])
        .env_remove("ZQL_LANG")
        .output()
        .expect("run zql-web --lang zh-CN --help");
    assert!(out_cn.status.success());
    let help_cn = String::from_utf8_lossy(&out_cn.stdout);
    assert!(help_cn.contains("独立 Web 服务端"), "got: {help_cn}");

    // `ZQL_LANG=zh-TW --help`
    let out_tw = Command::new(bin)
        .arg("--help")
        .env("ZQL_LANG", "zh-TW")
        .output()
        .expect("run ZQL_LANG=zh-TW zql-web --help");
    assert!(out_tw.status.success());
    let help_tw = String::from_utf8_lossy(&out_tw.stdout);
    assert!(help_tw.contains("獨立 Web 伺服器"), "got: {help_tw}");

    // Non-zh/en `ZQL_LANG=ja-JP` -> fallback to English
    let out_ja = Command::new(bin)
        .arg("--help")
        .env("ZQL_LANG", "ja-JP")
        .output()
        .expect("run ZQL_LANG=ja-JP zql-web --help");
    assert!(out_ja.status.success());
    let help_ja = String::from_utf8_lossy(&out_ja.stdout);
    assert!(
        help_ja.contains("ZQL standalone Web server"),
        "got: {help_ja}"
    );
    assert!(
        !contains_cjk(&help_ja),
        "Fallback help leaked CJK: {help_ja}"
    );

    // Localized runtime error output (`crypto-key adopt --key ""`)
    let err_tw = Command::new(bin)
        .args(["--lang", "zh-TW", "crypto-key", "adopt", "--key", ""])
        .env_remove("ZQL_LANG")
        .output()
        .expect("run zql-web adopt empty key");
    assert!(!err_tw.status.success());
    let stderr_tw = String::from_utf8_lossy(&err_tw.stderr);
    assert!(stderr_tw.contains("[BAD_REQUEST]"), "got: {stderr_tw}");
    assert!(
        stderr_tw.contains(WebMsg::MasterKeyEmpty.get(Locale::ZhTw)),
        "got: {stderr_tw}"
    );
}
