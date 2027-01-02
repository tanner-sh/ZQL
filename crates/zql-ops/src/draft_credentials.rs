//! 统一的草稿连接 / 草稿存储测试凭据安全回填与防 SSRF 校验。
//!
//! 同时供 `zql-server` 与 `zql-client-local` 复用，消除服务端与桌面本地适配器之间的安全漂移：
//! - 凡目标数据库端点（`db_type` / `jdbc_url` / `username` / `driver_mode`）或 SSH 跳板机参数
//!   （`enabled` / `host` / `port` / `username` / `auth_mode` / `skip_host_key_check` / `server_fingerprint`）
//!   发生任一变化，均同步禁止复用已存数据库密码与已存 SSH 凭据（阻断经跳板机探测内网的 SSRF）。
//! - 凡备份存储目标（`storage_type` / `host` / `port` / `username` / `smb_share` / `smb_domain` /
//!   `nfs_export_path` / `ftp_tls_mode` / `sftp_auth_mode` / `skip_server_verification` /
//!   `server_fingerprint`）发生任一变化，禁止回填已存存储密码、私钥或私钥口令，且覆盖 `FTPS`。

use crate::i18n::storage::StorageMsg;
use zql_core::{
    ConnectionProfile, PASSWORD_MASK, SshTunnelConfig, StorageProfileRecord,
    StorageProfileRequest, StorageProfileSecrets, TestConnectionRequest, ZqlError, ZqlResult,
};
use zql_store::ConnectionSecrets;

fn norm_ssh_port(port: u16) -> u16 {
    if port == 0 { 22 } else { port }
}

fn norm_opt_trimmed(val: Option<&str>) -> Option<&str> {
    val.map(str::trim).filter(|s| !s.is_empty())
}

fn is_non_empty(val: Option<&str>) -> bool {
    val.map(str::trim).is_some_and(|s| !s.is_empty())
}

/// Returns `true` when any security-relevant database target field differs from the saved profile.
pub fn draft_db_target_changed(saved: &ConnectionProfile, req: &TestConnectionRequest) -> bool {
    saved.db_type != req.db_type
        || saved.jdbc_url.trim() != req.jdbc_url.trim()
        || saved.username.trim() != req.username.trim()
        || saved.driver_mode != req.driver_mode
}

/// Returns `true` when any security-relevant SSH tunnel target or verification field differs.
pub fn draft_ssh_target_changed(saved: &ConnectionProfile, draft_ssh: &SshTunnelConfig) -> bool {
    if saved.ssh.enabled != draft_ssh.enabled {
        return true;
    }
    if !draft_ssh.enabled {
        return false;
    }
    saved.ssh.host.trim() != draft_ssh.host.trim()
        || norm_ssh_port(saved.ssh.port) != norm_ssh_port(draft_ssh.port)
        || saved.ssh.username.trim() != draft_ssh.username.trim()
        || saved.ssh.auth_mode != draft_ssh.auth_mode
        || saved.ssh.skip_host_key_check != draft_ssh.skip_host_key_check
        || norm_opt_trimmed(saved.ssh.server_fingerprint.as_deref())
            != norm_opt_trimmed(draft_ssh.server_fingerprint.as_deref())
}

fn ssh_tunnel_changed_for_db(
    saved: &ConnectionProfile,
    draft_ssh: Option<&SshTunnelConfig>,
) -> bool {
    match draft_ssh {
        Some(ssh) => draft_ssh_target_changed(saved, ssh),
        None => saved.ssh.enabled,
    }
}

