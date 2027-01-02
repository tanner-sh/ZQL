//! Integration tests for GPUI Web unification backend preparation:
//! - Static WASM hosting (`Accept-Encoding: br/gzip`, `.ttf` MIME, CSP `'wasm-unsafe-eval'`, 404 for missing `.wasm`, path traversal defense)
//! - `GET/PUT /api/preferences` (per-user isolation, normalization, CSRF, non-PAT)
//! - `GET /api/operations/active`, `GET /api/operations/stream`, `POST /api/operations/{op_id}/cancel`
//! - `POST /api/connections/pools/reap`
//! - `POST /api/system/drivers/install`
//! - `DELETE /api/schema-snapshots/{id}` (with audit chain verification)
//! - `GET /api/scheduled-queries/runs`, `DELETE /api/backups/history/{hid}`
//! - `GET /api/audit/{id}`, `GET /api/connections/{id}` (`hasSavedPassword`)
//! - `POST /api/connections/test` (`connectionId`) & `POST /api/storage-profiles/test` (`profileId`) anti-exfiltration credential backfill
//! - `POST /api/sql/transactions/{id}/execute` (`params` + `executionId`) & `POST /api/sql/transactions/{id}/query-page`
//! - `POST /api/sql/execute-multi` & `POST /api/sql/execute` (`includeExtraResultSets`)
//! - `POST /api/data/table/import` (4 formats: `csv`, `json`, `xlsx`, `sql`; preview + `ExecutionGuard`)
//! - `POST /api/metadata/{conn_id}/invalidate`, `GET /api/metadata/{conn_id}/objects/complete`, `GET /api/metadata/{conn_id}/objects/remarks`

use super::common::{
    ephemeral_loopback, init_tls, login_session, loopback_client, sqlite_conn_req, temp_home,
    temp_sqlite_url,
};
use base64::Engine as _;
use reqwest::Client;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use zql_core::{
    CellValue, ConnectionPermission, Environment, ExportFormat, PASSWORD_MASK, ResultColumn,
};
use zql_ops::{AppServices, OperationKind};
use zql_server::{AuthMode, ServerMode, ZqlServer, ZqlServerConfig, ZqlServerOptions};
use zql_store::{
    AuditChainStatus, BackupHistoryRecord, BackupTaskRequest, CryptoService,
    ScheduledQueryRunRecord, StorageProfileRequest, Store,
};

