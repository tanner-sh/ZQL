use crate::{
    connections::{encrypt_new_secret, resolve_secret_update},
    db::{Store, bool_to_int, clamp_sqlite_limit, clamp_sqlite_offset, int_to_bool, sqlite_err},
    i18n::StoreMsg,
};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use zql_core::i18n::Locale;
use zql_core::{BackupTask, ErrorCode, ZqlError, ZqlResult};

/// 进程异常重启后恢复僵尸任务时写入的统一失败原因（默认简体中文常量，兼容既有引用）。
pub const INTERRUPTED_JOB_RECOVERY_MESSAGE: &str =
    StoreMsg::InterruptedJobRecovery.get(Locale::ZhCn);

/// 返回当前生效语种下的僵尸任务中断恢复原因。
pub fn interrupted_job_recovery_message() -> &'static str {
    StoreMsg::InterruptedJobRecovery.text()
}

/// 异常重启后的僵尸任务恢复统计及关联残留文件路径清单。
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedRecoveryReport {
    pub backup_tasks: usize,
    pub backup_histories: usize,
    pub restore_jobs: usize,
    pub scheduled_query_runs: usize,
    pub sql_file_executions: usize,
    pub sql_command_jobs: usize,
    pub migration_jobs: usize,
    pub migration_items: usize,
    /// 总计恢复的任务/执行记录数（`sql_command_jobs` 与 `sql_file_executions` 共享主记录，不重复累加）。
    pub total_recovered: usize,
    pub residual_file_paths: Vec<String>,
}

impl InterruptedRecoveryReport {
    pub fn has_recovered(&self) -> bool {
        self.total_recovered > 0
    }
}

// ── Storage Profile ──────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StorageProfileRecord {
    pub id: i64,
    pub name: String,
    pub storage_type: String, // SMB | NFS | FTP | SFTP
    pub host: String,
    pub port: Option<i32>,
    pub base_path: Option<String>,
    pub username: Option<String>,
    pub has_password: bool,
    pub smb_share: Option<String>,
    pub smb_domain: Option<String>,
    pub nfs_export_path: Option<String>,
    pub nfs_uid: Option<i32>,
    pub nfs_gid: Option<i32>,
    pub nfs_groups: Option<String>,
    pub ftp_tls_mode: Option<String>,
    pub sftp_auth_mode: Option<String>,
    pub has_private_key: bool,
    pub has_private_key_passphrase: bool,
    pub server_fingerprint: Option<String>,
    pub skip_server_verification: bool,
    pub enabled: bool,
    pub last_test_status: Option<String>,
    pub last_test_message: Option<String>,
    pub last_tested_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct StorageProfileRequest {
    pub name: String,
    #[serde(alias = "type")]
    pub storage_type: String,
    pub host: String,
    pub port: Option<i32>,
    pub base_path: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub smb_share: Option<String>,
    pub smb_domain: Option<String>,
    pub nfs_export_path: Option<String>,
    pub nfs_uid: Option<i32>,
    pub nfs_gid: Option<i32>,
    #[serde(default, deserialize_with = "parse_nfs_groups")]
    pub nfs_groups: Option<String>,
    pub ftp_tls_mode: Option<String>,
    pub sftp_auth_mode: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
    pub server_fingerprint: Option<String>,
    #[serde(default)]
    pub skip_server_verification: bool,
    pub enabled: bool,
}

impl std::fmt::Debug for StorageProfileRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorageProfileRequest")
            .field("name", &self.name)
            .field("storage_type", &self.storage_type)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("base_path", &self.base_path)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("smb_share", &self.smb_share)
            .field("smb_domain", &self.smb_domain)
            .field("nfs_export_path", &self.nfs_export_path)
            .field("nfs_uid", &self.nfs_uid)
            .field("nfs_gid", &self.nfs_gid)
            .field("nfs_groups", &self.nfs_groups)
            .field("ftp_tls_mode", &self.ftp_tls_mode)
            .field("sftp_auth_mode", &self.sftp_auth_mode)
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "private_key_passphrase",
                &self.private_key_passphrase.as_ref().map(|_| "<redacted>"),
            )
            .field("server_fingerprint", &self.server_fingerprint)
            .field("skip_server_verification", &self.skip_server_verification)
            .field("enabled", &self.enabled)
            .finish()
    }
}

fn parse_nfs_groups<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Groups {
        Text(String),
        Ids(Vec<u32>),
    }
    Ok(Option::<Groups>::deserialize(d)?.map(|v| match v {
        Groups::Text(text) => text,
        Groups::Ids(ids) => ids.iter().map(u32::to_string).collect::<Vec<_>>().join(","),
    }))
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct StorageProfileSecrets {
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub private_key_passphrase: Option<String>,
}

impl std::fmt::Debug for StorageProfileSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StorageProfileSecrets")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "private_key_passphrase",
                &self.private_key_passphrase.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