/// Safely backfill `PASSWORD_MASK` credentials from `secrets` when testing an edited connection
/// draft, rejecting reuse of **both** stored DB password and stored SSH credentials whenever ANY
/// DB target or SSH target/verification parameter changed.
pub fn resolve_connection_draft_test_credentials(
    saved: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    req: &mut TestConnectionRequest,
) -> ZqlResult<()> {
    let db_changed = draft_db_target_changed(saved, req);
    let ssh_changed = ssh_tunnel_changed_for_db(saved, req.ssh.as_ref());
    let target_changed = db_changed || ssh_changed;

    if req.password.as_deref() == Some("") {
        req.password = None;
    } else if req.password.as_deref() == Some(PASSWORD_MASK) {
        let has_stored_pw = is_non_empty(secrets.password.as_deref());
        if has_stored_pw && target_changed {
            return Err(ZqlError::bad_request(
                StorageMsg::DraftTestReenterDbPassword.text(),
            ));
        }
        req.password = secrets.password.clone();
    }

    if let Some(ref mut ssh) = req.ssh {
        if ssh.password.as_deref() == Some("") {
            ssh.password = None;
        }
        if ssh.private_key.as_deref() == Some("") {
            ssh.private_key = None;
        }
        if ssh.passphrase.as_deref() == Some("") {
            ssh.passphrase = None;
        }
        if ssh.enabled {
            let needs_ssh_pw = ssh.password.as_deref() == Some(PASSWORD_MASK)
                && is_non_empty(secrets.ssh_password.as_deref());
            let needs_ssh_key = ssh.private_key.as_deref() == Some(PASSWORD_MASK)
                && is_non_empty(secrets.ssh_private_key.as_deref());
            let needs_ssh_pp = ssh.passphrase.as_deref() == Some(PASSWORD_MASK)
                && is_non_empty(secrets.ssh_passphrase.as_deref());
            if (needs_ssh_pw || needs_ssh_key || needs_ssh_pp) && target_changed {
                return Err(ZqlError::bad_request(
                    StorageMsg::DraftTestReenterSshSecret.text(),
                ));
            }
            if ssh.password.as_deref() == Some(PASSWORD_MASK) {
                ssh.password = secrets.ssh_password.clone();
            }
            if ssh.private_key.as_deref() == Some(PASSWORD_MASK) {
                ssh.private_key = secrets.ssh_private_key.clone();
            }
            if ssh.passphrase.as_deref() == Some(PASSWORD_MASK) {
                ssh.passphrase = secrets.ssh_passphrase.clone();
            }
        }
    }
    Ok(())
}

/// Returns `true` when any security-relevant backup storage target or verification field differs.
pub fn storage_target_changed(
    saved: &StorageProfileRecord,
    draft: &StorageProfileRequest,
) -> bool {
    fn norm(o: Option<&str>) -> &str {
        o.map(str::trim).unwrap_or("")
    }
    fn norm_ftp_tls(o: Option<&str>) -> &str {
        let v = norm(o);
        if v.is_empty() { "NONE" } else { v }
    }
    fn norm_sftp_auth(o: Option<&str>) -> &str {
        let v = norm(o);
        if v.is_empty() { "PASSWORD" } else { v }
    }
    !saved
        .storage_type
        .trim()
        .eq_ignore_ascii_case(draft.storage_type.trim())
        || saved.host.trim() != draft.host.trim()
        || saved.port != draft.port
        || norm(saved.username.as_deref()) != norm(draft.username.as_deref())
        || norm(saved.smb_share.as_deref()) != norm(draft.smb_share.as_deref())
        || norm(saved.smb_domain.as_deref()) != norm(draft.smb_domain.as_deref())
        || norm(saved.nfs_export_path.as_deref()) != norm(draft.nfs_export_path.as_deref())
        || saved.skip_server_verification != draft.skip_server_verification
        || norm(saved.server_fingerprint.as_deref()) != norm(draft.server_fingerprint.as_deref())
        || !norm_ftp_tls(saved.ftp_tls_mode.as_deref())
            .eq_ignore_ascii_case(norm_ftp_tls(draft.ftp_tls_mode.as_deref()))
        || !norm_sftp_auth(saved.sftp_auth_mode.as_deref())
            .eq_ignore_ascii_case(norm_sftp_auth(draft.sftp_auth_mode.as_deref()))
}

