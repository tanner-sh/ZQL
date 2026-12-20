//! SQLite WAL metadata repository, AES-256-GCM / PBKDF2 crypto & Keychain,
//! SHA-256 audit hash chain, RBAC, MCP settings, operational repos, and user preferences.

pub mod audit;
pub mod connections;
pub mod crypto;
pub mod db;
pub mod home;
pub mod mcp_repo;
pub mod migrations;
pub mod ops_repo;
pub mod preferences;
pub mod rbac_repo;
pub mod sql_dev;

pub use audit::{
    AuditAlertDispatcher, AuditChain, AuditChainStatus, AuditChainVerification, AuditLogQuery,
    AuditWebhookConfig, AuditWebhookService, NewAuditEvent,
};
pub use connections::{ConfigArchiveImportSummary, ConnectionSecrets, RemotePoolSettings};
pub use crypto::{
    ConfigArchiveCrypto, ConfigArchiveHeader, CryptoService, EncryptedConfigArchive,
    KEYRING_ACCOUNT, KEYRING_SERVICE, MASTER_KEY_ENV_VAR,
};
pub use db::Store;
pub use home::{AppHome, DesktopPaths};
pub use zql_core;
pub use mcp_repo::{McpAgentConnectionGrant, McpAgentCreated, McpAgentRecord, McpSettings};
pub use ops_repo::{
    BackupHistoryRecord, BackupTaskRequest, MigrationArtifactRecord, MigrationItemRecord,
    MigrationJobRecord, RestoreJobRecord, RestoreUploadRecord, ScheduledQueryRecord,
    ScheduledQueryRunRecord, SchemaSnapshotCaptureResult, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, StorageProfileRecord, StorageProfileRequest, StorageProfileSecrets,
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
    ActorStat, FailedSqlStat, SqlCommandJobRecord, SqlCommandLogRecord, SqlFileExecutionRecord,
    SqlHistoryQuery, SqlHistoryRecord, SqlHistoryStats, SqlSnippetRecord, SqlSnippetRequest,
    TableRelationRecord, canonical_relation_key,
};

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{
        ConnectionPermission, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode,
        McpAccessLevel, PASSWORD_MASK, SshAuthMode, SshTunnelConfig,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};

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
        assert_eq!(home.master_key_path(), dir.join("secrets").join("zql-master.key"));
        assert_eq!(home.log_path(), dir.join("logs").join("zql.log"));
        assert_eq!(home.app_lock_path(), dir.join("runtime").join("app.lock"));
        assert_eq!(home.cli_endpoint_path(), dir.join("runtime").join("cli-endpoint.json"));
        assert_eq!(home.preferences_path(), dir.join("preferences.json"));

        let crypto_a = Arc::new(CryptoService::new("master-key-A"));
        let store = Store::open_with_crypto(home.clone(), crypto_a.clone()).unwrap();
        store.create_connection(&sample_conn_req("pg-prod")).unwrap();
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
        let created = store.create_connection(&sample_conn_req("pg-main")).unwrap();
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
            store.get_connection_secrets(cloned.id).unwrap().password.as_deref(),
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
        let imported_conn = target_store.get_connection_by_name("pg-main").unwrap().unwrap();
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
            .insert_sql_history(conn.id, "SELECT slow()", "QUERY", "SUCCESS", 850, None, "alice")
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

        // Table relations canonical key upsert
        let rel1 = store
            .upsert_table_relation(conn.id, "orders", "user_id", "users", "id", "CONFIRMED", "USER", Some("alice"))
            .unwrap();
        let rel2 = store
            .upsert_table_relation(conn.id, "users", "id", "orders", "user_id", "REJECTED", "USER", Some("bob"))
            .unwrap();
        assert_eq!(rel1.id, rel2.id);
        assert_eq!(rel2.status, "REJECTED");
    }

    #[test]
    fn schema_snapshot_deduplication_and_ops_repos() {
        let store = Store::open_in_memory("ops-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("ops-db")).unwrap();

        let first = store
            .capture_schema_snapshot(conn.id, "public", Some("v1"), 12, "sha-aaa", "[]", "desktop")
            .unwrap();
        assert!(!first.deduplicated);

        let second = store
            .capture_schema_snapshot(conn.id, "public", None, 12, "sha-aaa", "[]", "desktop")
            .unwrap();
        assert!(second.deduplicated);
        assert_eq!(second.snapshot.id, first.snapshot.id);
        assert!(second.snapshot.last_seen_at >= first.snapshot.last_seen_at);

        let third = store
            .capture_schema_snapshot(conn.id, "public", Some("v2"), 13, "sha-bbb", "[{}]", "desktop")
            .unwrap();
        assert!(!third.deduplicated);
        assert_ne!(third.snapshot.id, first.snapshot.id);
        assert_eq!(store.list_schema_snapshots(conn.id, Some("public"), 10).unwrap().len(), 2);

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
        let csv = store.export_audit_logs_csv(&AuditLogQuery::default()).unwrap();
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
        assert!(!svc.try_enqueue_at(e1.clone(), t0 + Duration::from_secs(10)), "cooldown should suppress");
        assert!(svc.try_enqueue_at(e1.clone(), t0 + Duration::from_secs(31)), "after cooldown should pass");
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn rbac_lockout_permissions_pat_and_mcp_agents() {
        let store = Store::open_in_memory("rbac-key").unwrap();
        let conn = store.create_connection(&sample_conn_req("prod-db")).unwrap();

        let admin = store
            .create_local_user("admin", "Admin", "AdminPass123!", "ADMIN")
            .unwrap();
        let op = store
            .create_local_user("alice", "Alice", "AlicePass123!", "OPERATOR")
            .unwrap();
        let viewer = store
            .create_local_user("bob", "Bob", "BobPass123!", "VIEWER")
            .unwrap();

        // Successful auth
        assert_eq!(
            store.authenticate_local_user("alice", "AlicePass123!").unwrap().id,
            op.id
        );

        // Lockout after 5 failed attempts on bob
        for _ in 0..5 {
            assert!(store.authenticate_local_user("bob", "WrongPass!").is_err());
        }
        let locked_err = store
            .authenticate_local_user("bob", "BobPass123!")
            .err()
            .unwrap();
        assert_eq!(locked_err.status, 423);

        // RESTRICTED policy with direct + group grants
        store
            .set_connection_access_policy(conn.id, "RESTRICTED", None)
            .unwrap();
        assert!(store.evaluate_connection_permissions(op.id, conn.id).unwrap().is_empty());
        assert_eq!(
            store.evaluate_connection_permissions(admin.id, conn.id).unwrap().len(),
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
        let eff = store.evaluate_connection_permissions(op.id, conn.id).unwrap();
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
        assert!(!Store::token_allows_connection(&verified.token, conn.id + 99));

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
            .append_sql_command_log(job.id, "STMT_OK", Some(2), Some(3), Some(4), Some(5), "DONE")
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
                c.execute("DELETE FROM audit_log WHERE id = ?1", rusqlite::params![chained.id])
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

        store.add_mcp_allowed_origin("http://localhost:3000").unwrap();
        store.add_mcp_allowed_origin("http://127.0.0.1:15173").unwrap();
        assert_eq!(store.list_mcp_allowed_origins().unwrap().len(), 2);
        store.remove_mcp_allowed_origin("http://localhost:3000").unwrap();
        assert_eq!(
            store.list_mcp_allowed_origins().unwrap(),
            vec!["http://127.0.0.1:15173".to_string()]
        );
    }
}
