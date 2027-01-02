//! 纯 serde 存储与治理 DTO（从 `zql-store` 上提，保持序列化字段名与错误语意 100% 不变）。

use crate::enums::{ConnectionPermission, McpAccessLevel};
use crate::error::{ZqlError, ZqlResult};
use crate::i18n::messages::{CoreMsg, format_unsupported_archive_conflict};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::str::FromStr;

// ── SQL History / Snippets / File Executions / Command Logs ──────────────────

pub const DEFAULT_MAX_SQL_HISTORY_ROWS: usize = 5_000;
pub const DEFAULT_MAX_COMPLETED_COMMAND_LOG_JOBS: usize = 50;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlHistoryRecord {
    pub id: i64,
    pub connection_id: i64,
    pub sql_text: String,
    pub sql_type: String,
    pub status: String,
    pub elapsed_ms: i64,
    pub error_message: Option<String>,
    pub actor: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SqlHistoryQuery {
    pub connection_id: Option<i64>,
    pub status: Option<String>,
    pub actor: Option<String>,
    pub keyword: Option<String>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActorStat {
    pub actor: String,
    pub count: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FailedSqlStat {
    pub sql_text: String,
    pub fail_count: i64,
    pub last_error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlHistoryStats {
    pub total_count: i64,
    pub success_count: i64,
    pub failed_count: i64,
    pub slowest: Vec<SqlHistoryRecord>,
    pub most_failed: Vec<FailedSqlStat>,
    pub top_actors: Vec<ActorStat>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlSnippetRecord {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub sql_text: String,
    pub db_type: Option<String>,
    pub tags: Option<String>,
    pub parameters_json: Option<String>,
    pub visibility: String,
    pub owner_user_id: Option<i64>,
    pub use_count: i64,
    pub last_used_at: Option<String>,
    pub actor: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlSnippetRequest {
    pub name: String,
    pub description: Option<String>,
    pub sql_text: String,
    pub db_type: Option<String>,
    pub tags: Option<String>,
    pub parameters_json: Option<String>,
    pub visibility: Option<String>,
    pub owner_user_id: Option<i64>,
    pub actor: Option<String>,
}

#[derive(Default, Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlFileExecutionRecord {
    pub id: i64,
    pub connection_id: i64,
    pub connection_name: String,
    pub target_db_type: String,
    pub file_name: String,
    pub file_path: String,
    pub file_size: i64,
    pub checksum_sha256: String,
    pub detected_charset: String,
    pub statement_delimiter: Option<String>,
    pub transaction_mode: String,
    pub end_of_file_action: String,
    pub transaction_control_count: i64,
    pub opaque_count: i64,
    pub commit_count: i64,
    pub rollback_count: i64,
    pub last_commit_index: Option<i64>,
    pub transaction_outcome: Option<String>,
    pub status: String,
    pub phase: Option<String>,
    pub processed_bytes: i64,
    pub statement_total: i64,
    pub statement_done: i64,
    pub failed_start_line: Option<i64>,
    pub failed_end_line: Option<i64>,
    pub failed_sql: Option<String>,
    pub compilation_errors: Option<String>,
    pub message: Option<String>,
    pub cancel_requested: bool,
    pub actor: String,
    pub owner_agent_id: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlCommandJobRecord {
    pub job_id: i64,
    pub on_error: String,
    pub failed_count: i64,
    pub first_failed_index: Option<i64>,
    pub log_count: i64,
    pub log_truncated: bool,
}

#[derive(Clone, Debug)]
pub struct NewSqlCommandLog<'a> {
    pub kind: &'a str,
    pub statement_index: Option<i64>,
    pub start_line: Option<i64>,
    pub end_line: Option<i64>,
    pub elapsed_ms: Option<i64>,
    pub text: &'a str,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlCommandLogRecord {
    pub job_id: i64,
    pub seq: i64,
    pub kind: String,
    pub statement_index: Option<i64>,
    pub start_line: Option<i64>,
    pub end_line: Option<i64>,
    pub elapsed_ms: Option<i64>,
    pub text: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    pub total: i64,
    pub failed: i64,
    pub average_ms: i64,
    pub slowest_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryGroup {
    pub text: String,
    pub hits: i64,
    pub average_ms: i64,
    pub last_seen_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryWindow {
    pub summary: HistorySummary,
    pub slowest: Vec<SqlHistoryRecord>,
    pub failures: Vec<HistoryGroup>,
    pub busiest: Vec<HistoryGroup>,
}

// ── Audit & Alerts ───────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct NewAuditEvent {
    pub actor: String,
    pub action: String,
    pub connection_id: Option<i64>,
    pub target: Option<String>,
    pub detail: Option<String>,
    pub remote_address: Option<String>,
    pub forwarded_for: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogQuery {
    pub actor: Option<String>,
    pub action: Option<String>,
    pub connection_id: Option<i64>,
    pub keyword: Option<String>,
    pub from_ms: Option<i64>,
    pub to_ms: Option<i64>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AuditChainStatus {
    Valid,
    Partial,
    Invalid,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditChainVerification {
    pub status: AuditChainStatus,
    pub checked_count: usize,
    pub unchained_count: usize,
    pub first_invalid_id: Option<i64>,
    pub anchor_hash: Option<String>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditCsvExport {
    pub csv_bytes: Vec<u8>,
    pub row_count: usize,
    pub capped: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertStatus {
    pub enabled: bool,
    pub webhook_configured: bool,
    pub signed: bool,
    pub cooldown_seconds: u64,
    pub actions: Vec<String>,
}

pub fn parse_alert_actions(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

// ── MCP Settings & Agents ────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpSettings {
    pub enabled: bool,
    pub default_query_rows: i32,
    pub max_query_rows: i32,
    pub max_result_cells: i32,
    pub max_result_text_chars: i32,
    pub max_cell_text_chars: i32,
    pub max_sql_chars: i32,
    pub query_timeout_seconds: i32,
    pub execute_timeout_seconds: i32,
    pub export_max_kilobytes: i32,
    pub script_max_concurrent_per_connection: i32,
    pub metadata_page_size: i32,
    pub max_metadata_page_size: i32,
    pub table_page_size: i32,
    pub max_table_page_size: i32,
    pub session_ttl_minutes: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentConnectionGrant {
    pub agent_id: String,
    pub connection_id: i64,
    pub access_level: McpAccessLevel,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentRecord {
    pub id: i64,
    pub agent_id: String,
    pub enabled: bool,
    pub allow_production: bool,
    pub allow_connection_management: bool,
    pub connections: Vec<McpAgentConnectionGrant>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct McpAgentCreated {
    pub agent: McpAgentRecord,
    pub api_key: String,
}

impl std::fmt::Debug for McpAgentCreated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpAgentCreated")
            .field("agent", &self.agent)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// Validate all numeric lower/upper bounds and cross-field constraints on [`McpSettings`].
pub fn validate_mcp_settings(settings: &McpSettings) -> ZqlResult<()> {
    let limits = [
        (settings.default_query_rows, settings.max_query_rows),
        (settings.max_query_rows, 5_000),
        (settings.max_result_cells, 200_000),
        (settings.max_result_text_chars, 20_000_000),
        (
            settings.max_cell_text_chars,
            settings.max_result_text_chars.min(100_000),
        ),
        (settings.max_sql_chars, 1_000_000),
        (settings.query_timeout_seconds, 300),
        (settings.execute_timeout_seconds, 300),
        (settings.metadata_page_size, settings.max_metadata_page_size),
        (settings.max_metadata_page_size, 1_000),
        (settings.table_page_size, settings.max_table_page_size),
        (settings.max_table_page_size, 1_000),
        (settings.script_max_concurrent_per_connection, 16),
        (settings.session_ttl_minutes, 1_440),
    ];
    if limits.iter().any(|&(v, max)| v < 1 || v > max)
        || !(64..=10_240).contains(&settings.export_max_kilobytes)
    {
        return Err(ZqlError::bad_request(CoreMsg::McpSettingsOutOfRange.text()));
    }
    Ok(())
}

/// Validate and normalize MCP `allowed_origins` entries using strict bare `http`/`https` origin
/// syntax (no path beyond optional trailing `/`, no query/fragment/userinfo/wildcards, max 100
/// entries, max 500 bytes each). Shared between `zql-server` and `zql-client-local`.
pub fn validate_mcp_allowed_origins(raw_origins: &[String]) -> ZqlResult<Vec<String>> {
    if raw_origins.len() > 100 {
        return Err(ZqlError::bad_request(CoreMsg::McpMaxOriginsExceeded.text()));
    }
    let mut normalized = Vec::with_capacity(raw_origins.len());
    for raw in raw_origins {
        if raw.len() > 500 || raw.contains(['@', '#', '*']) {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        }
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > 500
            || trimmed
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        }
        let lower = trimmed.to_ascii_lowercase();
        let rest = if let Some(r) = lower.strip_prefix("http://") {
            r
        } else if let Some(r) = lower.strip_prefix("https://") {
            r
        } else {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        };
        let authority = rest.strip_suffix('/').unwrap_or(rest);
        if authority.is_empty() || authority.contains(['/', '?', '\\']) {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        }
        let (host, port_opt) = if let Some(bracketed) = authority.strip_prefix('[') {
            let Some((ipv6, tail)) = bracketed.split_once(']') else {
                return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
            };
            if ipv6.is_empty()
                || !ipv6
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
            {
                return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
            }
            if tail.is_empty() {
                (ipv6, None)
            } else if let Some(port) = tail.strip_prefix(':') {
                (ipv6, Some(port))
            } else {
                return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
            }
        } else if let Some((h, port)) = authority.rsplit_once(':') {
            if h.contains(':') {
                return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
            }
            (h, Some(port))
        } else {
            (authority, None)
        };
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
        {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        }
        if let Some(port_str) = port_opt
            && (port_str.is_empty()
                || !port_str.bytes().all(|b| b.is_ascii_digit())
                || port_str.parse::<u16>().ok().is_none_or(|p| p == 0))
        {
            return Err(ZqlError::bad_request(CoreMsg::McpOriginHttpOnly.text()));
        }
        normalized.push(lower.trim_end_matches('/').to_string());
    }
    Ok(normalized)
}

// ── Connections / Pool Settings / Config Archive ─────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePoolSettings {
    pub maximum_pool_size: i32,
    pub updated_at: String,
}

/// 配置归档导入时的同名冲突策略。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ConfigArchiveConflictStrategy {
    #[default]
    Skip,
    Rename,
    Overwrite,
}

impl ConfigArchiveConflictStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Rename => "rename",
            Self::Overwrite => "overwrite",
        }
    }
}

impl FromStr for ConfigArchiveConflictStrategy {
    type Err = ZqlError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "skip" => Ok(Self::Skip),
            "rename" => Ok(Self::Rename),
            "overwrite" => Ok(Self::Overwrite),
            other => Err(ZqlError::bad_request(format_unsupported_archive_conflict(
                other,
            ))),
        }
    }
}

/// 导出加密配置归档的可选项。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveExportOptions {
    pub connection_ids: Option<Vec<i64>>,
    #[serde(default)]
    pub include_mcp: bool,
    pub actor: Option<String>,
}

fn default_true() -> bool {
    true
}

/// 导入加密配置归档的可选项。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveImportOptions {
    #[serde(default)]
    pub conflict_strategy: ConfigArchiveConflictStrategy,
    #[serde(default = "default_true")]
    pub include_mcp: bool,
    pub actor: Option<String>,
}

impl Default for ConfigArchiveImportOptions {
    fn default() -> Self {
        Self {
            conflict_strategy: ConfigArchiveConflictStrategy::Skip,
            include_mcp: true,
            actor: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveImportSummary {
    pub imported: usize,
    pub updated: usize,
    pub skipped: usize,
    #[serde(default)]
    pub renamed: usize,
    #[serde(default)]
    pub mcp_settings_imported: bool,
    #[serde(default)]
    pub mcp_origins_imported: usize,
    #[serde(default)]
    pub mcp_agents_imported: usize,
    #[serde(default)]
    pub mcp_agents_updated: usize,
    #[serde(default)]
    pub mcp_agents_skipped: usize,
    #[serde(default)]
    pub mcp_agent_grants_remapped: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveHeader {
    pub format: String,
    pub version: u32,
    pub kdf: String,
    pub iterations: u32,
    pub salt: String,
    pub iv: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedConfigArchive {
    pub header: ConfigArchiveHeader,
    pub ciphertext: String,
}

/// 主密钥离线接管与迁移结果报告（不包含任何原始密钥材料）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MasterKeyAdoptReport {
    pub target_path: PathBuf,
    pub key_fingerprint: String,
    pub db_exists: bool,
    pub db_verified: bool,
    pub verified_secrets_count: usize,
    pub keychain_synced: bool,
    pub keychain_warning: Option<String>,
    pub replaced_existing_file: bool,
}

// ── Ops Repo Records (Storage / Backup / Restore / Snapshots / Scheduled / Migration) ──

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
    #[serde(default)]
    pub retention_days: Option<i32>,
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

// ── RBAC & Access Tokens ─────────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUserRecord {
    pub id: i64,
    pub provider: String,
    pub subject: Option<String>,
    pub username: String,
    pub display_name: String,
    pub role: String, // ADMIN | OPERATOR | VIEWER
    pub enabled: bool,
    pub auth_version: i64,
    pub failed_login_attempts: i32,
    pub locked_until: Option<String>,
    pub last_login_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUserGroupRecord {
    pub id: i64,
    pub name: String,
    pub description: Option<String>,
    pub member_user_ids: Vec<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionAccessPolicyRecord {
    pub connection_id: i64,
    pub access_mode: String, // OPEN | RESTRICTED
    pub owner_user_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionAccessGrantRecord {
    pub connection_id: i64,
    pub grantee_type: String, // USER | GROUP
    pub grantee_id: i64,
    pub permission: ConnectionPermission,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppAccessTokenRecord {
    pub id: String,
    pub user_id: i64,
    pub name: String,
    pub issued_auth_version: i64,
    pub issued_provider: String,
    pub connection_scope: String, // ALL | SELECTED
    pub connection_ids: Vec<i64>,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
    pub last_used_ip: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CreatedAccessToken {
    pub token: AppAccessTokenRecord,
    /// Full secret `zql_pat_<id>.<secret>` returned once at creation time.
    pub plaintext: String,
}

impl std::fmt::Debug for CreatedAccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedAccessToken")
            .field("token", &self.token)
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedAccessToken {
    pub user: AppUserRecord,
    pub token: AppAccessTokenRecord,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserInput {
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub enabled: bool,
    pub password: Option<String>,
}

impl std::fmt::Debug for UserInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UserInput")
            .field("username", &self.username)
            .field("display_name", &self.display_name)
            .field("role", &self.role)
            .field("enabled", &self.enabled)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GroupInput {
    pub name: String,
    pub description: Option<String>,
    pub member_user_ids: Vec<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub grantee_type: String,
    pub grantee_id: i64,
    pub permissions: Vec<ConnectionPermission>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AccessPolicy {
    pub access_mode: String,
    pub owner_user_id: Option<i64>,
    pub grants: Vec<Grant>,
}
