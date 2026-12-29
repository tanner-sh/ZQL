//! Shared integration test harness for `zql-server`.

#![allow(dead_code)]

use reqwest::Client;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::{CellValue, ConnectionRequest, DbType, DriverMode, Environment};
use zql_ops::AppServices;
use zql_store::{AppHome, CryptoService, Store};

#[allow(deprecated)]
pub fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn loopback_client() -> Client {
    init_tls();
    Client::builder().no_proxy().build().unwrap()
}

pub fn temp_home(prefix: &str) -> (AppHome, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-server-test-{prefix}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    (AppHome::new(dir.clone()), dir)
}

pub fn temp_sqlite_url(dir: &Path, name: &str) -> String {
    format!(
        "jdbc:sqlite:{}",
        dir.join(format!("{name}.sqlite")).display()
    )
}

pub fn ephemeral_loopback() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
}

pub fn sqlite_conn_req(
    name: &str,
    url: String,
    env: Environment,
    readonly: bool,
) -> ConnectionRequest {
    ConnectionRequest {
        name: name.to_string(),
        db_type: DbType::Sqlite,
        jdbc_url: url,
        username: String::new(),
        password: None,
        environment: env,
        readonly,
        driver_mode: DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: None,
    }
}

pub async fn login_with_headers(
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

pub async fn login_session(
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

pub async fn mcp_call(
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

pub async fn mcp_call_with_lang(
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

pub async fn mcp_initialize(client: &Client, url: &str, api_key: &str) -> String {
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

pub async fn poll_until<F, Fut>(timeout_ms: u64, step_ms: u64, mut cond: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if cond().await {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(step_ms)).await;
    }
}

pub async fn await_restore(client: &Client, base: &str, job: &Value) -> Value {
    let id = job["id"].as_i64().unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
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
        let in_flight = matches!(
            current["status"].as_str(),
            Some("RUNNING" | "CANCELLING" | "PENDING" | "COMMITTING")
        );
        if !in_flight {
            return current;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "restore timed out {id}: {current}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

pub struct TestEnv {
    pub root: PathBuf,
    pub services: Arc<AppServices>,
}

impl TestEnv {
    pub fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!("zql-srv-fix-{prefix}-{}", Uuid::new_v4()));
        let home = AppHome::new(&root);
        let crypto = Arc::new(CryptoService::new("server-infra-fix-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open test store"));
        let services = AppServices::from_store(store);
        Self { root, services }
    }

    pub fn create_sqlite_conn(&self, name: &str) -> (i64, PathBuf) {
        let db_path = self.root.join(format!("{name}.db"));
        let mut req = sqlite_conn_req(
            name,
            format!("jdbc:sqlite:{}", db_path.display()),
            Environment::Dev,
            false,
        );
        req.default_schema = Some("main".to_string());
        let conn = self
            .services
            .store
            .create_connection(&req)
            .expect("create sqlite connection");
        (conn.id, db_path)
    }

    pub async fn exec(&self, conn_id: i64, sql: &str) {
        let pooled = self.services.engine.pools.borrow(conn_id).await.unwrap();
        pooled
            .session()
            .execute_update(sql, &[], 30, CancellationToken::new())
            .await
            .unwrap();
    }

    pub async fn query(&self, conn_id: i64, sql: &str) -> Vec<Vec<CellValue>> {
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