// ── Backup & Restore ─────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct BackupTaskRequest {
    pub name: String,
    pub connection_id: i64,
    pub scope: String,
    pub schema_name: Option<String>,
    pub table_name: Option<String>,
    #[serde(default)]
    pub table_names: Vec<String>,
    #[serde(default)]
    pub backup_method: String,
    pub tool_path: Option<String>,
    pub extra_args: Option<String>,
    pub native_connect_name: Option<String>,
    pub cron: Option<String>,
    pub schedule_zone: Option<String>,
    pub retention_count: Option<i32>,
    pub storage_profile_id: Option<i64>,
    pub remote_path: Option<String>,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupHistoryRecord {
    pub id: i64,
    pub task_id: i64,
    pub connection_id: i64,
    pub status: String,
    pub message: Option<String>,
    pub file_path: Option<String>,
    pub remote_path: Option<String>,
    pub storage_profile_id: Option<i64>,
    pub staging_file_path: Option<String>,
    pub upload_status: Option<String>,
    pub file_size: Option<i64>,
    pub checksum_sha256: Option<String>,
    pub cancel_requested: bool,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RestoreUploadRecord {
    pub id: i64,
    pub original_name: String,
    pub file_path: String,
    pub file_size: i64,
    pub checksum_sha256: String,
    pub file_format: String,
    pub source_db_type: Option<String>,
    pub owner_user_id: Option<i64>,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RestoreJobRecord {
    pub id: i64,
    pub source_kind: String,
    pub source_id: i64,
    pub source_name: String,
    pub source_file_path: String,
    pub source_checksum: Option<String>,
    pub file_format: String,
    pub source_db_type: Option<String>,
    pub target_connection_id: i64,
    pub target_db_type: String,
    pub conflict_mode: String,
    pub namespace_mapping: Option<String>,
    pub status: String,
    pub phase: Option<String>,
    pub progress_current: i64,
    pub progress_total: i64,
    pub message: Option<String>,
    pub cancel_requested: bool,
    pub actor: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
}

// ── Schema Snapshots & Scheduled Queries ─────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotRecord {
    pub id: i64,
    pub connection_id: i64,
    pub schema_name: String,
    pub label: Option<String>,
    pub table_count: i64,
    pub checksum_sha256: String,
    pub content: String,
    pub captured_by: String,
    pub captured_at: String,
    pub last_seen_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotCaptureResult {
    pub snapshot: SchemaSnapshotRecord,
    pub deduplicated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaSnapshotTargetRecord {
    pub id: i64,
    pub connection_id: i64,
    pub schema_name: String,
    pub cron: String,
    pub schedule_zone: String,
    pub enabled: bool,
    pub keep_snapshots: i32,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryConfirmationAnchor {
    pub enabled: bool,
    pub production_confirmed: bool,
    pub confirmed_connection_name: Option<String>,
    pub confirmed_config_fingerprint: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryRecord {
    pub id: i64,
    pub connection_id: i64,
    pub name: String,
    pub sql_text: String,
    pub export_format: String,
    pub cron: String,
    pub schedule_zone: String,
    pub enabled: bool,
    pub production_confirmed: bool,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub last_file: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledQueryRunRecord {
    pub id: i64,
    pub task_id: i64,
    pub connection_id: i64,
    pub task_name: String,
    pub status: String,
    pub message: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub file_name: Option<String>,
    pub file_path: Option<String>,
    pub file_size: Option<i64>,
}

// ── Migration Engine ─────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationArtifactRecord {
    pub id: i64,
    pub name: String,
    pub file_path: String,
    pub storage_profile_id: Option<i64>,
    pub remote_path: Option<String>,
    pub file_size: i64,
    pub checksum: String,
    pub source_db_type: String,
    pub source_version: Option<String>,
    pub source_schema: Option<String>,
    pub format_version: i32,
    pub table_count: i64,
    pub total_rows: i64,
    pub total_bytes: i64,
    pub manifest_json: String,
    pub owner_user_id: Option<i64>,
    pub created_at: String,
    pub expires_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationJobRecord {
    pub id: i64,
    pub mode: String,
    pub source_kind: String,
    pub source_connection_id: Option<i64>,
    pub source_artifact_id: Option<i64>,
    pub source_db_type: String,
    pub source_schema: Option<String>,
    pub target_connection_id: Option<i64>,
    pub target_db_type: String,
    pub target_schema: Option<String>,
    pub output_artifact_id: Option<i64>,
    pub conflict_mode: String,
    pub options_json: String,
    pub assessment_json: Option<String>,
    pub snapshot_token: Option<String>,
    pub status: String,
    pub phase: Option<String>,
    pub total_items: i64,
    pub completed_items: i64,
    pub failed_items: i64,
    pub total_rows: i64,
    pub migrated_rows: i64,
    pub migrated_bytes: i64,
    pub verify_status: Option<String>,
    pub verify_report_json: Option<String>,
    pub actor: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationItemRecord {
    pub id: i64,
    pub job_id: i64,
    pub item_kind: String,
    pub source_name: String,
    pub target_name: String,
    pub table_id: Option<String>,
    pub execution_order: i64,
    pub status: String,
    pub source_rows: i64,
    pub migrated_rows: i64,
    pub migrated_bytes: i64,
    pub total_parts: i64,
    pub completed_parts: i64,
    pub checkpoint_json: Option<String>,
    pub ddl_json: Option<String>,
    pub warnings_json: Option<String>,
    pub verify_status: Option<String>,
    pub verify_detail_json: Option<String>,
    pub error_message: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

impl Store {
    // ── Storage Profiles ─────────────────────────────────────────────────────

    pub fn create_storage_profile(
        &self,
        req: &StorageProfileRequest,
    ) -> ZqlResult<StorageProfileRecord> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request(
                "Storage profile name cannot be empty",
            ));
        }
        let now = Utc::now().to_rfc3339();
        let enc_pw = encrypt_new_secret(self.crypto(), req.password.as_deref())?;
        let enc_pk = encrypt_new_secret(self.crypto(), req.private_key.as_deref())?;
        let enc_pp = encrypt_new_secret(self.crypto(), req.private_key_passphrase.as_deref())?;
        let id = {
            let conn = self.lock_conn()?;
            conn.execute(
                "INSERT INTO storage_profile (
                    name, type, host, port, base_path, username, encrypted_password,
                    smb_share, smb_domain, nfs_export_path, nfs_uid, nfs_gid, nfs_groups,
                    ftp_tls_mode, sftp_auth_mode, encrypted_private_key, encrypted_private_key_passphrase,
                    server_fingerprint, skip_server_verification, enabled, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?21)",
                params![
                    name,
                    req.storage_type.trim().to_ascii_uppercase(),
                    req.host.trim(),
                    req.port,
                    req.base_path.as_deref(),
                    req.username.as_deref(),
                    enc_pw,
                    req.smb_share.as_deref(),
                    req.smb_domain.as_deref(),
                    req.nfs_export_path.as_deref(),
                    req.nfs_uid,
                    req.nfs_gid,
                    req.nfs_groups.as_deref(),
                    req.ftp_tls_mode.as_deref(),
                    req.sftp_auth_mode.as_deref(),
                    enc_pk,
                    enc_pp,
                    req.server_fingerprint.as_deref(),
                    bool_to_int(req.skip_server_verification),
                    bool_to_int(req.enabled),
                    &now,
                ],
            )
            .map_err(map_unique_storage_profile_err)?;
            conn.last_insert_rowid()
        };
        self.get_storage_profile(id)
    }

    pub fn update_storage_profile(
        &self,
        id: i64,
        req: &StorageProfileRequest,
    ) -> ZqlResult<StorageProfileRecord> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request(
                "Storage profile name cannot be empty",
            ));
        }
        let req_type = req.storage_type.trim().to_ascii_uppercase();
        let now = Utc::now().to_rfc3339();

        // Single-transaction atomic read-existing-secrets -> merge/encrypt -> UPDATE -> read-back
        // prevents concurrent metadata updates and credential rotations from overwriting each other.
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let existing: (String, Option<String>, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT type, encrypted_password, encrypted_private_key, encrypted_private_key_passphrase
                 FROM storage_profile WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Storage profile {id} not found"))
            })?;
        if !req_type.is_empty() && req_type != existing.0 {
            return Err(ZqlError::conflict(
                ErrorCode::StorageProfileTypeImmutable,
                "Storage profile type cannot be changed after creation",
            ));
        }
        let enc_pw = resolve_secret_update(self.crypto(), req.password.as_deref(), existing.1)?;
        let enc_pk = resolve_secret_update(self.crypto(), req.private_key.as_deref(), existing.2)?;
        let enc_pp = resolve_secret_update(
            self.crypto(),
            req.private_key_passphrase.as_deref(),
            existing.3,
        )?;
        tx.execute(
            "UPDATE storage_profile SET
                name = ?1, host = ?2, port = ?3, base_path = ?4, username = ?5,
                encrypted_password = ?6, smb_share = ?7, smb_domain = ?8, nfs_export_path = ?9,
                nfs_uid = ?10, nfs_gid = ?11, nfs_groups = ?12, ftp_tls_mode = ?13,
                sftp_auth_mode = ?14, encrypted_private_key = ?15,
                encrypted_private_key_passphrase = ?16, server_fingerprint = ?17,
                skip_server_verification = ?18, enabled = ?19, updated_at = ?20
             WHERE id = ?21",
            params![
                name,
                req.host.trim(),
                req.port,
                req.base_path.as_deref(),
                req.username.as_deref(),
                enc_pw,
                req.smb_share.as_deref(),
                req.smb_domain.as_deref(),
                req.nfs_export_path.as_deref(),
                req.nfs_uid,
                req.nfs_gid,
                req.nfs_groups.as_deref(),
                req.ftp_tls_mode.as_deref(),
                req.sftp_auth_mode.as_deref(),
                enc_pk,
                enc_pp,
                req.server_fingerprint.as_deref(),
                bool_to_int(req.skip_server_verification),
                bool_to_int(req.enabled),
                &now,
                id,
            ],
        )
        .map_err(map_unique_storage_profile_err)?;
        let updated = tx
            .query_row(
                "SELECT id, name, type, host, port, base_path, username, encrypted_password,
                        smb_share, smb_domain, nfs_export_path, nfs_uid, nfs_gid, nfs_groups,
                        ftp_tls_mode, sftp_auth_mode, encrypted_private_key, encrypted_private_key_passphrase,
                        server_fingerprint, skip_server_verification, enabled,
                        last_test_status, last_test_message, last_tested_at, created_at, updated_at
                 FROM storage_profile WHERE id = ?1",
                params![id],
                map_storage_profile_row,
            )
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)?;
        Ok(updated)
    }

    /// Persist the outcome of testing a storage profile (`last_test_status`, `last_test_message`, `last_tested_at`).
    pub fn record_storage_profile_test(
        &self,
        id: i64,
        status: &str,
        message: Option<&str>,
    ) -> ZqlResult<StorageProfileRecord> {
        let now = Utc::now().to_rfc3339();
        let affected = self
            .lock_conn()?
            .execute(
                "UPDATE storage_profile
                 SET last_test_status = ?1, last_test_message = ?2, last_tested_at = ?3, updated_at = ?3
                 WHERE id = ?4",
                params![status.trim(), message, &now, id],
            )
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Storage profile {id} not found"),
            ));
        }
        self.get_storage_profile(id)
    }

    pub fn get_storage_profile(&self, id: i64) -> ZqlResult<StorageProfileRecord> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT id, name, type, host, port, base_path, username, encrypted_password,
                    smb_share, smb_domain, nfs_export_path, nfs_uid, nfs_gid, nfs_groups,
                    ftp_tls_mode, sftp_auth_mode, encrypted_private_key, encrypted_private_key_passphrase,
                    server_fingerprint, skip_server_verification, enabled,
                    last_test_status, last_test_message, last_tested_at, created_at, updated_at
             FROM storage_profile WHERE id = ?1",
            params![id],
            map_storage_profile_row,
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| {
            ZqlError::not_found(ErrorCode::NotFound, format!("Storage profile {id} not found"))
        })
    }

    pub fn list_storage_profiles(&self) -> ZqlResult<Vec<StorageProfileRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, type, host, port, base_path, username, encrypted_password,
                        smb_share, smb_domain, nfs_export_path, nfs_uid, nfs_gid, nfs_groups,
                        ftp_tls_mode, sftp_auth_mode, encrypted_private_key, encrypted_private_key_passphrase,
                        server_fingerprint, skip_server_verification, enabled,
                        last_test_status, last_test_message, last_tested_at, created_at, updated_at
                 FROM storage_profile ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], map_storage_profile_row)
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn get_storage_profile_secrets(&self, id: i64) -> ZqlResult<StorageProfileSecrets> {
        let conn = self.lock_read_conn()?;
        let row: Option<(Option<String>, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT encrypted_password, encrypted_private_key, encrypted_private_key_passphrase
                 FROM storage_profile WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(sqlite_err)?;
        let (pw, pk, pp) = row.ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Storage profile {id} not found"),
            )
        })?;
        Ok(StorageProfileSecrets {
            password: self.crypto().decrypt_opt(pw.as_deref())?,
            private_key: self.crypto().decrypt_opt(pk.as_deref())?,
            private_key_passphrase: self.crypto().decrypt_opt(pp.as_deref())?,
        })
    }

    pub fn delete_storage_profile(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let in_use: i64 = conn
            .query_row(
                "SELECT COUNT(1) FROM backup_task WHERE storage_profile_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(sqlite_err)?;
        if in_use > 0 {
            return Err(ZqlError::conflict(
                ErrorCode::StorageProfileInUse,
                format!("Storage profile {id} is referenced by {in_use} backup task(s)"),
            ));
        }
        conn.execute("DELETE FROM storage_profile WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        Ok(())
    }

    // ── Backup Tasks & History ───────────────────────────────────────────────

    pub fn create_backup_task(&self, req: &BackupTaskRequest) -> ZqlResult<BackupTask> {
        self.save_backup_task(None, req)
    }

    pub fn update_backup_task(&self, id: i64, req: &BackupTaskRequest) -> ZqlResult<BackupTask> {
        self.save_backup_task(Some(id), req)
    }

    pub fn save_backup_task(
        &self,
        existing: Option<i64>,
        req: &BackupTaskRequest,
    ) -> ZqlResult<BackupTask> {
        if req.name.trim().is_empty() {
            return Err(ZqlError::bad_request("Backup task name cannot be empty"));
        }
        let now = Utc::now().to_rfc3339();
        let id = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let sql = if existing.is_some() {
                "UPDATE backup_task SET name=?1, scope=?3, schema_name=?4, table_name=?5,
                    backup_method=?6, tool_path=?7, extra_args=?8, native_connect_name=?9,
                    cron=?10, schedule_zone=?11, retention_count=?12, storage_profile_id=?13,
                    remote_path=?14, enabled=?15 WHERE id=?16 AND connection_id=?2"
            } else {
                "INSERT INTO backup_task (
                    name, connection_id, scope, schema_name, table_name, backup_method,
                    tool_path, extra_args, native_connect_name, cron, schedule_zone,
                    retention_count, storage_profile_id, remote_path, enabled, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)"
            };
            let final_arg = existing.map_or_else(
                || rusqlite::types::Value::Text(now),
                rusqlite::types::Value::Integer,
            );
            let changed = tx
                .execute(
                    sql,
                    params![
                        req.name.trim(),
                        req.connection_id,
                        req.scope.trim().to_ascii_uppercase(),
                        req.schema_name.as_deref(),
                        req.table_name.as_deref(),
                        req.backup_method.trim().to_ascii_uppercase(),
                        req.tool_path.as_deref(),
                        req.extra_args.as_deref(),
                        req.native_connect_name.as_deref(),
                        req.cron.as_deref(),
                        req.schedule_zone.as_deref().unwrap_or("UTC"),
                        req.retention_count.unwrap_or(10),
                        req.storage_profile_id,
                        req.remote_path.as_deref(),
                        bool_to_int(req.enabled),
                        final_arg,
                    ],
                )
                .map_err(sqlite_err)?;
            if changed != 1 {
                return Err(ZqlError::bad_request(
                    StoreMsg::TaskNotFoundOrConnectionChanged.text(),
                ));
            }
            let task_id = existing.unwrap_or_else(|| tx.last_insert_rowid());
            if existing.is_some() {
                tx.execute("DELETE FROM backup_task_table WHERE task_id=?1", [task_id])
                    .map_err(sqlite_err)?;
            }
            for (idx, tbl) in req.table_names.iter().enumerate() {
                tx.execute(
                    "INSERT INTO backup_task_table (task_id, target_order, table_name) VALUES (?1, ?2, ?3)",
                    params![task_id, idx as i64, tbl],
                )
                .map_err(sqlite_err)?;
            }
            tx.commit().map_err(sqlite_err)?;
            task_id
        };
        self.bump_schedule_revision();
        self.get_backup_task(id)
    }

    pub fn get_backup_task(&self, id: i64) -> ZqlResult<BackupTask> {
        let conn = self.lock_read_conn()?;
        let mut task = conn
            .query_row(
                "SELECT id, name, connection_id, scope, schema_name, table_name, backup_method,
                        tool_path, extra_args, native_connect_name, cron, schedule_zone,
                        retention_count, storage_profile_id, remote_path, enabled,
                        last_status, last_message, last_file_path, last_file_size, last_run_at,
                        created_at, retention_days
                 FROM backup_task WHERE id = ?1",
                params![id],
                map_backup_task_row,
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Backup task {id} not found"))
            })?;
        task.table_names = load_backup_task_tables(&conn, id)?;
        Ok(task)
    }

    pub fn list_backup_tasks(&self, connection_id: Option<i64>) -> ZqlResult<Vec<BackupTask>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, connection_id, scope, schema_name, table_name, backup_method,
                        tool_path, extra_args, native_connect_name, cron, schedule_zone,
                        retention_count, storage_profile_id, remote_path, enabled,
                        last_status, last_message, last_file_path, last_file_size, last_run_at,
                        created_at, retention_days
                 FROM backup_task
                 WHERE (?1 IS NULL OR connection_id = ?1)
                 ORDER BY id DESC",
            )
            .map_err(sqlite_err)?;
        let mut tasks = stmt
            .query_map(params![connection_id], map_backup_task_row)
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;
        for t in &mut tasks {
            t.table_names = load_backup_task_tables(&conn, t.id)?;
        }
        Ok(tasks)
    }

    pub fn set_backup_task_retention_days(
        &self,
        task_id: i64,
        retention_days: Option<i32>,
    ) -> ZqlResult<BackupTask> {
        if let Some(days) = retention_days
            && days <= 0
        {
            return Err(ZqlError::bad_request(
                "Backup retention days must be a positive integer",
            ));
        }
        let changed = self
            .lock_conn()?
            .execute(
                "UPDATE backup_task SET retention_days = ?1 WHERE id = ?2",
                params![retention_days, task_id],
            )
            .map_err(sqlite_err)?;
        if changed != 1 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Backup task {task_id} not found"),
            ));
        }
        self.bump_schedule_revision();
        self.get_backup_task(task_id)
    }

    pub fn set_backup_enabled(&self, id: i64, enabled: bool) -> ZqlResult<BackupTask> {
        self.lock_conn()?
            .execute(
                "UPDATE backup_task SET enabled=?1 WHERE id=?2",
                params![enabled, id],
            )
            .map_err(sqlite_err)?;
        self.bump_schedule_revision();
        self.get_backup_task(id)
    }

    pub fn backup_uploaded(&self, id: i64, remote: &str) -> ZqlResult<BackupHistoryRecord> {
        self.lock_conn()?
            .execute(
                "UPDATE backup_history SET remote_path=?1, file_path=NULL, staging_file_path=NULL,
             upload_status='UPLOADED', message=?3 WHERE id=?2 AND upload_status='FAILED'",
                params![remote, id, StoreMsg::RemoteUploadCompleted.text()],
            )
            .map_err(sqlite_err)?;
        self.get_backup_history(id)
    }

    pub fn delete_backup_history(&self, task: i64, history: i64) -> ZqlResult<()> {
        self.lock_conn()?
            .execute(
                "DELETE FROM backup_history WHERE id=?1 AND task_id=?2 AND status<>'RUNNING'",
                params![history, task],
            )
            .map_err(sqlite_err)?;
        Ok(())
    }

    pub fn delete_backup_task(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM backup_task WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        self.bump_schedule_revision();
        Ok(())
    }

    pub fn insert_backup_history(
        &self,
        rec: &BackupHistoryRecord,
    ) -> ZqlResult<BackupHistoryRecord> {
        let started_at = if rec.started_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.started_at.clone()
        };
        let mut guard = self.lock_conn()?;
        let conn = guard.transaction().map_err(sqlite_err)?;
        let id = if rec.id > 0 {
            let updated = conn
                .execute(
                    "UPDATE backup_history SET status=?1, message=?2, file_path=?3, remote_path=?4,
                 staging_file_path=?5, upload_status=?6, file_size=?7, checksum_sha256=?8,
                 cancel_requested=MAX(cancel_requested, ?9), finished_at=?10
                 WHERE id=?11 AND task_id=?12 AND connection_id=?13 AND status='RUNNING'",
                    params![
                        rec.status,
                        rec.message,
                        rec.file_path,
                        rec.remote_path,
                        rec.staging_file_path,
                        rec.upload_status,
                        rec.file_size,
                        rec.checksum_sha256,
                        bool_to_int(rec.cancel_requested),
                        rec.finished_at,
                        rec.id,
                        rec.task_id,
                        rec.connection_id
                    ],
                )
                .map_err(sqlite_err)?;
            if updated != 1 {
                return Err(ZqlError::bad_request(
                    StoreMsg::NoRunningBackupRecord.text(),
                ));
            }
            rec.id
        } else {
            conn.execute(
                "INSERT INTO backup_history (
                    task_id, connection_id, status, message, file_path, remote_path,
                    storage_profile_id, staging_file_path, upload_status, file_size,
                    checksum_sha256, cancel_requested, started_at, finished_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    rec.task_id,
                    rec.connection_id,
                    &rec.status,
                    rec.message.as_deref(),
                    rec.file_path.as_deref(),
                    rec.remote_path.as_deref(),
                    rec.storage_profile_id,
                    rec.staging_file_path.as_deref(),
                    rec.upload_status.as_deref(),
                    rec.file_size,
                    rec.checksum_sha256.as_deref(),
                    bool_to_int(rec.cancel_requested),
                    &started_at,
                    rec.finished_at.as_deref(),
                ],
            )
            .map_err(sqlite_err)?;
            conn.last_insert_rowid()
        };
        let mut out = rec.clone();
        out.id = id;
        conn.execute(
            "UPDATE backup_task SET last_run_at = ?1, last_status = ?2, last_message = ?3,
                    last_file_path = CASE WHEN ?2 = 'SUCCESS' THEN ?4 ELSE last_file_path END,
                    last_file_size = CASE WHEN ?2 = 'SUCCESS' THEN ?5 ELSE last_file_size END
             WHERE id = ?6 AND connection_id = ?7",
            params![
                started_at,
                rec.status,
                rec.message,
                rec.file_path,
                rec.file_size,
                rec.task_id,
                rec.connection_id
            ],
        )
        .map_err(sqlite_err)?;
        conn.commit().map_err(sqlite_err)?;
        out.started_at = started_at;
        Ok(out)
    }

    pub fn list_backup_history(
        &self,
        task_id: Option<i64>,
        limit: usize,
    ) -> ZqlResult<Vec<BackupHistoryRecord>> {
        self.backup_history_rows(task_id, None, None, limit, 0)
    }

    /// Keyset-paginated backup history query ordered newest-first (`id DESC`), scanning older rows
    /// (`id < before_id`) stably even when entries are deleted between batches.
    pub fn list_backup_history_before_id(
        &self,
        task_id: i64,
        before_id: Option<i64>,
        limit: usize,
    ) -> ZqlResult<Vec<BackupHistoryRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, connection_id, status, message, file_path, remote_path,
                        storage_profile_id, staging_file_path, upload_status, file_size,
                        checksum_sha256, cancel_requested, started_at, finished_at
                 FROM backup_history
                 WHERE task_id = ?1 AND (?2 IS NULL OR id < ?2)
                 ORDER BY id DESC
                 LIMIT ?3",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![task_id, before_id, clamp_sqlite_limit(limit, 10_001)],
                |r| {
                    Ok(BackupHistoryRecord {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        connection_id: r.get(2)?,
                        status: r.get(3)?,
                        message: r.get(4)?,
                        file_path: r.get(5)?,
                        remote_path: r.get(6)?,
                        storage_profile_id: r.get(7)?,
                        staging_file_path: r.get(8)?,
                        upload_status: r.get(9)?,
                        file_size: r.get(10)?,
                        checksum_sha256: r.get(11)?,
                        cancel_requested: int_to_bool(r.get(12)?),
                        started_at: r.get(13)?,
                        finished_at: r.get(14)?,
                    })
                },
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn get_backup_history(&self, id: i64) -> ZqlResult<BackupHistoryRecord> {
        self.backup_history_rows(None, Some(id), None, 1, 0)?
            .pop()
            .ok_or_else(|| ZqlError::bad_request(StoreMsg::BackupHistoryNotFound.text()))
    }

    /// Persist `cancel_requested = 1` on a running/queued backup history record immediately when
    /// cancellation is requested (before the worker reaches its terminal write).
    pub fn request_backup_history_cancel(&self, history_id: i64) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE backup_history SET cancel_requested = 1
                 WHERE id = ?1 AND UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![history_id],
            )
            .map_err(sqlite_err)?;
        Ok(affected > 0)
    }

    /// Persist `cancel_requested = 1` on any active (`RUNNING` / `QUEUED`) backup history records
    /// for `task_id`, returning the count of updated rows.
    pub fn request_backup_task_cancel(&self, task_id: i64) -> ZqlResult<usize> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE backup_history SET cancel_requested = 1
             WHERE task_id = ?1 AND UPPER(status) IN ('RUNNING', 'QUEUED')",
            params![task_id],
        )
        .map_err(sqlite_err)
    }

    pub fn backup_history_rows(
        &self,
        task_id: Option<i64>,
        id: Option<i64>,
        connection: Option<i64>,
        limit: usize,
        offset: usize,
    ) -> ZqlResult<Vec<BackupHistoryRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, connection_id, status, message, file_path, remote_path,
                        storage_profile_id, staging_file_path, upload_status, file_size,
                        checksum_sha256, cancel_requested, started_at, finished_at
                 FROM backup_history
                 WHERE (?1 IS NULL OR task_id = ?1) AND (?3 IS NULL OR id = ?3) AND (?4 IS NULL OR connection_id = ?4)
                 ORDER BY id DESC LIMIT ?2 OFFSET ?5",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![
                    task_id,
                    clamp_sqlite_limit(limit, 10_001),
                    id,
                    connection,
                    clamp_sqlite_offset(offset)
                ],
                |r| {
                    Ok(BackupHistoryRecord {
                        id: r.get(0)?,
                        task_id: r.get(1)?,
                        connection_id: r.get(2)?,
                        status: r.get(3)?,
                        message: r.get(4)?,
                        file_path: r.get(5)?,
                        remote_path: r.get(6)?,
                        storage_profile_id: r.get(7)?,
                        staging_file_path: r.get(8)?,
                        upload_status: r.get(9)?,
                        file_size: r.get(10)?,
                        checksum_sha256: r.get(11)?,
                        cancel_requested: int_to_bool(r.get(12)?),
                        started_at: r.get(13)?,
                        finished_at: r.get(14)?,
                    })
                },
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    // ── Restore Uploads & Jobs ───────────────────────────────────────────────

    pub fn insert_restore_upload(
        &self,
        rec: &RestoreUploadRecord,
    ) -> ZqlResult<RestoreUploadRecord> {
        let now = if rec.created_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.created_at.clone()
        };
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO restore_upload (original_name, file_path, file_size, checksum_sha256, file_format, source_db_type, owner_user_id, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                &rec.original_name,
                &rec.file_path,
                rec.file_size,
                &rec.checksum_sha256,
                &rec.file_format,
                rec.source_db_type.as_deref(),
                rec.owner_user_id,
                &now,
                &rec.expires_at,
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        out.created_at = now;
        Ok(out)
    }

    pub fn get_restore_upload(&self, id: i64) -> ZqlResult<RestoreUploadRecord> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT id, original_name, file_path, file_size, checksum_sha256, file_format,
                    source_db_type, owner_user_id, created_at, expires_at
             FROM restore_upload WHERE id = ?1",
            params![id],
            map_restore_upload_row,
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Restore upload {id} not found"),
            )
        })
    }

    pub fn insert_restore_job(&self, rec: &RestoreJobRecord) -> ZqlResult<RestoreJobRecord> {
        let now = if rec.created_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.created_at.clone()
        };
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO restore_job (
                source_kind, source_id, source_name, source_file_path, source_checksum,
                file_format, source_db_type, target_connection_id, target_db_type,
                conflict_mode, namespace_mapping, status, phase, progress_current,
                progress_total, message, cancel_requested, actor, started_at, finished_at, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
            params![
                &rec.source_kind,
                rec.source_id,
                &rec.source_name,
                &rec.source_file_path,
                rec.source_checksum.as_deref(),
                &rec.file_format,
                rec.source_db_type.as_deref(),
                rec.target_connection_id,
                &rec.target_db_type,
                &rec.conflict_mode,
                rec.namespace_mapping.as_deref(),
                &rec.status,
                rec.phase.as_deref(),
                rec.progress_current,
                rec.progress_total,
                rec.message.as_deref(),
                bool_to_int(rec.cancel_requested),
                &rec.actor,
                rec.started_at.as_deref(),
                rec.finished_at.as_deref(),
                &now,
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        out.created_at = now;
        Ok(out)
    }

    pub fn update_restore_progress(&self, id: i64, current: i64, total: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE restore_job SET progress_current=?2, progress_total=?3
             WHERE id=?1 AND UPPER(status) IN ('RUNNING', 'CANCELLING')",
            params![id, current, total],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    /// Update the `phase` of an active restore job (`RUNNING` / `CANCELLING`), returning `true` if updated.
    pub fn update_restore_phase(&self, id: i64, phase: &str) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE restore_job SET phase = ?2
                 WHERE id = ?1 AND UPPER(status) IN ('RUNNING', 'CANCELLING')",
                params![id, phase.trim()],
            )
            .map_err(sqlite_err)?;
        Ok(affected == 1)
    }

    /// Atomically transition a running restore job into the `COMMITTING` phase only if no
    /// cancellation has been persisted (`cancel_requested = 0`). Returns `false` if cancellation
    /// won the race so the caller must roll back instead of committing.
    pub fn mark_restore_job_committing(&self, id: i64) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE restore_job SET phase = 'COMMITTING'
                 WHERE id = ?1 AND UPPER(status) = 'RUNNING' AND cancel_requested = 0",
                params![id],
            )
            .map_err(sqlite_err)?;
        Ok(affected == 1)
    }

    /// Persist a cancellation request on a restore job:
    /// - `QUEUED` -> immediately finalized as `CANCELLED` with `finished_at`;
    /// - `RUNNING` outside `COMMITTING` -> transitions to `status = 'CANCELLING', phase = 'CANCELLING'`;
    /// - `RUNNING` inside `COMMITTING` -> records `cancel_requested = 1` without overriding `COMMITTING`
    ///   so the commit result determines `SUCCESS` vs `UNKNOWN`.
    pub fn request_restore_job_cancel(&self, id: i64) -> ZqlResult<RestoreJobRecord> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM restore_job WHERE id = ?1)",
                params![id],
                |r| r.get::<_, i64>(0),
            )
            .map_err(sqlite_err)?
            != 0;
        if !exists {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Restore job {id} not found"),
            ));
        }
        tx.execute(
            "UPDATE restore_job
             SET cancel_requested = 1,
                 phase = CASE
                     WHEN UPPER(status) = 'QUEUED' THEN 'CANCELLED'
                     WHEN UPPER(COALESCE(phase, '')) = 'COMMITTING' THEN phase
                     ELSE 'CANCELLING'
                 END,
                 finished_at = CASE
                     WHEN UPPER(status) = 'QUEUED' THEN COALESCE(finished_at, ?2)
                     ELSE finished_at
                 END,
                 status = CASE
                     WHEN UPPER(status) = 'QUEUED' THEN 'CANCELLED'
                     WHEN UPPER(status) = 'RUNNING' AND UPPER(COALESCE(phase, '')) != 'COMMITTING' THEN 'CANCELLING'
                     ELSE status
                 END
             WHERE id = ?1 AND UPPER(status) IN ('RUNNING', 'QUEUED', 'CANCELLING')",
            params![id, &now],
        )
        .map_err(sqlite_err)?;
        let rec = tx
            .query_row(
                "SELECT id, source_kind, source_id, source_name, source_file_path, source_checksum,
                        file_format, source_db_type, target_connection_id, target_db_type,
                        conflict_mode, namespace_mapping, status, phase, progress_current,
                        progress_total, message, cancel_requested, actor, started_at, finished_at, created_at
                 FROM restore_job WHERE id = ?1",
                params![id],
                map_restore_job_row,
            )
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)?;
        Ok(rec)
    }

    pub fn finish_restore_job(&self, job: &RestoreJobRecord) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE restore_job
                 SET status = ?1,
                     phase = COALESCE(?8, 'FINISHED'),
                     progress_current = ?2,
                     progress_total = ?3,
                     message = ?4,
                     cancel_requested = MAX(cancel_requested, ?5),
                     finished_at = ?6
                 WHERE id = ?7 AND UPPER(status) IN ('RUNNING', 'CANCELLING', 'QUEUED')",
                params![
                    &job.status,
                    job.progress_current,
                    job.progress_total,
                    job.message.as_deref(),
                    bool_to_int(job.cancel_requested),
                    job.finished_at.as_deref(),
                    job.id,
                    job.phase.as_deref(),
                ],
            )
            .map_err(sqlite_err)?;
        if changed != 1 {
            return Err(ZqlError::conflict(
                ErrorCode::RestoreAlreadyRunning,
                StoreMsg::RestoreJobStatusChanged.text(),
            ));
        }
        Ok(())
    }

    pub fn get_restore_job(&self, id: i64) -> ZqlResult<RestoreJobRecord> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT id, source_kind, source_id, source_name, source_file_path, source_checksum,
                    file_format, source_db_type, target_connection_id, target_db_type,
                    conflict_mode, namespace_mapping, status, phase, progress_current,
                    progress_total, message, cancel_requested, actor, started_at, finished_at, created_at
             FROM restore_job WHERE id = ?1",
            params![id],
            map_restore_job_row,
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| ZqlError::not_found(ErrorCode::NotFound, format!("Restore job {id} not found")))
    }

    pub fn list_restore_jobs(&self, limit: usize) -> ZqlResult<Vec<RestoreJobRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, source_kind, source_id, source_name, source_file_path, source_checksum,
                        file_format, source_db_type, target_connection_id, target_db_type,
                        conflict_mode, namespace_mapping, status, phase, progress_current,
                        progress_total, message, cancel_requested, actor, started_at, finished_at, created_at
                 FROM restore_job ORDER BY id DESC LIMIT ?1",
            )
            .map_err(sqlite_err)?;
        stmt.query_map(params![limit.clamp(1, 1_000) as i64], map_restore_job_row)
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)
    }

    // ── Schema Snapshots (with Deduplication) & Targets ──────────────────────

    /// Capture a schema snapshot. If the latest snapshot for `(connection_id, schema_name)` has
    /// the exact same `checksum_sha256`, advances `last_seen_at` in place and returns `deduplicated = true`.
    #[allow(clippy::too_many_arguments)]
    pub fn capture_schema_snapshot(
        &self,
        connection_id: i64,
        schema_name: &str,
        label: Option<&str>,
        table_count: i64,
        checksum_sha256: &str,
        content: &str,
        captured_by: &str,
    ) -> ZqlResult<SchemaSnapshotCaptureResult> {
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        let latest: Option<(i64, String)> = tx
            .query_row(
                "SELECT id, checksum_sha256 FROM schema_snapshot
                 WHERE connection_id = ?1 AND schema_name = ?2
                 ORDER BY id DESC LIMIT 1",
                params![connection_id, schema_name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sqlite_err)?;

        if let Some((existing_id, existing_checksum)) = latest
            && existing_checksum == checksum_sha256
        {
            tx.execute(
                "UPDATE schema_snapshot SET last_seen_at = ?1, label = COALESCE(?2, label) WHERE id = ?3",
                params![&now, label, existing_id],
            )
            .map_err(sqlite_err)?;
            let snapshot = tx
                .query_row(
                    "SELECT id, connection_id, schema_name, label, table_count, checksum_sha256, content, captured_by, captured_at, last_seen_at
                     FROM schema_snapshot WHERE id = ?1",
                    params![existing_id],
                    map_snapshot_row,
                )
                .map_err(sqlite_err)?;
            tx.commit().map_err(sqlite_err)?;
            return Ok(SchemaSnapshotCaptureResult {
                snapshot,
                deduplicated: true,
            });
        }

        tx.execute(
            "INSERT INTO schema_snapshot (connection_id, schema_name, label, table_count, checksum_sha256, content, captured_by, captured_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                connection_id,
                schema_name,
                label,
                table_count,
                checksum_sha256,
                content,
                captured_by,
                &now
            ],
        )
        .map_err(sqlite_err)?;
        let id = tx.last_insert_rowid();
        let snapshot = tx
            .query_row(
                "SELECT id, connection_id, schema_name, label, table_count, checksum_sha256, content, captured_by, captured_at, last_seen_at
                 FROM schema_snapshot WHERE id = ?1",
                params![id],
                map_snapshot_row,
            )
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)?;
        Ok(SchemaSnapshotCaptureResult {
            snapshot,
            deduplicated: false,
        })
    }

    pub fn list_schema_snapshots(
        &self,
        connection_id: i64,
        schema_name: Option<&str>,
        limit: usize,
    ) -> ZqlResult<Vec<SchemaSnapshotRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, schema_name, label, table_count, checksum_sha256, content, captured_by, captured_at, last_seen_at
                 FROM schema_snapshot
                 WHERE connection_id = ?1 AND (?2 IS NULL OR schema_name = ?2)
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![
                    connection_id,
                    schema_name,
                    clamp_sqlite_limit(limit, 10_001)
                ],
                map_snapshot_row,
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn get_schema_snapshot(&self, id: i64) -> ZqlResult<SchemaSnapshotRecord> {
        self.lock_read_conn()?.query_row(
            "SELECT id, connection_id, schema_name, label, table_count, checksum_sha256, content,
             captured_by, captured_at, last_seen_at FROM schema_snapshot WHERE id=?1",
            [id], map_snapshot_row,
        ).optional().map_err(sqlite_err)?
            .ok_or_else(|| ZqlError::not_found(ErrorCode::SchemaSnapshotNotFound, StoreMsg::SnapshotNotFound.text()))
    }

    /// 按时间保留最新 `keep_count` 条结构快照，删除该连接与 schema 下多余的旧快照，返回删除条数。
    pub fn prune_schema_snapshots(
        &self,
        connection_id: i64,
        schema_name: &str,
        keep_count: usize,
    ) -> ZqlResult<usize> {
        let conn = self.lock_conn()?;
        if keep_count == 0 {
            return conn
                .execute(
                    "DELETE FROM schema_snapshot WHERE connection_id = ?1 AND schema_name = ?2",
                    params![connection_id, schema_name],
                )
                .map_err(sqlite_err);
        }
        conn.execute(
            "DELETE FROM schema_snapshot
             WHERE connection_id = ?1
               AND schema_name = ?2
               AND id NOT IN (
                   SELECT id FROM schema_snapshot
                   WHERE connection_id = ?1 AND schema_name = ?2
                   ORDER BY captured_at DESC, id DESC
                   LIMIT ?3
               )",
            params![
                connection_id,
                schema_name,
                keep_count.min(i64::MAX as usize) as i64
            ],
        )
        .map_err(sqlite_err)
    }

    pub fn delete_schema_snapshot(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute("DELETE FROM schema_snapshot WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::SchemaSnapshotNotFound,
                StoreMsg::SnapshotNotFound.text(),
            ));
        }
        Ok(())
    }

    pub fn get_schema_snapshot_target(&self, id: i64) -> ZqlResult<SchemaSnapshotTargetRecord> {
        self.lock_read_conn()?
            .query_row(
                "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                        last_run_at, last_status, last_message, created_at, updated_at
                 FROM schema_snapshot_target WHERE id = ?1",
                params![id],
                map_snapshot_target,
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::SchemaSnapshotTargetNotFound,
                    StoreMsg::SnapshotScheduleNotFound.text(),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_schema_snapshot_target(
        &self,
        id: i64,
        connection_id: i64,
        schema_name: &str,
        cron: &str,
        schedule_zone: &str,
        enabled: bool,
        keep_snapshots: i32,
    ) -> ZqlResult<SchemaSnapshotTargetRecord> {
        let now = Utc::now().to_rfc3339();
        let affected = self
            .lock_conn()?
            .execute(
                "UPDATE schema_snapshot_target
                 SET schema_name = ?1, cron = ?2, schedule_zone = ?3,
                     enabled = ?4, keep_snapshots = ?5, updated_at = ?6
                 WHERE id = ?7 AND connection_id = ?8",
                params![
                    schema_name.trim(),
                    cron.trim(),
                    schedule_zone.trim(),
                    bool_to_int(enabled),
                    keep_snapshots.max(1),
                    &now,
                    id,
                    connection_id
                ],
            )
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::SchemaSnapshotTargetNotFound,
                StoreMsg::SnapshotScheduleNotFound.text(),
            ));
        }
        self.bump_schedule_revision();
        self.get_schema_snapshot_target(id)
    }

    pub fn record_schema_snapshot_target_run(
        &self,
        id: i64,
        status: &str,
        message: Option<&str>,
    ) -> ZqlResult<SchemaSnapshotTargetRecord> {
        let now = Utc::now().to_rfc3339();
        let affected = self
            .lock_conn()?
            .execute(
                "UPDATE schema_snapshot_target
                 SET last_run_at = ?1, last_status = ?2, last_message = ?3, updated_at = ?1
                 WHERE id = ?4",
                params![&now, status, message, id],
            )
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::SchemaSnapshotTargetNotFound,
                StoreMsg::SnapshotScheduleNotFound.text(),
            ));
        }
        self.bump_schedule_revision();
        self.get_schema_snapshot_target(id)
    }

    pub fn snapshot_targets(
        &self,
        connection_id: i64,
    ) -> ZqlResult<Vec<SchemaSnapshotTargetRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
             last_run_at, last_status, last_message, created_at, updated_at
             FROM schema_snapshot_target WHERE connection_id=?1 ORDER BY id DESC"
        ).map_err(sqlite_err)?;
        stmt.query_map([connection_id], map_snapshot_target)
            .map_err(sqlite_err)?
            .collect::<Result<_, _>>()
            .map_err(sqlite_err)
    }

    /// Return all enabled schema snapshot targets across all connections in a single SQL query
    /// (eliminating periodic scheduler N+1 queries over `list_connections()`).
    pub fn list_enabled_snapshot_targets(&self) -> ZqlResult<Vec<SchemaSnapshotTargetRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                        last_run_at, last_status, last_message, created_at, updated_at
                 FROM schema_snapshot_target
                 WHERE enabled = 1
                 ORDER BY id DESC",
            )
            .map_err(sqlite_err)?;
        stmt.query_map([], map_snapshot_target)
            .map_err(sqlite_err)?
            .collect::<Result<_, _>>()
            .map_err(sqlite_err)
    }

    pub fn snapshot_target_connection(&self, id: i64) -> ZqlResult<i64> {
        self.lock_read_conn()?
            .query_row(
                "SELECT connection_id FROM schema_snapshot_target WHERE id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::SchemaSnapshotTargetNotFound,
                    StoreMsg::SnapshotScheduleNotFound.text(),
                )
            })
    }

    pub fn delete_snapshot_target(&self, id: i64, connection_id: i64) -> ZqlResult<()> {
        self.lock_conn()?
            .execute(
                "DELETE FROM schema_snapshot_target WHERE id=?1 AND connection_id=?2",
                params![id, connection_id],
            )
            .map_err(sqlite_err)?;
        self.bump_schedule_revision();
        Ok(())
    }

    pub fn upsert_schema_snapshot_target(
        &self,
        connection_id: i64,
        schema_name: &str,
        cron: &str,
        schedule_zone: &str,
        enabled: bool,
        keep_snapshots: i32,
    ) -> ZqlResult<SchemaSnapshotTargetRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO schema_snapshot_target (
                connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
            ON CONFLICT(connection_id, schema_name) DO UPDATE SET
                cron = excluded.cron,
                schedule_zone = excluded.schedule_zone,
                enabled = excluded.enabled,
                keep_snapshots = excluded.keep_snapshots,
                updated_at = excluded.updated_at",
            params![
                connection_id,
                schema_name,
                cron,
                schedule_zone,
                bool_to_int(enabled),
                keep_snapshots.max(1),
                &now
            ],
        )
        .map_err(sqlite_err)?;
        let out = conn.query_row(
            "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                    last_run_at, last_status, last_message, created_at, updated_at
             FROM schema_snapshot_target WHERE connection_id = ?1 AND schema_name = ?2",
            params![connection_id, schema_name],
            map_snapshot_target,
        )
        .map_err(sqlite_err)?;
        self.bump_schedule_revision();
        Ok(out)
    }

    // ── Scheduled Queries & Runs ─────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn create_scheduled_query(
        &self,
        connection_id: i64,
        name: &str,
        sql_text: &str,
        export_format: &str,
        cron: &str,
        schedule_zone: &str,
        enabled: bool,
        production_confirmed: bool,
    ) -> ZqlResult<ScheduledQueryRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let (confirmed_name, confirmed_fp) = if production_confirmed {
            let profile = crate::connections::query_connection_by_id(&conn, connection_id)?;
            (
                Some(profile.name.clone()),
                Some(crate::connections::connection_confirmation_fingerprint(
                    &profile,
                )),
            )
        } else {
            (None, None)
        };
        conn.execute(
            "INSERT INTO scheduled_query (
                connection_id, name, sql_text, export_format, cron, schedule_zone,
                enabled, production_confirmed, confirmed_connection_name,
                confirmed_config_fingerprint, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                connection_id,
                name.trim(),
                sql_text,
                export_format,
                cron,
                schedule_zone,
                bool_to_int(enabled),
                bool_to_int(production_confirmed),
                confirmed_name.as_deref(),
                confirmed_fp.as_deref(),
                &now
            ],
        )
        .map_err(sqlite_err)?;
        let id = conn.last_insert_rowid();
        drop(conn);
        self.bump_schedule_revision();
        Ok(ScheduledQueryRecord {
            id,
            connection_id,
            name: name.trim().to_string(),
            sql_text: sql_text.to_string(),
            export_format: export_format.to_string(),
            cron: cron.to_string(),
            schedule_zone: schedule_zone.to_string(),
            enabled,
            production_confirmed,
            last_run_at: None,
            last_status: None,
            last_message: None,
            last_file: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    pub fn update_scheduled_query(
        &self,
        task: &ScheduledQueryRecord,
    ) -> ZqlResult<ScheduledQueryRecord> {
        let changed = {
            let conn = self.lock_conn()?;
            let (confirmed_name, confirmed_fp) = if task.production_confirmed {
                let profile =
                    crate::connections::query_connection_by_id(&conn, task.connection_id)?;
                (
                    Some(profile.name.clone()),
                    Some(crate::connections::connection_confirmation_fingerprint(
                        &profile,
                    )),
                )
            } else {
                (None, None)
            };
            conn.execute(
                "UPDATE scheduled_query SET name=?1, sql_text=?2, export_format=?3, cron=?4,
                 schedule_zone=?5, enabled=?6, production_confirmed=?7,
                 confirmed_connection_name=?8, confirmed_config_fingerprint=?9, updated_at=?10
                 WHERE id=?11 AND connection_id=?12",
                params![
                    task.name.trim(),
                    task.sql_text,
                    task.export_format,
                    task.cron,
                    task.schedule_zone,
                    task.enabled,
                    task.production_confirmed,
                    confirmed_name.as_deref(),
                    confirmed_fp.as_deref(),
                    Utc::now().to_rfc3339(),
                    task.id,
                    task.connection_id
                ],
            )
            .map_err(sqlite_err)?
        };
        if changed == 0 {
            return Err(ZqlError::bad_request(
                StoreMsg::ScheduledQueryNotFoundOrConnectionChanged.text(),
            ));
        }
        self.bump_schedule_revision();
        self.get_scheduled_query(task.id)
    }

    pub fn get_scheduled_query_confirmation_anchor(
        &self,
        id: i64,
    ) -> ZqlResult<ScheduledQueryConfirmationAnchor> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT enabled, production_confirmed, confirmed_connection_name, confirmed_config_fingerprint
             FROM scheduled_query WHERE id = ?1",
            params![id],
            |r| {
                Ok(ScheduledQueryConfirmationAnchor {
                    enabled: int_to_bool(r.get(0)?),
                    production_confirmed: int_to_bool(r.get(1)?),
                    confirmed_connection_name: r.get(2)?,
                    confirmed_config_fingerprint: r.get(3)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| {
            ZqlError::not_found(ErrorCode::NotFound, format!("Scheduled query {id} not found"))
        })
    }

    pub fn set_scheduled_query_confirmation_anchor(
        &self,
        id: i64,
        production_confirmed: bool,
        confirmed_connection_name: Option<&str>,
        confirmed_config_fingerprint: Option<&str>,
    ) -> ZqlResult<()> {
        let changed = self
            .lock_conn()?
            .execute(
                "UPDATE scheduled_query
                 SET production_confirmed = ?1,
                     confirmed_connection_name = ?2,
                     confirmed_config_fingerprint = ?3,
                     updated_at = ?4
                 WHERE id = ?5",
                params![
                    bool_to_int(production_confirmed),
                    confirmed_connection_name,
                    confirmed_config_fingerprint,
                    Utc::now().to_rfc3339(),
                    id
                ],
            )
            .map_err(sqlite_err)?;
        if changed == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Scheduled query {id} not found"),
            ));
        }
        self.bump_schedule_revision();
        Ok(())
    }

    pub fn pause_scheduled_query_for_reconfirmation(&self, id: i64) -> ZqlResult<()> {
        let changed = self
            .lock_conn()?
            .execute(
                "UPDATE scheduled_query
                 SET enabled = 0,
                     production_confirmed = 0,
                     confirmed_connection_name = NULL,
                     confirmed_config_fingerprint = NULL,
                     updated_at = ?1
                 WHERE id = ?2",
                params![Utc::now().to_rfc3339(), id],
            )
            .map_err(sqlite_err)?;
        if changed > 0 {
            self.bump_schedule_revision();
        }
        Ok(())
    }

    pub fn set_scheduled_query_enabled(
        &self,
        id: i64,
        enabled: bool,
    ) -> ZqlResult<ScheduledQueryRecord> {
        self.lock_conn()?
            .execute(
                "UPDATE scheduled_query SET enabled=?1, updated_at=?2 WHERE id=?3",
                params![enabled, Utc::now().to_rfc3339(), id],
            )
            .map_err(sqlite_err)?;
        self.bump_schedule_revision();
        self.get_scheduled_query(id)
    }

    pub fn scheduled_query_download(
        &self,
        task_id: i64,
        run_id: i64,
        connection_id: i64,
    ) -> ZqlResult<String> {
        self.lock_conn()?.query_row(
            "SELECT file_name FROM scheduled_query_run WHERE task_id=?1 AND id=?2 AND connection_id=?3
             AND status='SUCCESS' AND file_name IS NOT NULL",
            params![task_id,run_id,connection_id], |r| r.get(0),
        ).optional().map_err(sqlite_err)?
            .ok_or_else(|| ZqlError::not_found(ErrorCode::ExportRunNotFound, StoreMsg::ExportRunNotFound.text()))
    }

    pub fn insert_scheduled_query_run(
        &self,
        rec: &ScheduledQueryRunRecord,
    ) -> ZqlResult<ScheduledQueryRunRecord> {
        let started_at = if rec.started_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.started_at.clone()
        };
        let mut guard = self.lock_conn()?;
        let conn = guard.transaction().map_err(sqlite_err)?;
        conn.execute(
            "INSERT INTO scheduled_query_run (
                task_id, connection_id, task_name, status, message, started_at, finished_at, file_name, file_path, file_size
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                rec.task_id,
                rec.connection_id,
                &rec.task_name,
                &rec.status,
                rec.message.as_deref(),
                &started_at,
                rec.finished_at.as_deref(),
                rec.file_name.as_deref(),
                rec.file_path.as_deref(),
                rec.file_size,
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        conn.execute(
            "UPDATE scheduled_query SET last_run_at = ?1, last_status = ?2, last_message = ?3,
                    last_file = CASE WHEN ?2 = 'SUCCESS' THEN ?4 ELSE last_file END,
                    updated_at = ?5
             WHERE id = ?6 AND connection_id = ?7",
            params![
                started_at,
                rec.status,
                rec.message,
                rec.file_name,
                Utc::now().to_rfc3339(),
                rec.task_id,
                rec.connection_id
            ],
        )
        .map_err(sqlite_err)?;
        conn.commit().map_err(sqlite_err)?;
        out.started_at = started_at;
        Ok(out)
    }

    pub fn get_scheduled_query(&self, id: i64) -> ZqlResult<ScheduledQueryRecord> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                    enabled, production_confirmed, last_run_at, last_status, last_message,
                    last_file, created_at, updated_at
             FROM scheduled_query WHERE id = ?1",
            params![id],
            map_scheduled_query_row,
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| {
            ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Scheduled query {id} not found"),
            )
        })
    }

    pub fn list_scheduled_queries(
        &self,
        connection_id: Option<i64>,
    ) -> ZqlResult<Vec<ScheduledQueryRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                        enabled, production_confirmed, last_run_at, last_status, last_message,
                        last_file, created_at, updated_at
                 FROM scheduled_query
                 WHERE (?1 IS NULL OR connection_id = ?1)
                 ORDER BY id DESC",
            )
            .map_err(sqlite_err)?;
        stmt.query_map(params![connection_id], map_scheduled_query_row)
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)
    }

    pub fn list_scheduled_query_runs(
        &self,
        task_id: i64,
        limit: usize,
    ) -> ZqlResult<Vec<ScheduledQueryRunRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, connection_id, task_name, status, message, started_at,
                        finished_at, file_name, file_path, file_size
                 FROM scheduled_query_run
                 WHERE task_id = ?1
                 ORDER BY id DESC LIMIT ?2",
            )
            .map_err(sqlite_err)?;
        stmt.query_map(params![task_id, limit.clamp(1, 1_000) as i64], |r| {
            Ok(ScheduledQueryRunRecord {
                id: r.get(0)?,
                task_id: r.get(1)?,
                connection_id: r.get(2)?,
                task_name: r.get(3)?,
                status: r.get(4)?,
                message: r.get(5)?,
                started_at: r.get(6)?,
                finished_at: r.get(7)?,
                file_name: r.get(8)?,
                file_path: r.get(9)?,
                file_size: r.get(10)?,
            })
        })
        .map_err(sqlite_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sqlite_err)
    }

    pub fn delete_scheduled_query(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute("DELETE FROM scheduled_query WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        if changed == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Scheduled query {id} not found"),
            ));
        }
        drop(conn);
        self.bump_schedule_revision();
        Ok(())
    }

    // ── Migration Artifacts, Jobs & Items ────────────────────────────────────

    pub fn insert_migration_artifact(
        &self,
        rec: &MigrationArtifactRecord,
    ) -> ZqlResult<MigrationArtifactRecord> {
        let now = if rec.created_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.created_at.clone()
        };
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO migration_artifact (
                name, file_path, storage_profile_id, remote_path, file_size, checksum,
                source_db_type, source_version, source_schema, format_version,
                table_count, total_rows, total_bytes, manifest_json, owner_user_id, created_at, expires_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                &rec.name,
                &rec.file_path,
                rec.storage_profile_id,
                rec.remote_path.as_deref(),
                rec.file_size,
                &rec.checksum,
                &rec.source_db_type,
                rec.source_version.as_deref(),
                rec.source_schema.as_deref(),
                rec.format_version,
                rec.table_count,
                rec.total_rows,
                rec.total_bytes,
                &rec.manifest_json,
                rec.owner_user_id,
                &now,
                rec.expires_at.as_deref(),
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        out.created_at = now;
        Ok(out)
    }

    pub fn insert_migration_job(&self, rec: &MigrationJobRecord) -> ZqlResult<MigrationJobRecord> {
        let now = if rec.created_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.created_at.clone()
        };
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO migration_job (
                mode, source_kind, source_connection_id, source_artifact_id, source_db_type, source_schema,
                target_connection_id, target_db_type, target_schema, output_artifact_id,
                conflict_mode, options_json, assessment_json, snapshot_token, status, phase,
                total_items, completed_items, failed_items, total_rows, migrated_rows, migrated_bytes,
                verify_status, verify_report_json, actor, started_at, finished_at, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19, ?20, ?21, ?22,
                ?23, ?24, ?25, ?26, ?27, ?28
            )",
            params![
                &rec.mode,
                &rec.source_kind,
                rec.source_connection_id,
                rec.source_artifact_id,
                &rec.source_db_type,
                rec.source_schema.as_deref(),
                rec.target_connection_id,
                &rec.target_db_type,
                rec.target_schema.as_deref(),
                rec.output_artifact_id,
                &rec.conflict_mode,
                &rec.options_json,
                rec.assessment_json.as_deref(),
                rec.snapshot_token.as_deref(),
                &rec.status,
                rec.phase.as_deref(),
                rec.total_items,
                rec.completed_items,
                rec.failed_items,
                rec.total_rows,
                rec.migrated_rows,
                rec.migrated_bytes,
                rec.verify_status.as_deref(),
                rec.verify_report_json.as_deref(),
                &rec.actor,
                rec.started_at.as_deref(),
                rec.finished_at.as_deref(),
                &now,
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        out.created_at = now;
        Ok(out)
    }

    pub fn insert_migration_item(
        &self,
        rec: &MigrationItemRecord,
    ) -> ZqlResult<MigrationItemRecord> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO migration_item (
                job_id, item_kind, source_name, target_name, table_id, execution_order,
                status, source_rows, migrated_rows, migrated_bytes, total_parts, completed_parts,
                checkpoint_json, ddl_json, warnings_json, verify_status, verify_detail_json,
                error_message, started_at, finished_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)",
            params![
                rec.job_id,
                &rec.item_kind,
                &rec.source_name,
                &rec.target_name,
                rec.table_id.as_deref(),
                rec.execution_order,
                &rec.status,
                rec.source_rows,
                rec.migrated_rows,
                rec.migrated_bytes,
                rec.total_parts,
                rec.completed_parts,
                rec.checkpoint_json.as_deref(),
                rec.ddl_json.as_deref(),
                rec.warnings_json.as_deref(),
                rec.verify_status.as_deref(),
                rec.verify_detail_json.as_deref(),
                rec.error_message.as_deref(),
                rec.started_at.as_deref(),
                rec.finished_at.as_deref(),
            ],
        )
        .map_err(sqlite_err)?;
        let mut out = rec.clone();
        out.id = conn.last_insert_rowid();
        Ok(out)
    }

    // ── Interrupted Job Recovery (Crash / Restart Cleanup) ───────────────────

    /// 单事务将进程异常重启前遗留的 `RUNNING` / `QUEUED` 任务转为 `FAILED`，
    /// 写入统一失败原因与 `finished_at`，并返回各表恢复计数及关联残留文件路径清单供上层清理。
    pub fn recover_interrupted_jobs(&self) -> ZqlResult<InterruptedRecoveryReport> {
        let now = Utc::now().to_rfc3339();
        let msg = interrupted_job_recovery_message();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        let mut report = InterruptedRecoveryReport::default();
        let mut seen_paths = HashSet::new();
        let mut push_path = |raw: Option<String>| {
            if let Some(p) = raw {
                let trimmed = p.trim();
                if !trimmed.is_empty() && seen_paths.insert(trimmed.to_string()) {
                    report.residual_file_paths.push(trimmed.to_string());
                }
            }
        };

        // 1. backup_task: reset last_status if RUNNING / QUEUED
        report.backup_tasks = tx
            .execute(
                "UPDATE backup_task
                 SET last_status = 'FAILED', last_message = ?1
                 WHERE UPPER(COALESCE(last_status, '')) IN ('RUNNING', 'QUEUED')",
                params![msg],
            )
            .map_err(sqlite_err)?;

        // 2. backup_history: collect staging/local paths, then mark FAILED
        {
            let mut stmt = tx
                .prepare(
                    "SELECT staging_file_path, file_path
                     FROM backup_history
                     WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, Option<String>>(1)?,
                    ))
                })
                .map_err(sqlite_err)?;
            for row in rows {
                let (staging, file_path) = row.map_err(sqlite_err)?;
                push_path(staging);
                push_path(file_path);
            }
        }
        report.backup_histories = tx
            .execute(
                "UPDATE backup_history
                 SET status = 'FAILED',
                     message = ?1,
                     finished_at = COALESCE(finished_at, ?2),
                     upload_status = CASE
                         WHEN UPPER(COALESCE(upload_status, '')) IN ('RUNNING', 'QUEUED', 'UPLOADING')
                         THEN 'FAILED'
                         ELSE upload_status
                     END
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![msg, &now],
            )
            .map_err(sqlite_err)?;

        // 3. restore_job: mark COMMITTING jobs as UNKNOWN (commit outcome uncertain) and other
        // RUNNING / QUEUED / CANCELLING jobs as FAILED.
        let unknown_msg = StoreMsg::InterruptedRestoreCommitUnknown.text();
        let unknown_restores = tx
            .execute(
                "UPDATE restore_job
                 SET status = 'UNKNOWN',
                     phase = 'UNKNOWN',
                     message = ?1,
                     finished_at = COALESCE(finished_at, ?2)
                 WHERE UPPER(status) IN ('RUNNING', 'CANCELLING')
                   AND UPPER(COALESCE(phase, '')) = 'COMMITTING'",
                params![unknown_msg, &now],
            )
            .map_err(sqlite_err)?;
        let failed_restores = tx
            .execute(
                "UPDATE restore_job
                 SET status = 'FAILED',
                     phase = 'FAILED',
                     message = ?1,
                     finished_at = COALESCE(finished_at, ?2)
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED', 'CANCELLING')",
                params![msg, &now],
            )
            .map_err(sqlite_err)?;
        report.restore_jobs = unknown_restores + failed_restores;

        // 4. scheduled_query_run (+ scheduled_query.last_status consistency)
        {
            let mut stmt = tx
                .prepare(
                    "SELECT file_path
                     FROM scheduled_query_run
                     WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, Option<String>>(0))
                .map_err(sqlite_err)?;
            for row in rows {
                push_path(row.map_err(sqlite_err)?);
            }
        }
        report.scheduled_query_runs = tx
            .execute(
                "UPDATE scheduled_query_run
                 SET status = 'FAILED',
                     message = ?1,
                     finished_at = COALESCE(finished_at, ?2)
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![msg, &now],
            )
            .map_err(sqlite_err)?;
        tx.execute(
            "UPDATE scheduled_query
             SET last_status = 'FAILED', last_message = ?1, updated_at = ?2
             WHERE UPPER(COALESCE(last_status, '')) IN ('RUNNING', 'QUEUED')",
            params![msg, &now],
        )
        .map_err(sqlite_err)?;

        // 5. sql_command_job (status lives on parent sql_file_execution) + sql_file_execution
        let interrupted_cmd_jobs: Vec<i64> = {
            let mut stmt = tx
                .prepare(
                    "SELECT c.job_id
                     FROM sql_command_job c
                     JOIN sql_file_execution e ON e.id = c.job_id
                     WHERE UPPER(e.status) IN ('RUNNING', 'QUEUED')",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, i64>(0))
                .map_err(sqlite_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)?
        };
        for job_id in &interrupted_cmd_jobs {
            let next_seq: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM sql_command_log WHERE job_id = ?1",
                    params![job_id],
                    |r| r.get(0),
                )
                .map_err(sqlite_err)?;
            tx.execute(
                "INSERT INTO sql_command_log (job_id, seq, kind, statement_index, start_line, end_line, elapsed_ms, text, created_at)
                 VALUES (?1, ?2, 'ERROR', NULL, NULL, NULL, NULL, ?3, ?4)",
                params![job_id, next_seq, msg, &now],
            )
            .map_err(sqlite_err)?;
            tx.execute(
                "UPDATE sql_command_job
                 SET failed_count = failed_count + 1,
                     log_count = log_count + 1
                 WHERE job_id = ?1",
                params![job_id],
            )
            .map_err(sqlite_err)?;
        }
        report.sql_command_jobs = interrupted_cmd_jobs.len();

        {
            let mut stmt = tx
                .prepare(
                    "SELECT file_path
                     FROM sql_file_execution
                     WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, Option<String>>(0))
                .map_err(sqlite_err)?;
            for row in rows {
                push_path(row.map_err(sqlite_err)?);
            }
        }
        report.sql_file_executions = tx
            .execute(
                "UPDATE sql_file_execution
                 SET status = 'FAILED',
                     phase = 'FAILED',
                     message = ?1,
                     finished_at = COALESCE(finished_at, ?2)
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![msg, &now],
            )
            .map_err(sqlite_err)?;

        // 6. migration_item & migration_job
        {
            let mut stmt = tx
                .prepare(
                    "SELECT ma.file_path
                     FROM migration_job mj
                     JOIN migration_artifact ma ON ma.id = mj.output_artifact_id
                     WHERE UPPER(mj.status) IN ('RUNNING', 'QUEUED')",
                )
                .map_err(sqlite_err)?;
            let rows = stmt
                .query_map([], |r| r.get::<_, Option<String>>(0))
                .map_err(sqlite_err)?;
            for row in rows {
                push_path(row.map_err(sqlite_err)?);
            }
        }
        report.migration_items = tx
            .execute(
                "UPDATE migration_item
                 SET status = 'FAILED',
                     error_message = COALESCE(NULLIF(error_message, ''), ?1),
                     finished_at = COALESCE(finished_at, ?2)
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![msg, &now],
            )
            .map_err(sqlite_err)?;
        report.migration_jobs = tx
            .execute(
                "UPDATE migration_job
                 SET status = 'FAILED',
                     phase = 'FAILED',
                     failed_items = MAX(
                         failed_items,
                         (SELECT COUNT(1) FROM migration_item WHERE job_id = migration_job.id AND UPPER(status) = 'FAILED')
                     ),
                     finished_at = COALESCE(finished_at, ?1)
                 WHERE UPPER(status) IN ('RUNNING', 'QUEUED')",
                params![&now],
            )
            .map_err(sqlite_err)?;

        report.total_recovered = report.backup_tasks
            + report.backup_histories
            + report.restore_jobs
            + report.scheduled_query_runs
            + report.sql_file_executions
            + report.migration_jobs
            + report.migration_items;

        tx.commit().map_err(sqlite_err)?;
        Ok(report)
    }
}

