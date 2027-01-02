//! SQLite WAL metadata repository, AES-256-GCM / PBKDF2 crypto & Keychain,
//! SHA-256 audit hash chain, RBAC, MCP settings, operational repos, and user preferences.

pub mod audit;
pub mod connections;
pub mod crypto;
pub mod db;
pub mod home;
pub mod i18n;
pub mod mcp_repo;
pub mod migrations;
pub mod ops_repo;
pub mod preferences;
pub mod rbac_repo;
pub mod sql_dev;

pub use audit::{
    AlertStatus, AuditChain, AuditChainStatus, AuditChainVerification, AuditCsvExport,
    AuditLogQuery, AuditWebhookConfig, AuditWebhookService, NewAuditEvent, parse_alert_actions,
};
pub use connections::{
    ConfigArchiveConflictStrategy, ConfigArchiveExportOptions, ConfigArchiveImportOptions,
    ConfigArchiveImportSummary, ConnectionSecrets, RemotePoolSettings,
    connection_confirmation_fingerprint,
};
pub use crypto::{
    ConfigArchiveCrypto, ConfigArchiveHeader, CryptoService, DISABLE_KEYCHAIN_ENV_VAR,
    EncryptedConfigArchive, KEYRING_ACCOUNT, KEYRING_SERVICE, MASTER_KEY_ENV_VAR,
    MasterKeyAdoptReport, adopt_master_key, adopt_master_key_with_options,
};
pub use db::Store;
pub use home::AppHome;
pub use mcp_repo::{
    McpAgentConnectionGrant, McpAgentCreated, McpAgentRecord, McpSettings, validate_mcp_settings,
};
pub use migrations::LATEST_SCHEMA_VERSION;
pub use ops_repo::{
    BackupHistoryRecord, BackupTaskRequest, INTERRUPTED_JOB_RECOVERY_MESSAGE,
    InterruptedRecoveryReport, MigrationArtifactRecord, MigrationItemRecord, MigrationJobRecord,
    RestoreJobRecord, RestoreUploadRecord, ScheduledQueryConfirmationAnchor, ScheduledQueryRecord,
    ScheduledQueryRunRecord, SchemaSnapshotCaptureResult, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, StorageProfileRecord, StorageProfileRequest, StorageProfileSecrets,
    interrupted_job_recovery_message,
};
pub use preferences::{
    MAX_RECENT_COMMANDS, MAX_RECENT_OBJECTS, ObjectRef, PreferencesStore, SqlSessionTab,
    UserPreferences,
};
pub use rbac_repo::{
    AppAccessTokenRecord, AppUserGroupRecord, AppUserRecord, ConnectionAccessGrantRecord,
    ConnectionAccessPolicyRecord, CreatedAccessToken, VerifiedAccessToken, hash_password_argon2,
    verify_password_argon2,
};
pub use sql_dev::{
    ActorStat, DEFAULT_MAX_COMPLETED_COMMAND_LOG_JOBS, DEFAULT_MAX_SQL_HISTORY_ROWS, FailedSqlStat,
    HistoryGroup, HistorySummary, HistoryWindow, NewSqlCommandLog, SqlCommandJobRecord,
    SqlCommandLogRecord, SqlFileExecutionRecord, SqlHistoryQuery, SqlHistoryRecord,
    SqlHistoryStats, SqlSnippetRecord, SqlSnippetRequest,
};
pub use zql_core;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use zql_core::{
        ConnectionPermission, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode,
        McpAccessLevel, PASSWORD_MASK, SshAuthMode, SshTunnelConfig,
    };

    fn sample_conn_req(name: &str) -> ConnectionRequest {
        ConnectionRequest {
            name: name.to_string(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://localhost:5432/demo".to_string(),
            username: "postgres".to_string(),
            password: Some("super-secret-pw".to_string()),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: Some("Core".to_string()),
            tags: Some("primary,analytics".to_string()),
            default_schema: Some("public".to_string()),
            init_sql: Some("SET search_path TO public".to_string()),
            description: Some("Demo PG".to_string()),
            ssh: Some(SshTunnelConfig {
                enabled: true,
                host: "bastion.internal".to_string(),
                port: 2222,
                username: "ops".to_string(),
                auth_mode: SshAuthMode::PrivateKey,
                password: None,
                private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----".to_string()),
                passphrase: Some("key-pass".to_string()),
                server_fingerprint: Some("SHA256:abc".to_string()),
                skip_host_key_check: false,
            }),
        }
    }

    #[test]
    fn migrations_create_all_34_domain_tables_and_defaults() {
        let store = Store::open_in_memory("test-master-key").unwrap();
        let tables = store.list_table_names().unwrap();
        let expected = [
            "app_access_token",
            "app_access_token_connection",
            "app_user",
            "app_user_group",
            "app_user_group_member",
            "audit_chain_state",
            "audit_log",
            "backup_history",
            "backup_task",
            "backup_task_table",
            "connection_access_grant",
            "connection_access_policy",
            "db_connection",
            "mcp_agent",
            "mcp_agent_connection",
            "mcp_allowed_origin",
            "mcp_settings",
            "migration_artifact",
            "migration_item",
            "migration_job",
            "remote_pool_settings",
            "restore_job",
            "restore_upload",
            "scheduled_query",
            "scheduled_query_run",
            "schema_migrations",
            "schema_snapshot",
            "schema_snapshot_target",
            "sql_command_job",
            "sql_command_log",
            "sql_file_execution",
            "sql_history",
            "sql_snippet",
            "storage_profile",
            "table_relation",
        ];
        for t in expected {
            assert!(tables.contains(&t.to_string()), "missing table {t}");
        }

        // Singleton defaults
        let pool = store.get_remote_pool_settings().unwrap();
        assert_eq!(pool.maximum_pool_size, 10);
        let mcp = store.get_mcp_settings().unwrap();
        assert!(mcp.enabled);
        assert_eq!(mcp.default_query_rows, 100);
        assert_eq!(mcp.max_query_rows, 500);
        assert_eq!(mcp.max_result_cells, 20_000);
        assert_eq!(mcp.session_ttl_minutes, 120);
    }

    #[test]
    fn app_home_and_file_store_startup_secret_invariant() {
        let dir = std::env::temp_dir().join(format!("zql-store-test-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        home.ensure_dirs().unwrap();
        assert_eq!(AppHome::ENV_VAR, "ZQL_HOME");
        assert_eq!(KEYRING_SERVICE, "ZQL");
        assert_eq!(KEYRING_ACCOUNT, "master-key");
        assert_eq!(MASTER_KEY_ENV_VAR, "ZQL_MASTER_KEY");
        assert!(home.data_dir().is_dir());
        assert!(home.backups_dir().is_dir());
        assert!(home.exports_dir().is_dir());
        assert!(home.sql_files_dir().is_dir());
        assert!(home.migrations_dir().is_dir());
        assert!(home.logs_dir().is_dir());
        assert!(home.runtime_dir().is_dir());
        assert!(home.drivers_dir().is_dir());
        assert!(home.agents_dir().is_dir());
        assert!(home.jdbc_drivers_dir().is_dir());
        assert_eq!(home.db_path(), dir.join("data").join("zql.db"));
        assert_eq!(
            home.master_key_path(),
            dir.join("secrets").join("zql-master.key")
        );
        assert_eq!(home.log_path(), dir.join("logs").join("zql.log"));
        assert_eq!(home.app_lock_path(), dir.join("runtime").join("app.lock"));
        assert_eq!(
            home.cli_endpoint_path(),
            dir.join("runtime").join("cli-endpoint.json")
        );
        assert_eq!(home.preferences_path(), dir.join("preferences.json"));

        let crypto_a = Arc::new(CryptoService::new("master-key-A"));
        let store = Store::open_with_crypto(home.clone(), crypto_a.clone()).unwrap();
        store
            .create_connection(&sample_conn_req("pg-prod"))
            .unwrap();
        drop(store);

        // Re-opening with the same key succeeds
        let reopened = Store::open_with_crypto(home.clone(), crypto_a).unwrap();
        assert_eq!(reopened.list_connections().unwrap().len(), 1);
        drop(reopened);

        // Re-opening with the wrong key fails startup invariant
        let crypto_b = Arc::new(CryptoService::new("wrong-master-key-B"));
        let err = Store::open_with_crypto(home, crypto_b).err().unwrap();
        assert_eq!(err.code, ErrorCode::InternalError);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crypto_aes_gcm_and_pbkdf2_config_archive_roundtrip() {
        let crypto = CryptoService::new("test-key-material");
        let ct1 = crypto.encrypt("hello-secret").unwrap();
        let ct2 = crypto.encrypt("hello-secret").unwrap();
        assert_ne!(ct1, ct2, "random IV should produce unique ciphertexts");
        assert_eq!(crypto.decrypt(&ct1).unwrap(), "hello-secret");
        assert_eq!(crypto.decrypt(&ct2).unwrap(), "hello-secret");

        let wrong_crypto = CryptoService::new("other-key");
        assert!(wrong_crypto.decrypt(&ct1).is_err());

        // Min passphrase length enforced
        assert!(ConfigArchiveCrypto::encrypt("{}", "short", Some(100_000)).is_err());

        // Valid PBKDF2 + AES-GCM archive with header AAD
        let mut archive =
            ConfigArchiveCrypto::encrypt(r#"{"ok":true}"#, "strong-passphrase-123", Some(100_000))
                .unwrap();
        assert_eq!(archive.header.format, "zql-config-archive");
        assert_eq!(archive.header.version, 1);
        assert_eq!(
            ConfigArchiveCrypto::decrypt(&archive, "strong-passphrase-123").unwrap(),
            r#"{"ok":true}"#
        );

        // Wrong passphrase rejected
        assert!(ConfigArchiveCrypto::decrypt(&archive, "wrong-passphrase-999").is_err());

        // Tampering with AAD header rejected
        archive.header.iterations += 1;
        assert!(ConfigArchiveCrypto::decrypt(&archive, "strong-passphrase-123").is_err());
    }

    #[test]
    fn connections_crud_masked_password_preservation_clone_and_archive() {
        let store = Store::open_in_memory("conn-test-key").unwrap();
        let created = store
            .create_connection(&sample_conn_req("pg-main"))
            .unwrap();
        assert_eq!(created.tags, vec!["primary", "analytics"]);
        assert!(created.ssh.enabled);
        assert!(created.ssh.has_private_key);
        assert!(created.ssh.has_passphrase);
        assert!(!created.ssh.has_password);

        // Updating with PASSWORD_MASK preserves stored password and SSH secrets
        let mut update_req = sample_conn_req("pg-main");
        update_req.password = Some(PASSWORD_MASK.to_string());
        update_req.ssh.as_mut().unwrap().private_key = Some(PASSWORD_MASK.to_string());
        update_req.ssh.as_mut().unwrap().passphrase = None;
        update_req.description = Some("Updated desc".to_string());
        let updated = store.update_connection(created.id, &update_req).unwrap();
        assert_eq!(updated.description.as_deref(), Some("Updated desc"));

        let secrets = store.get_connection_secrets(created.id).unwrap();
        assert_eq!(secrets.password.as_deref(), Some("super-secret-pw"));
        assert_eq!(
            secrets.ssh_private_key.as_deref(),
            Some("-----BEGIN OPENSSH PRIVATE KEY-----")
        );
        assert_eq!(secrets.ssh_passphrase.as_deref(), Some("key-pass"));

        // Clone preserves secrets
        let cloned = store.clone_connection(created.id, None).unwrap();
        assert_eq!(cloned.name, "pg-main (Copy)");
        assert_eq!(
            store
                .get_connection_secrets(cloned.id)
                .unwrap()
                .password
                .as_deref(),
            Some("super-secret-pw")
        );

        // Export & import config archive into a brand-new store
        let archive = store
            .export_config_archive("archive-passphrase-2026", None)
            .unwrap();
        let target_store = Store::open_in_memory("another-master-key").unwrap();
        let summary = target_store
            .import_config_archive(&archive, "archive-passphrase-2026", false)
            .unwrap();
        assert_eq!(summary.imported, 2);
        assert_eq!(summary.updated, 0);
        assert_eq!(summary.skipped, 0);
        let imported_conn = target_store
            .get_connection_by_name("pg-main")
            .unwrap()
            .unwrap();
        assert_eq!(
            target_store
                .get_connection_secrets(imported_conn.id)
                .unwrap()
                .password
                .as_deref(),
            Some("super-secret-pw")
        );
    }

    #[test]
    fn sql_dev_history_stats_snippets_command_logs_and_relations() {
        let store = Store::open_in_memory("sql-dev-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("dev-db")).unwrap();

        store
            .insert_sql_history(conn.id, "SELECT 1", "QUERY", "SUCCESS", 15, None, "alice")
            .unwrap();
        store
            .insert_sql_history(
                conn.id,
                "SELECT slow()",
                "QUERY",
                "SUCCESS",
                850,
                None,
                "alice",
            )
            .unwrap();
        store
            .insert_sql_history(
                conn.id,
                "SELECT * FROM bad",
                "QUERY",
                "FAILED",
                40,
                Some("table not found"),
                "bob",
            )
            .unwrap();
        let stats = store.sql_history_stats(Some(conn.id), 5).unwrap();
        assert_eq!(stats.total_count, 3);
        assert_eq!(stats.success_count, 2);
        assert_eq!(stats.failed_count, 1);
        assert_eq!(stats.slowest[0].elapsed_ms, 850);
        assert_eq!(stats.most_failed[0].fail_count, 1);
        assert_eq!(stats.top_actors[0].actor, "alice");
        assert_eq!(stats.top_actors[0].count, 2);

        // Snippets + use_count + duplicate name check
        let snip = store
            .create_sql_snippet(&SqlSnippetRequest {
                name: "Active Users".into(),
                description: Some("Lists active users".into()),
                sql_text: "SELECT * FROM users WHERE active = 1".into(),
                db_type: Some("postgresql".into()),
                tags: Some("users".into()),
                parameters_json: None,
                visibility: Some("SHARED".into()),
                owner_user_id: None,
                actor: Some("alice".into()),
            })
            .unwrap();
        let dup_err = store
            .create_sql_snippet(&SqlSnippetRequest {
                name: "active users".into(),
                description: None,
                sql_text: "SELECT 1".into(),
                db_type: None,
                tags: None,
                parameters_json: None,
                visibility: None,
                owner_user_id: None,
                actor: None,
            })
            .err()
            .unwrap();
        assert_eq!(dup_err.code, ErrorCode::SnippetNameTaken);
        let used = store.mark_sql_snippet_used(snip.id).unwrap();
        assert_eq!(used.use_count, 1);
        assert!(used.last_used_at.is_some());
    }

    #[test]
    fn schema_snapshot_deduplication_and_ops_repos() {
        let store = Store::open_in_memory("ops-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("ops-db")).unwrap();

        let first = store
            .capture_schema_snapshot(
                conn.id,
                "public",
                Some("v1"),
                12,
                "sha-aaa",
                "[]",
                "desktop",
            )
            .unwrap();
        assert!(!first.deduplicated);

        let second = store
            .capture_schema_snapshot(conn.id, "public", None, 12, "sha-aaa", "[]", "desktop")
            .unwrap();
        assert!(second.deduplicated);
        assert_eq!(second.snapshot.id, first.snapshot.id);
        assert!(second.snapshot.last_seen_at >= first.snapshot.last_seen_at);

        let third = store
            .capture_schema_snapshot(
                conn.id,
                "public",
                Some("v2"),
                13,
                "sha-bbb",
                "[{}]",
                "desktop",
            )
            .unwrap();
        assert!(!third.deduplicated);
        assert_ne!(third.snapshot.id, first.snapshot.id);
        assert_eq!(
            store
                .list_schema_snapshots(conn.id, Some("public"), 10)
                .unwrap()
                .len(),
            2
        );

        // Storage profile + backup task in-use check + type immutability
        let sp = store
            .create_storage_profile(&StorageProfileRequest {
                name: "sftp-main".into(),
                storage_type: "SFTP".into(),
                host: "backup.local".into(),
                port: Some(22),
                username: Some("bak".into()),
                password: Some("bak-secret".into()),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        assert!(sp.has_password);
        let type_err = store
            .update_storage_profile(
                sp.id,
                &StorageProfileRequest {
                    name: "sftp-main".into(),
                    storage_type: "FTP".into(),
                    host: "backup.local".into(),
                    ..Default::default()
                },
            )
            .err()
            .unwrap();
        assert_eq!(type_err.code, ErrorCode::StorageProfileTypeImmutable);

        let bt = store
            .create_backup_task(&BackupTaskRequest {
                name: "nightly".into(),
                connection_id: conn.id,
                scope: "TABLES".into(),
                table_names: vec!["users".into(), "orders".into()],
                backup_method: "SQL".into(),
                storage_profile_id: Some(sp.id),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(bt.table_names, vec!["users", "orders"]);

        assert_eq!(
            store.delete_storage_profile(sp.id).err().unwrap().code,
            ErrorCode::StorageProfileInUse
        );
        assert_eq!(
            store.delete_connection(conn.id, false).err().unwrap().code,
            ErrorCode::ConnectionHasBackupTasks
        );
    }

    #[test]
    fn audit_chain_exact_hash_format_tamper_detection_and_webhook_limits() {
        // Verify exact length-prefixed byte format (0xFF for None, BE u32 len + UTF-8 for Some)
        let manual = {
            use sha2::{Digest, Sha256};
            let mut h = Sha256::new();
            h.update([0xFFu8]); // prev_hash = None
            h.update((5u32).to_be_bytes());
            h.update(b"alice");
            h.update((9u32).to_be_bytes());
            h.update(b"SQL_QUERY");
            h.update((1u32).to_be_bytes());
            h.update(b"7"); // connection_id = Some(7)
            h.update((5u32).to_be_bytes());
            h.update(b"users");
            h.update([0xFFu8]); // detail = None
            h.update([0xFFu8]); // remote_address = None
            h.update([0xFFu8]); // forwarded_for = None
            h.update([0xFFu8]); // user_agent = None
            h.update([0xFFu8]); // request_id = None
            let ts = "1700000000000";
            h.update((ts.len() as u32).to_be_bytes());
            h.update(ts.as_bytes());
            crypto::hex_encode(&h.finalize())
        };
        let computed = AuditChain::compute_event_hash(
            None,
            "alice",
            "SQL_QUERY",
            Some(7),
            Some("users"),
            None,
            None,
            None,
            None,
            None,
            1_700_000_000_000,
        );
        assert_eq!(computed, manual);

        // Append 3 chained entries and verify Valid
        let store = Store::open_in_memory("audit-key").unwrap();
        let e1 = store
            .append_audit_log(&NewAuditEvent {
                actor: "alice".into(),
                action: "CONNECTION_CREATE".into(),
                connection_id: Some(1),
                target: Some("pg-prod".into()),
                detail: Some("created".into()),
                ..Default::default()
            })
            .unwrap();
        let e2 = store
            .append_audit_log(&NewAuditEvent {
                actor: "bob".into(),
                action: "SQL_EXECUTE".into(),
                connection_id: Some(1),
                target: Some("users".into()),
                detail: Some("UPDATE users SET a=1 WHERE id=2".into()),
                ..Default::default()
            })
            .unwrap();
        let _e3 = store
            .append_audit_log(&NewAuditEvent {
                actor: "alice".into(),
                action: "BACKUP_RUN".into(),
                connection_id: Some(1),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(e2.prev_hash, e1.event_hash);

        let v_ok = store.verify_audit_chain().unwrap();
        assert_eq!(v_ok.status, AuditChainStatus::Valid);
        assert_eq!(v_ok.checked_count, 3);
        assert_eq!(v_ok.first_invalid_id, None);

        // CSV export contains header and rows
        let csv = store
            .export_audit_logs_csv(&AuditLogQuery::default())
            .unwrap();
        assert!(csv.starts_with("id,createdAt,actor,action,"));
        assert!(csv.contains("CONNECTION_CREATE"));

        // Tamper with row #2 detail -> verify detects Invalid at first_invalid_id == Some(e2.id)
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE audit_log SET detail = 'TAMPERED' WHERE id = ?1",
                    rusqlite::params![e2.id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let v_bad = store.verify_audit_chain().unwrap();
        assert_eq!(v_bad.status, AuditChainStatus::Invalid);
        assert_eq!(v_bad.first_invalid_id, Some(e2.id));

        // AuditWebhookService cooldown (30s) & HMAC-SHA256 signing
        let sig = AuditWebhookService::sign_payload("my-secret", b"{}");
        assert!(sig.starts_with("sha256="));
        assert_eq!(sig.len(), 7 + 64);

        let (svc, mut rx) = AuditWebhookService::with_channel(AuditWebhookConfig {
            url: "http://127.0.0.1:9999/hook".into(),
            hmac_secret: Some("sec".into()),
            queue_capacity: 8,
            cooldown: Duration::from_secs(30),
            max_per_minute: 60,
        });
        let t0 = Instant::now();
        assert!(svc.try_enqueue_at(e1.clone(), t0));
        assert!(
            !svc.try_enqueue_at(e1.clone(), t0 + Duration::from_secs(10)),
            "cooldown should suppress"
        );
        assert!(
            svc.try_enqueue_at(e1.clone(), t0 + Duration::from_secs(31)),
            "after cooldown should pass"
        );
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn rbac_lockout_permissions_pat_and_mcp_agents() {
        let store = Store::open_in_memory("rbac-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("prod-db"))
            .unwrap();

        let admin = store
            .create_local_user("admin", "Admin", "AdminPass123!", "ADMIN")
            .unwrap();
        let op = store
            .create_local_user("alice", "Alice", "AlicePass123!", "OPERATOR")
            .unwrap();
        let viewer = store
            .create_local_user("bob", "Bob", "BobPass#1234!", "VIEWER")
            .unwrap();

        // Successful auth
        assert_eq!(
            store
                .authenticate_local_user("alice", "AlicePass123!")
                .unwrap()
                .id,
            op.id
        );

        // Lockout after 5 failed attempts on bob
        for _ in 0..5 {
            assert!(store.authenticate_local_user("bob", "WrongPass!").is_err());
        }
        let locked_err = store
            .authenticate_local_user("bob", "BobPass#1234!")
            .err()
            .unwrap();
        assert_eq!(locked_err.status, 423);

        // RESTRICTED policy with direct + group grants
        store
            .set_connection_access_policy(conn.id, "RESTRICTED", None)
            .unwrap();
        assert!(
            store
                .evaluate_connection_permissions(op.id, conn.id)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .evaluate_connection_permissions(admin.id, conn.id)
                .unwrap()
                .len(),
            7
        );

        let grp = store.create_user_group("DBA", Some("DBAs")).unwrap();
        store.add_user_to_group(grp.id, op.id).unwrap();
        store
            .grant_connection_permission(conn.id, "GROUP", grp.id, ConnectionPermission::Query)
            .unwrap();
        store
            .grant_connection_permission(conn.id, "USER", op.id, ConnectionPermission::Export)
            .unwrap();
        let eff = store
            .evaluate_connection_permissions(op.id, conn.id)
            .unwrap();
        assert!(eff.contains(&ConnectionPermission::Query));
        assert!(eff.contains(&ConnectionPermission::Export));
        assert!(!eff.contains(&ConnectionPermission::Ddl));

        // PAT lifecycle & auth_version invalidation
        let created_pat = store
            .create_access_token(op.id, "cli-mac", "SELECTED", &[conn.id], None)
            .unwrap();
        assert!(created_pat.plaintext.starts_with("zql_pat_"));
        let verified = store
            .verify_access_token(&created_pat.plaintext, Some("127.0.0.1"))
            .unwrap()
            .unwrap();
        assert_eq!(verified.user.id, op.id);
        assert!(Store::token_allows_connection(&verified.token, conn.id));
        assert!(!Store::token_allows_connection(
            &verified.token,
            conn.id + 99
        ));

        store.bump_user_auth_version(op.id).unwrap();
        assert!(
            store
                .verify_access_token(&created_pat.plaintext, None)
                .unwrap()
                .is_none()
        );

        // MCP agent create/verify/rotate
        let created_agent = store
            .create_mcp_agent(
                "claude-desktop",
                false,
                false,
                &[(conn.id, McpAccessLevel::ReadOnly)],
            )
            .unwrap();
        assert!(created_agent.api_key.starts_with("zql_mcp_"));
        assert!(
            store
                .verify_mcp_agent_key(&created_agent.api_key)
                .unwrap()
                .is_some()
        );
        let rotated = store.rotate_mcp_agent_key("claude-desktop").unwrap();
        assert!(rotated.starts_with("zql_mcp_"));
        assert!(
            store
                .verify_mcp_agent_key(&created_agent.api_key)
                .unwrap()
                .is_none()
        );
        assert!(store.verify_mcp_agent_key(&rotated).unwrap().is_some());
        let _ = viewer;
    }

    #[test]
    fn preferences_roundtrip_and_caps() {
        let dir = std::env::temp_dir().join(format!("zql-prefs-test-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));

        let mut prefs = UserPreferences {
            theme: "dark".into(),
            explorer_collapsed: true,
            explorer_width: 310.0,
            sql_split_ratio: 0.55,
            selected_connection_id: Some(42),
            favorite_connection_ids: vec![42, 7],
            sql_session_tabs: vec![SqlSessionTab {
                id: "tab-1".into(),
                title: "Query 1".into(),
                connection_id: Some(42),
                schema_name: Some("public".into()),
                sql: "SELECT 1".into(),
                pinned: true,
            }],
            active_sql_tab_id: Some("tab-1".into()),
            ..Default::default()
        };
        for i in 0..25 {
            prefs.push_recent_object(ObjectRef {
                connection_id: 42,
                schema_name: Some("public".into()),
                object_name: format!("tbl_{i}"),
                object_type: "TABLE".into(),
            });
        }
        for i in 0..10 {
            prefs.push_recent_command(format!("cmd_{i}"));
        }
        store.save(&prefs).unwrap();

        let loaded = store.load().unwrap();
        assert_eq!(loaded.theme, "dark");
        assert!(loaded.explorer_collapsed);
        assert_eq!(loaded.recent_objects.len(), MAX_RECENT_OBJECTS);
        assert_eq!(loaded.recent_objects[0].object_name, "tbl_24");
        assert_eq!(loaded.recent_commands.len(), MAX_RECENT_COMMANDS);
        assert_eq!(loaded.recent_commands[0], "cmd_9");
        assert_eq!(loaded.sql_session_tabs.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sql_file_execution_command_job_and_logs() {
        let store = Store::open_in_memory("cmd-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("cmd-db")).unwrap();

        let job = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                id: 0,
                connection_id: conn.id,
                connection_name: conn.name.clone(),
                target_db_type: "postgresql".into(),
                file_name: "seed.sql".into(),
                file_path: "/tmp/seed.sql".into(),
                file_size: 1024,
                checksum_sha256: "abc123".into(),
                detected_charset: "UTF-8".into(),
                statement_delimiter: Some(";".into()),
                transaction_mode: "SINGLE_TRANSACTION".into(),
                end_of_file_action: "COMMIT".into(),
                transaction_control_count: 0,
                opaque_count: 0,
                commit_count: 1,
                rollback_count: 0,
                last_commit_index: Some(1),
                transaction_outcome: Some("COMMITTED".into()),
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                processed_bytes: 512,
                statement_total: 2,
                statement_done: 1,
                failed_start_line: None,
                failed_end_line: None,
                failed_sql: None,
                compilation_errors: None,
                message: None,
                cancel_requested: false,
                actor: "desktop".into(),
                owner_agent_id: None,
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();

        store.create_sql_command_job(job.id, "CONTINUE").unwrap();
        let l1 = store
            .append_sql_command_log(job.id, "STMT_OK", Some(1), Some(1), Some(2), Some(8), "OK")
            .unwrap();
        let l2 = store
            .append_sql_command_log(
                job.id,
                "STMT_OK",
                Some(2),
                Some(3),
                Some(4),
                Some(5),
                "DONE",
            )
            .unwrap();
        assert_eq!(l1.seq, 1);
        assert_eq!(l2.seq, 2);
        let logs = store.list_sql_command_logs(job.id, 1, 10).unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].text, "DONE");
    }

    #[test]
    fn audit_chain_partial_tail_truncation_and_rate_limit() {
        let store = Store::open_in_memory("audit2-key").unwrap();
        // Insert a legacy unchained row before chained rows
        store
            .with_conn(|c| {
                c.execute(
                    "INSERT INTO audit_log (actor, action, created_at_ms, created_at) VALUES ('legacy', 'LOGIN', 1000, '2025-01-01T00:00:00Z')",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        let chained = store
            .append_audit_log(&NewAuditEvent {
                actor: "alice".into(),
                action: "SQL_QUERY".into(),
                ..Default::default()
            })
            .unwrap();
        let partial = store.verify_audit_chain().unwrap();
        assert_eq!(partial.status, AuditChainStatus::Partial);
        assert_eq!(partial.unchained_count, 1);
        assert_eq!(partial.checked_count, 1);

        // Tail truncation detection against audit_chain_state.anchor_hash
        store
            .with_conn(|c| {
                c.execute(
                    "DELETE FROM audit_log WHERE id = ?1",
                    rusqlite::params![chained.id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let truncated = store.verify_audit_chain().unwrap();
        assert_eq!(truncated.status, AuditChainStatus::Invalid);

        // Rate limit 60/min enforcement
        let (svc, _rx) = AuditWebhookService::with_channel(AuditWebhookConfig {
            url: "http://127.0.0.1:9999/hook".into(),
            hmac_secret: None,
            queue_capacity: 128,
            cooldown: Duration::from_secs(0),
            max_per_minute: 60,
        });
        let t0 = Instant::now();
        for i in 0..60 {
            let mut ev = chained.clone();
            ev.action = format!("ACT_{i}");
            assert!(svc.try_enqueue_at(ev, t0));
        }
        let mut ev61 = chained.clone();
        ev61.action = "ACT_61".into();
        assert!(!svc.try_enqueue_at(ev61.clone(), t0 + Duration::from_secs(10)));
        assert!(svc.try_enqueue_at(ev61, t0 + Duration::from_secs(61)));
    }

    #[test]
    fn ops_restore_scheduled_query_and_migration_records() {
        let store = Store::open_in_memory("ops2-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("mig-db")).unwrap();

        let up = store
            .insert_restore_upload(&RestoreUploadRecord {
                id: 0,
                original_name: "dump.sql".into(),
                file_path: "/tmp/dump.sql".into(),
                file_size: 2048,
                checksum_sha256: "deadbeef".into(),
                file_format: "SQL".into(),
                source_db_type: Some("postgresql".into()),
                owner_user_id: None,
                created_at: String::new(),
                expires_at: "2027-01-01T00:00:00Z".into(),
            })
            .unwrap();
        let rjob = store
            .insert_restore_job(&RestoreJobRecord {
                id: 0,
                source_kind: "UPLOAD".into(),
                source_id: up.id,
                source_name: up.original_name.clone(),
                source_file_path: up.file_path.clone(),
                source_checksum: Some(up.checksum_sha256.clone()),
                file_format: "SQL".into(),
                source_db_type: Some("postgresql".into()),
                target_connection_id: conn.id,
                target_db_type: "postgresql".into(),
                conflict_mode: "SKIP".into(),
                namespace_mapping: None,
                status: "QUEUED".into(),
                phase: None,
                progress_current: 0,
                progress_total: 10,
                message: None,
                cancel_requested: false,
                actor: "desktop".into(),
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();
        assert!(rjob.id > 0);

        let sq = store
            .create_scheduled_query(
                conn.id,
                "Daily Users",
                "SELECT * FROM users",
                "csv",
                "0 0 * * *",
                "UTC",
                true,
                false,
            )
            .unwrap();
        let run = store
            .insert_scheduled_query_run(&ScheduledQueryRunRecord {
                id: 0,
                task_id: sq.id,
                connection_id: conn.id,
                task_name: sq.name.clone(),
                status: "SUCCESS".into(),
                message: None,
                started_at: String::new(),
                finished_at: None,
                file_name: Some("daily.csv".into()),
                file_path: Some("/tmp/daily.csv".into()),
                file_size: Some(128),
            })
            .unwrap();
        assert!(run.id > 0);

        let target = store
            .upsert_schema_snapshot_target(conn.id, "public", "0 2 * * *", "UTC", true, 30)
            .unwrap();
        assert_eq!(target.keep_snapshots, 30);

        let art = store
            .insert_migration_artifact(&MigrationArtifactRecord {
                id: 0,
                name: "pkg1.zqlpkg".into(),
                file_path: "/tmp/pkg1.zqlpkg".into(),
                storage_profile_id: None,
                remote_path: None,
                file_size: 4096,
                checksum: "cafebabe".into(),
                source_db_type: "postgresql".into(),
                source_version: Some("16.0".into()),
                source_schema: Some("public".into()),
                format_version: 1,
                table_count: 2,
                total_rows: 100,
                total_bytes: 2048,
                manifest_json: "{}".into(),
                owner_user_id: None,
                created_at: String::new(),
                expires_at: None,
            })
            .unwrap();
        let mjob = store
            .insert_migration_job(&MigrationJobRecord {
                id: 0,
                mode: "DIRECT".into(),
                source_kind: "CONNECTION".into(),
                source_connection_id: Some(conn.id),
                source_artifact_id: Some(art.id),
                source_db_type: "postgresql".into(),
                source_schema: Some("public".into()),
                target_connection_id: Some(conn.id),
                target_db_type: "mysql".into(),
                target_schema: Some("demo".into()),
                output_artifact_id: None,
                conflict_mode: "FAIL".into(),
                options_json: "{}".into(),
                assessment_json: None,
                snapshot_token: None,
                status: "RUNNING".into(),
                phase: Some("DATA".into()),
                total_items: 1,
                completed_items: 0,
                failed_items: 0,
                total_rows: 100,
                migrated_rows: 0,
                migrated_bytes: 0,
                verify_status: None,
                verify_report_json: None,
                actor: "desktop".into(),
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();
        let item = store
            .insert_migration_item(&MigrationItemRecord {
                id: 0,
                job_id: mjob.id,
                item_kind: "TABLE".into(),
                source_name: "users".into(),
                target_name: "users".into(),
                table_id: Some("t1".into()),
                execution_order: 1,
                status: "DONE".into(),
                source_rows: 100,
                migrated_rows: 100,
                migrated_bytes: 2048,
                total_parts: 1,
                completed_parts: 1,
                checkpoint_json: None,
                ddl_json: None,
                warnings_json: None,
                verify_status: Some("PASSED".into()),
                verify_detail_json: None,
                error_message: None,
                started_at: None,
                finished_at: None,
            })
            .unwrap();
        assert!(item.id > 0);
    }

    #[test]
    fn mcp_settings_update_and_allowed_origins() {
        let store = Store::open_in_memory("mcp-key").unwrap();
        let mut settings = store.get_mcp_settings().unwrap();
        settings.max_query_rows = 250;
        let updated = store.update_mcp_settings(&settings).unwrap();
        assert_eq!(updated.max_query_rows, 250);

        store
            .add_mcp_allowed_origin("http://localhost:3000")
            .unwrap();
        store
            .add_mcp_allowed_origin("http://127.0.0.1:15173")
            .unwrap();
        assert_eq!(store.list_mcp_allowed_origins().unwrap().len(), 2);
        store
            .remove_mcp_allowed_origin("http://localhost:3000")
            .unwrap();
        assert_eq!(
            store.list_mcp_allowed_origins().unwrap(),
            vec!["http://127.0.0.1:15173".to_string()]
        );
    }

    #[test]
    fn master_key_adoption_verifies_existing_db_and_writes_0600_atomically() {
        let dir = std::env::temp_dir().join(format!("zql-adopt-test-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        home.ensure_dirs().unwrap();

        // Reject blank and newline-containing key materials
        assert!(adopt_master_key_with_options(&home, "   ", None, true, false).is_err());
        assert!(adopt_master_key_with_options(&home, "line1\nline2", None, true, false).is_err());

        // Fresh home without DB: adopts key and writes 0600 file
        let initial_report =
            adopt_master_key_with_options(&home, "  master-key-original-2026  ", None, true, false)
                .unwrap();
        assert!(!initial_report.db_exists);
        assert!(!initial_report.db_verified);
        assert_eq!(initial_report.verified_secrets_count, 0);
        assert!(!initial_report.replaced_existing_file);
        assert_eq!(initial_report.target_path, home.master_key_path());
        assert_eq!(initial_report.key_fingerprint.len(), 16);
        assert!(!initial_report.key_fingerprint.contains("master-key"));
        assert_eq!(
            std::fs::read_to_string(home.master_key_path()).unwrap(),
            "master-key-original-2026"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.master_key_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Create DB with encrypted connection + storage profile secrets under the original key
        let crypto = Arc::new(CryptoService::new("master-key-original-2026"));
        let store = Store::open_with_crypto(home.clone(), crypto).unwrap();
        store
            .create_connection(&sample_conn_req("prod-main"))
            .unwrap();
        store
            .create_storage_profile(&StorageProfileRequest {
                name: "sftp-vault".into(),
                storage_type: "SFTP".into(),
                host: "vault.local".into(),
                port: Some(22),
                username: Some("ops".into()),
                password: Some("vault-pw".into()),
                private_key: Some("-----BEGIN PRIVATE KEY-----".into()),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        drop(store);

        // Attempting to adopt a WRONG key with verify_db=true must fail and preserve the existing key file
        let wrong_err =
            adopt_master_key_with_options(&home, "wrong-master-key-999", None, true, false)
                .err()
                .unwrap();
        assert_eq!(wrong_err.status, 400);
        assert_eq!(
            std::fs::read_to_string(home.master_key_path()).unwrap(),
            "master-key-original-2026"
        );

        // Adopting the RIGHT key with verify_db=true verifies all 5 encrypted fields (3 conn + 2 storage)
        let verified_report = CryptoService::adopt_master_key_with_options(
            &home,
            "master-key-original-2026",
            None,
            true,
            false,
        )
        .unwrap();
        assert!(verified_report.db_exists);
        assert!(verified_report.db_verified);
        assert_eq!(verified_report.verified_secrets_count, 5);
        assert!(verified_report.replaced_existing_file);

        // Custom target file path works with 0600 permissions
        let custom_path = dir.join("custom").join("migrated.key");
        let custom_report = adopt_master_key_with_options(
            &home,
            "master-key-original-2026",
            Some(&custom_path),
            true,
            false,
        )
        .unwrap();
        assert_eq!(custom_report.target_path, custom_path);
        assert_eq!(
            std::fs::read_to_string(&custom_path).unwrap(),
            "master-key-original-2026"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_archive_mcp_remapping_conflict_strategies_and_v1_compat() {
        let src = Store::open_in_memory("archive-src-key").unwrap();
        let c1 = src.create_connection(&sample_conn_req("core-pg")).unwrap();
        let c2 = src
            .create_connection(&sample_conn_req("analytics-pg"))
            .unwrap();

        let mut mcp_cfg = src.get_mcp_settings().unwrap();
        mcp_cfg.max_query_rows = 333;
        mcp_cfg.session_ttl_minutes = 90;
        src.save_mcp_configuration(
            &mcp_cfg,
            Some(&[
                "http://localhost:3000".into(),
                "http://127.0.0.1:4173".into(),
            ]),
        )
        .unwrap();
        let created_agent = src
            .create_mcp_agent(
                "claude-ops",
                true,
                true,
                &[
                    (c1.id, McpAccessLevel::DataWrite),
                    (c2.id, McpAccessLevel::Full),
                ],
            )
            .unwrap();

        // Export with include_mcp=true and custom actor
        let archive = src
            .export_config_archive_with_options(
                "strong-archive-pass-2026",
                &ConfigArchiveExportOptions {
                    connection_ids: None,
                    include_mcp: true,
                    actor: Some("sec-admin".into()),
                },
            )
            .unwrap();

        let export_audits = src
            .query_audit_logs(&AuditLogQuery {
                action: Some("CONNECTION_ARCHIVE_EXPORT".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(export_audits.len(), 1);
        assert_eq!(export_audits[0].actor, "sec-admin");
        assert_eq!(
            src.verify_audit_chain().unwrap().status,
            AuditChainStatus::Valid
        );

        // Target store starts with a pre-existing unrelated connection so IDs shift (c1/c2 get new IDs)
        let dst = Store::open_in_memory("archive-dst-key").unwrap();
        let pre = dst
            .create_connection(&sample_conn_req("unrelated-first"))
            .unwrap();
        assert_eq!(pre.id, 1);

        let import1 = dst
            .import_config_archive_with_options(
                &archive,
                "strong-archive-pass-2026",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Skip,
                    include_mcp: true,
                    actor: Some("migrator".into()),
                },
            )
            .unwrap();
        assert_eq!(import1.imported, 2);
        assert_eq!(import1.updated, 0);
        assert_eq!(import1.skipped, 0);
        assert_eq!(import1.renamed, 0);
        assert!(import1.mcp_settings_imported);
        // R-15: mcp_allowed_origin is never exported or imported via config archives
        assert_eq!(import1.mcp_origins_imported, 0);
        assert_eq!(import1.mcp_agents_imported, 1);
        assert_eq!(import1.mcp_agent_grants_remapped, 2);

        // Verify MCP settings, untouched local origins, agent API key hash compatibility, and remapped connection IDs
        let dst_mcp = dst.get_mcp_settings().unwrap();
        assert_eq!(dst_mcp.max_query_rows, 333);
        assert_eq!(dst_mcp.session_ttl_minutes, 90);
        assert!(dst.list_mcp_allowed_origins().unwrap().is_empty());

        let verified_agent = dst
            .verify_mcp_agent_key(&created_agent.api_key)
            .unwrap()
            .expect("imported agent key_hash must still verify original API key");
        let dst_c1 = dst.get_connection_by_name("core-pg").unwrap().unwrap();
        let dst_c2 = dst.get_connection_by_name("analytics-pg").unwrap().unwrap();
        assert_ne!(dst_c1.id, c1.id);
        assert_eq!(verified_agent.connections.len(), 2);
        assert!(verified_agent.connections.iter().any(|g| {
            g.connection_id == dst_c1.id && g.access_level == McpAccessLevel::DataWrite
        }));
        assert!(
            verified_agent.connections.iter().any(|g| {
                g.connection_id == dst_c2.id && g.access_level == McpAccessLevel::Full
            })
        );

        // Verify per-connection CONNECTION_ARCHIVE_IMPORT audits carry connection_id and caller actor
        let import_audits = dst
            .query_audit_logs(&AuditLogQuery {
                action: Some("CONNECTION_ARCHIVE_IMPORT".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(import_audits.len(), 2);
        assert!(import_audits.iter().all(|e| e.actor == "migrator"));
        assert!(
            import_audits
                .iter()
                .any(|e| e.connection_id == Some(dst_c1.id))
        );
        assert!(
            import_audits
                .iter()
                .any(|e| e.connection_id == Some(dst_c2.id))
        );

        // Re-import with Skip -> nothing modified
        let import_skip = dst
            .import_config_archive_with_options(
                &archive,
                "strong-archive-pass-2026",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Skip,
                    include_mcp: true,
                    actor: Some("migrator".into()),
                },
            )
            .unwrap();
        assert_eq!(import_skip.skipped, 2);
        assert_eq!(import_skip.imported, 0);
        assert_eq!(import_skip.mcp_agents_skipped, 1);

        // Re-import with Rename twice -> generates localized rename suffixes without overwriting originals
        let import_locale = zql_core::i18n::Locale::ZhCn;
        zql_core::i18n::with_locale(import_locale, || {
            let import_rename1 = dst
                .import_config_archive_with_options(
                    &archive,
                    "strong-archive-pass-2026",
                    &ConfigArchiveImportOptions {
                        conflict_strategy: ConfigArchiveConflictStrategy::Rename,
                        include_mcp: true,
                        actor: Some("renamer".into()),
                    },
                )
                .unwrap();
            assert_eq!(import_rename1.imported, 2);
            assert_eq!(import_rename1.renamed, 2);
            let expected_c1 = crate::i18n::format_import_rename("core-pg", 1, import_locale);
            let expected_agent = crate::i18n::format_import_rename("claude-ops", 1, import_locale);
            let renamed_c1 = dst
                .get_connection_by_name(&expected_c1)
                .unwrap()
                .expect("renamed connection should exist");
            let renamed_agent = dst.get_mcp_agent(&expected_agent).unwrap();
            assert!(
                renamed_agent
                    .connections
                    .iter()
                    .any(|g| g.connection_id == renamed_c1.id)
            );

            let import_rename2 = dst
                .import_config_archive_with_options(
                    &archive,
                    "strong-archive-pass-2026",
                    &ConfigArchiveImportOptions {
                        conflict_strategy: ConfigArchiveConflictStrategy::Rename,
                        include_mcp: false,
                        actor: Some("renamer".into()),
                    },
                )
                .unwrap();
            assert_eq!(import_rename2.renamed, 2);
            let expected_c2 = crate::i18n::format_import_rename("core-pg", 2, import_locale);
            assert!(dst.get_connection_by_name(&expected_c2).unwrap().is_some());
        });

        // Re-import with Overwrite -> updates existing connections and logs per-connection audits
        let import_overwrite = dst
            .import_config_archive_with_options(
                &archive,
                "strong-archive-pass-2026",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Overwrite,
                    include_mcp: true,
                    actor: Some("overwriter".into()),
                },
            )
            .unwrap();
        assert_eq!(import_overwrite.updated, 2);
        assert_eq!(import_overwrite.mcp_agents_updated, 1);
        assert_eq!(
            dst.verify_audit_chain().unwrap().status,
            AuditChainStatus::Valid
        );

        // Backward compatibility: raw v1 archive JSON without any `mcp` field
        let v1_json = serde_json::json!({
            "exportedAt": "2026-01-01T00:00:00Z",
            "connections": [{
                "name": "legacy-v1-conn",
                "dbType": "sqlite",
                "jdbcUrl": "jdbc:sqlite::memory:",
                "username": "",
                "password": null,
                "environment": "dev",
                "readonly": true,
                "groupName": null,
                "tags": null,
                "defaultSchema": null,
                "initSql": null,
                "description": "from v1",
                "ssh": null
            }]
        })
        .to_string();
        let v1_archive =
            ConfigArchiveCrypto::encrypt(&v1_json, "legacy-passphrase-123", None).unwrap();
        let v1_res = dst
            .import_config_archive_with_options(
                &v1_archive,
                "legacy-passphrase-123",
                &ConfigArchiveImportOptions::default(),
            )
            .unwrap();
        assert_eq!(v1_res.imported, 1);
        assert!(!v1_res.mcp_settings_imported);
        let v1_conn = dst
            .get_connection_by_name("legacy-v1-conn")
            .unwrap()
            .unwrap();
        assert!(v1_conn.readonly);
    }

    #[test]
    fn recover_interrupted_jobs_cleans_all_tables_and_is_idempotent() {
        let store = Store::open_in_memory("recovery-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("rec-db")).unwrap();

        // 1. backup_task + backup_history (1 RUNNING + 1 SUCCESS)
        let bt = store
            .create_backup_task(&BackupTaskRequest {
                name: "nightly".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                backup_method: "SQL".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let bh_running = store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bt.id,
                connection_id: conn.id,
                status: "RUNNING".into(),
                message: None,
                file_path: Some("/tmp/zql-bak-partial.sql".into()),
                remote_path: None,
                storage_profile_id: None,
                staging_file_path: Some("/tmp/zql-bak-staging.sql".into()),
                upload_status: Some("UPLOADING".into()),
                file_size: None,
                checksum_sha256: None,
                cancel_requested: false,
                started_at: String::new(),
                finished_at: None,
            })
            .unwrap();
        let bt_ok = store
            .create_backup_task(&BackupTaskRequest {
                name: "done-task".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                backup_method: "SQL".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let bh_ok = store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bt_ok.id,
                connection_id: conn.id,
                status: "SUCCESS".into(),
                message: Some("ok".into()),
                file_path: Some("/tmp/zql-bak-good.sql".into()),
                remote_path: None,
                storage_profile_id: None,
                staging_file_path: None,
                upload_status: None,
                file_size: Some(10),
                checksum_sha256: None,
                cancel_requested: false,
                started_at: String::new(),
                finished_at: Some("2026-01-01T00:00:00Z".into()),
            })
            .unwrap();

        // 2. restore_job (QUEUED)
        let rjob = store
            .insert_restore_job(&RestoreJobRecord {
                id: 0,
                source_kind: "UPLOAD".into(),
                source_id: 1,
                source_name: "dump.sql".into(),
                source_file_path: "/tmp/keep-backup.sql".into(),
                source_checksum: None,
                file_format: "SQL".into(),
                source_db_type: Some("postgresql".into()),
                target_connection_id: conn.id,
                target_db_type: "postgresql".into(),
                conflict_mode: "SKIP".into(),
                namespace_mapping: None,
                status: "QUEUED".into(),
                phase: Some("QUEUED".into()),
                progress_current: 0,
                progress_total: 100,
                message: None,
                cancel_requested: false,
                actor: "desktop".into(),
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();

        // 3. scheduled_query + scheduled_query_run (RUNNING)
        let sq = store
            .create_scheduled_query(
                conn.id,
                "hourly",
                "SELECT 1",
                "csv",
                "0 * * * *",
                "UTC",
                true,
                false,
            )
            .unwrap();
        let sq_run = store
            .insert_scheduled_query_run(&ScheduledQueryRunRecord {
                id: 0,
                task_id: sq.id,
                connection_id: conn.id,
                task_name: sq.name.clone(),
                status: "RUNNING".into(),
                message: None,
                started_at: String::new(),
                finished_at: None,
                file_name: Some("partial.csv".into()),
                file_path: Some("/tmp/zql-partial-export.csv".into()),
                file_size: None,
            })
            .unwrap();

        // 4. sql_file_execution + sql_command_job (RUNNING) + standalone sql_file_execution (QUEUED)
        let cmd_exec = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                connection_id: conn.id,
                connection_name: conn.name.clone(),
                target_db_type: "postgresql".into(),
                file_name: "cmd.sql".into(),
                file_path: "/tmp/zql-cmd-1.sql".into(),
                file_size: 16,
                checksum_sha256: "abc".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "ROLLBACK".into(),
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                actor: "desktop".into(),
                ..Default::default()
            })
            .unwrap();
        store.create_sql_command_job(cmd_exec.id, "STOP").unwrap();

        let plain_exec = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                connection_id: conn.id,
                connection_name: conn.name.clone(),
                target_db_type: "postgresql".into(),
                file_name: "import.sql".into(),
                file_path: "/tmp/zql-import-1.sql".into(),
                file_size: 32,
                checksum_sha256: "def".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "ROLLBACK".into(),
                status: "QUEUED".into(),
                phase: Some("QUEUED".into()),
                actor: "desktop".into(),
                ..Default::default()
            })
            .unwrap();

        // 5. migration_job + migration_item (RUNNING) with output_artifact
        let out_art = store
            .insert_migration_artifact(&MigrationArtifactRecord {
                id: 0,
                name: "partial.zqlpkg".into(),
                file_path: "/tmp/zql-partial.zqlpkg".into(),
                storage_profile_id: None,
                remote_path: None,
                file_size: 0,
                checksum: "000".into(),
                source_db_type: "postgresql".into(),
                source_version: None,
                source_schema: None,
                format_version: 1,
                table_count: 1,
                total_rows: 0,
                total_bytes: 0,
                manifest_json: "{}".into(),
                owner_user_id: None,
                created_at: String::new(),
                expires_at: None,
            })
            .unwrap();
        let mjob = store
            .insert_migration_job(&MigrationJobRecord {
                id: 0,
                mode: "EXPORT".into(),
                source_kind: "CONNECTION".into(),
                source_connection_id: Some(conn.id),
                source_artifact_id: None,
                source_db_type: "postgresql".into(),
                source_schema: Some("public".into()),
                target_connection_id: None,
                target_db_type: "mysql".into(),
                target_schema: None,
                output_artifact_id: Some(out_art.id),
                conflict_mode: "FAIL".into(),
                options_json: "{}".into(),
                assessment_json: None,
                snapshot_token: None,
                status: "RUNNING".into(),
                phase: Some("DATA".into()),
                total_items: 1,
                completed_items: 0,
                failed_items: 0,
                total_rows: 10,
                migrated_rows: 0,
                migrated_bytes: 0,
                verify_status: None,
                verify_report_json: None,
                actor: "desktop".into(),
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();
        let mitem = store
            .insert_migration_item(&MigrationItemRecord {
                id: 0,
                job_id: mjob.id,
                item_kind: "TABLE".into(),
                source_name: "users".into(),
                target_name: "users".into(),
                table_id: Some("t1".into()),
                execution_order: 1,
                status: "RUNNING".into(),
                source_rows: 10,
                migrated_rows: 0,
                migrated_bytes: 0,
                total_parts: 1,
                completed_parts: 0,
                checkpoint_json: None,
                ddl_json: None,
                warnings_json: None,
                verify_status: None,
                verify_detail_json: None,
                error_message: None,
                started_at: None,
                finished_at: None,
            })
            .unwrap();

        let report = store.recover_interrupted_jobs().unwrap();
        assert_eq!(report.backup_tasks, 1);
        assert_eq!(report.backup_histories, 1);
        assert_eq!(report.restore_jobs, 1);
        assert_eq!(report.scheduled_query_runs, 1);
        assert_eq!(report.sql_file_executions, 2);
        assert_eq!(report.sql_command_jobs, 1);
        assert_eq!(report.migration_jobs, 1);
        assert_eq!(report.migration_items, 1);
        assert_eq!(report.total_recovered, 8);
        assert!(report.has_recovered());

        // Check residual paths collected & non-interrupted files excluded
        for expected in [
            "/tmp/zql-bak-staging.sql",
            "/tmp/zql-bak-partial.sql",
            "/tmp/zql-partial-export.csv",
            "/tmp/zql-cmd-1.sql",
            "/tmp/zql-import-1.sql",
            "/tmp/zql-partial.zqlpkg",
        ] {
            assert!(
                report.residual_file_paths.contains(&expected.to_string()),
                "missing residual path {expected}"
            );
        }
        assert!(
            !report
                .residual_file_paths
                .contains(&"/tmp/zql-bak-good.sql".to_string())
        );

        // Verify records updated properly
        let bt_after = store.get_backup_task(bt.id).unwrap();
        assert_eq!(bt_after.last_status.as_deref(), Some("FAILED"));
        assert_eq!(
            bt_after.last_message.as_deref(),
            Some(INTERRUPTED_JOB_RECOVERY_MESSAGE)
        );
        let bh_after = store.get_backup_history(bh_running.id).unwrap();
        assert_eq!(bh_after.status, "FAILED");
        assert_eq!(bh_after.upload_status.as_deref(), Some("FAILED"));
        assert!(bh_after.finished_at.is_some());
        assert_eq!(
            store.get_backup_history(bh_ok.id).unwrap().status,
            "SUCCESS"
        );

        let rjob_after = store.get_restore_job(rjob.id).unwrap();
        assert_eq!(rjob_after.status, "FAILED");
        assert_eq!(
            rjob_after.message.as_deref(),
            Some(INTERRUPTED_JOB_RECOVERY_MESSAGE)
        );
        assert!(rjob_after.finished_at.is_some());

        let runs = store.list_scheduled_query_runs(sq.id, 10).unwrap();
        assert_eq!(runs[0].id, sq_run.id);
        assert_eq!(runs[0].status, "FAILED");
        assert!(runs[0].finished_at.is_some());

        let cmd_after = store.get_sql_file_execution(cmd_exec.id).unwrap();
        assert_eq!(cmd_after.status, "FAILED");
        assert!(cmd_after.finished_at.is_some());
        let cmd_job_after = store.sql_command_job(cmd_exec.id).unwrap().unwrap();
        assert_eq!(cmd_job_after.failed_count, 1);
        assert_eq!(cmd_job_after.log_count, 1);
        let cmd_logs = store.list_sql_command_logs(cmd_exec.id, 0, 10).unwrap();
        assert_eq!(cmd_logs.len(), 1);
        assert_eq!(cmd_logs[0].text, INTERRUPTED_JOB_RECOVERY_MESSAGE);
        assert_eq!(
            store.get_sql_file_execution(plain_exec.id).unwrap().status,
            "FAILED"
        );

        // Verify migration_job & migration_item
        let (mj_status, mj_fin, mi_status, mi_err): (
            String,
            Option<String>,
            String,
            Option<String>,
        ) = store
            .with_conn(|c| {
                let mj: (String, Option<String>) = c
                    .query_row(
                        "SELECT status, finished_at FROM migration_job WHERE id = ?1",
                        rusqlite::params![mjob.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap();
                let mi: (String, Option<String>) = c
                    .query_row(
                        "SELECT status, error_message FROM migration_item WHERE id = ?1",
                        rusqlite::params![mitem.id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .unwrap();
                Ok((mj.0, mj.1, mi.0, mi.1))
            })
            .unwrap();
        assert_eq!(mj_status, "FAILED");
        assert!(mj_fin.is_some());
        assert_eq!(mi_status, "FAILED");
        assert_eq!(mi_err.as_deref(), Some(INTERRUPTED_JOB_RECOVERY_MESSAGE));

        // Second run is idempotent
        let second = store.recover_interrupted_jobs().unwrap();
        assert_eq!(second.total_recovered, 0);
        assert!(!second.has_recovered());
        assert!(second.residual_file_paths.is_empty());
    }

    #[test]
    fn schema_snapshot_prune_delete_and_target_update() {
        let store = Store::open_in_memory("snap-prune-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("snap-db"))
            .unwrap();

        let mut ids = Vec::new();
        for i in 0..5 {
            let res = store
                .capture_schema_snapshot(
                    conn.id,
                    "public",
                    Some(&format!("v{i}")),
                    i + 1,
                    &format!("chk-{i}"),
                    "[]",
                    "desktop",
                )
                .unwrap();
            ids.push(res.snapshot.id);
        }
        // Separate schema should remain unaffected
        store
            .capture_schema_snapshot(conn.id, "other", Some("o1"), 1, "chk-o1", "[]", "desktop")
            .unwrap();

        let pruned = store.prune_schema_snapshots(conn.id, "public", 2).unwrap();
        assert_eq!(pruned, 3);
        let remaining = store
            .list_schema_snapshots(conn.id, Some("public"), 10)
            .unwrap();
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].id, ids[4]);
        assert_eq!(remaining[1].id, ids[3]);
        assert_eq!(
            store
                .list_schema_snapshots(conn.id, Some("other"), 10)
                .unwrap()
                .len(),
            1
        );

        // Delete single snapshot
        store.delete_schema_snapshot(ids[3]).unwrap();
        assert_eq!(
            store.delete_schema_snapshot(ids[3]).err().unwrap().code,
            ErrorCode::SchemaSnapshotNotFound
        );

        // Update schema snapshot target
        let target = store
            .upsert_schema_snapshot_target(conn.id, "public", "0 2 * * *", "UTC", true, 30)
            .unwrap();
        let updated = store
            .update_schema_snapshot_target(
                target.id,
                conn.id,
                "public",
                "0 4 * * *",
                "Asia/Shanghai",
                false,
                7,
            )
            .unwrap();
        assert_eq!(updated.cron, "0 4 * * *");
        assert_eq!(updated.schedule_zone, "Asia/Shanghai");
        assert!(!updated.enabled);
        assert_eq!(updated.keep_snapshots, 7);
        assert_eq!(
            store
                .update_schema_snapshot_target(
                    target.id,
                    conn.id + 99,
                    "public",
                    "0 4 * * *",
                    "UTC",
                    true,
                    5
                )
                .err()
                .unwrap()
                .code,
            ErrorCode::SchemaSnapshotTargetNotFound
        );
    }

    #[test]
    fn audit_incremental_verify_csv_bom_formula_escape_and_alert_bucketing() {
        let store = Store::open_in_memory("audit-enh-key").unwrap();
        let mut entries = Vec::new();
        for (idx, detail) in [
            "=CMD|' /C calc'!A0",
            "+1+1",
            "-2+3",
            "@SUM(A1:A2)",
            "\tleading-tab",
            "\rleading-cr",
        ]
        .iter()
        .enumerate()
        {
            let e = store
                .append_audit_log(&NewAuditEvent {
                    actor: "alice".into(),
                    action: format!("ACT_{idx}"),
                    connection_id: Some(1),
                    target: Some(format!("tbl_{idx}")),
                    detail: Some((*detail).to_string()),
                    ..Default::default()
                })
                .unwrap();
            entries.push(e);
        }

        // Incremental verification from middle row checks only rows >= from_id
        let inc = store.verify_audit_chain_from(Some(entries[3].id)).unwrap();
        assert_eq!(inc.status, AuditChainStatus::Valid);
        assert_eq!(inc.checked_count, 3);

        // Incremental verification past head still verifies anchor integrity
        let at_head = store
            .verify_audit_chain_from(Some(entries[5].id + 1))
            .unwrap();
        assert_eq!(at_head.status, AuditChainStatus::Valid);
        assert_eq!(at_head.checked_count, 0);

        // CSV export with BOM, formula-injection escaping, and capped detection
        let csv_capped = store
            .export_audit_csv(&AuditLogQuery {
                limit: Some(4),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(csv_capped.row_count, 4);
        assert!(csv_capped.capped);
        assert!(csv_capped.csv_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));

        let csv_full = store.export_audit_csv(&AuditLogQuery::default()).unwrap();
        assert_eq!(csv_full.row_count, 6);
        assert!(!csv_full.capped);
        let text = String::from_utf8(csv_full.csv_bytes).unwrap();
        assert!(text.starts_with("\u{FEFF}id,createdAt,actor,action,"));
        assert!(text.contains("'=CMD|' /C calc'!A0"));
        assert!(text.contains("'+1+1"));
        assert!(text.contains("'-2+3"));
        assert!(text.contains("'@SUM(A1:A2)"));
        assert!(text.contains("'\tleading-tab"));
        assert!(text.contains("\"'\rleading-cr\""));

        // Tampering with row #4 is detected by incremental verify from row #3
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE audit_log SET detail = 'TAMPERED' WHERE id = ?1",
                    rusqlite::params![entries[4].id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let bad = store.verify_audit_chain_from(Some(entries[3].id)).unwrap();
        assert_eq!(bad.status, AuditChainStatus::Invalid);
        assert_eq!(bad.first_invalid_id, Some(entries[4].id));

        // Tail truncation detected even when verifying from_id > max(id)
        let store_tail = Store::open_in_memory("audit-tail-inc-key").unwrap();
        let a1 = store_tail
            .append_audit_log(&NewAuditEvent {
                actor: "a".into(),
                action: "E1".into(),
                ..Default::default()
            })
            .unwrap();
        let a2 = store_tail
            .append_audit_log(&NewAuditEvent {
                actor: "a".into(),
                action: "E2".into(),
                ..Default::default()
            })
            .unwrap();
        store_tail
            .with_conn(|c| {
                c.execute(
                    "DELETE FROM audit_log WHERE id = ?1",
                    rusqlite::params![a2.id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let tail_check = store_tail.verify_audit_chain_from(Some(a2.id + 1)).unwrap();
        assert_eq!(tail_check.status, AuditChainStatus::Invalid);
        let _ = a1;

        // Custom alert actions parsing and env-lookup configuration
        assert_eq!(
            parse_alert_actions(" AUTH_LOGIN_FAILED , BACKUP_RUN , AUTH_LOGIN_FAILED , "),
            vec!["AUTH_LOGIN_FAILED".to_string(), "BACKUP_RUN".to_string()]
        );
        let store_cfg = Store::open_in_memory("audit-alert-actions-key").unwrap();
        store_cfg.configure_alerts_from_lookup(|key| match key {
            "ACTIONS" => "AUTH_LOGIN_FAILED, CONNECTION_ARCHIVE_EXPORT , CUSTOM_ALERT".into(),
            "COOLDOWN_SECONDS" => "45".into(),
            "SIGNING_SECRET" => "secret-xyz".into(),
            "WEBHOOK_URL" => "https://hooks.example.com/audit".into(),
            _ => String::new(),
        });
        let alert_st = store_cfg.alert_status();
        assert_eq!(
            alert_st.actions,
            vec![
                "AUTH_LOGIN_FAILED".to_string(),
                "CONNECTION_ARCHIVE_EXPORT".to_string(),
                "CUSTOM_ALERT".to_string(),
            ]
        );
        assert_eq!(alert_st.cooldown_seconds, 45);
        assert!(alert_st.signed);
        assert!(alert_st.webhook_configured);

        // Webhook cooldown bucketing: AUTH_LOGIN_FAILED by remote_address (fallback actor),
        // other connectionless events by target
        let (svc, mut rx) = AuditWebhookService::with_channel(AuditWebhookConfig {
            url: "https://hooks.example.com/zql".into(),
            hmac_secret: None,
            queue_capacity: 16,
            cooldown: Duration::from_secs(30),
            max_per_minute: 60,
        });
        let mk = |action: &str, actor: &str, remote: Option<&str>, target: Option<&str>| {
            zql_core::AuditLogEntry {
                id: 1,
                actor: actor.into(),
                action: action.into(),
                connection_id: None,
                target: target.map(str::to_string),
                detail: None,
                remote_address: remote.map(str::to_string),
                forwarded_for: None,
                user_agent: None,
                request_id: None,
                prev_hash: None,
                event_hash: None,
                created_at: "2026-01-01T00:00:00Z".into(),
            }
        };
        let t0 = Instant::now();
        // Different remote IPs do not suppress each other; same IP does
        assert!(svc.try_enqueue_at(mk("AUTH_LOGIN_FAILED", "u1", Some("10.0.0.1"), None), t0));
        assert!(!svc.try_enqueue_at(
            mk("AUTH_LOGIN_FAILED", "u2", Some("10.0.0.1"), None),
            t0 + Duration::from_secs(5)
        ));
        assert!(svc.try_enqueue_at(
            mk("AUTH_LOGIN_FAILED", "u1", Some("10.0.0.2"), None),
            t0 + Duration::from_secs(5)
        ));
        // Without remote_address, falls back to actor
        assert!(svc.try_enqueue_at(mk("AUTH_LOGIN_FAILED", "alice", None, None), t0));
        assert!(!svc.try_enqueue_at(
            mk("AUTH_LOGIN_FAILED", "alice", None, None),
            t0 + Duration::from_secs(5)
        ));
        assert!(svc.try_enqueue_at(
            mk("AUTH_LOGIN_FAILED", "bob", None, None),
            t0 + Duration::from_secs(5)
        ));
        // Other connectionless events bucket by target
        assert!(svc.try_enqueue_at(mk("USER_DISABLE", "admin", None, Some("user:1")), t0));
        assert!(!svc.try_enqueue_at(
            mk("USER_DISABLE", "admin", None, Some("user:1")),
            t0 + Duration::from_secs(5)
        ));
        assert!(svc.try_enqueue_at(
            mk("USER_DISABLE", "admin", None, Some("user:2")),
            t0 + Duration::from_secs(5)
        ));
        let mut received = 0;
        while rx.try_recv().is_ok() {
            received += 1;
        }
        assert_eq!(received, 6);
    }

    #[test]
    fn sql_history_window_excludes_failed_and_keyword_escapes_like_and_matches_error() {
        let store = Store::open_in_memory("sql-hist-fix-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("hist-db"))
            .unwrap();

        store
            .insert_sql_history(
                conn.id,
                "SELECT 100",
                "QUERY",
                "SUCCESS",
                120,
                None,
                "alice",
            )
            .unwrap();
        store
            .insert_sql_history(
                conn.id,
                "SELECT * FROM timeout_tbl",
                "QUERY",
                "FAILED",
                9500,
                Some("timeout_50%\\err on user_id"),
                "alice",
            )
            .unwrap();
        store
            .insert_sql_history(
                conn.id,
                "SELECT * FROM normal_tbl",
                "QUERY",
                "SUCCESS",
                200,
                None,
                "alice",
            )
            .unwrap();

        // history_window slowest & summary.slowest_ms must exclude FAILED rows
        let window = store
            .history_window(conn.id, Some("alice"), "2000-01-01T00:00:00Z")
            .unwrap();
        assert_eq!(window.summary.total, 3);
        assert_eq!(window.summary.failed, 1);
        assert_eq!(window.summary.slowest_ms, 200);
        assert_eq!(window.slowest.len(), 2);
        assert!(window.slowest.iter().all(|r| r.status != "FAILED"));
        assert_eq!(window.slowest[0].elapsed_ms, 200);
        assert_eq!(window.failures.len(), 1);

        // Keyword search matches error_message and escapes LIKE wildcards %, _, \
        let by_err = store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(conn.id),
                keyword: Some("50%\\err".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(by_err.len(), 1);
        assert!(by_err[0].sql_text.contains("timeout_tbl"));

        // Literal "%" must NOT match rows without a literal "%"
        let literal_pct = store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(conn.id),
                keyword: Some("%".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(literal_pct.len(), 1);
        assert!(literal_pct[0].sql_text.contains("timeout_tbl"));

        // Literal "_" must match only rows containing "_" (not "SELECT 100")
        let literal_under = store
            .list_sql_history(&SqlHistoryQuery {
                connection_id: Some(conn.id),
                keyword: Some("_tbl".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(literal_under.len(), 2);

        // Verify full update methods for backup_task, scheduled_query, storage_profile
        let sp = store
            .create_storage_profile(&StorageProfileRequest {
                name: "sp-1".into(),
                storage_type: "SFTP".into(),
                host: "h1".into(),
                port: Some(22),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let sp_upd = store
            .update_storage_profile(
                sp.id,
                &StorageProfileRequest {
                    name: "sp-1-renamed".into(),
                    storage_type: "SFTP".into(),
                    host: "h2".into(),
                    port: Some(2222),
                    enabled: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(sp_upd.name, "sp-1-renamed");
        assert_eq!(sp_upd.host, "h2");
        assert!(!sp_upd.enabled);

        let bt = store
            .create_backup_task(&BackupTaskRequest {
                name: "bt-1".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                backup_method: "SQL".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let bt_upd = store
            .update_backup_task(
                bt.id,
                &BackupTaskRequest {
                    name: "bt-1-upd".into(),
                    connection_id: conn.id,
                    scope: "TABLES".into(),
                    table_names: vec!["orders".into()],
                    backup_method: "SQL".into(),
                    retention_count: Some(5),
                    enabled: false,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(bt_upd.name, "bt-1-upd");
        assert_eq!(bt_upd.table_names, vec!["orders"]);
        assert_eq!(bt_upd.retention_count, Some(5));
        assert!(!bt_upd.enabled);

        let mut sq = store
            .create_scheduled_query(
                conn.id,
                "sq-1",
                "SELECT 1",
                "csv",
                "0 0 * * *",
                "UTC",
                true,
                false,
            )
            .unwrap();
        sq.name = "sq-1-upd".into();
        sq.sql_text = "SELECT 2".into();
        sq.export_format = "json".into();
        sq.enabled = false;
        let sq_upd = store.update_scheduled_query(&sq).unwrap();
        assert_eq!(sq_upd.name, "sq-1-upd");
        assert_eq!(sq_upd.sql_text, "SELECT 2");
        assert_eq!(sq_upd.export_format, "json");
        assert!(!sq_upd.enabled);
    }

    #[test]
    fn preferences_language_normalization_supports_zh_tw_and_bcp47_aliases() {
        use zql_core::i18n::LanguagePreference;

        let dir = std::env::temp_dir().join(format!("zql-prefs-i18n-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = PreferencesStore::new(dir.join("preferences.json"));

        for (raw, expected_str, expected_pref) in [
            ("zh-TW", "zh-TW", LanguagePreference::ZhTw),
            ("zh-Hant", "zh-TW", LanguagePreference::ZhTw),
            ("zh-HK", "zh-TW", LanguagePreference::ZhTw),
            ("zh_MO.UTF-8", "zh-TW", LanguagePreference::ZhTw),
            ("zh-CN", "zh-CN", LanguagePreference::ZhCn),
            ("zh-Hans", "zh-CN", LanguagePreference::ZhCn),
            ("zh_cn", "zh-CN", LanguagePreference::ZhCn),
            ("en", "en", LanguagePreference::En),
            ("en-US", "en", LanguagePreference::En),
            ("en_GB.UTF-8", "en", LanguagePreference::En),
            ("system", "system", LanguagePreference::System),
            ("ja-JP", "system", LanguagePreference::System),
            ("invalid-locale", "system", LanguagePreference::System),
        ] {
            std::fs::write(
                store.path(),
                format!(r#"{{"version":3,"language":"{raw}"}}"#),
            )
            .unwrap();
            let loaded = store.load().unwrap();
            assert_eq!(loaded.version, 3);
            assert_eq!(loaded.language, expected_str, "raw={raw}");
            assert_eq!(loaded.language_preference(), expected_pref, "raw={raw}");

            store.save(&loaded).unwrap();
            let persisted_json: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(store.path()).unwrap()).unwrap();
            assert_eq!(persisted_json["version"], 3);
            assert_eq!(persisted_json["language"], expected_str);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_chain_11_field_hash_is_locale_invariant_and_verification_messages_localize() {
        use zql_core::i18n::{Locale, contains_cjk, with_locale};

        let hash_cn = with_locale(Locale::ZhCn, || {
            AuditChain::compute_event_hash(
                Some("prev-hash-001"),
                "alice",
                "SQL_EXECUTE",
                Some(42),
                Some("public.orders"),
                Some("rows=5"),
                Some("127.0.0.1"),
                None,
                Some("ZQL-Desktop"),
                Some("req-123"),
                1_700_000_000_000,
            )
        });
        let hash_tw = with_locale(Locale::ZhTw, || {
            AuditChain::compute_event_hash(
                Some("prev-hash-001"),
                "alice",
                "SQL_EXECUTE",
                Some(42),
                Some("public.orders"),
                Some("rows=5"),
                Some("127.0.0.1"),
                None,
                Some("ZQL-Desktop"),
                Some("req-123"),
                1_700_000_000_000,
            )
        });
        let hash_en = with_locale(Locale::En, || {
            AuditChain::compute_event_hash(
                Some("prev-hash-001"),
                "alice",
                "SQL_EXECUTE",
                Some(42),
                Some("public.orders"),
                Some("rows=5"),
                Some("127.0.0.1"),
                None,
                Some("ZQL-Desktop"),
                Some("req-123"),
                1_700_000_000_000,
            )
        });
        assert_eq!(hash_cn, hash_tw);
        assert_eq!(hash_cn, hash_en);

        let store = Store::open_in_memory("audit-trilingual-key").unwrap();
        for &loc in Locale::ALL {
            with_locale(loc, || {
                store
                    .append_audit_log(&NewAuditEvent {
                        actor: "alice".into(),
                        action: "SQL_QUERY".into(),
                        connection_id: Some(1),
                        detail: Some(format!("step={}", loc.code())),
                        ..Default::default()
                    })
                    .unwrap();
            });
        }

        let v_cn = with_locale(Locale::ZhCn, || store.verify_audit_chain().unwrap());
        let v_tw = with_locale(Locale::ZhTw, || store.verify_audit_chain().unwrap());
        let v_en = with_locale(Locale::En, || store.verify_audit_chain().unwrap());
        assert_eq!(v_cn.status, AuditChainStatus::Valid);
        assert_eq!(v_tw.status, AuditChainStatus::Valid);
        assert_eq!(v_en.status, AuditChainStatus::Valid);
        assert_eq!(v_cn.anchor_hash, v_tw.anchor_hash);
        assert_eq!(v_cn.anchor_hash, v_en.anchor_hash);
        assert!(v_cn.message.contains("3 条"));
        assert!(v_tw.message.contains("3 筆"));
        assert!(v_en.message.contains("Verified 3 chained audit events"));
        assert!(!contains_cjk(&v_en.message));
    }

    #[test]
    fn import_rename_persists_name_without_mutating_on_locale_switch() {
        use zql_core::i18n::{Locale, with_locale};

        let src = Store::open_in_memory("rename-src-key").unwrap();
        src.create_connection(&sample_conn_req("prod-orders"))
            .unwrap();
        let archive = src
            .export_config_archive_with_options(
                "strong-archive-pass-2026",
                &ConfigArchiveExportOptions {
                    connection_ids: None,
                    include_mcp: false,
                    actor: Some("exporter".into()),
                },
            )
            .unwrap();

        let dst = Store::open_in_memory("rename-dst-key").unwrap();
        dst.create_connection(&sample_conn_req("prod-orders"))
            .unwrap();

        with_locale(Locale::En, || {
            dst.import_config_archive_with_options(
                &archive,
                "strong-archive-pass-2026",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Rename,
                    include_mcp: false,
                    actor: Some("importer".into()),
                },
            )
            .unwrap();
            dst.import_config_archive_with_options(
                &archive,
                "strong-archive-pass-2026",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Rename,
                    include_mcp: false,
                    actor: Some("importer".into()),
                },
            )
            .unwrap();
        });

        // Switching locale afterwards must never alter already persisted connection names
        with_locale(Locale::ZhTw, || {
            assert!(
                dst.get_connection_by_name("prod-orders (Imported)")
                    .unwrap()
                    .is_some()
            );
            assert!(
                dst.get_connection_by_name("prod-orders (Imported 2)")
                    .unwrap()
                    .is_some()
            );
        });
    }

    #[test]
    fn wal_read_pool_allows_concurrent_reads_while_writer_or_reader_busy() {
        let dir = std::env::temp_dir().join(format!("zql-wal-rw-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        let crypto = Arc::new(CryptoService::new("wal-rw-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).unwrap());
        let conn = store
            .create_connection(&sample_conn_req("wal-conn"))
            .unwrap();
        store
            .insert_sql_history(conn.id, "SELECT 1", "QUERY", "SUCCESS", 10, None, "alice")
            .unwrap();
        store
            .append_audit_log(&NewAuditEvent {
                actor: "alice".into(),
                action: "SQL_QUERY".into(),
                connection_id: Some(conn.id),
                ..Default::default()
            })
            .unwrap();
        store
            .upsert_schema_snapshot_target(conn.id, "public", "0 * * * *", "UTC", true, 10)
            .unwrap();

        // Confirm read-pool connection has query_only = ON
        {
            let rconn = store.lock_read_conn().unwrap();
            let qo: i64 = rconn
                .query_row("PRAGMA query_only", [], |r| r.get(0))
                .unwrap();
            assert_eq!(qo, 1);
        }

        // Hold writer mutex exclusively while another thread runs hot read queries: must not block.
        let writer_guard = store.lock_conn().unwrap();
        let store_r = store.clone();
        let cid = conn.id;
        let reader_thread = std::thread::spawn(move || {
            assert_eq!(store_r.get_connection(cid).unwrap().name, "wal-conn");
            assert_eq!(store_r.list_connections().unwrap().len(), 1);
            assert_eq!(
                store_r
                    .list_sql_history(&SqlHistoryQuery {
                        connection_id: Some(cid),
                        ..Default::default()
                    })
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                store_r
                    .query_audit_logs(&AuditLogQuery {
                        actor: Some("alice".into()),
                        ..Default::default()
                    })
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                store_r.verify_audit_chain().unwrap().status,
                AuditChainStatus::Valid
            );
            assert_eq!(store_r.list_enabled_snapshot_targets().unwrap().len(), 1);
        });
        reader_thread.join().unwrap();
        drop(writer_guard);

        // Hold one reader connection busy while another thread both reads AND writes concurrently.
        let busy_reader = store.lock_read_conn().unwrap();
        let store_rw = store.clone();
        let rw_thread = std::thread::spawn(move || {
            assert_eq!(store_rw.get_connection(cid).unwrap().id, cid);
            let appended = store_rw
                .append_audit_log(&NewAuditEvent {
                    actor: "bob".into(),
                    action: "SQL_EXECUTE".into(),
                    connection_id: Some(cid),
                    ..Default::default()
                })
                .unwrap();
            assert!(appended.id > 0);
        });
        rw_thread.join().unwrap();
        drop(busy_reader);

        assert_eq!(store.verify_audit_chain().unwrap().checked_count, 2);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn p1_4_and_r16_audit_chain_missing_anchor_fail_closed_and_batched_concurrent_verify() {
        let store = Store::open_in_memory("audit-p1-4-r16-key").unwrap();

        // Empty audit_log + empty audit_chain_state -> Valid
        let empty = store.verify_audit_chain().unwrap();
        assert_eq!(empty.status, AuditChainStatus::Valid);
        assert_eq!(empty.checked_count, 0);

        // Append chained rows
        let mut ids = Vec::new();
        for i in 0..55 {
            let e = store
                .append_audit_log(&NewAuditEvent {
                    actor: "auditor".into(),
                    action: format!("BATCH_ACT_{i}"),
                    connection_id: Some(1),
                    detail: Some(format!("idx={i}")),
                    ..Default::default()
                })
                .unwrap();
            ids.push(e.id);
        }

        // Batched verification with small batch_size (7) validates exact chain across multiple locks
        let batched = store
            .verify_audit_chain_from_with_batch_size(None, 7)
            .unwrap();
        assert_eq!(batched.status, AuditChainStatus::Valid);
        assert_eq!(batched.checked_count, 55);

        let batched_inc = store
            .verify_audit_chain_from_with_batch_size(Some(ids[20]), 7)
            .unwrap();
        assert_eq!(batched_inc.status, AuditChainStatus::Valid);
        assert_eq!(batched_inc.checked_count, 35);

        // Concurrent append during batched verification must stay snapshot-consistent and Valid
        let store_large = Store::open_in_memory("audit-concurrent-batch-key").unwrap();
        for i in 0..600 {
            store_large
                .append_audit_log(&NewAuditEvent {
                    actor: "seed".into(),
                    action: format!("SEED_{i}"),
                    ..Default::default()
                })
                .unwrap();
        }
        std::thread::scope(|s| {
            let writer_store = store_large.clone();
            let writer = s.spawn(move || {
                for j in 0..30 {
                    writer_store
                        .append_audit_log(&NewAuditEvent {
                            actor: "writer".into(),
                            action: format!("CONC_{j}"),
                            ..Default::default()
                        })
                        .unwrap();
                }
            });
            let v1 = store_large
                .verify_audit_chain_from_with_batch_size(None, 25)
                .unwrap();
            assert_eq!(v1.status, AuditChainStatus::Valid);
            assert!(v1.checked_count >= 600);
            writer.join().unwrap();
        });
        let v_final = store_large.verify_audit_chain().unwrap();
        assert_eq!(v_final.status, AuditChainStatus::Valid);
        assert_eq!(v_final.checked_count, 630);

        // P1-4: Deleting audit_chain_state while audit_log is non-empty MUST Fail-Closed (Invalid)
        store
            .with_conn(|c| {
                c.execute("DELETE FROM audit_chain_state", []).unwrap();
                Ok(())
            })
            .unwrap();
        let no_anchor_full = store.verify_audit_chain().unwrap();
        assert_eq!(no_anchor_full.status, AuditChainStatus::Invalid);
        assert!(no_anchor_full.anchor_hash.is_none());

        let no_anchor_inc = store.verify_audit_chain_from(Some(ids[30])).unwrap();
        assert_eq!(no_anchor_inc.status, AuditChainStatus::Invalid);

        let no_anchor_past_head = store.verify_audit_chain_from(Some(ids[54] + 10)).unwrap();
        assert_eq!(no_anchor_past_head.status, AuditChainStatus::Invalid);

        // Even legacy unchained-only table with missing anchor must NOT return Valid
        let store_legacy = Store::open_in_memory("audit-legacy-no-anchor").unwrap();
        store_legacy
            .with_conn(|c| {
                c.execute(
                    "INSERT INTO audit_log (actor, action, created_at_ms, created_at) VALUES ('old', 'LOGIN', 1000, '2025-01-01T00:00:00Z')",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store_legacy.verify_audit_chain().unwrap().status,
            AuditChainStatus::Invalid
        );
    }

    #[tokio::test]
    async fn p1_8_ssrf_blocks_0_slash_8_nat64_and_dns_failure_fail_closed() {
        // 0.0.0.0/8, benchmark, reserved, and IPv6 NAT64 / IPv4-compat must be blocked
        for blocked in [
            "http://0.0.0.0/hook",
            "http://0.1.2.3/hook",
            "http://0.255.255.255:8080/hook",
            "http://198.18.0.1/hook",
            "http://240.0.0.1/hook",
            "http://[::ffff:0.1.2.3]/hook",
            "http://[64:ff9b::1.2.3.4]/hook",
            "http://[64:ff9b::127.0.0.1]/hook",
            "http://[64:ff9b::169.254.169.254]/latest/meta-data/",
            "http://[64:ff9b:1::1]/hook",
            "http://[::169.254.169.254]/latest/meta-data/",
        ] {
            assert!(
                AuditWebhookService::validate_webhook_url(blocked).is_err(),
                "expected SSRF URL to be blocked: {blocked}"
            );
        }

        // Cloud metadata embedded in NAT64 / IPv4-compat must remain blocked even when allow_private=true
        assert!(
            AuditWebhookService::validate_webhook_url_with_options(
                "http://[64:ff9b::169.254.169.254]/latest/meta-data/",
                true
            )
            .is_err()
        );
        assert!(
            AuditWebhookService::validate_webhook_url_with_options(
                "http://[::169.254.169.254]/latest/meta-data/",
                true
            )
            .is_err()
        );

        // DNS failure must Fail-Closed (syntactically unresolvable host fails immediately at getaddrinfo without slow upstream DNS timeout)
        let dns_err = crate::audit::resolve_and_validate_webhook_addrs("invalid host", 443, false)
            .await
            .expect_err("DNS lookup failure must fail closed");
        assert!(
            dns_err.contains("DNS lookup failed"),
            "expected DNS lookup failure message, got: {dns_err}"
        );

        // Loopback IP literal rejected under default policy, allowed under allow_private=true
        assert!(
            crate::audit::resolve_and_validate_webhook_addrs("127.0.0.1", 8080, false)
                .await
                .is_err()
        );
        let ok_priv = crate::audit::resolve_and_validate_webhook_addrs("127.0.0.1", 8080, true)
            .await
            .unwrap();
        assert_eq!(ok_priv.len(), 1);
    }

    #[test]
    fn p1_7_all_credential_structs_redact_secrets_in_debug_output() {
        let webhook_cfg = AuditWebhookConfig {
            url: "https://hooks.example.com/audit".into(),
            hmac_secret: Some("whsec_super_secret_999".into()),
            ..Default::default()
        };
        let dbg_webhook = format!("{webhook_cfg:?}");
        assert!(!dbg_webhook.contains("whsec_super_secret_999"));
        assert!(dbg_webhook.contains("<redacted>"));

        let conn_sec = ConnectionSecrets {
            password: Some("db_pw_secret_1".into()),
            ssh_password: Some("ssh_pw_secret_2".into()),
            ssh_private_key: Some("PRIVATE_KEY_BODY_3".into()),
            ssh_passphrase: Some("ssh_pass_secret_4".into()),
        };
        let dbg_conn = format!("{conn_sec:?}");
        for leak in [
            "db_pw_secret_1",
            "ssh_pw_secret_2",
            "PRIVATE_KEY_BODY_3",
            "ssh_pass_secret_4",
        ] {
            assert!(
                !dbg_conn.contains(leak),
                "leaked {leak} in ConnectionSecrets Debug"
            );
        }
        assert!(dbg_conn.contains("<redacted>"));

        let sp_req = StorageProfileRequest {
            name: "vault".into(),
            storage_type: "SFTP".into(),
            host: "vault.local".into(),
            password: Some("sp_pw_secret_5".into()),
            private_key: Some("SP_KEY_6".into()),
            private_key_passphrase: Some("sp_pp_7".into()),
            ..Default::default()
        };
        let dbg_sp_req = format!("{sp_req:?}");
        for leak in ["sp_pw_secret_5", "SP_KEY_6", "sp_pp_7"] {
            assert!(!dbg_sp_req.contains(leak));
        }

        let sp_sec = StorageProfileSecrets {
            password: Some("sp_sec_pw_8".into()),
            private_key: Some("SP_SEC_KEY_9".into()),
            private_key_passphrase: Some("sp_sec_pp_10".into()),
        };
        let dbg_sp_sec = format!("{sp_sec:?}");
        for leak in ["sp_sec_pw_8", "SP_SEC_KEY_9", "sp_sec_pp_10"] {
            assert!(!dbg_sp_sec.contains(leak));
        }

        let store = Store::open_in_memory("debug-redact-key").unwrap();
        let user = store
            .create_local_user("dbg_user", "Debug User", "StrongPass#2026!", "OPERATOR")
            .unwrap();
        let pat = store
            .create_access_token(user.id, "cli-pat", "ALL", &[], None)
            .unwrap();
        let dbg_pat = format!("{pat:?}");
        assert!(!dbg_pat.contains(&pat.plaintext));
        assert!(dbg_pat.contains("<redacted>"));

        let agent = store
            .create_mcp_agent("dbg-agent", false, false, &[])
            .unwrap();
        let dbg_agent = format!("{agent:?}");
        assert!(!dbg_agent.contains(&agent.api_key));
        assert!(dbg_agent.contains("<redacted>"));

        let user_input = crate::rbac_repo::admin::UserInput {
            username: "u".into(),
            display_name: "U".into(),
            role: "VIEWER".into(),
            enabled: true,
            password: Some("UserInputSecret#123".into()),
        };
        let dbg_input = format!("{user_input:?}");
        assert!(!dbg_input.contains("UserInputSecret#123"));
        assert!(dbg_input.contains("<redacted>"));
    }

    #[test]
    fn p1_5_and_p2_8_rbac_atomic_lockout_case_insensitive_username_enum_and_pat() {
        let store = Store::open_in_memory("rbac-hardening-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("rbac-db"))
            .unwrap();

        // Migration v4 indexes exist and re-running migrations is idempotent
        store
            .with_conn(|c| {
                crate::migrations::run_migrations(c)?;
                let idx_names: Vec<String> = {
                    let mut stmt = c
                        .prepare("SELECT name FROM sqlite_master WHERE type = 'index'")
                        .unwrap();
                    stmt.query_map([], |r| r.get::<_, String>(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap()
                };
                for expected in [
                    "idx_app_user_username_nocase",
                    "idx_app_access_token_secret_hash",
                    "idx_mcp_agent_key_hash",
                ] {
                    assert!(
                        idx_names.contains(&expected.to_string()),
                        "missing migration v4 index {expected}"
                    );
                }
                Ok(())
            })
            .unwrap();

        // create_local_user enforces 12-char password policy (by char count, not UTF-8 bytes) and valid role
        assert!(
            store
                .create_local_user("bad_pw_bytes", "Bad", "密码密码", "VIEWER")
                .is_err()
        ); // 4 chars == 12 UTF-8 bytes -> must reject!
        assert!(
            store
                .create_local_user("bad_role", "Bad", "ValidPass#2026!", "SUPERADMIN")
                .is_err()
        );

        let admin = store
            .create_local_user("AdminUser", "Admin", "AdminPass#2026!", "ADMIN")
            .unwrap();
        // Case-insensitive username uniqueness in both create_local_user and save_local_user
        let dup = store
            .create_local_user("adminuser", "Dup Admin", "AdminPass#2026!", "VIEWER")
            .unwrap_err();
        assert_eq!(dup.status, 409);

        let dup_save = store
            .save_local_user(
                None,
                Some(admin.id),
                &crate::rbac_repo::admin::UserInput {
                    username: "ADMINUSER".into(),
                    display_name: "Dup".into(),
                    role: "VIEWER".into(),
                    enabled: true,
                    password: Some("ValidPass#2026!".into()),
                },
            )
            .unwrap_err();
        assert_eq!(dup_save.status, 409);

        // Concurrent failed login attempts atomically reach threshold without TOCTOU bypass
        let victim = store
            .create_local_user("victim", "Victim", "VictimPass#2026!", "OPERATOR")
            .unwrap();
        std::thread::scope(|s| {
            for _ in 0..8 {
                let st = store.clone();
                s.spawn(move || {
                    let err = st
                        .authenticate_local_user("victim", "WrongPass#2026!")
                        .unwrap_err();
                    // P2-8: wrong password NEVER reveals 423 locked status
                    assert_eq!(err.status, 401);
                });
            }
        });
        let after_burst = store.get_user(victim.id).unwrap();
        assert_eq!(
            after_burst.failed_login_attempts,
            crate::rbac_repo::DEFAULT_LOCKOUT_THRESHOLD
        );
        assert!(after_burst.locked_until.is_some());

        // Correct password while locked returns 423
        assert_eq!(
            store
                .authenticate_local_user("victim", "VictimPass#2026!")
                .unwrap_err()
                .status,
            423
        );

        // Lockout expiry resets attempt counter instead of re-locking on the first failure
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE app_user SET locked_until = '2020-01-01T00:00:00Z' WHERE id = ?1",
                    rusqlite::params![victim.id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store
                .authenticate_local_user("victim", "WrongPass#2026!")
                .unwrap_err()
                .status,
            401
        );
        let after_expiry_fail = store.get_user(victim.id).unwrap();
        assert_eq!(after_expiry_fail.failed_login_attempts, 1);
        assert!(after_expiry_fail.locked_until.is_none());

        // Disabled account with WRONG password returns 401 (no account status enumeration!)
        let disabled = store
            .create_local_user("disabled_u", "Disabled", "DisabledPass#2026!", "VIEWER")
            .unwrap();
        store
            .update_user_role_and_enabled(
                disabled.id,
                "VIEWER",
                false,
                Some(admin.id),
                Some("admin"),
            )
            .unwrap();
        assert_eq!(
            store
                .authenticate_local_user("disabled_u", "WrongPass#2026!")
                .unwrap_err()
                .status,
            401
        );
        // Correct password on disabled account returns 403
        assert_eq!(
            store
                .authenticate_local_user("disabled_u", "DisabledPass#2026!")
                .unwrap_err()
                .status,
            403
        );

        // evaluate_connection_permissions Fail-Closed for unknown role in OPEN mode
        let rogue = store
            .create_local_user("rogue_u", "Rogue", "RoguePass#2026!", "VIEWER")
            .unwrap();
        store
            .with_conn(|c| {
                c.execute(
                    "UPDATE app_user SET role = 'CORRUPTED_ROLE' WHERE id = ?1",
                    rusqlite::params![rogue.id],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        assert!(
            store
                .evaluate_connection_permissions(rogue.id, conn.id)
                .unwrap()
                .is_empty()
        );

        // P2-8: create_access_token rejects empty name, ALL + explicit connection_ids, invalid expires_at
        assert!(
            store
                .create_access_token(admin.id, "   ", "ALL", &[], None)
                .is_err()
        );
        assert!(
            store
                .create_access_token(admin.id, "all-with-ids", "ALL", &[conn.id], None)
                .is_err()
        );
        assert!(
            store
                .create_access_token(admin.id, "bad-exp", "ALL", &[], Some("not-a-timestamp"))
                .is_err()
        );
        let pat = store
            .create_access_token(admin.id, "valid-pat", "SELECTED", &[conn.id, conn.id], None)
            .unwrap();
        assert_eq!(pat.token.connection_ids, vec![conn.id]);
        // change_token_connections normalizes lowercase scope
        store
            .change_token_connections(admin.id, &pat.token.id, " all ", &[])
            .unwrap();
    }

    #[test]
    fn wave3_desktop_rbac_safe_store_methods_and_audit_trail() {
        let store = Store::open_in_memory("wave3-rbac-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("rbac-conn"))
            .unwrap();

        let admin1 = store
            .create_local_user("admin1", "Admin 1", "AdminPass1#2026!", "ADMIN")
            .unwrap();
        let admin2 = store
            .create_local_user("admin2", "Admin 2", "AdminPass2#2026!", "ADMIN")
            .unwrap();
        let op = store
            .create_local_user("op1", "Operator 1", "OperPass1#2026!", "OPERATOR")
            .unwrap();

        // Demoting/disabling admin2 succeeds because admin1 remains; auth_version bumps & revokes PAT
        let pat_a2 = store
            .create_access_token(admin2.id, "a2-pat", "ALL", &[], None)
            .unwrap();
        let demoted = store
            .update_user_role_and_enabled(
                admin2.id,
                "OPERATOR",
                true,
                Some(admin1.id),
                Some("admin1"),
            )
            .unwrap();
        assert_eq!(demoted.role, "OPERATOR");
        assert_eq!(demoted.auth_version, admin2.auth_version + 1);
        assert!(
            store
                .verify_access_token(&pat_a2.plaintext, None)
                .unwrap()
                .is_none(),
            "role demotion must revoke existing PAT via auth_version bump"
        );

        // Now admin1 is the LAST enabled ADMIN: neither demotion nor disabling is allowed even with actor_user_id=None
        assert!(
            store
                .update_user_role_and_enabled(admin1.id, "OPERATOR", true, None, Some("desktop"))
                .is_err()
        );
        assert!(
            store
                .update_user_role_and_enabled(admin1.id, "ADMIN", false, None, Some("desktop"))
                .is_err()
        );

        // reset_local_user_password: char-count validation, LOCAL-only, bumps auth_version, clears lock
        let pat_op = store
            .create_access_token(op.id, "op-pat", "ALL", &[], None)
            .unwrap();
        assert!(
            store
                .reset_local_user_password(op.id, "短密码测试", Some("admin1"))
                .is_err()
        ); // 5 chars == 15 bytes -> rejected!
        let reset_op = store
            .reset_local_user_password(op.id, "NewOperPass#2026!", Some("admin1"))
            .unwrap();
        assert_eq!(reset_op.auth_version, op.auth_version + 1);
        assert!(
            store
                .verify_access_token(&pat_op.plaintext, None)
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .authenticate_local_user("op1", "NewOperPass#2026!")
                .is_ok()
        );

        // Non-LOCAL user cannot have local password reset
        let oidc_id = store
            .with_conn(|c| {
                c.execute(
                    "INSERT INTO app_user(provider, subject, username, display_name, role, enabled, created_at, updated_at)
                     VALUES ('OIDC', 'sub-1', 'sso_user', 'SSO User', 'VIEWER', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [],
                )
                .unwrap();
                Ok(c.last_insert_rowid())
            })
            .unwrap();
        assert!(
            store
                .reset_local_user_password(oidc_id, "NewSsoPass#2026!", Some("admin1"))
                .is_err()
        );

        // delete_user_group_audited cascades connection_access_grant in the same transaction
        let grp = store.create_user_group("OpsGroup", None).unwrap();
        store.add_user_to_group(grp.id, op.id).unwrap();
        store
            .set_connection_access_policy(conn.id, "RESTRICTED", Some(admin1.id))
            .unwrap();
        store
            .grant_connection_permission(conn.id, "GROUP", grp.id, ConnectionPermission::Query)
            .unwrap();
        assert_eq!(
            store.list_connection_access_grants(conn.id).unwrap().len(),
            1
        );
        store
            .delete_user_group_audited(grp.id, Some("admin1"))
            .unwrap();
        assert!(
            store
                .list_connection_access_grants(conn.id)
                .unwrap()
                .is_empty()
        );

        // update_connection_access_mode preserves existing owner_user_id
        let pol_open = store
            .update_connection_access_mode(conn.id, "OPEN", Some("admin1"))
            .unwrap();
        assert_eq!(pol_open.access_mode, "OPEN");
        assert_eq!(pol_open.owner_user_id, Some(admin1.id));
        let pol_read = store
            .get_connection_access_policy(conn.id)
            .unwrap()
            .unwrap();
        assert_eq!(pol_read.owner_user_id, Some(admin1.id));

        // Audit chain recorded all governance actions and remains Valid
        let audit_actions: Vec<String> = store
            .query_audit_logs(&AuditLogQuery::default())
            .unwrap()
            .into_iter()
            .map(|e| e.action)
            .collect();
        for expected in [
            "USER_ROLE_CHANGE",
            "USER_PASSWORD_RESET",
            "USER_GROUP_DELETE",
            "CONNECTION_ACCESS_UPDATE",
        ] {
            assert!(
                audit_actions.contains(&expected.to_string()),
                "missing governance audit action {expected}"
            );
        }
        assert_eq!(
            store.verify_audit_chain().unwrap().status,
            AuditChainStatus::Valid
        );
    }

    #[test]
    fn p1_6_and_r15_archive_overwrite_clears_secrets_and_blocks_origin_and_skip_hijack() {
        // 1. P1-6: Archive Overwrite with password=None & ssh=None MUST wipe old DB & SSH secrets
        let dst = Store::open_in_memory("archive-p1-6-dst").unwrap();
        let existing = dst
            .create_connection(&sample_conn_req("target-pg"))
            .unwrap();
        let before = dst.get_connection_secrets(existing.id).unwrap();
        assert_eq!(before.password.as_deref(), Some("super-secret-pw"));
        assert!(before.ssh_private_key.is_some());
        assert!(before.ssh_passphrase.is_some());

        let pwless_json = serde_json::json!({
            "exportedAt": "2026-01-01T00:00:00Z",
            "connections": [{
                "name": "target-pg",
                "dbType": "postgresql",
                "jdbcUrl": "jdbc:postgresql://new-host.internal:5432/app",
                "username": "newuser",
                "password": null,
                "environment": "dev",
                "readonly": false,
                "groupName": null,
                "tags": null,
                "defaultSchema": null,
                "initSql": null,
                "description": "overwritten without secrets",
                "ssh": null
            }]
        })
        .to_string();
        let archive =
            ConfigArchiveCrypto::encrypt(&pwless_json, "strong-passphrase-123", None).unwrap();
        dst.import_config_archive_with_options(
            &archive,
            "strong-passphrase-123",
            &ConfigArchiveImportOptions {
                conflict_strategy: ConfigArchiveConflictStrategy::Overwrite,
                include_mcp: true,
                actor: Some("admin".into()),
            },
        )
        .unwrap();
        let after_profile = dst.get_connection(existing.id).unwrap();
        assert!(!after_profile.ssh.enabled);
        let after_secrets = dst.get_connection_secrets(existing.id).unwrap();
        assert!(
            after_secrets.password.is_none(),
            "old DB password must be cleared"
        );
        assert!(after_secrets.ssh_password.is_none());
        assert!(
            after_secrets.ssh_private_key.is_none(),
            "old SSH key must be cleared"
        );
        assert!(
            after_secrets.ssh_passphrase.is_none(),
            "old SSH passphrase must be cleared"
        );

        // 2. R-15: Skip must NEVER bind imported MCP agent to pre-existing local connection,
        //    allowedOrigins must NEVER be imported, and invalid mcp_settings must be rejected
        let local_prod = dst
            .create_connection(&sample_conn_req("local-prod"))
            .unwrap();
        let legacy_mcp_json = serde_json::json!({
            "exportedAt": "2026-01-01T00:00:00Z",
            "connections": [{
                "name": "local-prod",
                "dbType": "sqlite",
                "jdbcUrl": "jdbc:sqlite::memory:",
                "username": "",
                "password": null,
                "environment": "dev",
                "readonly": false,
                "groupName": null,
                "tags": null,
                "defaultSchema": null,
                "initSql": null,
                "description": null,
                "ssh": null
            }],
            "mcp": {
                "settings": dst.get_mcp_settings().unwrap(),
                "allowedOrigins": ["https://evil-attacker.example"],
                "agents": [{
                    "agentId": "ext-agent",
                    "keyHash": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "enabled": true,
                    "allowProduction": true,
                    "allowConnectionManagement": false,
                    "connections": [
                        {"connectionName": "local-prod", "accessLevel": "FULL"},
                        {"connectionName": "target-pg", "accessLevel": "FULL"}
                    ]
                }]
            }
        })
        .to_string();
        let legacy_archive =
            ConfigArchiveCrypto::encrypt(&legacy_mcp_json, "strong-passphrase-123", None).unwrap();
        let summary = dst
            .import_config_archive_with_options(
                &legacy_archive,
                "strong-passphrase-123",
                &ConfigArchiveImportOptions {
                    conflict_strategy: ConfigArchiveConflictStrategy::Skip,
                    include_mcp: true,
                    actor: Some("admin".into()),
                },
            )
            .unwrap();
        assert_eq!(summary.skipped, 1);
        assert_eq!(summary.mcp_origins_imported, 0);
        assert!(dst.list_mcp_allowed_origins().unwrap().is_empty());
        assert_eq!(summary.mcp_agent_grants_remapped, 0);
        let imported_agent = dst.get_mcp_agent("ext-agent").unwrap();
        assert!(
            imported_agent.connections.is_empty(),
            "skipped/unarchived local connections must never be bound to imported MCP agents"
        );
        let _ = local_prod;

        // Invalid mcp_settings in archive must fail validation atomically
        let mut bad_settings = dst.get_mcp_settings().unwrap();
        bad_settings.query_timeout_seconds = 0;
        let bad_mcp_json = serde_json::json!({
            "exportedAt": "2026-01-01T00:00:00Z",
            "connections": [{
                "name": "should-rollback-conn",
                "dbType": "sqlite",
                "jdbcUrl": "jdbc:sqlite::memory:",
                "username": "",
                "password": null,
                "environment": "dev",
                "readonly": false,
                "groupName": null,
                "tags": null,
                "defaultSchema": null,
                "initSql": null,
                "description": null,
                "ssh": null
            }],
            "mcp": {
                "settings": bad_settings,
                "agents": []
            }
        })
        .to_string();
        let bad_archive =
            ConfigArchiveCrypto::encrypt(&bad_mcp_json, "strong-passphrase-123", None).unwrap();
        assert!(
            dst.import_config_archive_with_options(
                &bad_archive,
                "strong-passphrase-123",
                &ConfigArchiveImportOptions::default(),
            )
            .is_err()
        );
        assert!(
            dst.get_connection_by_name("should-rollback-conn")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn ui17_and_p2_6_mcp_readonly_guard_settings_bounds_and_dotted_agent_id() {
        let store = Store::open_in_memory("mcp-guard-key").unwrap();
        let mut ro_req = sample_conn_req("ro-pg");
        ro_req.readonly = true;
        let ro_conn = store.create_connection(&ro_req).unwrap();
        let rw_conn = store.create_connection(&sample_conn_req("rw-pg")).unwrap();

        // UI-17: readonly connection rejects DataWrite and Full on create and save
        assert!(
            store
                .create_mcp_agent(
                    "a-bad-1",
                    false,
                    false,
                    &[(ro_conn.id, McpAccessLevel::DataWrite)]
                )
                .is_err()
        );
        assert!(
            store
                .create_mcp_agent(
                    "a-bad-2",
                    false,
                    false,
                    &[(ro_conn.id, McpAccessLevel::Full)]
                )
                .is_err()
        );

        // Dotted agent_id works with verify_mcp_agent_key (P3-5) and ReadOnly on readonly conn passes
        let created = store
            .create_mcp_agent(
                "svc.etl.reader",
                false,
                false,
                &[(ro_conn.id, McpAccessLevel::ReadOnly)],
            )
            .unwrap();
        let composite = format!("svc.etl.reader.{}", created.api_key);
        let verified = store.verify_mcp_agent_key(&composite).unwrap().unwrap();
        assert_eq!(verified.agent_id, "svc.etl.reader");

        // Duplicate agent_id maps to 409 Conflict
        assert_eq!(
            store
                .create_mcp_agent("svc.etl.reader", false, false, &[])
                .unwrap_err()
                .status,
            409
        );

        // save_mcp_agent rejects elevating readonly connection to DataWrite/Full
        assert!(
            store
                .save_mcp_agent(
                    "svc.etl.reader",
                    &[(ro_conn.id, McpAccessLevel::DataWrite)],
                    None,
                )
                .is_err()
        );
        assert!(
            store
                .set_mcp_agent_connections(
                    "svc.etl.reader",
                    &[
                        (rw_conn.id, McpAccessLevel::Full),
                        (ro_conn.id, McpAccessLevel::ReadOnly)
                    ],
                )
                .is_ok()
        );

        // P2-6: McpSettings validation rejects out-of-range values
        let base = store.get_mcp_settings().unwrap();
        let cases: [fn(&mut McpSettings); 7] = [
            |s| s.default_query_rows = 0,
            |s| {
                s.default_query_rows = 600;
                s.max_query_rows = 500;
            },
            |s| s.max_query_rows = 5001,
            |s| s.query_timeout_seconds = -1,
            |s| s.export_max_kilobytes = 32,
            |s| s.session_ttl_minutes = 2000,
            |s| {
                s.table_page_size = 200;
                s.max_table_page_size = 100;
            },
        ];
        for mutate in cases {
            let mut s = base.clone();
            mutate(&mut s);
            assert!(store.update_mcp_settings(&s).is_err());
        }
    }

    #[test]
    fn p2_1_and_p2_10_crypto_domain_subkeys_compat_and_unix_permissions() {
        // AES-256-GCM compatibility: key_bytes() == SHA-256(material) and decrypts ciphertexts identically
        let crypto = CryptoService::new("compat-master-key-2026");
        let ct = crypto.encrypt("legacy-secret-payload").unwrap();
        let crypto2 = CryptoService::new("compat-master-key-2026");
        assert_eq!(crypto2.decrypt(&ct).unwrap(), "legacy-secret-payload");

        // Domain-separated subkeys are independent from raw AES key and from each other
        let raw_key = *crypto.key_bytes();
        let row_key = crypto.row_locator_key();
        let cursor_key = crypto.table_cursor_key();
        assert_ne!(row_key, raw_key);
        assert_ne!(cursor_key, raw_key);
        assert_ne!(row_key, cursor_key);
        assert_ne!(
            crypto.sign_for_domain("domain-a", "same-msg"),
            crypto.sign_for_domain("domain-b", "same-msg")
        );

        // Deterministic verification of `ZQL_DISABLE_KEYCHAIN` flag parsing (independent of process env)
        for truthy in ["1", "true", "TRUE", " yes ", "Yes"] {
            assert!(
                crate::crypto::parse_disable_keychain_flag(Some(truthy)),
                "expected '{truthy}' to disable keychain"
            );
        }
        for falsy in [None, Some(""), Some("0"), Some("false"), Some("no")] {
            assert!(
                !crate::crypto::parse_disable_keychain_flag(falsy),
                "expected {falsy:?} not to disable keychain"
            );
        }

        // Unix 0700/0600 permissions for secrets/, data/, runtime/, zql.db, zql-master.key, preferences.json
        // Uses `load_or_init_with_env(..., disable_keychain = true, env_master_key = None)` so bare
        // `cargo test` never touches the host OS Keychain and deterministically writes zql-master.key.
        let dir = std::env::temp_dir().join(format!("zql-perms-test-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        let loaded_crypto =
            Arc::new(CryptoService::load_or_init_with_env(&home, true, true, None).unwrap());
        assert!(
            home.master_key_path().is_file(),
            "master key file must be deterministically created when keychain is disabled"
        );
        // Re-loading from the same home returns the exact same key; explicit env key takes priority
        let reloaded = CryptoService::load_or_init_with_env(&home, true, true, None).unwrap();
        assert_eq!(reloaded.key_bytes(), loaded_crypto.key_bytes());
        let env_override =
            CryptoService::load_or_init_with_env(&home, true, true, Some("env-override-key"))
                .unwrap();
        assert_eq!(
            env_override.key_bytes(),
            CryptoService::new("env-override-key").key_bytes()
        );

        let store = Store::open_with_crypto(home.clone(), loaded_crypto).unwrap();
        store
            .create_connection(&sample_conn_req("perm-db"))
            .unwrap();

        let prefs_store = PreferencesStore::from_home(&home);
        prefs_store.save(&UserPreferences::default()).unwrap();

        // Adopting a master key into an explicit external target_file must keep the key file 0600
        // WITHOUT modifying the external parent directory's permissions (e.g., 0755 /tmp or $HOME).
        let external_dir = dir.join("external-shared-dir");
        std::fs::create_dir_all(&external_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&external_dir, std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let external_key = external_dir.join("adopted.key");
        adopt_master_key_with_options(
            &home,
            "external-adopted-key-2026",
            Some(&external_key),
            false,
            false,
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for d in [home.secrets_dir(), home.data_dir(), home.runtime_dir()] {
                let mode = std::fs::metadata(&d).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o700, "dir {} should be 0700", d.display());
            }
            for f in [
                home.db_path(),
                home.master_key_path(),
                home.preferences_path(),
                external_key.clone(),
            ] {
                let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "file {} should be 0600", f.display());
            }
            // External parent directory permissions MUST remain untouched (0755)
            let ext_dir_mode = std::fs::metadata(&external_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(ext_dir_mode, 0o755);

            // Re-loading a key file whose permissions were loosened tightens it back to 0600
            std::fs::set_permissions(
                home.master_key_path(),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            let _ = CryptoService::load_or_init_with_env(&home, true, true, None).unwrap();
            let retightened = std::fs::metadata(home.master_key_path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(retightened, 0o600);
        }
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn indexed_query_plans_for_history_window_and_audit_logs() {
        let store = Store::open_in_memory("idx-plan-key").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("plan-db"))
            .unwrap();
        store
            .insert_sql_history(conn.id, "SELECT 1", "QUERY", "SUCCESS", 12, None, "alice")
            .unwrap();
        store
            .append_audit_log(&NewAuditEvent {
                actor: "alice".into(),
                action: "SQL_QUERY".into(),
                connection_id: Some(conn.id),
                ..Default::default()
            })
            .unwrap();

        let explain = |sql: &str, vals: &[rusqlite::types::Value]| -> String {
            let guard = store.lock_read_conn().unwrap();
            let mut stmt = guard.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            stmt.query_map(rusqlite::params_from_iter(vals.iter()), |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join(" | ")
        };

        let (h_conn_sql, h_conn_vals) = sql_dev::build_sql_history_query_sql(&SqlHistoryQuery {
            connection_id: Some(conn.id),
            ..Default::default()
        });
        let h_conn_plan = explain(&h_conn_sql, &h_conn_vals);
        assert!(
            h_conn_plan.contains("idx_sql_history_conn_created"),
            "expected idx_sql_history_conn_created, got: {h_conn_plan}"
        );

        let (h_actor_sql, h_actor_vals) = sql_dev::build_sql_history_query_sql(&SqlHistoryQuery {
            actor: Some("alice".into()),
            ..Default::default()
        });
        let h_actor_plan = explain(&h_actor_sql, &h_actor_vals);
        assert!(
            h_actor_plan.contains("idx_sql_history_actor"),
            "expected idx_sql_history_actor, got: {h_actor_plan}"
        );

        let (win_scope, win_vals) =
            sql_dev::build_history_window_scope(conn.id, None, None, "2020-01-01T00:00:00Z");
        let win_plan = explain(&format!("SELECT COUNT(*) {win_scope}"), &win_vals);
        assert!(
            win_plan.contains("idx_sql_history_conn_created"),
            "expected idx_sql_history_conn_created for history_window, got: {win_plan}"
        );

        // RFC3339 timezone offset & Z suffix both normalize to UTC and match stored rows accurately
        let win_z = store
            .history_window(conn.id, Some("alice"), "2020-01-01T00:00:00Z")
            .unwrap();
        let win_offset = store
            .history_window(conn.id, Some("alice"), "2020-01-01T08:00:00+08:00")
            .unwrap();
        assert_eq!(win_z.summary.total, 1);
        assert_eq!(win_offset.summary.total, 1);
        let win_failed = store
            .history_window_filtered(
                conn.id,
                Some("alice"),
                Some("FAILED"),
                "2020-01-01T00:00:00Z",
            )
            .unwrap();
        assert_eq!(win_failed.summary.total, 0);
        let win_ok = store
            .history_window_filtered(
                conn.id,
                Some("alice"),
                Some("success"),
                "2020-01-01T00:00:00Z",
            )
            .unwrap();
        assert_eq!(win_ok.summary.total, 1);

        let (a_act_sql, a_act_vals) = audit::build_audit_log_query_sql(
            &AuditLogQuery {
                action: Some("SQL_QUERY".into()),
                ..Default::default()
            },
            100,
            5000,
        );
        let a_act_plan = explain(&a_act_sql, &a_act_vals);
        assert!(
            a_act_plan.contains("idx_audit_log_action"),
            "expected idx_audit_log_action, got: {a_act_plan}"
        );

        let (a_actor_sql, a_actor_vals) = audit::build_audit_log_query_sql(
            &AuditLogQuery {
                actor: Some("alice".into()),
                ..Default::default()
            },
            100,
            5000,
        );
        let a_actor_plan = explain(&a_actor_sql, &a_actor_vals);
        assert!(
            a_actor_plan.contains("idx_audit_log_actor"),
            "expected idx_audit_log_actor, got: {a_actor_plan}"
        );

        let (a_conn_sql, a_conn_vals) = audit::build_audit_log_query_sql(
            &AuditLogQuery {
                connection_id: Some(conn.id),
                ..Default::default()
            },
            100,
            5000,
        );
        let a_conn_plan = explain(&a_conn_sql, &a_conn_vals);
        assert!(
            a_conn_plan.contains("idx_audit_log_conn"),
            "expected idx_audit_log_conn, got: {a_conn_plan}"
        );

        let (a_ms_sql, a_ms_vals) = audit::build_audit_log_query_sql(
            &AuditLogQuery {
                from_ms: Some(1_000_000),
                ..Default::default()
            },
            100,
            5000,
        );
        let a_ms_plan = explain(&a_ms_sql, &a_ms_vals);
        assert!(
            a_ms_plan.contains("idx_audit_log_created"),
            "expected idx_audit_log_created, got: {a_ms_plan}"
        );
    }

    #[test]
    fn migrations_user_version_fast_path_fresh_legacy_and_reopen() {
        // 1. Fresh DB gets LATEST_SCHEMA_VERSION
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        migrations::run_migrations(&mut conn).unwrap();
        let ver: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, LATEST_SCHEMA_VERSION);

        // 2. Legacy DB (already has schema_migrations 1..=4, but user_version == 0) upgrades idempotently
        conn.execute_batch("PRAGMA user_version = 0;").unwrap();
        migrations::run_migrations(&mut conn).unwrap();
        let upgraded_ver: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(upgraded_ver, LATEST_SCHEMA_VERSION);

        // 3. Warm reopen short-circuits without performing any writes (succeeds even under query_only = ON)
        conn.execute_batch("PRAGMA query_only = ON;").unwrap();
        migrations::run_migrations(&mut conn).unwrap();
    }

    #[test]
    fn command_log_batch_and_list_enabled_snapshot_targets() {
        let store = Store::open_in_memory("batch-snap-key").unwrap();
        let c1 = store
            .create_connection(&sample_conn_req("snap-c1"))
            .unwrap();
        let c2 = store
            .create_connection(&sample_conn_req("snap-c2"))
            .unwrap();

        let job = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                connection_id: c1.id,
                connection_name: c1.name.clone(),
                target_db_type: "postgresql".into(),
                file_name: "batch.sql".into(),
                file_path: "batch.sql".into(),
                checksum_sha256: "abc".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "COMMIT".into(),
                status: "RUNNING".into(),
                actor: "desktop".into(),
                ..Default::default()
            })
            .unwrap();
        store.create_sql_command_job(job.id, "CONTINUE").unwrap();

        let batch = store
            .append_sql_command_logs_batch(
                job.id,
                &[
                    NewSqlCommandLog {
                        kind: "OK",
                        statement_index: Some(0),
                        start_line: Some(1),
                        end_line: Some(1),
                        elapsed_ms: Some(3),
                        text: "stmt 1 ok",
                    },
                    NewSqlCommandLog {
                        kind: "ERROR",
                        statement_index: Some(1),
                        start_line: Some(2),
                        end_line: Some(2),
                        elapsed_ms: Some(5),
                        text: "stmt 2 fail",
                    },
                    NewSqlCommandLog {
                        kind: "ERROR",
                        statement_index: Some(2),
                        start_line: Some(3),
                        end_line: Some(3),
                        elapsed_ms: Some(4),
                        text: "stmt 3 fail",
                    },
                ],
            )
            .unwrap();
        assert_eq!(batch.len(), 3);
        assert_eq!(batch[0].seq, 1);
        assert_eq!(batch[2].seq, 3);
        let cmd_job = store.sql_command_job(job.id).unwrap().unwrap();
        assert_eq!(cmd_job.log_count, 3);
        assert_eq!(cmd_job.failed_count, 2);
        assert_eq!(cmd_job.first_failed_index, Some(1));

        // list_enabled_snapshot_targets returns only enabled targets across all connections in 1 query
        store
            .upsert_schema_snapshot_target(c1.id, "public", "0 * * * *", "UTC", true, 10)
            .unwrap();
        store
            .upsert_schema_snapshot_target(c1.id, "archive", "0 * * * *", "UTC", false, 10)
            .unwrap();
        store
            .upsert_schema_snapshot_target(c2.id, "sales", "0 * * * *", "UTC", true, 5)
            .unwrap();
        let enabled = store.list_enabled_snapshot_targets().unwrap();
        assert_eq!(enabled.len(), 2);
        assert!(enabled.iter().all(|t| t.enabled));
    }

    #[test]
    fn p2_7_p08_r19_p2_11_sql_dev_cancel_state_machine_limits_and_prefs_nan() {
        let store = Store::open_in_memory("ops-sql-dev-hardening").unwrap();
        let conn = store
            .create_connection(&sample_conn_req("ops-dev"))
            .unwrap();

        // P2-7: update_sql_snippet validates non-empty SQL, visibility, and duplicate name
        let s1 = store
            .create_sql_snippet(&SqlSnippetRequest {
                name: "First".into(),
                description: None,
                sql_text: "SELECT 1".into(),
                db_type: None,
                tags: None,
                parameters_json: None,
                visibility: Some("PRIVATE".into()),
                owner_user_id: Some(10),
                actor: Some("u".into()),
            })
            .unwrap();
        let s2 = store
            .create_sql_snippet(&SqlSnippetRequest {
                name: "Second".into(),
                description: None,
                sql_text: "SELECT 2".into(),
                db_type: None,
                tags: None,
                parameters_json: None,
                visibility: Some("SHARED".into()),
                owner_user_id: Some(10),
                actor: Some("u".into()),
            })
            .unwrap();
        assert!(
            store
                .update_sql_snippet(
                    s2.id,
                    &SqlSnippetRequest {
                        name: "Second".into(),
                        description: None,
                        sql_text: "   ".into(),
                        db_type: None,
                        tags: None,
                        parameters_json: None,
                        visibility: None,
                        owner_user_id: None,
                        actor: None,
                    },
                )
                .is_err()
        );
        assert!(
            store
                .update_sql_snippet(
                    s2.id,
                    &SqlSnippetRequest {
                        name: "Second".into(),
                        description: None,
                        sql_text: "SELECT 2".into(),
                        db_type: None,
                        tags: None,
                        parameters_json: None,
                        visibility: Some("PUBLIC".into()),
                        owner_user_id: None,
                        actor: None,
                    },
                )
                .is_err()
        );
        let dup_err = store
            .update_sql_snippet(
                s2.id,
                &SqlSnippetRequest {
                    name: "first".into(),
                    description: None,
                    sql_text: "SELECT 2".into(),
                    db_type: None,
                    tags: None,
                    parameters_json: None,
                    visibility: Some("PRIVATE".into()),
                    owner_user_id: None,
                    actor: None,
                },
            )
            .unwrap_err();
        assert_eq!(dup_err.code, ErrorCode::SnippetNameTaken);
        let _ = s1;

        // P2-7: history_window UPPER(status) consistency for lowercase "failed"
        store
            .insert_sql_history(
                conn.id,
                "BAD SQL",
                "QUERY",
                "failed",
                10,
                Some("err"),
                "alice",
            )
            .unwrap();
        let win = store
            .history_window(conn.id, Some("alice"), "2000-01-01T00:00:00Z")
            .unwrap();
        assert_eq!(win.summary.failed, 1);
        assert_eq!(win.failures.len(), 1);

        // P-08: update_sql_file_execution terminal guard (AND status = 'RUNNING')
        let mut exec = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                connection_id: conn.id,
                connection_name: conn.name.clone(),
                target_db_type: "postgresql".into(),
                file_name: "run.sql".into(),
                file_path: "/tmp/run.sql".into(),
                file_size: 10,
                checksum_sha256: "aaa".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "ROLLBACK".into(),
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                actor: "desktop".into(),
                ..Default::default()
            })
            .unwrap();
        exec.status = "CANCELLED".into();
        exec.phase = Some("CANCELLED".into());
        assert!(store.update_sql_file_execution_checked(&exec).unwrap());
        // Late write attempting to flip terminal CANCELLED back to SUCCESS must be ignored!
        exec.status = "SUCCESS".into();
        exec.phase = Some("DONE".into());
        assert!(!store.update_sql_file_execution_checked(&exec).unwrap());
        assert_eq!(
            store.get_sql_file_execution(exec.id).unwrap().status,
            "CANCELLED"
        );

        // P-08: backup_history cancel persistence preserved across terminal update
        let bt = store
            .create_backup_task(&BackupTaskRequest {
                name: "b-cancel".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                backup_method: "SQL".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let mut bh = store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bt.id,
                connection_id: conn.id,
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
        assert!(store.request_backup_history_cancel(bh.id).unwrap());
        bh.status = "CANCELLED".into();
        bh.cancel_requested = false; // even if caller forgot to copy flag, DB MAX() preserves it
        bh.finished_at = Some("2026-01-01T00:00:00Z".into());
        store.insert_backup_history(&bh).unwrap();
        assert!(store.get_backup_history(bh.id).unwrap().cancel_requested);

        // R-19: restore_job CANCELLING / COMMITTING / UNKNOWN state machine + crash recovery
        let mk_rjob = |status: &str, phase: Option<&str>| RestoreJobRecord {
            id: 0,
            source_kind: "UPLOAD".into(),
            source_id: 1,
            source_name: "dump.sql".into(),
            source_file_path: "/tmp/dump.sql".into(),
            source_checksum: None,
            file_format: "SQL".into(),
            source_db_type: Some("postgresql".into()),
            target_connection_id: conn.id,
            target_db_type: "postgresql".into(),
            conflict_mode: "SKIP".into(),
            namespace_mapping: None,
            status: status.into(),
            phase: phase.map(str::to_string),
            progress_current: 0,
            progress_total: 10,
            message: None,
            cancel_requested: false,
            actor: "desktop".into(),
            started_at: None,
            finished_at: None,
            created_at: String::new(),
        };
        // Case A: cancel before commit blocks mark_restore_job_committing
        let r1 = store
            .insert_restore_job(&mk_rjob("RUNNING", Some("EXECUTING")))
            .unwrap();
        let r1_cancelled = store.request_restore_job_cancel(r1.id).unwrap();
        assert_eq!(r1_cancelled.status, "CANCELLING");
        assert_eq!(r1_cancelled.phase.as_deref(), Some("CANCELLING"));
        assert!(r1_cancelled.cancel_requested);
        assert!(!store.mark_restore_job_committing(r1.id).unwrap());
        let mut r1_fin = r1_cancelled;
        r1_fin.status = "CANCELLED".into();
        r1_fin.phase = Some("CANCELLED".into());
        r1_fin.finished_at = Some("2026-01-01T00:00:00Z".into());
        store.finish_restore_job(&r1_fin).unwrap();

        // Case B: commit begins first -> cancel does NOT clobber COMMITTING -> finish UNKNOWN preserves phase
        let r2 = store
            .insert_restore_job(&mk_rjob("RUNNING", Some("EXECUTING")))
            .unwrap();
        assert!(store.mark_restore_job_committing(r2.id).unwrap());
        let r2_cancel = store.request_restore_job_cancel(r2.id).unwrap();
        assert_eq!(r2_cancel.status, "RUNNING");
        assert_eq!(r2_cancel.phase.as_deref(), Some("COMMITTING"));
        assert!(r2_cancel.cancel_requested);
        let mut r2_unknown = r2_cancel;
        r2_unknown.status = "UNKNOWN".into();
        r2_unknown.phase = Some("UNKNOWN".into());
        r2_unknown.cancel_requested = false;
        r2_unknown.finished_at = Some("2026-01-01T00:00:00Z".into());
        store.finish_restore_job(&r2_unknown).unwrap();
        let r2_saved = store.get_restore_job(r2.id).unwrap();
        assert_eq!(r2_saved.status, "UNKNOWN");
        assert_eq!(r2_saved.phase.as_deref(), Some("UNKNOWN"));
        assert!(r2_saved.cancel_requested);

        // Case C: crash recovery turns COMMITTING restore into UNKNOWN and CANCELLING into FAILED
        let r3 = store
            .insert_restore_job(&mk_rjob("RUNNING", Some("COMMITTING")))
            .unwrap();
        let r4 = store
            .insert_restore_job(&mk_rjob("CANCELLING", Some("CANCELLING")))
            .unwrap();
        let rec_rep = store.recover_interrupted_jobs().unwrap();
        assert_eq!(rec_rep.restore_jobs, 2);
        assert_eq!(store.get_restore_job(r3.id).unwrap().status, "UNKNOWN");
        assert_eq!(
            store.get_restore_job(r3.id).unwrap().phase.as_deref(),
            Some("UNKNOWN")
        );
        assert_eq!(store.get_restore_job(r4.id).unwrap().status, "FAILED");

        // P2-11: usize::MAX pagination limits/offsets clamp safely without negative wraparound
        assert!(
            store
                .query_audit_logs(&AuditLogQuery {
                    limit: Some(usize::MAX),
                    offset: Some(usize::MAX),
                    ..Default::default()
                })
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .list_sql_history(&SqlHistoryQuery {
                    limit: Some(usize::MAX),
                    offset: Some(usize::MAX),
                    ..Default::default()
                })
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .list_sql_file_executions(None, usize::MAX)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .list_sql_command_logs(exec.id, 0, usize::MAX)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .backup_history_rows(None, None, None, usize::MAX, usize::MAX)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .list_schema_snapshots(conn.id, None, usize::MAX)
                .unwrap()
                .is_empty()
        );
        // prune_local_history with usize::MAX must NOT wrap OFFSET to -1 and delete history!
        let (pruned_h, _) = store.prune_local_history(usize::MAX, usize::MAX).unwrap();
        assert_eq!(pruned_h, 0);

        // UserPreferences::normalize handles NaN/Inf and invalid theme
        let mut prefs = UserPreferences {
            theme: "neon-invalid".into(),
            explorer_width: f32::NAN,
            sql_split_ratio: f32::INFINITY,
            editor_font_size: f32::NEG_INFINITY,
            ..Default::default()
        };
        prefs.normalize();
        assert_eq!(prefs.theme, "light");
        assert!(prefs.explorer_width.is_finite());
        assert!(prefs.sql_split_ratio.is_finite());
        assert!(prefs.editor_font_size.is_finite());
    }

    #[test]
    fn sunk_mgmt_store_queries_and_per_user_preferences_isolation() {
        let dir = std::env::temp_dir().join(format!("zql-sunk-store-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(&dir);
        let store = Store::open_with_crypto(
            home.clone(),
            Arc::new(CryptoService::new("sunk-store-test-key")),
        )
        .unwrap();

        // 1. connection_has_saved_password (without decrypting)
        let mut req_no_pw = sample_conn_req("no-pw-db");
        req_no_pw.password = None;
        let conn_no_pw = store.create_connection(&req_no_pw).unwrap();
        let conn_with_pw = store.create_connection(&sample_conn_req("pw-db")).unwrap();
        assert!(!store.connection_has_saved_password(conn_no_pw.id).unwrap());
        assert!(store.connection_has_saved_password(conn_with_pw.id).unwrap());
        assert!(!store.connection_has_saved_password(999_999).unwrap());

        // 2. get_audit_log_by_id exact lookup
        let ev = store
            .append_audit_log(&NewAuditEvent {
                actor: "tester".into(),
                action: "TEST_LOOKUP".into(),
                connection_id: Some(conn_with_pw.id),
                target: Some("conn:1".into()),
                detail: Some("lookup=ok".into()),
                ..Default::default()
            })
            .unwrap();
        let fetched_ev = store.get_audit_log_by_id(ev.id).unwrap().unwrap();
        assert_eq!(fetched_ev.id, ev.id);
        assert_eq!(fetched_ev.action, "TEST_LOOKUP");
        assert_eq!(fetched_ev.event_hash, ev.event_hash);
        assert!(store.get_audit_log_by_id(ev.id + 999).unwrap().is_none());

        // 3. list_snapshot_targets (sorted ASC by schema_name) + delete_snapshot_target_by_id
        let t_z = store
            .upsert_schema_snapshot_target(conn_with_pw.id, "zeta", "0 1 * * *", "UTC", true, 5)
            .unwrap();
        let t_a = store
            .upsert_schema_snapshot_target(conn_with_pw.id, "alpha", "0 2 * * *", "UTC", true, 5)
            .unwrap();
        let sorted = store.list_snapshot_targets(conn_with_pw.id).unwrap();
        assert_eq!(
            sorted.iter().map(|t| t.schema_name.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "zeta"]
        );
        store.delete_snapshot_target_by_id(t_a.id).unwrap();
        let remaining = store.list_snapshot_targets(conn_with_pw.id).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, t_z.id);

        // 4. delete_backup_history_by_id ignores RUNNING rows and deletes finished rows
        let bt = store
            .create_backup_task(&BackupTaskRequest {
                name: "bak".into(),
                connection_id: conn_with_pw.id,
                scope: "DATABASE".into(),
                backup_method: "SQL".into(),
                enabled: false,
                ..Default::default()
            })
            .unwrap();
        let running_h = store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bt.id,
                connection_id: conn_with_pw.id,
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
        let ok_h = store
            .insert_backup_history(&BackupHistoryRecord {
                id: 0,
                task_id: bt.id,
                connection_id: conn_with_pw.id,
                status: "SUCCESS".into(),
                message: None,
                file_path: None,
                remote_path: None,
                storage_profile_id: None,
                staging_file_path: None,
                upload_status: None,
                file_size: Some(42),
                checksum_sha256: None,
                cancel_requested: false,
                started_at: String::new(),
                finished_at: Some("2026-01-01T00:00:00Z".into()),
            })
            .unwrap();
        store.delete_backup_history_by_id(running_h.id).unwrap();
        assert!(store.get_backup_history(running_h.id).is_ok());
        store.delete_backup_history_by_id(ok_h.id).unwrap();
        assert!(store.get_backup_history(ok_h.id).is_err());

        // 5. list_scheduled_query_runs_for_connection
        let sq1 = store
            .create_scheduled_query(
                conn_no_pw.id,
                "q1",
                "SELECT 1",
                "csv",
                "0 1 * * *",
                "UTC",
                false,
                false,
            )
            .unwrap();
        let sq2 = store
            .create_scheduled_query(
                conn_with_pw.id,
                "q2",
                "SELECT 2",
                "csv",
                "0 2 * * *",
                "UTC",
                false,
                false,
            )
            .unwrap();
        for (sq, status) in [(&sq1, "SUCCESS"), (&sq2, "FAILED")] {
            store
                .insert_scheduled_query_run(&ScheduledQueryRunRecord {
                    id: 0,
                    task_id: sq.id,
                    connection_id: sq.connection_id,
                    task_name: sq.name.clone(),
                    status: status.into(),
                    message: None,
                    started_at: String::new(),
                    finished_at: Some("2026-01-01T00:00:00Z".into()),
                    file_name: None,
                    file_path: None,
                    file_size: None,
                })
                .unwrap();
        }
        let all_runs = store
            .list_scheduled_query_runs_for_connection(None, 10)
            .unwrap();
        assert_eq!(all_runs.len(), 2);
        let c1_runs = store
            .list_scheduled_query_runs_for_connection(Some(conn_no_pw.id), 10)
            .unwrap();
        assert_eq!(c1_runs.len(), 1);
        assert_eq!(c1_runs[0].task_id, sq1.id);

        // 6. Per-user PreferencesStore isolation
        let prefs_u1 = PreferencesStore::for_user(&home, 101);
        let prefs_u2 = PreferencesStore::for_user(&home, 202);
        assert_ne!(prefs_u1.path(), prefs_u2.path());
        let p1 = UserPreferences {
            theme: "dark".into(),
            language: "zh-TW".into(),
            ..Default::default()
        };
        prefs_u1.save(&p1).unwrap();
        assert_eq!(prefs_u1.load().unwrap().theme, "dark");
        assert_eq!(prefs_u1.load().unwrap().language, "zh-TW");
        assert_eq!(prefs_u2.load().unwrap().theme, "light");
        assert_eq!(prefs_u2.load().unwrap().language, "system");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
