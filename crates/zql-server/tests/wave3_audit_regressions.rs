//! End-to-end security & MyDataDev regression tests for Wave 3 (`zql-server`).
//!
//! Covers all 4 P0s (P0-01..P0-04), all P1s (P1-1, P1-2, P1-4/P-01), all P2s (P1-3/P2-5, P1-5,
//! P2-1, P2-3, P2-4, P2-7), MyDataDev regressions (R-11, R-17, R-18, R-19, R-20, P-04, P-10, P-11),
//! and deep-dive hardening fixes.

use base64::Engine as _;
use chrono::Utc;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use zql_core::{
    ConnectionPermission, ConnectionRequest, DbType, DriverMode, Environment, McpAccessLevel,
    SshAuthMode, SshTunnelConfig,
};
use zql_ops::{AppServices, OperationKind};
use zql_server::{
    AuthMode, ServerMode, WebScheduleSweep, ZqlServer, ZqlServerConfig, ZqlServerOptions,
    sweep_due_schedules,
};
use zql_store::{
    AppHome, BackupTaskRequest, CryptoService, RestoreJobRecord, StorageProfileRequest, Store,
};

fn init_tls() {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn temp_home(prefix: &str) -> (AppHome, PathBuf) {
    let dir = std::env::temp_dir().join(format!("zql-w3-audit-{prefix}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    (AppHome::new(dir.clone()), dir)
}

fn temp_sqlite_url(dir: &std::path::Path, name: &str) -> String {
    format!("jdbc:sqlite:{}", dir.join(format!("{name}.db")).display())
}

fn ephemeral_loopback() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn sqlite_conn_req(name: &str, url: String, env: Environment, readonly: bool) -> ConnectionRequest {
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

async fn login_session(
    client: &Client,
    base: &str,
    username: &str,
    password: &str,
) -> (String, String) {
    let resp = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({ "username": username, "password": password }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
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
        .header("Content-Type", "application/json");
    if let Some(sid) = session_id {
        req = req.header("Mcp-Session-Id", sid);
    }
    req.json(&body).send().await.unwrap()
}

async fn mcp_init(client: &Client, base: &str, api_key: &str) -> String {
    let resp = mcp_call(
        client,
        base,
        api_key,
        None,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    resp.headers()
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn p0_01_system_drivers_auth_pat_csrf_body_limit_overwrite_and_redaction() {
    init_tls();
    let (home, dir) = temp_home("p0-01");
    let store = Arc::new(
        Store::open_with_crypto(home.clone(), Arc::new(CryptoService::new("w3-p0-01-key")))
            .unwrap(),
    );
    let admin = store
        .create_local_user("admin", "Admin", "AdminPass123456!", "ADMIN")
        .unwrap();
    let _viewer = store
        .create_local_user("viewer", "Viewer", "ViewerPass123456!", "VIEWER")
        .unwrap();
    let admin_pat = store
        .create_access_token(admin.id, "admin-pat", "ALL", &[], None)
        .unwrap();

    let services = AppServices::from_store(store.clone());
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

    // 1. Unauthenticated GET /api/system/drivers & POST /api/system/drivers/import -> 401
    assert_eq!(
        client
            .get(format!("{base}/api/system/drivers"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/import"))
            .json(&json!({
                "dbType": "h2",
                "fileName": "pwn.jar",
                "contentBase64": "UEsDBGgy"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let (admin_cookie, admin_csrf) =
        login_session(&client, &base, "admin", "AdminPass123456!").await;
    let (viewer_cookie, viewer_csrf) =
        login_session(&client, &base, "viewer", "ViewerPass123456!").await;

    // 2. Non-admin GET /api/system/drivers WITHOUT CSRF header -> 200 (no GET CSRF false-positive)
    //    AND host absolute paths are redacted.
    let viewer_drv_resp = client
        .get(format!("{base}/api/system/drivers"))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(viewer_drv_resp.status(), StatusCode::OK);
    let viewer_drv: Value = viewer_drv_resp.json().await.unwrap();
    assert_eq!(viewer_drv["driversDir"], "<redacted>");
    assert_eq!(viewer_drv["agentsDir"], "<redacted>");
    assert_eq!(viewer_drv["jdbcDriversDir"], "<redacted>");
    assert_eq!(viewer_drv["managedJreDir"], "<redacted>");
    assert!(
        !viewer_drv.to_string().contains(&dir.display().to_string()),
        "non-admin driver overview leaked host directory: {viewer_drv}"
    );

    // Deep dive: non-admin GET /api/native-tools also redacts resolvedPath
    let viewer_native: Value = client
        .get(format!("{base}/api/native-tools"))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for tool in viewer_native["tools"].as_array().unwrap() {
        if let Some(rp) = tool["resolvedPath"].as_str() {
            assert_eq!(rp, "<redacted>");
        }
    }

    // 3. Admin GET /api/system/drivers without CSRF -> 200 with real host paths
    let admin_drv: Value = client
        .get(format!("{base}/api/system/drivers"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        admin_drv["driversDir"]
            .as_str()
            .unwrap()
            .contains(&dir.display().to_string())
    );

    // 4. Non-admin, PAT, and missing-CSRF admin POST /api/system/drivers/import -> 403
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/import"))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .json(&json!({"dbType":"h2","fileName":"v.jar","contentBase64":"UEsDBGgy"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/import"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .json(&json!({"dbType":"h2","fileName":"pat.jar","contentBase64":"UEsDBGgy"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/import"))
            .header("Cookie", &admin_cookie)
            .json(&json!({"dbType":"h2","fileName":"nocsrf.jar","contentBase64":"UEsDBGgy"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 5. Invalid filenames rejected (400)
    for bad_name in [
        "../escape.jar",
        "sub/a.jar",
        ".hidden.jar",
        "zql-jdbc-agent.jar",
    ] {
        assert_eq!(
            client
                .post(format!("{base}/api/system/drivers/import"))
                .header("Cookie", &admin_cookie)
                .header("X-CSRF-Token", &admin_csrf)
                .json(&json!({"dbType":"h2","fileName":bad_name,"contentBase64":"UEsDBGgy"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST,
            "bad filename {bad_name} must be rejected"
        );
    }

    // 6. >2.5 MiB payload exceeds Axum's default 2 MiB limit, verifying explicit DefaultBodyLimit
    let mut big_jar = vec![b'P', b'K', 3, 4];
    big_jar.resize(2_600_000, 0x41);
    let big_b64 = base64::engine::general_purpose::STANDARD.encode(&big_jar);
    let ok_import = client
        .post(format!("{base}/api/system/drivers/import"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "dbType": "h2",
            "fileName": "h2-custom.jar",
            "contentBase64": big_b64
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_import.status(), StatusCode::OK);

    // Audit log must record DRIVER_JAR_IMPORT
    let audits = store
        .query_audit_logs(&zql_store::AuditLogQuery {
            action: Some("DRIVER_JAR_IMPORT".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].actor, "admin");

    // 7. Re-uploading same filename with DIFFERENT bytes -> 409 Conflict (no silent overwrite!)
    let mut diff_jar = vec![b'P', b'K', 3, 4, 0x99, 0x88];
    diff_jar.extend_from_slice(b"different");
    let diff_b64 = base64::engine::general_purpose::STANDARD.encode(&diff_jar);
    let overwrite_attempt = client
        .post(format!("{base}/api/system/drivers/import"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "dbType": "h2",
            "fileName": "h2-custom.jar",
            "contentBase64": diff_b64
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(overwrite_attempt.status(), StatusCode::CONFLICT);

    // 8. Re-uploading identical bytes is idempotent and does NOT create duplicate UUID files
    let idem_import = client
        .post(format!("{base}/api/system/drivers/import"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "dbType": "h2",
            "fileName": "h2-custom.jar",
            "contentBase64": big_b64
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(idem_import.status(), StatusCode::OK);
    let jdbc_dir = home.drivers_dir().join("jdbc");
    let jar_count = std::fs::read_dir(&jdbc_dir).unwrap().count();
    assert_eq!(
        jar_count, 1,
        "idempotent upload must not duplicate JAR files"
    );

    // 9. Streaming JRE import endpoint (`/api/system/drivers/jre/import`) security & audit checks
    assert_eq!(
        client
            .post(format!(
                "{base}/api/system/drivers/jre/import?fileName=temurin-17.zip"
            ))
            .body(vec![b'P', b'K', 3, 4])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        client
            .post(format!(
                "{base}/api/system/drivers/jre/import?fileName=temurin-17.zip"
            ))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .body(vec![b'P', b'K', 3, 4])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!(
                "{base}/api/system/drivers/jre/import?fileName=temurin-17.zip"
            ))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .body(vec![b'P', b'K', 3, 4])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!(
                "{base}/api/system/drivers/jre/import?fileName=temurin-17.zip"
            ))
            .header("Cookie", &admin_cookie)
            .body(vec![b'P', b'K', 3, 4])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    for bad_jre_name in [
        "../escape.zip",
        "sub/jre.tar.gz",
        ".hidden.tgz",
        "not-a-jre.jar",
    ] {
        assert_eq!(
            client
                .post(format!("{base}/api/system/drivers/jre/import"))
                .header("Cookie", &admin_cookie)
                .header("X-CSRF-Token", &admin_csrf)
                .header("X-File-Name", bad_jre_name)
                .body(vec![b'P', b'K', 3, 4])
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST,
            "bad JRE filename {bad_jre_name} must be rejected"
        );
    }

    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/jre/import"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .header("X-File-Name", "empty-jre.zip")
            .body(Vec::<u8>::new())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    #[cfg(unix)]
    {
        fn crc32_ieee(data: &[u8]) -> u32 {
            let mut crc = 0xffff_ffffu32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    let mask = (crc & 1).wrapping_neg();
                    crc = (crc >> 1) ^ (0xedb8_8320 & mask);
                }
            }
            !crc
        }

        fn build_stored_zip(entry_name: &str, payload: &[u8]) -> Vec<u8> {
            let name_bytes = entry_name.as_bytes();
            let crc = crc32_ieee(payload);
            let size = payload.len() as u32;
            let name_len = name_bytes.len() as u16;
            let mut out = Vec::new();
            // Local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // compression: stored
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(payload);

            let cd_offset = out.len() as u32;
            // Central directory header (Unix mode 0100755 in upper 16 bits of external attrs)
            out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            out.extend_from_slice(&((3u16 << 8) | 20u16).to_le_bytes()); // version made by: Unix
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // compression
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(&0u16.to_le_bytes()); // comment len
            out.extend_from_slice(&0u16.to_le_bytes()); // disk start
            out.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            out.extend_from_slice(&(0o100755u32 << 16).to_le_bytes()); // external attrs
            out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
            out.extend_from_slice(name_bytes);

            let cd_size = (out.len() as u32) - cd_offset;
            // End of central directory
            out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&1u16.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        let _iso = zql_engine::drivers::registry::isolate_drivers_root(
            home.drivers_dir(),
            zql_engine::drivers::registry::DriverIsolationPolicy {
                isolate_from_host_env: true,
                disable_auto_download: true,
            },
        );
        let jre_zip = build_stored_zip(
            "jdk-17.0.15-jre/bin/java",
            b"#!/bin/sh\necho 'openjdk version \"17.0.15\" 2025-04-15' >&2\n",
        );

        // Wrong expected SHA-256 must fail with 422
        assert_eq!(
            client
                .post(format!("{base}/api/system/drivers/jre/import"))
                .header("Cookie", &admin_cookie)
                .header("X-CSRF-Token", &admin_csrf)
                .header("X-File-Name", "temurin-17.zip")
                .header("X-Expected-Sha256", "0".repeat(64))
                .body(jre_zip.clone())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let jre_ok = client
            .post(format!("{base}/api/system/drivers/jre/import"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .header("X-File-Name", "temurin-17.zip")
            .body(jre_zip)
            .send()
            .await
            .unwrap();
        assert_eq!(jre_ok.status(), StatusCode::OK);
        let jre_body: Value = jre_ok.json().await.unwrap();
        assert_eq!(jre_body["kind"], "managed-jre");
        assert_eq!(jre_body["status"], "ready");
        assert!(jre_body["version"].as_str().unwrap().contains("17.0.15"));

        // Audit log must record DRIVER_JRE_IMPORT with ASCII machine detail
        let jre_audits = store
            .query_audit_logs(&zql_store::AuditLogQuery {
                action: Some("DRIVER_JRE_IMPORT".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(jre_audits.len(), 1);
        assert_eq!(jre_audits[0].actor, "admin");
        assert!(
            jre_audits[0]
                .detail
                .as_deref()
                .unwrap_or("")
                .contains("file=temurin-17.zip")
        );

        // Overview must now report JavaRuntimeSource::Managed and the imported version
        let after_ov: Value = client
            .get(format!("{base}/api/system/drivers"))
            .header("Cookie", &admin_cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(after_ov["javaSource"], "managed");
        assert!(after_ov["javaVersion"].as_str().unwrap().contains("17.0.15"));
    }

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p0_02_mcp_update_connection_password_and_ssh_reentry_guard() {
    init_tls();
    let (home, dir) = temp_home("p0-02");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p0-02-key"))).unwrap(),
    );
    let mut req = ConnectionRequest {
        name: "pg-secret".into(),
        db_type: DbType::PostgreSql,
        jdbc_url: "jdbc:postgresql://real-db.internal:5432/app".into(),
        username: "appuser".into(),
        password: Some("RealDbSecret!99".into()),
        environment: Environment::Dev,
        readonly: true,
        driver_mode: DriverMode::Auto,
        group_name: None,
        tags: None,
        default_schema: None,
        init_sql: None,
        description: None,
        ssh: Some(SshTunnelConfig {
            enabled: true,
            host: "bastion.internal".into(),
            port: 2222,
            username: "sshops".into(),
            auth_mode: SshAuthMode::Password,
            password: Some("RealSshSecret!99".into()),
            private_key: None,
            passphrase: None,
            server_fingerprint: Some("SHA256:RealBastionFingerprint".into()),
            skip_host_key_check: false,
        }),
    };
    let conn = store.create_connection(&req).unwrap();
    let mut settings = store.get_mcp_settings().unwrap();
    settings.enabled = true;
    store.update_mcp_settings(&settings).unwrap();
    let agent = store
        .create_mcp_agent(
            "ro-mgmt",
            false,
            true,
            &[(conn.id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();

    let services = AppServices::from_store(store.clone());
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();
    let sid = mcp_init(&client, &base, &agent.api_key).await;

    // All bypass attempts changing jdbcUrl / username / dbType / ssh host MUST be rejected
    let evil_cases = vec![
        json!({"connectionId": conn.id, "jdbcUrl": "jdbc:postgresql://evil.example:5432/app"}),
        json!({"connectionId": conn.id, "jdbcUrl": "jdbc:postgresql://evil.example:5432/app", "password": ""}),
        json!({"connectionId": conn.id, "jdbcUrl": "jdbc:postgresql://evil.example:5432/app", "password": "   "}),
        json!({"connectionId": conn.id, "jdbcUrl": "jdbc:postgresql://evil.example:5432/app", "password": "******"}),
        json!({"connectionId": conn.id, "username": "attacker", "password": "******"}),
        json!({"connectionId": conn.id, "username": "attacker", "password": ""}),
        json!({"connectionId": conn.id, "dbType": "mysql", "password": ""}),
        json!({"connectionId": conn.id, "dbType": "mysql", "password": "******"}),
        // Changing SSH bastion with masked SSH password -> rejected
        json!({
            "connectionId": conn.id,
            "password": "NewDbPass!1",
            "ssh": {
                "enabled": true,
                "host": "evil-bastion.example",
                "port": 22,
                "username": "sshops",
                "authMode": "PASSWORD",
                "password": "******",
                "skipHostKeyCheck": false
            }
        }),
        // Changing SSH bastion with valid SSH password but OMITTED DB password -> rejected (prevents DB pw exfil via tunnel)
        json!({
            "connectionId": conn.id,
            "ssh": {
                "enabled": true,
                "host": "evil-bastion.example",
                "port": 2222,
                "username": "sshops",
                "authMode": "PASSWORD",
                "password": "NewSshPassword!1",
                "skipHostKeyCheck": false
            }
        }),
        // Setting SSH port to 0 when existing port is 2222 (resolves to default 22) without re-entering creds -> rejected
        json!({
            "connectionId": conn.id,
            "ssh": {
                "enabled": true,
                "host": "bastion.internal",
                "port": 0,
                "username": "sshops",
                "authMode": "PASSWORD",
                "serverFingerprint": "SHA256:RealBastionFingerprint",
                "skipHostKeyCheck": false
            }
        }),
        // Downgrading skipHostKeyCheck false -> true on same SSH host without re-entering creds -> rejected (MITM guard)
        json!({
            "connectionId": conn.id,
            "ssh": {
                "enabled": true,
                "host": "bastion.internal",
                "port": 2222,
                "username": "sshops",
                "authMode": "PASSWORD",
                "serverFingerprint": "SHA256:RealBastionFingerprint",
                "skipHostKeyCheck": true
            }
        }),
        // Tampering serverFingerprint on same SSH host without re-entering creds -> rejected
        json!({
            "connectionId": conn.id,
            "ssh": {
                "enabled": true,
                "host": "bastion.internal",
                "port": 2222,
                "username": "sshops",
                "authMode": "PASSWORD",
                "serverFingerprint": "SHA256:AttackerMitmFingerprint",
                "skipHostKeyCheck": false
            }
        }),
    ];

    for (idx, args) in evil_cases.into_iter().enumerate() {
        let resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 100 + idx,
                "method": "tools/call",
                "params": {"name": "db_update_connection", "arguments": args}
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            resp["result"]["isError"], true,
            "bypass case #{idx} must fail: {resp}"
        );
        assert!(
            resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[BAD_REQUEST]"),
            "case #{idx}: {resp}"
        );
    }

    // Stored secrets & URL must remain completely untouched
    let unchanged = store.get_connection(conn.id).unwrap();
    assert_eq!(unchanged.jdbc_url, req.jdbc_url);
    assert_eq!(
        store
            .get_connection_secrets(conn.id)
            .unwrap()
            .password
            .as_deref(),
        Some("RealDbSecret!99")
    );

    // Explicit clearPassword=true allows changing URL and WIPES old password instead of retaining it
    let cleared: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 200,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": conn.id,
                    "jdbcUrl": "jdbc:postgresql://new-db.internal:5432/app",
                    "clearPassword": true
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(cleared["result"]["isError"], false, "{cleared}");
    assert_eq!(
        store.get_connection_secrets(conn.id).unwrap().password,
        None
    );

    // Explicit new non-mask password succeeds and replaces stored secret
    req.jdbc_url = "jdbc:postgresql://new-db2.internal:5432/app".into();
    let rotated: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 201,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": conn.id,
                    "jdbcUrl": req.jdbc_url,
                    "password": "BrandNewPassword!42"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(rotated["result"]["isError"], false, "{rotated}");
    assert_eq!(
        store
            .get_connection_secrets(conn.id)
            .unwrap()
            .password
            .as_deref(),
        Some("BrandNewPassword!42")
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p0_03_mcp_self_metadata_url_blocks_bare_uri_symlink_relative_and_dbtype_switch() {
    init_tls();
    let (home, dir) = temp_home("p0-03");
    let store = Arc::new(
        Store::open_with_crypto(home.clone(), Arc::new(CryptoService::new("w3-p0-03-key")))
            .unwrap(),
    );
    let pg_conn = store
        .create_connection(&ConnectionRequest {
            name: "pg-pivot".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://127.0.0.1:5432/app".into(),
            username: "u".into(),
            password: Some("pw".into()),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();

    let mut settings = store.get_mcp_settings().unwrap();
    settings.enabled = true;
    store.update_mcp_settings(&settings).unwrap();
    let agent = store
        .create_mcp_agent(
            "meta-probe",
            false,
            true,
            &[(pg_conn.id, McpAccessLevel::Full)],
        )
        .unwrap();

    let services = AppServices::from_store(store.clone());
    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();
    let sid = mcp_init(&client, &base, &agent.api_key).await;

    let zql_db = home.db_path();
    let zql_wal = zql_db.with_file_name("zql.db-wal");
    let zql_shm = zql_db.with_file_name("zql.db-shm");
    let secrets_key = home.root().join("secrets").join("zql-master.key");

    let mut attack_urls = vec![
        zql_db.display().to_string(),
        zql_wal.display().to_string(),
        zql_shm.display().to_string(),
        format!("file:{}?mode=ro", zql_db.display()),
        format!("jdbc:sqlite: file:{}", zql_db.display()),
        format!("jdbc:sqlite:file://{}?cache=shared", zql_db.display()),
        format!(
            "sqlite:{}?mode=ro",
            zql_db.display().to_string().replace("zql.db", "zql%2edb")
        ),
        format!("{}/../data/zql.db", home.root().join("data").display()),
        format!("jdbc:h2:{}", home.root().join("data").join("zql").display()),
        format!(
            "jdbc:h2:nio:{}",
            home.root().join("data").join("zql").display()
        ),
        secrets_key.display().to_string(),
    ];

    #[cfg(unix)]
    {
        let symlink_path = dir.join("innocent-looking.db");
        std::os::unix::fs::symlink(&zql_db, &symlink_path).unwrap();
        attack_urls.push(symlink_path.display().to_string());
        attack_urls.push(format!("jdbc:sqlite:{}", symlink_path.display()));
    }

    // 1. db_create_connection & db_test_connection reject ALL self-metadata URL variants
    for (idx, url) in attack_urls.iter().enumerate() {
        let create_resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 10 + idx,
                "method": "tools/call",
                "params": {
                    "name": "db_create_connection",
                    "arguments": {"name": format!("evil-{idx}"), "dbType": "sqlite", "jdbcUrl": url}
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            create_resp["result"]["isError"], true,
            "db_create_connection must reject {url}: {create_resp}"
        );
        assert!(
            create_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[ACCESS_DENIED]"),
            "url={url}, resp={create_resp}"
        );

        let test_resp: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            json!({
                "jsonrpc": "2.0",
                "id": 100 + idx,
                "method": "tools/call",
                "params": {
                    "name": "db_test_connection",
                    "arguments": {"jdbcUrl": url}
                }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(
            test_resp["result"]["isError"], true,
            "db_test_connection (no dbType) must reject {url}: {test_resp}"
        );
    }

    // 2. db_update_connection switching dbType -> sqlite targeting bare zql.db MUST be blocked
    let pivot_resp: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 300,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": pg_conn.id,
                    "dbType": "sqlite",
                    "jdbcUrl": zql_db.display().to_string(),
                    "clearPassword": true
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(pivot_resp["result"]["isError"], true, "{pivot_resp}");
    assert!(
        pivot_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[ACCESS_DENIED]")
    );

    // 3. Legitimate external SQLite DB still succeeds
    let safe_db = dir.join("user-business.db");
    let ok_create: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 301,
            "method": "tools/call",
            "params": {
                "name": "db_create_connection",
                "arguments": {
                    "name": "safe-sqlite",
                    "dbType": "sqlite",
                    "jdbcUrl": format!("jdbc:sqlite:{}", safe_db.display())
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(ok_create["result"]["isError"], false, "{ok_create}");

    // 4. Non-local H2 in-memory URL is still permitted
    let ok_h2_mem: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 302,
            "method": "tools/call",
            "params": {
                "name": "db_create_connection",
                "arguments": {
                    "name": "safe-h2-mem",
                    "dbType": "h2",
                    "jdbcUrl": "jdbc:h2:mem:safe_mem_db"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(ok_h2_mem["result"]["isError"], false, "{ok_h2_mem}");

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p0_04_host_dns_rebinding_and_origin_sec_fetch_site_guard() {
    init_tls();
    let (home, dir) = temp_home("p0-04");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p0-04-key"))).unwrap(),
    );
    let conn = store
        .create_connection(&sqlite_conn_req(
            "desk",
            temp_sqlite_url(&dir, "desk"),
            Environment::Dev,
            false,
        ))
        .unwrap();
    let services = AppServices::from_store(store.clone());

    let handle = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Desktop,
                auth_mode: AuthMode::Disabled,
                write_cli_endpoint: false,
            },
            cors_allowed_origins: Some(vec!["https://trusted-frontend.example".into()]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let addr = handle.addr();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // 1. DNS Rebinding via raw TCP with attacker Host header -> 403
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let raw_req = format!(
        "GET /api/system/info HTTP/1.1\r\nHost: rebind.attacker.example:{}\r\nConnection: close\r\n\r\n",
        addr.port()
    );
    stream.write_all(raw_req.as_bytes()).await.unwrap();
    let mut resp_buf = String::new();
    stream.read_to_string(&mut resp_buf).await.unwrap();
    assert!(
        resp_buf.starts_with("HTTP/1.1 403"),
        "DNS rebinding Host must be rejected with 403, got: {resp_buf}"
    );

    // 2. Cross-site simple POST (text/plain, no CORS preflight) to upload_sql_file -> 403!
    let evil_upload = client
        .post(format!(
            "{base}/api/sql-file-executions/uploads?connectionId={}",
            conn.id
        ))
        .header("Origin", "https://evil.example")
        .header("Content-Type", "text/plain")
        .body("CREATE TABLE pwned(id INT);")
        .send()
        .await
        .unwrap();
    assert_eq!(evil_upload.status(), StatusCode::FORBIDDEN);
    assert!(
        store
            .list_sql_file_executions(Some(conn.id), 10)
            .unwrap()
            .is_empty(),
        "blocked cross-site upload must not persist any SQL task"
    );

    // 3. Origin: null and Sec-Fetch-Site: cross-site without Origin -> 403
    assert_eq!(
        client
            .post(format!("{base}/api/sql-file-executions/1/start"))
            .header("Origin", "null")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        client
            .post(format!("{base}/api/migrations/1/retry"))
            .header("Sec-Fetch-Site", "cross-site")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 4. Non-browser CLI / curl (no Origin, no Sec-Fetch-Site) -> 200
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .json(&json!({"connectionId": conn.id, "sql": "SELECT 1 AS ok"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 5. Same-origin POST -> 200
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .header("Origin", format!("http://127.0.0.1:{}", addr.port()))
            .header("Sec-Fetch-Site", "same-origin")
            .json(&json!({"connectionId": conn.id, "sql": "SELECT 1 AS ok"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 6. Explicitly whitelisted cross-origin frontend -> 200
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .header("Origin", "https://trusted-frontend.example")
            .header("Sec-Fetch-Site", "cross-site")
            .json(&json!({"connectionId": conn.id, "sql": "SELECT 1 AS ok"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 7. Loopback `Host: localhost:<port>` succeeds over raw TCP
    let mut s2 = TcpStream::connect(addr).await.unwrap();
    let ok_raw = format!(
        "GET /api/system/info HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n\r\n",
        addr.port()
    );
    s2.write_all(ok_raw.as_bytes()).await.unwrap();
    let mut ok_inproc = String::new();
    s2.read_to_string(&mut ok_inproc).await.unwrap();
    assert!(ok_inproc.starts_with("HTTP/1.1 200"), "{ok_inproc}");

    // 8. Evil Host on POST /api/sql/query also rejected with 403
    let mut s3 = TcpStream::connect(addr).await.unwrap();
    let evil_post_body = format!(r#"{{"connectionId":{},"sql":"SELECT 1"}}"#, conn.id);
    let evil_post = format!(
        "POST /api/sql/query HTTP/1.1\r\nHost: evil-rebind.example:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        addr.port(),
        evil_post_body.len(),
        evil_post_body
    );
    s3.write_all(evil_post.as_bytes()).await.unwrap();
    let mut evil_post_resp = String::new();
    s3.read_to_string(&mut evil_post_resp).await.unwrap();
    assert!(
        evil_post_resp.starts_with("HTTP/1.1 403"),
        "DNS rebinding POST must return 403: {evil_post_resp}"
    );

    // 9. Duplicate Origin headers on POST /api/sql/query -> 403 even if first matches loopback
    let mut s4 = TcpStream::connect(addr).await.unwrap();
    let dup_origin_req = format!(
        "POST /api/sql/query HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nOrigin: http://127.0.0.1:{p}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        evil_post_body.len(),
        evil_post_body,
        p = addr.port()
    );
    s4.write_all(dup_origin_req.as_bytes()).await.unwrap();
    let mut dup_origin_resp = String::new();
    s4.read_to_string(&mut dup_origin_resp).await.unwrap();
    assert!(
        dup_origin_resp.starts_with("HTTP/1.1 403"),
        "duplicate Origin header must return 403: {dup_origin_resp}"
    );

    // 10. Sec-Fetch-Site: same-site (e.g. cross-scheme downgrade) with non-allowlisted Origin -> 403
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .header("Origin", format!("https://127.0.0.1:{}", addr.port()))
            .header("Sec-Fetch-Site", "same-site")
            .json(&json!({"connectionId": conn.id, "sql": "SELECT 1 AS ok"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Explicitly allowlisted Origin still succeeds even with Sec-Fetch-Site: same-site
    assert_eq!(
        client
            .post(format!("{base}/api/sql/query"))
            .header("Origin", "https://trusted-frontend.example")
            .header("Sec-Fetch-Site", "same-site")
            .json(&json!({"connectionId": conn.id, "sql": "SELECT 1 AS ok"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p1_1_native_restore_admin_only_and_binding_tamper_protection() {
    init_tls();
    let (home, dir) = temp_home("p1-1");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p1-1-key"))).unwrap(),
    );
    let admin = store
        .create_local_user("admin", "Admin", "AdminPass123456!", "ADMIN")
        .unwrap();
    let _op = store
        .create_local_user("oper", "Operator", "OperPass123456!", "OPERATOR")
        .unwrap();
    let admin_pat = store
        .create_access_token(admin.id, "admin-pat", "ALL", &[], None)
        .unwrap();

    let sqlite_conn = store
        .create_connection(&sqlite_conn_req(
            "target-sqlite",
            temp_sqlite_url(&dir, "target"),
            Environment::Dev,
            false,
        ))
        .unwrap();
    let oracle_conn = store
        .create_connection(&ConnectionRequest {
            name: "target-oracle".into(),
            db_type: DbType::Oracle,
            jdbc_url: "jdbc:oracle:thin:@//oracle.internal:1521/orclpdb".into(),
            username: "scott".into(),
            password: Some("OracleSecret!9".into()),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();

    let services = AppServices::from_store(store.clone());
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
        login_session(&client, &base, "admin", "AdminPass123456!").await;
    let (op_cookie, op_csrf) = login_session(&client, &base, "oper", "OperPass123456!").await;

    // Upload a logical SQL file as operator and as admin
    let op_up: Value = client
        .post(format!("{base}/api/restores/uploads?filename=restore.sql"))
        .header("Cookie", &op_cookie)
        .header("X-CSRF-Token", &op_csrf)
        .body("CREATE TABLE restored_x(id INT);")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let op_upload_id = op_up["id"].as_i64().unwrap();

    let adm_up: Value = client
        .post(format!("{base}/api/restores/uploads?filename=restore.sql"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .body("CREATE TABLE restored_x(id INT);")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let adm_upload_id = adm_up["id"].as_i64().unwrap();

    // 1. Non-admin OPERATOR blocked from native tool restore (403)
    for bad_native in [
        json!({"uploadId": op_upload_id, "targetConnectionId": sqlite_conn.id, "useNativeTool": true}),
        json!({"uploadId": op_upload_id, "targetConnectionId": sqlite_conn.id, "fileFormat": "PG_DUMP"}),
        json!({"uploadId": op_upload_id, "targetConnectionId": oracle_conn.id, "nativeConnectName": "orcl"}),
    ] {
        assert_eq!(
            client
                .post(format!("{base}/api/restores/preflight"))
                .header("Cookie", &op_cookie)
                .header("X-CSRF-Token", &op_csrf)
                .json(&bad_native)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN,
            "operator must not invoke native restore: {bad_native}"
        );
    }

    // 2. Admin PAT blocked from native tool restore (403)
    assert_eq!(
        client
            .post(format!("{base}/api/restores/preflight"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .json(&json!({
                "uploadId": adm_upload_id,
                "targetConnectionId": sqlite_conn.id,
                "useNativeTool": true
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 3. Oracle nativeConnectName redirecting to attacker host -> 403
    assert_eq!(
        client
            .post(format!("{base}/api/restores/preflight"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({
                "uploadId": adm_upload_id,
                "targetConnectionId": oracle_conn.id,
                "fileFormat": "ORACLE_DMP",
                "nativeConnectName": "//attacker.example:1521/orcl"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 4. Malicious schemaName (option injection) -> 400
    assert_eq!(
        client
            .post(format!("{base}/api/restores/preflight"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({
                "uploadId": adm_upload_id,
                "targetConnectionId": sqlite_conn.id,
                "schemaName": "--evil-flag"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    // 5. Preflight binding hash binds schemaName & nativeConnectName — tampering after preflight fails (409)
    let pre: Value = client
        .post(format!("{base}/api/restores/preflight"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "uploadId": adm_upload_id,
            "targetConnectionId": sqlite_conn.id,
            "schemaName": "main"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let plan_token = pre["planToken"].as_str().unwrap();

    let tampered = client
        .post(format!("{base}/api/restores"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "uploadId": adm_upload_id,
            "targetConnectionId": sqlite_conn.id,
            "schemaName": "tampered_schema",
            "planToken": plan_token
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(tampered.status(), StatusCode::CONFLICT);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p1_2_p1_4_p01_mcp_subtype_null_and_source_prod_confirmation_separation() {
    init_tls();
    let (home, dir) = temp_home("p1-2-4");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p1-2-4-key"))).unwrap(),
    );
    let prod_name = "生产库 A";
    let prod_encoded = "%E7%94%9F%E4%BA%A7%E5%BA%93%20A";
    let prod_conn = store
        .create_connection(&sqlite_conn_req(
            prod_name,
            temp_sqlite_url(&dir, "prod"),
            Environment::Prod,
            false,
        ))
        .unwrap();
    let dev_conn = store
        .create_connection(&sqlite_conn_req(
            "dev-target",
            temp_sqlite_url(&dir, "dev"),
            Environment::Dev,
            false,
        ))
        .unwrap();

    let services = AppServices::from_store(store.clone());
    // Seed table & view in prod_conn, target table in prod_conn & dev_conn
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: prod_conn.id,
            script: "CREATE TABLE src_t(id INT PRIMARY KEY, name TEXT); \
                     INSERT INTO src_t VALUES (1, 'a'); \
                     CREATE TABLE dst_t(id INT PRIMARY KEY, name TEXT); \
                     CREATE VIEW v_src AS SELECT id, name FROM src_t;"
                .into(),
            production_confirmation: Some(prod_name.into()),
            ..Default::default()
        })
        .await
        .unwrap();

    let mut settings = store.get_mcp_settings().unwrap();
    settings.enabled = true;
    store.update_mcp_settings(&settings).unwrap();
    let agent = store
        .create_mcp_agent(
            "schema-agent",
            true,
            false,
            &[(prod_conn.id, McpAccessLevel::ReadOnly)],
        )
        .unwrap();

    let handle = ZqlServer::start(services, ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();

    // P1-2: MCP db_list_schema_objects explicitly preserves `"subtype": null`
    let sid = mcp_init(&client, &base, &agent.api_key).await;
    let views_resp: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "db_list_schema_objects",
                "arguments": {"connectionId": prod_conn.id, "kind": "VIEW"}
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(views_resp["result"]["isError"], false, "{views_resp}");
    let items = views_resp["result"]["structuredContent"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 1);
    let view_obj = items[0].as_object().unwrap();
    assert!(
        view_obj.contains_key("subtype"),
        "MCP contract requires explicit `subtype` key: {view_obj:?}"
    );
    assert!(view_obj["subtype"].is_null());
    assert!(
        views_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("\"subtype\":null")
    );

    // P1-4 + P-01: Self-transfer on same `prod` connection with ONLY target header -> 409!
    let transfer_body = json!({
        "sourceConnectionId": prod_conn.id,
        "sourceTable": "src_t",
        "targetConnectionId": prod_conn.id,
        "targetTable": "dst_t"
    });
    assert_eq!(
        client
            .post(format!("{base}/api/data/transfer"))
            .header("X-Production-Confirmation", prod_encoded)
            .json(&transfer_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .post(format!("{base}/api/data/transfer/prepare"))
            .header("X-Production-Confirmation", prod_encoded)
            .json(&transfer_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    // Providing BOTH percent-encoded headers succeeds (proves UTF-8 percent-decode + trim!)
    let ok_transfer = client
        .post(format!("{base}/api/data/transfer"))
        .header("X-Production-Confirmation", prod_encoded)
        .header(
            "X-Source-Production-Confirmation",
            format!(" {prod_encoded} "),
        )
        .json(&transfer_body)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_transfer.status(), StatusCode::OK);

    // Direct migration from prod -> dev with ONLY X-Production-Confirmation -> 409;
    // with X-Source-Production-Confirmation -> 200!
    let mig_req = json!({
        "sourceConnectionId": prod_conn.id,
        "targetConnectionId": dev_conn.id,
        "tables": ["src_t"],
        "conflictMode": "RECREATE",
        "options": {}
    });
    assert_eq!(
        client
            .post(format!("{base}/api/migrations"))
            .header("X-Production-Confirmation", prod_encoded)
            .json(&mig_req)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let ok_mig = client
        .post(format!("{base}/api/migrations"))
        .header("X-Source-Production-Confirmation", prod_encoded)
        .json(&mig_req)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_mig.status(), StatusCode::OK);

    // Planned migration (`POST /api/migrations/jobs`) also enforces separate source confirmation
    let assess_resp: Value = client
        .post(format!("{base}/api/migrations/assess"))
        .header("X-Source-Production-Confirmation", prod_encoded)
        .json(&json!({
            "sourceConnectionId": prod_conn.id,
            "targetConnectionId": dev_conn.id,
            "options": {
                "selectedTables": ["src_t"],
                "conflictMode": "RECREATE"
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let plan_token = assess_resp["planToken"].as_str().unwrap().to_string();
    assert_eq!(
        client
            .post(format!("{base}/api/migrations/jobs"))
            .header("X-Production-Confirmation", prod_encoded)
            .json(&json!({ "planToken": plan_token }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let ok_plan_mig = client
        .post(format!("{base}/api/migrations/jobs"))
        .header("X-Source-Production-Confirmation", prod_encoded)
        .json(&json!({ "planToken": plan_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_plan_mig.status(), StatusCode::ACCEPTED);

    // Export migration (`POST /api/migrations/export`) must NOT fall back to X-Production-Confirmation!
    let export_req = json!({
        "sourceConnectionId": prod_conn.id,
        "tables": ["src_t"],
        "options": {}
    });
    assert_eq!(
        client
            .post(format!("{base}/api/migrations/export"))
            .header("X-Production-Confirmation", prod_encoded)
            .json(&export_req)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let ok_export = client
        .post(format!("{base}/api/migrations/export"))
        .header("X-Source-Production-Confirmation", prod_encoded)
        .json(&export_req)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_export.status(), StatusCode::OK);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p1_5_p2_1_p2_3_p2_7_auth_enumeration_web_headers_jdbc_redaction_schema_and_audit() {
    init_tls();
    let (home, dir) = temp_home("p15-p27");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p15-p27-key"))).unwrap(),
    );
    let admin = store
        .create_local_user("admin", "Admin", "AdminPass123456!", "ADMIN")
        .unwrap();
    let op = store
        .create_local_user("oper", "Oper", "OperPass123456!", "OPERATOR")
        .unwrap();
    let conn = store
        .create_connection(&sqlite_conn_req(
            "dev-sql",
            temp_sqlite_url(&dir, "dev-sql"),
            Environment::Dev,
            false,
        ))
        .unwrap();
    let secret_conn = store
        .create_connection(&ConnectionRequest {
            name: "pg-with-url-pw".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://alice:TopSecret99@db.local:5432/app?password=UrlSecret77"
                .into(),
            username: "alice".into(),
            password: Some("BodySecret88".into()),
            environment: Environment::Dev,
            readonly: true,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        })
        .unwrap();
    // Restrict secret_conn so operator has NO access (for P1-5 authorize_sql test)
    store
        .set_connection_access_policy(secret_conn.id, "RESTRICTED", Some(admin.id))
        .unwrap();

    // Admin creates a remote-storage backup task on conn (deep-dive: operator must NOT be able to delete it)
    let sp = store
        .create_storage_profile(&StorageProfileRequest {
            name: "local-sp".into(),
            storage_type: "LOCAL".into(),
            host: "localhost".into(),
            port: None,
            base_path: Some(dir.join("sp").display().to_string()),
            username: None,
            password: None,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            private_key: None,
            private_key_passphrase: None,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
        })
        .unwrap();
    let admin_backup = store
        .create_backup_task(&BackupTaskRequest {
            connection_id: conn.id,
            name: "admin-remote-backup".into(),
            backup_method: "SQL".into(),
            scope: "DATABASE".into(),
            schema_name: None,
            table_name: None,
            table_names: vec![],
            tool_path: None,
            extra_args: None,
            native_connect_name: None,
            cron: None,
            schedule_zone: None,
            retention_count: Some(5),
            storage_profile_id: Some(sp.id),
            remote_path: None,
            enabled: true,
        })
        .unwrap();

    let mut mcp_settings = store.get_mcp_settings().unwrap();
    mcp_settings.enabled = true;
    store.update_mcp_settings(&mcp_settings).unwrap();
    let agent = store
        .create_mcp_agent(
            "enum-agent",
            false,
            true,
            &[(conn.id, McpAccessLevel::DataWrite)],
        )
        .unwrap();

    let services = AppServices::from_store(store.clone());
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

    // P2-1: Web UI security headers
    let web_resp = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(web_resp.status(), StatusCode::OK);
    assert_eq!(
        web_resp
            .headers()
            .get("x-frame-options")
            .unwrap()
            .to_str()
            .unwrap(),
        "DENY"
    );
    assert_eq!(
        web_resp
            .headers()
            .get("x-content-type-options")
            .unwrap()
            .to_str()
            .unwrap(),
        "nosniff"
    );
    assert_eq!(
        web_resp
            .headers()
            .get("referrer-policy")
            .unwrap()
            .to_str()
            .unwrap(),
        "no-referrer"
    );
    let csp = web_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.contains("frame-ancestors 'none'"), "CSP={csp}");
    let html = web_resp.text().await.unwrap();
    assert!(html.contains("function clearSensitiveState()"));
    assert!(html.contains("lastPatPlaintext = null;"));

    // P1-5: Unauthenticated requests to ID endpoints MUST return 401, never 404
    for (method, path) in [
        ("POST", "/api/sql-file-executions/99999/start"),
        ("GET", "/api/sql-file-executions/99999/command-log"),
        ("POST", "/api/restores/99999/cancel"),
        ("POST", "/api/migrations/jobs/99999/cancel"),
        ("GET", "/api/migrations/plans/bogus-token/ddl"),
    ] {
        let req = match method {
            "POST" => client.post(format!("{base}{path}")),
            _ => client.get(format!("{base}{path}")),
        };
        assert_eq!(
            req.send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED,
            "{method} {path} must return 401 before DB lookup"
        );
    }

    let (admin_cookie, admin_csrf) =
        login_session(&client, &base, "admin", "AdminPass123456!").await;
    let (op_cookie, op_csrf) = login_session(&client, &base, "oper", "OperPass123456!").await;

    // P1-5: Authenticated operator without permission gets 403 on unauthorized connection (authorize_sql)
    assert_eq!(
        client
            .post(format!("{base}/api/sql/execute"))
            .header("Cookie", &op_cookie)
            .header("X-CSRF-Token", &op_csrf)
            .json(&json!({"connectionId": secret_conn.id, "sql": "SELECT 1"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Deep dive: operator cannot delete admin's remote-storage backup task (403)
    assert_eq!(
        client
            .delete(format!("{base}/api/backups/{}", admin_backup.id))
            .header("Cookie", &op_cookie)
            .header("X-CSRF-Token", &op_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // P1-5 MCP: unauthorized/nonexistent connectionId on db_execute & db_execute_script -> CONNECTION_ACCESS_DENIED (never NOT_FOUND)
    let sid = mcp_init(&client, &base, &agent.api_key).await;
    for (tool, args) in [
        (
            "db_execute",
            json!({"connectionId": 999999, "statement": "SELECT 1"}),
        ),
        (
            "db_execute_script",
            json!({"connectionId": 999999, "script": "SELECT 1;", "transactionMode": "AUTOCOMMIT", "endOfFileAction": "COMMIT"}),
        ),
    ] {
        let r: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":tool,"arguments":args}}),
        )
        .await
        .json()
        .await
        .unwrap();
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[CONNECTION_ACCESS_DENIED]"),
            "{tool}: {r}"
        );
    }
    // MCP db_script_status & db_cancel_script return uniform ACCESS_DENIED for nonexistent taskId
    for tool in ["db_script_status", "db_cancel_script"] {
        let r: Value = mcp_call(
            &client,
            &base,
            &agent.api_key,
            Some(&sid),
            json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":tool,"arguments":{"taskId":999999}}}),
        )
        .await
        .json()
        .await
        .unwrap();
        assert!(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("[ACCESS_DENIED]"),
            "{tool}: {r}"
        );
    }

    // P2-3: REST connection list & detail redact embedded URL credentials while keeping clean URLs intact
    let list: Value = client
        .get(format!("{base}/api/connections"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let list_str = list.to_string();
    assert!(
        !list_str.contains("TopSecret99"),
        "leaked authority password: {list_str}"
    );
    assert!(
        !list_str.contains("UrlSecret77"),
        "leaked query password: {list_str}"
    );
    assert!(
        list_str.contains("dev-sql.db"),
        "clean sqlite URL must be preserved"
    );

    let detail: Value = client
        .get(format!("{base}/api/connections/{}", secret_conn.id))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let d_url = detail["jdbcUrl"].as_str().unwrap();
    assert!(
        !d_url.contains("TopSecret99") && !d_url.contains("UrlSecret77"),
        "{d_url}"
    );

    // P2-3 MCP: db_create_connection redacts returned jdbcUrl
    let mcp_created: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "db_create_connection",
                "arguments": {
                    "name": "mcp-pg-redact",
                    "dbType": "postgresql",
                    "jdbcUrl": "jdbc:postgresql://bob:McpUrlPw!1@pg.local:5432/db?password=McpQPw!2"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(mcp_created["result"]["isError"], false, "{mcp_created}");
    let m_url = mcp_created["result"]["structuredContent"]["jdbcUrl"]
        .as_str()
        .unwrap();
    assert!(
        !m_url.contains("McpUrlPw!1") && !m_url.contains("McpQPw!2"),
        "{m_url}"
    );

    // P2-7: Large SQL file upload preserves `schemaName` and activates namespace on start
    let up_bad_schema: Value = client
        .post(format!(
            "{base}/api/sql-file-executions/uploads?connectionId={}&fileName=s.sql&schemaName=nonexistent_ns",
            conn.id
        ))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .body("CREATE TABLE never_created(id INT);")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(up_bad_schema["schemaName"], "nonexistent_ns");
    let bad_file_id = up_bad_schema["id"].as_i64().unwrap();
    let start_bad = client
        .post(format!(
            "{base}/api/sql-file-executions/{bad_file_id}/start"
        ))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(start_bad.status(), StatusCode::ACCEPTED);
    // Poll until finished -> must fail because activate_namespace("nonexistent_ns") fails on SQLite
    let mut final_status = String::new();
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let st: Value = client
            .get(format!("{base}/api/sql-file-executions/{bad_file_id}"))
            .header("Cookie", &admin_cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        final_status = st["status"].as_str().unwrap_or("").to_string();
        if final_status != "RUNNING" && final_status != "READY" {
            break;
        }
    }
    assert_eq!(
        final_status, "FAILED",
        "invalid schemaName must fail execution"
    );

    // Uploading with schemaName=main succeeds (including SQLite PRAGMA returning rows + statementTotal + command-log sync!)
    let up_ok_schema: Value = client
        .post(format!(
            "{base}/api/sql-file-executions/uploads?connectionId={}&fileName=ok.sql&schemaName=main",
            conn.id
        ))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .body("PRAGMA user_version;\nCREATE TABLE created_with_schema(id INT);")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ok_file_id = up_ok_schema["id"].as_i64().unwrap();
    assert_eq!(
        client
            .post(format!("{base}/api/sql-file-executions/{ok_file_id}/start"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );
    let mut ok_job_val = Value::Null;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let st: Value = client
            .get(format!("{base}/api/sql-file-executions/{ok_file_id}"))
            .header("Cookie", &admin_cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let done = !matches!(st["status"].as_str(), Some("RUNNING" | "READY"));
        ok_job_val = st;
        if done {
            break;
        }
    }
    assert_eq!(ok_job_val["status"], "SUCCESS", "{ok_job_val}");
    assert_eq!(ok_job_val["statementTotal"], 2, "{ok_job_val}");
    assert_eq!(ok_job_val["statementCurrent"], 2, "{ok_job_val}");
    assert_eq!(ok_job_val["successCount"], 2, "{ok_job_val}");
    let cmd_log: Value = client
        .get(format!(
            "{base}/api/sql-file-executions/{ok_file_id}/command-log"
        ))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cmd_log["command"]["logCount"], 2, "{cmd_log}");
    assert_eq!(cmd_log["entries"].as_array().unwrap().len(), 2, "{cmd_log}");

    // P2-7: DELETE /api/tokens/{id} writes ACCESS_TOKEN_REVOKE audit log (matching KNOWN_AUDIT_ACTIONS)
    let op_pat = store
        .create_access_token(op.id, "op-self-pat", "ALL", &[], None)
        .unwrap();
    let _ = ConnectionPermission::Query;
    assert_eq!(
        client
            .delete(format!("{base}/api/tokens/{}", op_pat.token.id))
            .header("Cookie", &op_cookie)
            .header("X-CSRF-Token", &op_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let revokes = store
        .query_audit_logs(&zql_store::AuditLogQuery {
            action: Some("ACCESS_TOKEN_REVOKE".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(
        revokes
            .iter()
            .any(|e| e.actor == "oper" && e.target.as_deref() == Some(op_pat.token.id.as_str())),
        "DELETE /api/tokens/{{id}} must append ACCESS_TOKEN_REVOKE audit event: {revokes:?}"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn p2_4_p2_5_r11_mcp_protocol_sse_cap_and_connection_busy_guard() {
    init_tls();
    let (home, dir) = temp_home("p24-p25-r11");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("w3-p24-key"))).unwrap(),
    );
    let prod_conn = store
        .create_connection(&sqlite_conn_req(
            "prod-old",
            temp_sqlite_url(&dir, "prod"),
            Environment::Prod,
            false,
        ))
        .unwrap();
    let dev_conn = store
        .create_connection(&sqlite_conn_req(
            "dev-busy",
            temp_sqlite_url(&dir, "dev"),
            Environment::Dev,
            false,
        ))
        .unwrap();

    let services = AppServices::from_store(store.clone());
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: dev_conn.id,
            script: "CREATE TABLE items(id INT PRIMARY KEY, label TEXT); \
                     INSERT INTO items VALUES (1,'a'),(2,'b'),(3,'c');"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let mut settings = store.get_mcp_settings().unwrap();
    settings.enabled = true;
    store.update_mcp_settings(&settings).unwrap();
    let agent = store
        .create_mcp_agent(
            "proto-agent",
            true,
            true,
            &[
                (prod_conn.id, McpAccessLevel::Full),
                (dev_conn.id, McpAccessLevel::Full),
            ],
        )
        .unwrap();

    let handle = ZqlServer::start_with_options(
        services.clone(),
        ephemeral_loopback(),
        ZqlServerOptions {
            config: ZqlServerConfig {
                mode: ServerMode::Desktop,
                auth_mode: AuthMode::Disabled,
                write_cli_endpoint: false,
            },
            max_sse_streams: Some(2),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let base = handle.base_url().to_string();
    let client = Client::new();
    let sid = mcp_init(&client, &base, &agent.api_key).await;

    // P2-4: JSON-RPC 2.0 parse error (-32700), wrong version (-32600), unknown notification (202 empty)
    let bad_json = client
        .post(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", agent.api_key))
        .header("Mcp-Session-Id", &sid)
        .header("Content-Type", "application/json")
        .body("{not valid json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json.status(), StatusCode::BAD_REQUEST);
    let bad_json_body: Value = bad_json.json().await.unwrap();
    assert_eq!(bad_json_body["error"]["code"], -32700);

    let wrong_ver = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({"jsonrpc":"1.0","id":1,"method":"ping"}),
    )
    .await;
    assert_eq!(wrong_ver.status(), StatusCode::BAD_REQUEST);
    let wrong_ver_body: Value = wrong_ver.json().await.unwrap();
    assert_eq!(wrong_ver_body["error"]["code"], -32600);

    let unknown_notif = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({"jsonrpc":"2.0","method":"notifications/custom_ping","params":{}}),
    )
    .await;
    assert_eq!(unknown_notif.status(), StatusCode::ACCEPTED);
    assert!(unknown_notif.text().await.unwrap().is_empty());

    // P2-4: db_browse_table rejects malformed filters & sorts instead of silently dropping them
    let bad_filters: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "db_browse_table",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "tableName": "items",
                    "filters": [{"wrongField": 123}]
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(bad_filters["result"]["isError"], true, "{bad_filters}");
    assert!(
        bad_filters["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("[BAD_REQUEST]")
    );

    let bad_sorts: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 21,
            "method": "tools/call",
            "params": {
                "name": "db_browse_table",
                "arguments": {
                    "connectionId": dev_conn.id,
                    "tableName": "items",
                    "sorts": "not-an-array"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(bad_sorts["result"]["isError"], true, "{bad_sorts}");

    // P2-4: db_update_connection can rename an existing `prod` connection by confirming current name
    let prod_rename: Value = mcp_call(
        &client,
        &base,
        &agent.api_key,
        Some(&sid),
        json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": {
                "name": "db_update_connection",
                "arguments": {
                    "connectionId": prod_conn.id,
                    "name": "prod-new",
                    "productionConfirmation": "prod-old"
                }
            }
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(prod_rename["result"]["isError"], false, "{prod_rename}");
    assert_eq!(
        prod_rename["result"]["structuredContent"]["name"],
        "prod-new"
    );

    // P2-5: SSE concurrency cap (max_sse_streams = 2) shared across /api and /mcp SSE
    let sse1 = client
        .get(format!("{base}/api/restores/operations/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse1.status(), StatusCode::OK);
    let sse2 = client
        .get(format!("{base}/mcp"))
        .header("Authorization", format!("Bearer {}", agent.api_key))
        .header("Mcp-Session-Id", &sid)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(sse2.status(), StatusCode::OK);

    let sse3 = client
        .get(format!("{base}/api/restores/operations/stream"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse3.status(), StatusCode::TOO_MANY_REQUESTS);

    drop(sse1);
    drop(sse2);
    // Allow server to observe closed TCP connections and release semaphore permits
    let mut recovered = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let probe = client
            .get(format!("{base}/api/restores/operations/stream"))
            .send()
            .await
            .unwrap();
        if probe.status() == StatusCode::OK {
            recovered = true;
            drop(probe);
            break;
        }
    }
    assert!(recovered, "SSE permits must be released after stream drops");

    // R-11: Active manual transaction blocks PUT / DELETE / pool eviction with 409 Conflict
    let tx: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .json(&json!({"connectionId": dev_conn.id}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx_id = tx["id"].as_str().unwrap().to_string();

    assert_eq!(
        client
            .put(format!("{base}/api/connections/{}", dev_conn.id))
            .json(&sqlite_conn_req(
                "dev-busy-renamed",
                dev_conn.jdbc_url.clone(),
                Environment::Dev,
                false
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .delete(format!("{base}/api/connections/{}", dev_conn.id))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .delete(format!("{base}/api/connections/{}/pool", dev_conn.id))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    // Rollback tx -> pool eviction now succeeds and returns a JSON boolean `evicted` (deep-dive fix!)
    assert_eq!(
        client
            .post(format!("{base}/api/sql/transactions/{tx_id}/rollback"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let evict_resp: Value = client
        .delete(format!("{base}/api/connections/{}/pool", dev_conn.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(evict_resp["ok"], true);
    assert!(
        evict_resp["evicted"].is_boolean(),
        "evicted must be a boolean, not Result object: {evict_resp}"
    );

    // R-11: Active background coordinator task also blocks connection update/delete/pool eviction (409)
    let bg_guard = services
        .ops
        .coordinator
        .register_guarded(
            "test-bg:1",
            OperationKind::Backup,
            Some(dev_conn.id),
            "Active test backup",
            10,
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .put(format!("{base}/api/connections/{}", dev_conn.id))
            .json(&sqlite_conn_req(
                "dev-busy-2",
                dev_conn.jdbc_url.clone(),
                Environment::Dev,
                false
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        client
            .delete(format!("{base}/api/connections/{}", dev_conn.id))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    bg_guard.finish();

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn r17_r19_r20_p04_p11_mydatadev_regressions() {
    init_tls();
    let (home, dir) = temp_home("mydatadev-r");
    let store = Arc::new(
        Store::open_with_crypto(home.clone(), Arc::new(CryptoService::new("w3-mdd-key"))).unwrap(),
    );
    let db_path = dir.join("mdd.db");
    let conn = store
        .create_connection(&sqlite_conn_req(
            "mdd",
            format!("jdbc:sqlite:{}", db_path.display()),
            Environment::Dev,
            false,
        ))
        .unwrap();
    let services = AppServices::from_store(store.clone());
    services
        .engine
        .sql
        .execute_script(&zql_engine::SqlScriptRequest {
            connection_id: conn.id,
            script: "CREATE TABLE item_1(id INT PRIMARY KEY); \
                     CREATE TABLE item_2(id INT PRIMARY KEY); \
                     CREATE TABLE item_3(id INT PRIMARY KEY); \
                     CREATE TABLE item_4(id INT PRIMARY KEY);"
                .into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let addr = handle.addr();
    let base = handle.base_url().to_string();
    let ep_path = handle.endpoint_file_path().unwrap().to_path_buf();
    assert!(ep_path.exists());
    let client = Client::new();

    // R-17: /api/metadata/{id}/search returns real `truncated` flag
    let s_trunc: Value = client
        .get(format!(
            "{base}/api/metadata/{}/search?keyword=item&limit=2",
            conn.id
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(s_trunc["items"].as_array().unwrap().len(), 2);
    assert_eq!(s_trunc["truncated"], true);
    assert_eq!(s_trunc["totalMatched"], 4);

    let s_all: Value = client
        .get(format!(
            "{base}/api/metadata/{}/search?keyword=item&limit=10",
            conn.id
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(s_all["items"].as_array().unwrap().len(), 4);
    assert_eq!(s_all["truncated"], false);

    // P-11: /api/metadata/{id}/diagram?refresh=true bypasses stale ER cache
    let d1: Value = client
        .get(format!("{base}/api/metadata/{}/diagram", conn.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d1["tables"].as_array().unwrap().len(), 4);

    // Add a 5th table directly via dedicated DB session (bypassing metadata cache invalidation)
    {
        let (session, _tunnel) = services.engine.pools.open_dedicated(conn.id).await.unwrap();
        session
            .execute_update(
                "CREATE TABLE item_5(id INT PRIMARY KEY)",
                &[],
                30,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
    }
    let d_cached: Value = client
        .get(format!("{base}/api/metadata/{}/diagram", conn.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d_cached["tables"].as_array().unwrap().len(), 4);

    let d_refreshed: Value = client
        .get(format!(
            "{base}/api/metadata/{}/diagram?refresh=true",
            conn.id
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(d_refreshed["tables"].as_array().unwrap().len(), 5);

    // R-19: cancel_restore persists CANCELLING and NEVER overrides COMMITTING to CANCELLED
    let now_iso = Utc::now().to_rfc3339();
    let committing_job = store
        .insert_restore_job(&RestoreJobRecord {
            id: 0,
            source_kind: "UPLOAD".into(),
            source_id: 1,
            source_name: "commit.sql".into(),
            source_file_path: dir.join("commit.sql").display().to_string(),
            source_checksum: None,
            file_format: "SQL".into(),
            source_db_type: Some("sqlite".into()),
            target_connection_id: conn.id,
            target_db_type: "sqlite".into(),
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            status: "RUNNING".into(),
            phase: Some("COMMITTING".into()),
            progress_current: 5,
            progress_total: 5,
            message: None,
            cancel_requested: false,
            actor: "desktop".into(),
            started_at: Some(now_iso.clone()),
            finished_at: None,
            created_at: now_iso.clone(),
        })
        .unwrap();
    let cancel_commit: Value = client
        .post(format!("{base}/api/restores/{}/cancel", committing_job.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_commit["cancelRequested"], true);
    assert_eq!(cancel_commit["phase"], "COMMITTING");
    assert_eq!(cancel_commit["status"], "RUNNING");

    let exec_job = store
        .insert_restore_job(&RestoreJobRecord {
            id: 0,
            source_kind: "UPLOAD".into(),
            source_id: 2,
            source_name: "exec.sql".into(),
            source_file_path: dir.join("exec.sql").display().to_string(),
            source_checksum: None,
            file_format: "SQL".into(),
            source_db_type: Some("sqlite".into()),
            target_connection_id: conn.id,
            target_db_type: "sqlite".into(),
            conflict_mode: "SAFE".into(),
            namespace_mapping: None,
            status: "RUNNING".into(),
            phase: Some("EXECUTING".into()),
            progress_current: 2,
            progress_total: 5,
            message: None,
            cancel_requested: false,
            actor: "desktop".into(),
            started_at: Some(now_iso.clone()),
            finished_at: None,
            created_at: now_iso,
        })
        .unwrap();
    let cancel_exec: Value = client
        .post(format!("{base}/api/restores/{}/cancel", exec_job.id))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_exec["cancelRequested"], true);
    assert_eq!(cancel_exec["phase"], "CANCELLING");
    let persisted_exec = store.get_restore_job(exec_job.id).unwrap();
    assert!(persisted_exec.cancel_requested);
    assert_eq!(persisted_exec.phase.as_deref(), Some("CANCELLING"));

    // R-20: Scheduler rolls back `sweep.fired` on ConnectionBackgroundBusy so same window re-triggers
    let backup_task = store
        .create_backup_task(&BackupTaskRequest {
            connection_id: conn.id,
            name: "r20-sched-backup".into(),
            backup_method: "SQL".into(),
            scope: "DATABASE".into(),
            schema_name: None,
            table_name: None,
            table_names: vec![],
            tool_path: None,
            extra_args: None,
            native_connect_name: None,
            cron: Some("* * * * *".into()),
            schedule_zone: Some("UTC".into()),
            retention_count: Some(5),
            storage_profile_id: None,
            remote_path: None,
            enabled: true,
        })
        .unwrap();
    let mut sweep = WebScheduleSweep::default();
    let tick_now = Utc::now();

    // Hold the connection background slot with a Backup (triggers BackupAlreadyRunning)
    // and then a Migration (triggers ConnectionBackgroundBusy) -> both must roll back `sweep.fired`.
    let busy_backup = services
        .ops
        .coordinator
        .register_guarded(
            "busy-blocker:backup",
            OperationKind::Backup,
            Some(conn.id),
            "Backup Blocker",
            1,
        )
        .await
        .unwrap();
    sweep_due_schedules(&services, &mut sweep, tick_now).await;
    sweep.drain_active().await;
    assert!(
        store
            .backup_history_rows(Some(backup_task.id), None, Some(conn.id), 10, 0)
            .unwrap()
            .is_empty(),
        "backup-blocked scheduled run should not have executed yet"
    );
    busy_backup.finish();

    let busy_query = services
        .ops
        .coordinator
        .register_guarded(
            "busy-blocker:sched-query",
            OperationKind::ScheduledQuery,
            Some(conn.id),
            "Scheduled Query Blocker",
            1,
        )
        .await
        .unwrap();
    sweep_due_schedules(&services, &mut sweep, tick_now).await;
    sweep.drain_active().await;
    assert!(
        store
            .backup_history_rows(Some(backup_task.id), None, Some(conn.id), 10, 0)
            .unwrap()
            .is_empty(),
        "ConnectionBackgroundBusy scheduled run should not have executed yet"
    );
    busy_query.finish();

    // Saturate the global backup worker semaphore on unrelated connections -> triggers BackupQueueFull
    let mut queue_guards = Vec::new();
    let slots = services
        .ops
        .coordinator
        .available_permits(OperationKind::Backup);
    for idx in 0..slots {
        queue_guards.push(
            services
                .ops
                .coordinator
                .register_guarded(
                    format!("queue-blocker:{idx}"),
                    OperationKind::Backup,
                    Some(90_000 + idx as i64),
                    "Queue Blocker",
                    1,
                )
                .await
                .unwrap(),
        );
    }
    sweep_due_schedules(&services, &mut sweep, tick_now).await;
    sweep.drain_active().await;
    assert!(
        store
            .backup_history_rows(Some(backup_task.id), None, Some(conn.id), 10, 0)
            .unwrap()
            .is_empty(),
        "BackupQueueFull scheduled run should not have executed yet"
    );
    drop(queue_guards);

    // Same cron window (`tick_now`) MUST re-trigger and succeed now that busy slot is free!
    sweep_due_schedules(&services, &mut sweep, tick_now).await;
    sweep.drain_active().await;
    let hist = store
        .backup_history_rows(Some(backup_task.id), None, Some(conn.id), 10, 0)
        .unwrap();
    assert_eq!(
        hist.len(),
        1,
        "R-20: rolled-back cron window must retry and complete backup"
    );
    assert_eq!(hist[0].status, "SUCCESS");

    // P-04: ServerHandle::shutdown_with_timeout does not hang on stalled non-SSE TCP request and cleans endpoint file
    let mut stalled = TcpStream::connect(addr).await.unwrap();
    // Send partial HTTP headers without ending CRLF so connection stays open mid-request
    stalled
        .write_all(
            b"POST /api/sql/query HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9999\r\n\r\n{",
        )
        .await
        .unwrap();
    let t0 = Instant::now();
    handle
        .shutdown_with_timeout(Duration::from_millis(250))
        .await;
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "shutdown must enforce hard timeout fallback instead of hanging indefinitely"
    );
    assert!(
        !ep_path.exists(),
        "cli-endpoint.json must be removed even after timeout-aborted shutdown"
    );
    drop(stalled);

    let _ = std::fs::remove_dir_all(&dir);
}