fn map_unique_storage_profile_err(err: rusqlite::Error) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return ZqlError::conflict(
            ErrorCode::BadRequest,
            StoreMsg::StorageProfileNameTaken.text(),
        );
    }
    sqlite_err(err)
}

fn map_storage_profile_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<StorageProfileRecord> {
    let pw: Option<String> = r.get(7)?;
    let pk: Option<String> = r.get(16)?;
    let pp: Option<String> = r.get(17)?;
    Ok(StorageProfileRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        storage_type: r.get(2)?,
        host: r.get(3)?,
        port: r.get(4)?,
        base_path: r.get(5)?,
        username: r.get(6)?,
        has_password: pw.as_deref().is_some_and(|s| !s.is_empty()),
        smb_share: r.get(8)?,
        smb_domain: r.get(9)?,
        nfs_export_path: r.get(10)?,
        nfs_uid: r.get(11)?,
        nfs_gid: r.get(12)?,
        nfs_groups: r.get(13)?,
        ftp_tls_mode: r.get(14)?,
        sftp_auth_mode: r.get(15)?,
        has_private_key: pk.as_deref().is_some_and(|s| !s.is_empty()),
        has_private_key_passphrase: pp.as_deref().is_some_and(|s| !s.is_empty()),
        server_fingerprint: r.get(18)?,
        skip_server_verification: int_to_bool(r.get(19)?),
        enabled: int_to_bool(r.get(20)?),
        last_test_status: r.get(21)?,
        last_test_message: r.get(22)?,
        last_tested_at: r.get(23)?,
        created_at: r.get(24)?,
        updated_at: r.get(25)?,
    })
}