/// Safely resolve secrets for testing a backup storage draft (new or editing an existing profile).
pub fn resolve_storage_draft_test_secrets(
    saved: Option<(&StorageProfileRecord, &StorageProfileSecrets)>,
    draft: &StorageProfileRequest,
) -> ZqlResult<StorageProfileSecrets> {
    enum FieldEdit<'a> {
        Keep,
        Clear,
        Replace(&'a str),
    }

    fn classify(raw: Option<&str>) -> FieldEdit<'_> {
        match raw {
            None => FieldEdit::Keep,
            Some("") => FieldEdit::Clear,
            Some(v) if v == PASSWORD_MASK => FieldEdit::Keep,
            Some(v) => FieldEdit::Replace(v),
        }
    }

    let Some((profile, existing)) = saved else {
        return Ok(StorageProfileSecrets {
            password: draft.password.clone().filter(|s| !s.is_empty()),
            private_key: draft.private_key.clone().filter(|s| !s.is_empty()),
            private_key_passphrase: draft
                .private_key_passphrase
                .clone()
                .filter(|s| !s.is_empty()),
        });
    };

    let pw_edit = classify(draft.password.as_deref());
    let pk_edit = classify(draft.private_key.as_deref());
    let pp_edit = classify(draft.private_key_passphrase.as_deref());

    if storage_target_changed(profile, draft) {
        let explicit_mask_reuse = (draft.password.as_deref() == Some(PASSWORD_MASK)
            && is_non_empty(existing.password.as_deref()))
            || (draft.private_key.as_deref() == Some(PASSWORD_MASK)
                && is_non_empty(existing.private_key.as_deref()))
            || (draft.private_key_passphrase.as_deref() == Some(PASSWORD_MASK)
                && is_non_empty(existing.private_key_passphrase.as_deref()));
        if explicit_mask_reuse {
            return Err(ZqlError::bad_request(
                StorageMsg::StorageDraftReenterSecret.text(),
            ));
        }

        let proto = draft.storage_type.trim().to_ascii_uppercase();
        let sftp_mode = draft
            .sftp_auth_mode
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("PASSWORD")
            .to_ascii_uppercase();

        if proto == "SFTP" && sftp_mode == "PRIVATE_KEY" {
            if matches!(pk_edit, FieldEdit::Keep) && is_non_empty(existing.private_key.as_deref()) {
                return Err(ZqlError::bad_request(
                    StorageMsg::StorageDraftReenterSecret.text(),
                ));
            }
            return Ok(StorageProfileSecrets {
                password: None,
                private_key: match pk_edit {
                    FieldEdit::Replace(v) => Some(v.to_string()),
                    _ => None,
                },
                private_key_passphrase: match pp_edit {
                    FieldEdit::Replace(v) => Some(v.to_string()),
                    _ => None,
                },
            });
        }

        if matches!(proto.as_str(), "SFTP" | "FTP" | "FTPS" | "SMB") {
            if matches!(pw_edit, FieldEdit::Keep) && is_non_empty(existing.password.as_deref()) {
                return Err(ZqlError::bad_request(
                    StorageMsg::StorageDraftReenterSecret.text(),
                ));
            }
            return Ok(StorageProfileSecrets {
                password: match pw_edit {
                    FieldEdit::Replace(v) => Some(v.to_string()),
                    _ => None,
                },
                private_key: None,
                private_key_passphrase: None,
            });
        }

        return Ok(StorageProfileSecrets::default());
    }

    Ok(StorageProfileSecrets {
        password: match pw_edit {
            FieldEdit::Keep => existing.password.clone(),
            FieldEdit::Clear => None,
            FieldEdit::Replace(v) => Some(v.to_string()),
        },
        private_key: match pk_edit {
            FieldEdit::Keep => existing.private_key.clone(),
            FieldEdit::Clear => None,
            FieldEdit::Replace(v) => Some(v.to_string()),
        },
        private_key_passphrase: match pp_edit {
            FieldEdit::Keep => existing.private_key_passphrase.clone(),
            FieldEdit::Clear => None,
            FieldEdit::Replace(v) => Some(v.to_string()),
        },
    })
}