#[tokio::test]
async fn preferences_operations_reap_driver_install_audit_and_crud_gaps_enforce_auth_csrf_pat_rbac()
{
    init_tls();
    let (home, dir) = temp_home("wb-prep-auth");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("wb-prep-auth-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let admin = store
        .create_local_user("prep_admin", "Prep Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let dev_user = store
        .create_local_user("prep_dev", "Prep Dev", "DevPass#2026!!", "OPERATOR")
        .unwrap();
    let _viewer = store
        .create_local_user("prep_viewer", "Prep Viewer", "ViewerPass#2026", "VIEWER")
        .unwrap();

    let mut conn_a_req = sqlite_conn_req(
        "prep-a",
        temp_sqlite_url(&dir, "prep_a"),
        Environment::Dev,
        false,
    );
    conn_a_req.password = Some("secret-db-pass".into());
    let conn_a = services
        .engine
        .create_connection(&conn_a_req, "setup")
        .unwrap();
    let conn_b = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "prep-b",
                temp_sqlite_url(&dir, "prep_b"),
                Environment::Dev,
                false,
            ),
            "setup",
        )
        .unwrap();

    // Restrict both connections: dev_user has Query+DataWrite+Export+ViewMetadata on conn_a only (NO BackupRestore!)
    store
        .set_connection_access_policy(conn_a.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    store
        .set_connection_access_policy(conn_b.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    for perm in [
        ConnectionPermission::ViewMetadata,
        ConnectionPermission::Query,
        ConnectionPermission::DataWrite,
        ConnectionPermission::Export,
    ] {
        store
            .grant_connection_permission(conn_a.id, "USER", dev_user.id, perm)
            .unwrap();
    }

    let admin_pat = store
        .create_access_token(admin.id, "admin-pat", "ALL", &[], None)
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
    let client = loopback_client();

    let (admin_cookie, admin_csrf) =
        login_session(&client, &base, "prep_admin", "AdminPass#2026!").await;
    let (dev_cookie, dev_csrf) = login_session(&client, &base, "prep_dev", "DevPass#2026!!").await;
    let (viewer_cookie, viewer_csrf) =
        login_session(&client, &base, "prep_viewer", "ViewerPass#2026").await;

    // 1. Unauthenticated 401 checks (P1-5: never leak 404 before auth)
    for (method, path) in [
        ("GET", "/api/preferences"),
        ("PUT", "/api/preferences"),
        ("GET", "/api/operations/active"),
        ("POST", "/api/operations/op-1/cancel"),
        ("POST", "/api/connections/pools/reap"),
        ("POST", "/api/system/drivers/install"),
        ("DELETE", "/api/schema-snapshots/99999"),
        ("GET", "/api/scheduled-queries/runs"),
        ("DELETE", "/api/backups/history/99999"),
        ("GET", "/api/audit/99999"),
    ] {
        let req = match method {
            "PUT" => client.put(format!("{base}{path}")).json(&json!({})),
            "POST" => client.post(format!("{base}{path}")).json(&json!({})),
            "DELETE" => client.delete(format!("{base}{path}")),
            _ => client.get(format!("{base}{path}")),
        };
        assert_eq!(
            req.send().await.unwrap().status(),
            401,
            "{method} {path} must return 401 unauthenticated"
        );
    }

    // 2. GET/PUT /api/preferences: CSRF, non-PAT, per-user isolation, normalization & trilingual language
    assert_eq!(
        client
            .put(format!("{base}/api/preferences"))
            .header("Cookie", &dev_cookie)
            .json(&json!({"theme": "dark"}))
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "PUT /api/preferences without CSRF must return 403"
    );
    assert_eq!(
        client
            .put(format!("{base}/api/preferences"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .json(&json!({"theme": "dark"}))
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "PAT must be blocked from PUT /api/preferences"
    );
    let saved_dev_prefs: Value = client
        .put(format!("{base}/api/preferences"))
        .header("Cookie", &dev_cookie)
        .header("X-CSRF-Token", &dev_csrf)
        .json(&json!({
            "theme": "dark",
            "language": "zh-HK",
            "sqlPageSize": 25000,
            "explorerWidth": 9999.0
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved_dev_prefs["theme"], "dark");
    assert_eq!(saved_dev_prefs["language"], "zh-TW");
    assert_eq!(saved_dev_prefs["sqlPageSize"], 10000);
    assert_eq!(saved_dev_prefs["explorerWidth"], 640.0);

    // Admin preferences remain isolated from dev_user
    let admin_prefs: Value = client
        .get(format!("{base}/api/preferences"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(admin_prefs["theme"], "light");
    assert_eq!(admin_prefs["language"], "system");

    // 3. GET /api/connections/{id} hasSavedPassword (without touching ConnectionProfile struct)
    let conn_a_json: Value = client
        .get(format!("{base}/api/connections/{}", conn_a.id))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conn_a_json["hasSavedPassword"], true);
    let conn_b_json: Value = client
        .get(format!("{base}/api/connections/{}", conn_b.id))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conn_b_json["hasSavedPassword"], false);

    // 4. POST /api/connections/pools/reap: admin + non-PAT + CSRF
    assert_eq!(
        client
            .post(format!("{base}/api/connections/pools/reap"))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/connections/pools/reap"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/connections/pools/reap"))
            .header("Cookie", &admin_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let reap_resp: Value = client
        .post(format!("{base}/api/connections/pools/reap"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reap_resp["ok"], true);
    assert!(reap_resp["reapedSessions"].is_number());
    assert!(reap_resp["reapedPools"].is_number());
    assert!(reap_resp["reapedAgents"].is_number());

    // 5. Generalized /api/operations/active, /api/operations/stream & /api/operations/{op_id}/cancel
    let dev_sql_rec = store
        .create_sql_file_execution(&zql_store::SqlFileExecutionRecord {
            connection_id: conn_a.id,
            connection_name: conn_a.name.clone(),
            target_db_type: "sqlite".into(),
            file_name: "dev.sql".into(),
            status: "RUNNING".into(),
            phase: Some("EXECUTING".into()),
            actor: "prep_dev".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            ..Default::default()
        })
        .unwrap();
    let dev_sql_op_id = format!("sqlfile:{}", dev_sql_rec.id);
    let g_sql = services
        .ops
        .coordinator
        .register_guarded(&dev_sql_op_id, OperationKind::SqlFile, Some(conn_a.id), "sql a", 10)
        .await
        .unwrap();
    let g_bak = services
        .ops
        .coordinator
        .register_guarded("op-bak-a", OperationKind::Backup, Some(conn_a.id), "bak a", 10)
        .await
        .unwrap();
    let g_drv = services
        .ops
        .coordinator
        .register_guarded("driver-h2", OperationKind::DriverInstall, None, "install h2", 0)
        .await
        .unwrap();

    // dev_user (no BackupRestore) sees ONLY dev's sql op on /api/operations/active (NOT backup, NOT driver install)
    let dev_ops: Value = client
        .get(format!("{base}/api/operations/active"))
        .header("Cookie", &dev_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_ops["total"], 1);
    assert_eq!(dev_ops["items"][0]["id"], dev_sql_op_id);

    // SSE /api/operations/stream sends initial snapshot filtered for dev_user
    let mut sse_resp = client
        .get(format!("{base}/api/operations/stream"))
        .header("Cookie", &dev_cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), 200);
    let chunk = tokio::time::timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let sse_text = String::from_utf8_lossy(&chunk);
    assert!(sse_text.contains(&dev_sql_op_id), "SSE={sse_text}");
    assert!(!sse_text.contains("op-bak-a"), "SSE leaked backup op: {sse_text}");
    assert!(!sse_text.contains("driver-h2"), "SSE leaked driver op: {sse_text}");
    drop(sse_resp);

    // dev_user CANNOT cancel driver install or backup op (403), CAN cancel own dev_sql_op_id (with CSRF)
    assert_eq!(
        client
            .post(format!("{base}/api/operations/driver-h2/cancel"))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/operations/op-bak-a/cancel"))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{dev_sql_op_id}/cancel"))
            .header("Cookie", &dev_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "cancel without CSRF must return 403"
    );
    let cancel_sql: Value = client
        .post(format!("{base}/api/operations/{dev_sql_op_id}/cancel"))
        .header("Cookie", &dev_cookie)
        .header("X-CSRF-Token", &dev_csrf)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_sql["cancelled"], true);
    assert!(g_sql.is_cancelled());

    // 6. POST /api/system/drivers/install: admin + non-PAT + CSRF + validation + 429 concurrency guard
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/install"))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .json(&json!({"dbType": "h2"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/install"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .json(&json!({"dbType": "h2"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/install"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({"dbType": "sqlite"}))
            .send()
            .await
            .unwrap()
            .status(),
        400,
        "native-only sqlite must be rejected with 400"
    );
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/install"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({"component": "unknown"}))
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    // While g_drv holds the DriverInstall semaphore, POST /api/system/drivers/install returns 429
    assert_eq!(
        client
            .post(format!("{base}/api/system/drivers/install"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .json(&json!({"dbType": "h2"}))
            .send()
            .await
            .unwrap()
            .status(),
        429
    );
    // Admin cancels g_drv via /api/operations/driver-h2/cancel, then releases guards
    let cancel_drv: Value = client
        .post(format!("{base}/api/operations/driver-h2/cancel"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cancel_drv["cancelled"], true);
    assert!(g_drv.is_cancelled());
    drop(g_drv);
    drop(g_bak);
    drop(g_sql);

    // Now POST /api/system/drivers/install returns 202 Accepted (fails fast offline due to no bundled jar in temp ZQL_HOME)
    let install_resp = client
        .post(format!("{base}/api/system/drivers/install"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({"dbType": "h2"}))
        .send()
        .await
        .unwrap();
    assert_eq!(install_resp.status(), 202);
    let install_body: Value = install_resp.json().await.unwrap();
    assert_eq!(install_body["operationId"], "driver-h2");
    assert_eq!(install_body["kind"], "DRIVER_INSTALL");
    // Wait briefly for the offline fast-fail background task to finish & append terminal audit
    let _ = super::common::poll_until(2000, 20, || {
        let coord = services.ops.coordinator.clone();
        async move { !coord.is_active("driver-h2") }
    })
    .await;

    // 7. DELETE /api/schema-snapshots/{id} (RBAC + CSRF + audit)
    let snap = store
        .capture_schema_snapshot(conn_a.id, "main", Some("s1"), 1, "abc123", "[]", "setup")
        .unwrap()
        .snapshot;
    assert_eq!(
        client
            .delete(format!("{base}/api/schema-snapshots/{}", snap.id))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .delete(format!("{base}/api/schema-snapshots/{}", snap.id))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    assert!(store.get_schema_snapshot(snap.id).is_err());

    // 8. GET /api/scheduled-queries/runs (optional connectionId & limit, RBAC + filePath redaction)
    let sq_a = store
        .create_scheduled_query(
            conn_a.id,
            "run-a",
            "SELECT 1",
            "csv",
            "0 1 * * *",
            "UTC",
            false,
            false,
        )
        .unwrap();
    let sq_b = store
        .create_scheduled_query(
            conn_b.id,
            "run-b",
            "SELECT 1",
            "csv",
            "0 1 * * *",
            "UTC",
            false,
            false,
        )
        .unwrap();
    for (sq, path) in [(&sq_a, "/secret/a.csv"), (&sq_b, "/secret/b.csv")] {
        store
            .insert_scheduled_query_run(&ScheduledQueryRunRecord {
                id: 0,
                task_id: sq.id,
                connection_id: sq.connection_id,
                task_name: sq.name.clone(),
                status: "SUCCESS".into(),
                message: None,
                started_at: String::new(),
                finished_at: Some("2026-01-01T00:00:00Z".into()),
                file_name: Some("out.csv".into()),
                file_path: Some(path.into()),
                file_size: Some(12),
            })
            .unwrap();
    }
    let dev_runs: Value = client
        .get(format!("{base}/api/scheduled-queries/runs?limit=10"))
        .header("Cookie", &dev_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dev_runs_arr = dev_runs.as_array().unwrap();
    assert_eq!(dev_runs_arr.len(), 1);
    assert_eq!(dev_runs_arr[0]["connectionId"], conn_a.id);
    assert!(dev_runs_arr[0].get("filePath").is_none());
    assert_eq!(
        client
            .get(format!(
                "{base}/api/scheduled-queries/runs?connectionId={}",
                conn_b.id
            ))
            .header("Cookie", &dev_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );

    // 9. DELETE /api/backups/history/{hid} (standalone delete, RBAC, RUNNING guard)
    let bt = store
        .create_backup_task(&BackupTaskRequest {
            name: "bak-standalone".into(),
            connection_id: conn_a.id,
            scope: "DATABASE".into(),
            backup_method: "SQL".into(),
            enabled: false,
            ..Default::default()
        })
        .unwrap();
    let running_hist = store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: bt.id,
            connection_id: conn_a.id,
            status: "RUNNING".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: None,
            upload_status: None,
            file_size: None,
            checksum_sha256: None,
            cancel_requested: false,
            started_at: String::new(),
            finished_at: None,
        })
        .unwrap();
    let done_hist = store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: bt.id,
            connection_id: conn_a.id,
            status: "SUCCESS".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: None,
            upload_status: None,
            file_size: Some(64),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: String::new(),
            finished_at: Some("2026-01-01T00:00:00Z".into()),
        })
        .unwrap();
    // dev_user lacks BackupRestore -> 403
    assert_eq!(
        client
            .delete(format!("{base}/api/backups/history/{}", done_hist.id))
            .header("Cookie", &dev_cookie)
            .header("X-CSRF-Token", &dev_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    // Admin cannot delete RUNNING history -> 409
    assert_eq!(
        client
            .delete(format!("{base}/api/backups/history/{}", running_hist.id))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    // Admin deletes finished history -> 200
    let del_h = client
        .delete(format!("{base}/api/backups/history/{}", done_hist.id))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .send()
        .await
        .unwrap();
    assert_eq!(del_h.status(), 200);
    assert!(store.get_backup_history(done_hist.id).is_err());

    // 10. GET /api/audit/{id} returns full AuditLogEntry (admin only, PAT forbidden, 404 on missing)
    let snap_audits = store
        .query_audit_logs(&zql_store::AuditLogQuery {
            action: Some("SCHEMA_SNAPSHOT_DELETE".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(snap_audits.len(), 1);
    let audit_id = snap_audits[0].id;
    assert_eq!(
        client
            .get(format!("{base}/api/audit/{audit_id}"))
            .header("Cookie", &dev_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .get(format!("{base}/api/audit/{audit_id}"))
            .header("Authorization", format!("Bearer {}", admin_pat.plaintext))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let audit_entry: Value = client
        .get(format!("{base}/api/audit/{audit_id}"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(audit_entry["id"], audit_id);
    assert_eq!(audit_entry["action"], "SCHEMA_SNAPSHOT_DELETE");
    assert_eq!(audit_entry["actor"], "prep_dev");
    assert!(audit_entry["eventHash"].as_str().is_some());
    assert_eq!(
        client
            .get(format!("{base}/api/audit/9999999"))
            .header("Cookie", &admin_cookie)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );

    // 11. Audit chain integrity remains 100% Valid across all new endpoints
    assert_eq!(
        store.verify_audit_chain().unwrap().status,
        AuditChainStatus::Valid
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sql_tx_params_paging_multi_import_metadata_and_draft_credential_backfill() {
    init_tls();
    let (home, dir) = temp_home("wb-prep-sql");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("wb-prep-sql-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let dev_url = temp_sqlite_url(&dir, "sql_dev");
    let mut dev_req = sqlite_conn_req("sql-dev", dev_url.clone(), Environment::Dev, false);
    dev_req.password = Some("saved-secret-pw".into());
    let dev_conn = services.engine.create_connection(&dev_req, "setup").unwrap();

    let prod_conn = services
        .engine
        .create_connection(
            &sqlite_conn_req(
                "sql-prod",
                temp_sqlite_url(&dir, "sql_prod"),
                Environment::Prod,
                false,
            ),
            "setup",
        )
        .unwrap();
    let ro_conn = services
        .engine
        .create_connection(
            &sqlite_conn_req("sql-ro", dev_url, Environment::Dev, true),
            "setup",
        )
        .unwrap();

    for cid in [dev_conn.id, prod_conn.id] {
        let pooled = services.engine.pools.borrow(cid).await.unwrap();
        pooled
            .session()
            .execute_update(
                "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, score INTEGER)",
                &[],
                30,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
        pooled
            .session()
            .execute_update(
                "INSERT INTO items VALUES (1, 'alpha', 10), (2, 'beta', 20)",
                &[],
                30,
                tokio_util::sync::CancellationToken::new(),
            )
            .await
            .unwrap();
    }

    let handle = ZqlServer::start(services.clone(), ephemeral_loopback())
        .await
        .unwrap();
    let base = handle.base_url().to_string();
    let client = loopback_client();

    // 1. POST /api/sql/execute (default keeps backward-compatible shape) vs /api/sql/execute-multi
    let plain_exec: Value = client
        .post(format!("{base}/api/sql/execute"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "sql": "SELECT id, name FROM items ORDER BY id"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        plain_exec.get("extraResultSets").is_none(),
        "default /api/sql/execute must not alter response keys"
    );

    let multi_exec_bytes = client
        .post(format!("{base}/api/sql/execute-multi"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "sql": "SELECT id, name FROM items ORDER BY id"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let multi_val: Value = serde_json::from_slice(&multi_exec_bytes).unwrap();
    assert!(multi_val["extraResultSets"].is_array());
    let multi_typed: zql_core::MultiSqlResult = serde_json::from_slice(&multi_exec_bytes).unwrap();
    assert_eq!(multi_typed.primary.rows.len(), 2);
    assert!(multi_typed.extra_result_sets.is_empty());

    // 2. Manual transaction execute with `:params` + `executionId` and `query-page`
    let tx_info: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .json(&json!({ "connectionId": dev_conn.id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx_id = tx_info["id"].as_str().unwrap().to_string();

    let tx_ins: Value = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/execute"))
        .json(&json!({
            "sql": "INSERT INTO items (id, name, score) VALUES (:id, :name, :score)",
            "executionId": "tx-exec-1",
            "params": {
                "id": 3,
                "name": "gamma",
                "score": 30
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tx_ins["status"], "SUCCESS");

    // Uncommitted row visible via POST /api/sql/transactions/{id}/query-page with sort + params + pageSize
    let tx_page: Value = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/query-page"))
        .json(&json!({
            "sql": "SELECT id, name, score FROM items WHERE score >= :min_score",
            "params": { "min_score": 20 },
            "sortColumn": "id",
            "sortDirection": "DESC",
            "pageSize": 1,
            "offset": 0
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tx_page["rows"].as_array().unwrap().len(), 1);
    assert_eq!(tx_page["rows"][0][0], 3);
    assert_eq!(tx_page["rows"][0][1], "gamma");
    assert_eq!(tx_page["hasMore"], true);

    client
        .post(format!("{base}/api/sql/transactions/{tx_id}/rollback"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // 3. POST /api/data/table/import: CSV, JSON, XLSX, SQL + previewOnly + ExecutionGuard
    let preview: Value = client
        .post(format!("{base}/api/data/table/import"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "tableName": "items",
            "format": "csv",
            "content": "id,name,score\n10,delta,40\n",
            "previewOnly": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview["previewOnly"], true);
    assert_eq!(preview["rowCount"], 1);
    assert_eq!(preview["statementCount"], 1);

    // JSON direct import executes and persists rows
    let json_imp: Value = client
        .post(format!("{base}/api/data/table/import"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "tableName": "items",
            "format": "json",
            "content": r#"[{"id": 10, "name": "delta", "score": 40}]"#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(json_imp["rowsImported"], 1);

    // XLSX direct import (generated via zql_core)
    let xlsx_cols = vec![
        ResultColumn {
            key: "id".into(),
            label: "id".into(),
            type_name: Some("INTEGER".into()),
            nullable: false,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        },
        ResultColumn {
            key: "name".into(),
            label: "name".into(),
            type_name: Some("TEXT".into()),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        },
        ResultColumn {
            key: "score".into(),
            label: "score".into(),
            type_name: Some("INTEGER".into()),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        },
    ];
    let xlsx_bytes = zql_core::sql_export::export_result(
        ExportFormat::Xlsx,
        &xlsx_cols,
        &[vec![
            CellValue::Int(11),
            CellValue::from("epsilon"),
            CellValue::Int(50),
        ]],
        &Default::default(),
    )
    .unwrap();
    let xlsx_imp: Value = client
        .post(format!("{base}/api/data/table/import"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "tableName": "items",
            "format": "xlsx",
            "contentBase64": base64::engine::general_purpose::STANDARD.encode(xlsx_bytes)
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(xlsx_imp["rowsImported"], 1);

    // SQL direct import executes
    let sql_imp: Value = client
        .post(format!("{base}/api/data/table/import"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "tableName": "items",
            "format": "sql",
            "content": "INSERT INTO items (id, name, score) VALUES (12, 'zeta', 60);"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sql_imp["rowsImported"], 1);

    // ExecutionGuard enforced on /api/data/table/import: readonly -> 403, prod without confirm -> 409, prod with confirm -> 200
    assert_eq!(
        client
            .post(format!("{base}/api/data/table/import"))
            .json(&json!({
                "connectionId": ro_conn.id,
                "tableName": "items",
                "format": "csv",
                "content": "id,name,score\n99,ro,1\n"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        client
            .post(format!("{base}/api/data/table/import"))
            .json(&json!({
                "connectionId": prod_conn.id,
                "tableName": "items",
                "format": "csv",
                "content": "id,name,score\n99,prod,1\n"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        client
            .post(format!("{base}/api/data/table/import"))
            .header("X-Production-Confirmation", "sql-prod")
            .json(&json!({
                "connectionId": prod_conn.id,
                "tableName": "items",
                "format": "csv",
                "content": "id,name,score\n99,prod,1\n"
            }))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    // 4. Metadata complete catalog, remarks, and explicit invalidate
    let complete: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/complete?schemaName=main",
            dev_conn.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(complete["objects"].as_array().unwrap().iter().any(|o| o["name"] == "items"));
    assert!(complete["schemaObjects"].is_array());

    let remarks: Value = client
        .get(format!(
            "{base}/api/metadata/{}/objects/remarks?schemaName=main",
            dev_conn.id
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(remarks["remarks"].is_object());

    let inv: Value = client
        .post(format!("{base}/api/metadata/{}/invalidate", dev_conn.id))
        .json(&json!({ "schemaName": "main" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inv["ok"], true);

    // 5. Draft connection test with connectionId: unchanged target succeeds, changed target blocks credential exfiltration (400)
    let ok_draft: Value = client
        .post(format!("{base}/api/connections/test"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "dbType": "sqlite",
            "jdbcUrl": dev_conn.jdbc_url,
            "username": "",
            "password": PASSWORD_MASK
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok_draft["ok"], true);

    let evil_draft = client
        .post(format!("{base}/api/connections/test"))
        .json(&json!({
            "connectionId": dev_conn.id,
            "dbType": "sqlite",
            "jdbcUrl": "jdbc:sqlite::memory:",
            "username": "",
            "password": PASSWORD_MASK
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        evil_draft.status(),
        400,
        "changed URL with PASSWORD_MASK must be rejected to prevent secret exfiltration"
    );

    // 6. Draft storage profile test with profileId: changed target blocks stored secret reuse (400)
    let sp = store
        .create_storage_profile(&StorageProfileRequest {
            name: "sftp-draft-test".into(),
            storage_type: "SFTP".into(),
            host: "backup.internal".into(),
            port: Some(22),
            username: Some("bak".into()),
            password: Some("storage-secret-pw".into()),
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let evil_sp = client
        .post(format!("{base}/api/storage-profiles/test"))
        .json(&json!({
            "profileId": sp.id,
            "name": "sftp-draft-test",
            "storageType": "SFTP",
            "host": "attacker.example.com",
            "port": 22,
            "username": "bak",
            "password": PASSWORD_MASK,
            "enabled": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        evil_sp.status(),
        400,
        "changed storage host with PASSWORD_MASK must be rejected to prevent secret exfiltration"
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn web_static_http_wasm_precompressed_negotiation_and_security_headers() {
    init_tls();
    let (home, dir) = temp_home("wb-prep-static");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("wb-prep-static-key"))).unwrap(),
    );
    let services = AppServices::from_store(store);

    let static_dir = dir.join("wasm-dist");
    std::fs::create_dir_all(static_dir.join("assets/fonts")).unwrap();
    std::fs::write(dir.join("parent-secret.txt"), "DO_NOT_LEAK").unwrap();
    std::fs::write(static_dir.join("index.html"), "<!doctype html><html>WASM</html>").unwrap();
    std::fs::write(static_dir.join("zql_web_bg.wasm"), b"RAW_WASM").unwrap();
    std::fs::write(static_dir.join("zql_web_bg.wasm.br"), b"BR_WASM").unwrap();
    std::fs::write(static_dir.join("zql_web_bg.wasm.gz"), b"GZ_WASM").unwrap();
    std::fs::write(static_dir.join("assets/fonts/Inter.ttf"), b"TTF_BYTES").unwrap();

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
    // Disable auto-decompression so we can assert raw Content-Encoding + bytes over wire
    let client = Client::builder().no_proxy().build().unwrap();

    // 1. Brotli negotiation on `.wasm`
    let br_resp = client
        .get(format!("{base}/zql_web_bg.wasm"))
        .header("Accept-Encoding", "gzip, deflate, br")
        .send()
        .await
        .unwrap();
    assert_eq!(br_resp.status(), 200);
    assert_eq!(
        br_resp.headers().get("content-type").unwrap(),
        "application/wasm"
    );
    assert_eq!(br_resp.headers().get("content-encoding").unwrap(), "br");
    assert_eq!(br_resp.headers().get("vary").unwrap(), "Accept-Encoding");
    assert_eq!(&br_resp.bytes().await.unwrap()[..], b"BR_WASM");

    // 2. Gzip negotiation on `.wasm`
    let gz_resp = client
        .get(format!("{base}/zql_web_bg.wasm"))
        .header("Accept-Encoding", "gzip")
        .send()
        .await
        .unwrap();
    assert_eq!(gz_resp.status(), 200);
    assert_eq!(
        gz_resp.headers().get("content-type").unwrap(),
        "application/wasm"
    );
    assert_eq!(gz_resp.headers().get("content-encoding").unwrap(), "gzip");
    assert_eq!(&gz_resp.bytes().await.unwrap()[..], b"GZ_WASM");

    // 3. `.ttf` font MIME
    let ttf_resp = client
        .get(format!("{base}/assets/fonts/Inter.ttf"))
        .send()
        .await
        .unwrap();
    assert_eq!(ttf_resp.status(), 200);
    assert_eq!(ttf_resp.headers().get("content-type").unwrap(), "font/ttf");

    // 4. Missing `.wasm` returns 404 (not HTML)
    let missing_wasm = client
        .get(format!("{base}/does-not-exist.wasm"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_wasm.status(), 404);

    // 5. SPA route returns index.html with CSP containing 'wasm-unsafe-eval'
    let spa_resp = client
        .get(format!("{base}/workbench/sql"))
        .send()
        .await
        .unwrap();
    assert_eq!(spa_resp.status(), 200);
    let csp = spa_resp
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("'wasm-unsafe-eval'"), "CSP={csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "CSP={csp}");
    assert_eq!(
        spa_resp.text().await.unwrap(),
        "<!doctype html><html>WASM</html>"
    );

    // 6. Traversal blocked with 404
    let trav = client
        .get(format!("{base}/%2e%2e/parent-secret.txt"))
        .send()
        .await
        .unwrap();
    assert_eq!(trav.status(), 404);

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn code_review_security_and_server_pushdown_regressions() {
    init_tls();
    let (home, dir) = temp_home("wb-review-regs");
    let store = Arc::new(
        Store::open_with_crypto(home, Arc::new(CryptoService::new("wb-review-regs-key"))).unwrap(),
    );
    let services = AppServices::from_store(store.clone());

    let admin = store
        .create_local_user("rev_admin", "Rev Admin", "AdminPass#2026!", "ADMIN")
        .unwrap();
    let viewer = store
        .create_local_user("rev_viewer", "Rev Viewer", "ViewerPass#2026", "VIEWER")
        .unwrap();
    let operator = store
        .create_local_user("rev_ops", "Rev Ops", "OpsPass#2026!!", "OPERATOR")
        .unwrap();

    let conn_a = services
        .engine
        .create_connection(
            &sqlite_conn_req("rev-a", temp_sqlite_url(&dir, "rev_a"), Environment::Dev, false),
            "setup",
        )
        .unwrap();
    let conn_b = services
        .engine
        .create_connection(
            &sqlite_conn_req("rev-b", temp_sqlite_url(&dir, "rev_b"), Environment::Dev, false),
            "setup",
        )
        .unwrap();

    // Restrict connections: viewer has Query on conn_a only; operator has BackupRestore on conn_a only.
    store
        .set_connection_access_policy(conn_a.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    store
        .set_connection_access_policy(conn_b.id, "RESTRICTED", Some(admin.id))
        .unwrap();
    store
        .grant_connection_permission(conn_a.id, "USER", viewer.id, ConnectionPermission::Query)
        .unwrap();
    store
        .grant_connection_permission(
            conn_a.id,
            "USER",
            operator.id,
            ConnectionPermission::BackupRestore,
        )
        .unwrap();

    // Create a table + view on conn_a for metadata objectType, metadataChanged, and export row-count tests
    services
        .engine
        .sql
        .execute(
            &zql_core::SqlExecuteRequest {
                connection_id: conn_a.id,
                sql: "CREATE TABLE t_items (id INTEGER PRIMARY KEY, val TEXT)".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    services
        .engine
        .sql
        .execute(
            &zql_core::SqlExecuteRequest {
                connection_id: conn_a.id,
                sql: "INSERT INTO t_items (id, val) VALUES (1, 'a'), (2, 'b'), (3, 'c')".into(),
                ..Default::default()
            },
            false,
        )
        .await
        .unwrap();
    services
        .engine
        .sql
        .execute(
            &zql_core::SqlExecuteRequest {
                connection_id: conn_a.id,
                sql: "CREATE VIEW v_items AS SELECT id, val FROM t_items".into(),
                ..Default::default()
            },
            false,
        )
        .await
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
    let client = loopback_client();
    let (admin_cookie, admin_csrf) =
        login_session(&client, &base, "rev_admin", "AdminPass#2026!").await;
    let (viewer_cookie, viewer_csrf) =
        login_session(&client, &base, "rev_viewer", "ViewerPass#2026").await;
    let (ops_cookie, ops_csrf) =
        login_session(&client, &base, "rev_ops", "OpsPass#2026!!").await;

    // [C-02] 1. Unmapped or admin-owned script:<uuid> / routine:<uuid> cannot be cancelled by VIEWER (403)
    let admin_script_op = "script:11111111-2222-3333-4444-555555555555";
    let g_admin_script = services
        .ops
        .coordinator
        .register_guarded(
            admin_script_op,
            OperationKind::SqlFile,
            Some(conn_a.id),
            "admin script",
            5,
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{admin_script_op}/cancel"))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "VIEWER must not cancel unmapped/admin script:<uuid>"
    );
    assert!(!g_admin_script.is_cancelled());
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{admin_script_op}/cancel"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert!(g_admin_script.is_cancelled());
    drop(g_admin_script);

    let admin_routine_op = "routine:aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let g_admin_routine = services
        .ops
        .coordinator
        .register_guarded(
            admin_routine_op,
            OperationKind::SqlFile,
            Some(conn_a.id),
            "admin routine",
            1,
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{admin_routine_op}/cancel"))
            .header("Cookie", &viewer_cookie)
            .header("X-CSRF-Token", &viewer_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "VIEWER must not cancel routine:<uuid>"
    );
    assert!(!g_admin_routine.is_cancelled());
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{admin_routine_op}/cancel"))
            .header("Cookie", &admin_cookie)
            .header("X-CSRF-Token", &admin_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert!(g_admin_routine.is_cancelled());
    drop(g_admin_routine);

    // [C-02] 2. Backup op `backup:{task_id}:{started_at}` marks cancel_requested=1 in DB
    let bak_task = services
        .ops
        .backup
        .create_task(
            &BackupTaskRequest {
                name: "rev-bak".into(),
                connection_id: conn_a.id,
                scope: "DATABASE".into(),
                schema_name: None,
                table_name: None,
                table_names: Vec::new(),
                backup_method: "SQL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: Some("0 0 1 * * *".into()),
                schedule_zone: Some("UTC".into()),
                retention_count: Some(5),
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: false,
            },
            "rev_admin",
        )
        .unwrap();
    let bak_hist = store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: bak_task.id,
            connection_id: conn_a.id,
            status: "RUNNING".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: None,
            upload_status: None,
            file_size: None,
            checksum_sha256: None,
            cancel_requested: false,
            started_at: "2027-01-02T00:00:00Z".into(),
            finished_at: None,
        })
        .unwrap();
    let bak_op = format!("backup:{}:2027-01-02T00:00:00Z", bak_task.id);
    let g_bak = services
        .ops
        .coordinator
        .register_guarded(&bak_op, OperationKind::Backup, Some(conn_a.id), "rev-bak", 100)
        .await
        .unwrap();
    let bak_cancel: Value = client
        .post(format!("{base}/api/operations/{bak_op}/cancel"))
        .header("Cookie", &ops_cookie)
        .header("X-CSRF-Token", &ops_csrf)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bak_cancel["cancelled"], true);
    assert!(g_bak.is_cancelled());
    assert!(store.get_backup_history(bak_hist.id).unwrap().cancel_requested);
    drop(g_bak);

    // [C-02] 3. Migration export/import op_id enforces owner check (non-owner operator -> 403, admin -> 200)
    let mig_job = store
        .insert_migration_job(&zql_core::MigrationJobRecord {
            id: 0,
            mode: "EXPORT".into(),
            source_kind: "CONNECTION".into(),
            source_connection_id: Some(conn_a.id),
            source_artifact_id: None,
            source_db_type: "sqlite".into(),
            source_schema: None,
            target_connection_id: None,
            target_db_type: "sqlite".into(),
            target_schema: None,
            output_artifact_id: None,
            conflict_mode: "FAIL".into(),
            options_json: "{}".into(),
            assessment_json: None,
            snapshot_token: None,
            status: "RUNNING".into(),
            phase: Some("EXPORTING".into()),
            total_items: 1,
            completed_items: 0,
            failed_items: 0,
            total_rows: 0,
            migrated_rows: 0,
            migrated_bytes: 0,
            verify_status: None,
            verify_report_json: None,
            actor: "rev_admin".into(),
            started_at: Some(chrono::Utc::now().to_rfc3339()),
            finished_at: None,
            created_at: chrono::Utc::now().to_rfc3339(),
        })
        .unwrap();
    let mig_op = format!("migration-export-{}", mig_job.id);
    let g_mig = services
        .ops
        .coordinator
        .register_guarded(&mig_op, OperationKind::Migration, Some(conn_a.id), "mig exp", 1)
        .await
        .unwrap();
    assert_eq!(
        client
            .post(format!("{base}/api/operations/{mig_op}/cancel"))
            .header("Cookie", &ops_cookie)
            .header("X-CSRF-Token", &ops_csrf)
            .send()
            .await
            .unwrap()
            .status(),
        403,
        "non-owner must not cancel admin's migration-export op"
    );
    assert!(!g_mig.is_cancelled());
    let mig_ok: Value = client
        .post(format!("{base}/api/operations/{mig_op}/cancel"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mig_ok["cancelled"], true);
    assert!(g_mig.is_cancelled());
    drop(g_mig);

    // [M-01] Table import >16 MiB returns 413 with ErrorCode::SqlFileTooLarge ("SQL_FILE_TOO_LARGE")
    let oversized_csv = "id,val\n".to_string() + &"1,aaaaaaaaaa\n".repeat(1_550_000);
    let import_413 = client
        .post(format!("{base}/api/data/table/import"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "connectionId": conn_a.id,
            "tableName": "t_items",
            "format": "csv",
            "content": oversized_csv,
            "previewOnly": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(import_413.status(), 413);
    let err_413: Value = import_413.json().await.unwrap();
    assert_eq!(err_413["code"], "SQL_FILE_TOO_LARGE");

    // [M-04] SQL history & history stats server-side status/actor pushdown (and scope=mine isolation)
    store
        .insert_sql_history(conn_a.id, "SELECT 1", "QUERY", "SUCCESS", 5, None, "rev_admin")
        .unwrap();
    store
        .insert_sql_history(
            conn_a.id,
            "SELECT bad",
            "QUERY",
            "FAILED",
            12,
            Some("syntax"),
            "rev_admin",
        )
        .unwrap();
    store
        .insert_sql_history(conn_a.id, "SELECT 2", "QUERY", "SUCCESS", 3, None, "rev_viewer")
        .unwrap();

    let failed_only: Vec<Value> = client
        .get(format!(
            "{base}/api/sql/history?connectionId={}&scope=all&status=FAILED&actor=rev_admin",
            conn_a.id
        ))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(failed_only.len(), 1);
    assert_eq!(failed_only[0]["status"], "FAILED");
    assert_eq!(failed_only[0]["actor"], "rev_admin");

    // Viewer requesting scope=mine&actor=rev_admin gets empty list (never leaks admin's SQL)
    let viewer_peek: Vec<Value> = client
        .get(format!(
            "{base}/api/sql/history?connectionId={}&scope=mine&actor=rev_admin",
            conn_a.id
        ))
        .header("Cookie", &viewer_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(viewer_peek.is_empty());

    let stats_failed: Value = client
        .get(format!(
            "{base}/api/sql/history/stats?connectionId={}&scope=all&status=FAILED&actor=rev_admin",
            conn_a.id
        ))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stats_failed["summary"]["total"], 1);
    assert_eq!(stats_failed["summary"]["failed"], 1);

    // [M-05] execute-script & tx execute explicitly return metadataChanged
    let script_select: Value = client
        .post(format!("{base}/api/sql/execute-script"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "connectionId": conn_a.id,
            "sql": "SELECT id FROM t_items;"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(script_select["metadataChanged"], false);

    let script_ddl: Value = client
        .post(format!("{base}/api/sql/execute-script"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "connectionId": conn_a.id,
            "sql": "CREATE TABLE t_ddl_check (id INTEGER PRIMARY KEY);"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(script_ddl["metadataChanged"], true);

    let tx_begin: Value = client
        .post(format!("{base}/api/sql/transactions"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({ "connectionId": conn_a.id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let tx_id = tx_begin["id"].as_str().unwrap().to_string();
    let tx_select: Value = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/execute"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({ "sql": "SELECT id FROM t_items" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tx_select["metadataChanged"], false);
    let _ = client
        .post(format!("{base}/api/sql/transactions/{tx_id}/rollback"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .send()
        .await
        .unwrap();

    // [M-06] GET /api/metadata/{conn_id}/objects?objectType=VIEW filters server-side
    let views_page: Value = client
        .get(format!("{base}/api/metadata/{}/objects?objectType=VIEW", conn_a.id))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(views_page["total"], 1);
    assert_eq!(views_page["items"][0]["name"], "v_items");
    assert_eq!(views_page["items"][0]["objectType"], "VIEW");

    // [M-06] GET /api/backups/history without connectionId returns visible connections' history
    // while hiding conn_b from operator (which only has BackupRestore on conn_a).
    let bak_task_b = services
        .ops
        .backup
        .create_task(
            &BackupTaskRequest {
                name: "rev-bak-b".into(),
                connection_id: conn_b.id,
                scope: "DATABASE".into(),
                schema_name: None,
                table_name: None,
                table_names: Vec::new(),
                backup_method: "SQL".into(),
                tool_path: None,
                extra_args: None,
                native_connect_name: None,
                cron: Some("0 0 1 * * *".into()),
                schedule_zone: Some("UTC".into()),
                retention_count: Some(5),
                retention_days: None,
                storage_profile_id: None,
                remote_path: None,
                enabled: false,
            },
            "rev_admin",
        )
        .unwrap();
    let _bak_b_hist = store
        .insert_backup_history(&BackupHistoryRecord {
            id: 0,
            task_id: bak_task_b.id,
            connection_id: conn_b.id,
            status: "SUCCESS".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: None,
            staging_file_path: None,
            upload_status: None,
            file_size: Some(12),
            checksum_sha256: None,
            cancel_requested: false,
            started_at: "2027-01-02T01:00:00Z".into(),
            finished_at: Some("2027-01-02T01:00:01Z".into()),
        })
        .unwrap();

    let ops_hist: Value = client
        .get(format!("{base}/api/backups/history?limit=20"))
        .header("Cookie", &ops_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let ops_items = ops_hist["items"].as_array().unwrap();
    assert_eq!(ops_items.len(), 1);
    assert_eq!(ops_items[0]["connectionId"], conn_a.id);

    let admin_hist: Value = client
        .get(format!("{base}/api/backups/history?limit=20"))
        .header("Cookie", &admin_cookie)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(admin_hist["items"].as_array().unwrap().len(), 2);

    // [L-02] POST /api/sql/export & POST /api/data/table/export attach x-export-row-count header
    let sql_exp_resp = client
        .post(format!("{base}/api/sql/export"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "connectionId": conn_a.id,
            "sql": "SELECT id, val FROM t_items ORDER BY id",
            "format": "csv",
            "executionId": "exp-row-count-check"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        sql_exp_resp
            .headers()
            .get("x-export-row-count")
            .and_then(|v| v.to_str().ok()),
        Some("3")
    );

    let tbl_exp_resp = client
        .post(format!("{base}/api/data/table/export"))
        .header("Cookie", &admin_cookie)
        .header("X-CSRF-Token", &admin_csrf)
        .json(&json!({
            "query": {
                "connectionId": conn_a.id,
                "tableName": "t_items"
            },
            "format": "csv"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        tbl_exp_resp
            .headers()
            .get("x-export-row-count")
            .and_then(|v| v.to_str().ok()),
        Some("3")
    );

    handle.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}