fn map_backup_task_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<BackupTask> {
    Ok(BackupTask {
        id: r.get(0)?,
        name: r.get(1)?,
        connection_id: r.get(2)?,
        scope: r.get(3)?,
        schema_name: r.get(4)?,
        table_name: r.get(5)?,
        table_names: Vec::new(),
        backup_method: r.get(6)?,
        tool_path: r.get(7)?,
        extra_args: r.get(8)?,
        native_connect_name: r.get(9)?,
        cron: r.get(10)?,
        schedule_zone: r.get(11)?,
        retention_count: r.get(12)?,
        retention_days: r.get(22)?,
        storage_profile_id: r.get(13)?,
        remote_path: r.get(14)?,
        enabled: int_to_bool(r.get(15)?),
        last_status: r.get(16)?,
        last_message: r.get(17)?,
        last_file_path: r.get(18)?,
        last_file_size: r.get(19)?,
        last_run_at: r.get(20)?,
        created_at: r.get(21)?,
    })
}

fn load_backup_task_tables(conn: &rusqlite::Connection, task_id: i64) -> ZqlResult<Vec<String>> {
    let mut stmt = conn
        .prepare(
            "SELECT table_name FROM backup_task_table WHERE task_id = ?1 ORDER BY target_order ASC",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map(params![task_id], |r| r.get::<_, String>(0))
        .map_err(sqlite_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
}

fn map_snapshot_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SchemaSnapshotRecord> {
    Ok(SchemaSnapshotRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        schema_name: r.get(2)?,
        label: r.get(3)?,
        table_count: r.get(4)?,
        checksum_sha256: r.get(5)?,
        content: r.get(6)?,
        captured_by: r.get(7)?,
        captured_at: r.get(8)?,
        last_seen_at: r.get(9)?,
    })
}

fn map_scheduled_query_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledQueryRecord> {
    Ok(ScheduledQueryRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        name: r.get(2)?,
        sql_text: r.get(3)?,
        export_format: r.get(4)?,
        cron: r.get(5)?,
        schedule_zone: r.get(6)?,
        enabled: int_to_bool(r.get(7)?),
        production_confirmed: int_to_bool(r.get(8)?),
        last_run_at: r.get(9)?,
        last_status: r.get(10)?,
        last_message: r.get(11)?,
        last_file: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
    })
}