/// Construct a transient [`StorageProfileRecord`] for draft connection testing using the **already
/// resolved** [`StorageProfileSecrets`] so `has_password` / `has_private_key` /
/// `has_private_key_passphrase` accurately reflect backfilled credentials.
pub fn build_storage_draft_record(
    profile_id: Option<i64>,
    req: &StorageProfileRequest,
    secrets: &StorageProfileSecrets,
) -> StorageProfileRecord {
    StorageProfileRecord {
        id: profile_id.unwrap_or(0),
        name: if req.name.trim().is_empty() {
            "draft".to_string()
        } else {
            req.name.trim().to_string()
        },
        storage_type: req.storage_type.trim().to_ascii_uppercase(),
        host: req.host.trim().to_string(),
        port: req.port,
        base_path: req.base_path.clone(),
        username: req.username.clone(),
        has_password: is_non_empty(secrets.password.as_deref()),
        smb_share: req.smb_share.clone(),
        smb_domain: req.smb_domain.clone(),
        nfs_export_path: req.nfs_export_path.clone(),
        nfs_uid: req.nfs_uid,
        nfs_gid: req.nfs_gid,
        nfs_groups: req.nfs_groups.clone(),
        ftp_tls_mode: req.ftp_tls_mode.clone(),
        sftp_auth_mode: req.sftp_auth_mode.clone(),
        has_private_key: is_non_empty(secrets.private_key.as_deref()),
        has_private_key_passphrase: is_non_empty(secrets.private_key_passphrase.as_deref()),
        server_fingerprint: req.server_fingerprint.clone(),
        skip_server_verification: req.skip_server_verification,
        enabled: true,
        last_test_status: None,
        last_test_message: None,
        last_tested_at: None,
        created_at: String::new(),
        updated_at: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{DbType, DriverMode, Environment, SshAuthMode, SshTunnelSummary};

    fn sample_profile_with_ssh() -> (ConnectionProfile, ConnectionSecrets) {
        let profile = ConnectionProfile {
            id: 1,
            name: "bastion-pg".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://10.0.0.10:5432/app".into(),
            username: "app_user".into(),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Native,
            group_name: None,
            tags: vec![],
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary {
                enabled: true,
                host: "bastion.internal".into(),
                port: 22,
                username: "jump".into(),
                auth_mode: SshAuthMode::PrivateKey,
                has_password: false,
                has_private_key: true,
                has_passphrase: true,
                server_fingerprint: Some("SHA256:abc123".into()),
                skip_host_key_check: false,
            },
            created_at: String::new(),
            updated_at: String::new(),
        };
        let secrets = ConnectionSecrets {
            password: Some("db-real-pw".into()),
            ssh_password: Some("ssh-real-pw".into()),
            ssh_private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----".into()),
            ssh_passphrase: Some("ssh-real-pp".into()),
        };
        (profile, secrets)
    }

    fn base_ssh_req() -> SshTunnelConfig {
        SshTunnelConfig {
            enabled: true,
            host: "bastion.internal".into(),
            port: 22,
            username: "jump".into(),
            auth_mode: SshAuthMode::PrivateKey,
            password: None,
            private_key: Some(PASSWORD_MASK.into()),
            passphrase: Some(PASSWORD_MASK.into()),
            server_fingerprint: Some("SHA256:abc123".into()),
            skip_host_key_check: false,
        }
    }

    #[test]
    fn connection_draft_rejects_ssh_secret_reuse_when_db_target_changes_anti_ssrf() {
        let (saved, secrets) = sample_profile_with_ssh();

        // Attacker changes jdbc_url to an internal metadata/admin host, supplies a dummy DB password
        // (not PASSWORD_MASK), and keeps SSH host/port unchanged hoping to reuse saved SSH private key.
        let mut req = TestConnectionRequest {
            db_type: DbType::PostgreSql,
            jdbc_url: "jdbc:postgresql://169.254.169.254:5432/meta".into(),
            username: "app_user".into(),
            password: Some("dummy".into()),
            driver_mode: DriverMode::Native,
            ssh: Some(base_ssh_req()),
        };
        let err = resolve_connection_draft_test_credentials(&saved, &secrets, &mut req).unwrap_err();
        assert_eq!(err.status, 400);

        // Changing driver_mode must also reject stored DB and SSH credential reuse.
        let mut req_driver = TestConnectionRequest {
            db_type: DbType::PostgreSql,
            jdbc_url: saved.jdbc_url.clone(),
            username: saved.username.clone(),
            password: Some(PASSWORD_MASK.into()),
            driver_mode: DriverMode::JdbcAgent,
            ssh: Some(base_ssh_req()),
        };
        assert!(
            resolve_connection_draft_test_credentials(&saved, &secrets, &mut req_driver).is_err()
        );

        // Changing SSH auth_mode must reject stored SSH secret reuse.
        let mut ssh_auth_changed = base_ssh_req();
        ssh_auth_changed.auth_mode = SshAuthMode::Password;
        ssh_auth_changed.password = Some(PASSWORD_MASK.into());
        ssh_auth_changed.private_key = None;
        ssh_auth_changed.passphrase = None;
        let mut req_ssh_auth = TestConnectionRequest {
            db_type: DbType::PostgreSql,
            jdbc_url: saved.jdbc_url.clone(),
            username: saved.username.clone(),
            password: Some("dummy".into()),
            driver_mode: DriverMode::Native,
            ssh: Some(ssh_auth_changed),
        };
        assert!(
            resolve_connection_draft_test_credentials(&saved, &secrets, &mut req_ssh_auth).is_err()
        );

        // Unchanged DB + SSH target safely backfills all masked credentials.
        let mut req_same = TestConnectionRequest {
            db_type: DbType::PostgreSql,
            jdbc_url: saved.jdbc_url.clone(),
            username: saved.username.clone(),
            password: Some(PASSWORD_MASK.into()),
            driver_mode: DriverMode::Native,
            ssh: Some(base_ssh_req()),
        };
        resolve_connection_draft_test_credentials(&saved, &secrets, &mut req_same).unwrap();
        assert_eq!(req_same.password.as_deref(), Some("db-real-pw"));
        let ssh = req_same.ssh.unwrap();
        assert_eq!(
            ssh.private_key.as_deref(),
            Some("-----BEGIN OPENSSH PRIVATE KEY-----")
        );
        assert_eq!(ssh.passphrase.as_deref(), Some("ssh-real-pp"));
    }

    #[test]
    fn storage_draft_checks_all_target_fields_and_ftps_and_sets_flags_after_backfill() {
        let saved_smb = StorageProfileRecord {
            id: 2,
            name: "corp-smb".into(),
            storage_type: "SMB".into(),
            host: "nas.internal".into(),
            port: Some(445),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            has_password: true,
            smb_share: Some("db-bak".into()),
            smb_domain: Some("CORP".into()),
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            has_private_key: false,
            has_private_key_passphrase: false,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
            last_test_status: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let secrets = StorageProfileSecrets {
            password: Some("smb-secret".into()),
            private_key: None,
            private_key_passphrase: None,
        };

        let mut req_domain_changed = StorageProfileRequest {
            name: "corp-smb".into(),
            storage_type: "SMB".into(),
            host: "nas.internal".into(),
            port: Some(445),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            password: None,
            smb_share: Some("db-bak".into()),
            smb_domain: Some("EVIL".into()),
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
        };
        assert!(storage_target_changed(&saved_smb, &req_domain_changed));
        assert!(
            resolve_storage_draft_test_secrets(Some((&saved_smb, &secrets)), &req_domain_changed)
                .is_err()
        );

        // Restoring domain allows backfill and sets `has_password = true` even when req.password was None.
        req_domain_changed.smb_domain = Some("CORP".into());
        let resolved =
            resolve_storage_draft_test_secrets(Some((&saved_smb, &secrets)), &req_domain_changed)
                .unwrap();
        assert_eq!(resolved.password.as_deref(), Some("smb-secret"));
        let record = build_storage_draft_record(Some(2), &req_domain_changed, &resolved);
        assert!(record.has_password);

        // FTPS target change must reject keeping stored password.
        let mut saved_ftps = saved_smb.clone();
        saved_ftps.storage_type = "FTPS".into();
        saved_ftps.port = Some(990);
        saved_ftps.smb_share = None;
        saved_ftps.smb_domain = None;
        saved_ftps.ftp_tls_mode = Some("IMPLICIT".into());
        let req_ftps_evil = StorageProfileRequest {
            name: "ftps".into(),
            storage_type: "FTPS".into(),
            host: "evil.example.com".into(),
            port: Some(990),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            password: None,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: Some("IMPLICIT".into()),
            sftp_auth_mode: None,
            private_key: None,
            private_key_passphrase: None,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
        };
        assert!(
            resolve_storage_draft_test_secrets(Some((&saved_ftps, &secrets)), &req_ftps_evil)
                .is_err()
        );

        // SFTP auth mode change must be detected as a target change.
        let mut saved_sftp = saved_smb;
        saved_sftp.storage_type = "SFTP".into();
        saved_sftp.port = Some(22);
        saved_sftp.smb_share = None;
        saved_sftp.smb_domain = None;
        saved_sftp.sftp_auth_mode = Some("PASSWORD".into());
        let req_sftp_mode = StorageProfileRequest {
            name: "sftp".into(),
            storage_type: "SFTP".into(),
            host: "nas.internal".into(),
            port: Some(22),
            base_path: Some("/backups".into()),
            username: Some("backup".into()),
            password: Some(PASSWORD_MASK.into()),
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: Some("PRIVATE_KEY".into()),
            private_key: Some("new-key".into()),
            private_key_passphrase: None,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
        };
        assert!(storage_target_changed(&saved_sftp, &req_sftp_mode));
        assert!(
            resolve_storage_draft_test_secrets(Some((&saved_sftp, &secrets)), &req_sftp_mode)
                .is_err()
        );
    }
}