fn map_restore_upload_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RestoreUploadRecord> {
    Ok(RestoreUploadRecord {
        id: r.get(0)?,
        original_name: r.get(1)?,
        file_path: r.get(2)?,
        file_size: r.get(3)?,
        checksum_sha256: r.get(4)?,
        file_format: r.get(5)?,
        source_db_type: r.get(6)?,
        owner_user_id: r.get(7)?,
        created_at: r.get(8)?,
        expires_at: r.get(9)?,
    })
}

fn map_restore_job_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RestoreJobRecord> {
    Ok(RestoreJobRecord {
        id: r.get(0)?,
        source_kind: r.get(1)?,
        source_id: r.get(2)?,
        source_name: r.get(3)?,
        source_file_path: r.get(4)?,
        source_checksum: r.get(5)?,
        file_format: r.get(6)?,
        source_db_type: r.get(7)?,
        target_connection_id: r.get(8)?,
        target_db_type: r.get(9)?,
        conflict_mode: r.get(10)?,
        namespace_mapping: r.get(11)?,
        status: r.get(12)?,
        phase: r.get(13)?,
        progress_current: r.get(14)?,
        progress_total: r.get(15)?,
        message: r.get(16)?,
        cancel_requested: int_to_bool(r.get(17)?),
        actor: r.get(18)?,
        started_at: r.get(19)?,
        finished_at: r.get(20)?,
        created_at: r.get(21)?,
    })
}

fn map_snapshot_target(r: &rusqlite::Row<'_>) -> rusqlite::Result<SchemaSnapshotTargetRecord> {
    Ok(SchemaSnapshotTargetRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        schema_name: r.get(2)?,
        cron: r.get(3)?,
        schedule_zone: r.get(4)?,
        enabled: int_to_bool(r.get(5)?),
        keep_snapshots: r.get(6)?,
        last_run_at: r.get(7)?,
        last_status: r.get(8)?,
        last_message: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
    })
}
