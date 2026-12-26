use crate::{
    audit::{NewAuditEvent, append_audit_log_in_tx},
    crypto::{ConfigArchiveCrypto, EncryptedConfigArchive, hex_encode},
    db::{Store, bool_to_int, int_to_bool, sqlite_err},
    mcp_repo::{
        McpSettings, mcp_level_to_str, str_to_mcp_level, validate_mcp_agent_grants_in_tx,
        validate_mcp_settings,
    },
};
use chrono::Utc;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, str::FromStr};
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode,
    McpAccessLevel, PASSWORD_MASK, SshAuthMode, SshTunnelConfig, SshTunnelSummary, ZqlError,
    ZqlResult,
};

/// Decrypted credentials for opening a real database connection or SSH tunnel.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ConnectionSecrets {
    pub password: Option<String>,
    pub ssh_password: Option<String>,
    pub ssh_private_key: Option<String>,
    pub ssh_passphrase: Option<String>,
}

impl std::fmt::Debug for ConnectionSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectionSecrets")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field(
                "ssh_password",
                &self.ssh_password.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "ssh_private_key",
                &self.ssh_private_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "ssh_passphrase",
                &self.ssh_passphrase.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePoolSettings {
    pub maximum_pool_size: i32,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ExportedConnectionPayload {
    name: String,
    db_type: DbType,
    jdbc_url: String,
    username: String,
    password: Option<String>,
    environment: Environment,
    readonly: bool,
    #[serde(default)]
    driver_mode: DriverMode,
    group_name: Option<String>,
    tags: Option<String>,
    default_schema: Option<String>,
    init_sql: Option<String>,
    description: Option<String>,
    ssh: Option<SshTunnelConfig>,
}

impl std::fmt::Debug for ExportedConnectionPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportedConnectionPayload")
            .field("name", &self.name)
            .field("db_type", &self.db_type)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("environment", &self.environment)
            .field("readonly", &self.readonly)
            .field("driver_mode", &self.driver_mode)
            .field("ssh", &self.ssh.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct ExportedMcpAgentConnectionPayload {
    connection_name: String,
    access_level: McpAccessLevel,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ExportedMcpAgentPayload {
    agent_id: String,
    key_hash: String,
    enabled: bool,
    allow_production: bool,
    allow_connection_management: bool,
    #[serde(default)]
    connections: Vec<ExportedMcpAgentConnectionPayload>,
}

impl std::fmt::Debug for ExportedMcpAgentPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportedMcpAgentPayload")
            .field("agent_id", &self.agent_id)
            .field("key_hash", &"<redacted>")
            .field("enabled", &self.enabled)
            .field("allow_production", &self.allow_production)
            .field(
                "allow_connection_management",
                &self.allow_connection_management,
            )
            .field("connections", &self.connections)
            .finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct ExportedMcpPayload {
    settings: McpSettings,
    /// Legacy v1/v2 field retained only for deserializing older archives; never exported or imported
    /// to prevent untrusted archives from expanding the local MCP CORS/Origin allowlist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    allowed_origins: Vec<String>,
    #[serde(default)]
    agents: Vec<ExportedMcpAgentPayload>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct ConfigArchivePayload {
    exported_at: String,
    connections: Vec<ExportedConnectionPayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mcp: Option<ExportedMcpPayload>,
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
            other => Err(ZqlError::bad_request(
                crate::i18n::format_unsupported_archive_conflict(other),
            )),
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

impl Store {
    pub fn list_connections(&self) -> ZqlResult<Vec<ConnectionProfile>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                        group_name, tags, default_schema, init_sql, description,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                        ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                        ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                        driver_mode
                 FROM db_connection
                 ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt.query_map([], map_connection_row).map_err(sqlite_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(sqlite_err)?);
        }
        Ok(out)
    }

    pub fn get_connection(&self, id: i64) -> ZqlResult<ConnectionProfile> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                        group_name, tags, default_schema, init_sql, description,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                        ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                        ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                        driver_mode
                 FROM db_connection WHERE id = ?1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row(params![id], map_connection_row)
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found"))
            })
    }

    pub fn get_connection_by_name(&self, name: &str) -> ZqlResult<Option<ConnectionProfile>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                        group_name, tags, default_schema, init_sql, description,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                        ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                        ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                        driver_mode
                 FROM db_connection WHERE name = ?1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row(params![name.trim()], map_connection_row)
            .optional()
            .map_err(sqlite_err)
    }

    pub fn get_connection_secrets(&self, id: i64) -> ZqlResult<ConnectionSecrets> {
        type EncryptedSecretRow = (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT encrypted_password, ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase
                 FROM db_connection WHERE id = ?1",
            )
            .map_err(sqlite_err)?;
        let row: Option<EncryptedSecretRow> = stmt
            .query_row(params![id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(sqlite_err)?;
        let (pw, ssh_pw, ssh_pk, ssh_pp) = row.ok_or_else(|| {
            ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found"))
        })?;
        Ok(ConnectionSecrets {
            password: self.crypto().decrypt_opt(pw.as_deref())?,
            ssh_password: self.crypto().decrypt_opt(ssh_pw.as_deref())?,
            ssh_private_key: self.crypto().decrypt_opt(ssh_pk.as_deref())?,
            ssh_passphrase: self.crypto().decrypt_opt(ssh_pp.as_deref())?,
        })
    }

    pub fn create_connection(&self, req: &ConnectionRequest) -> ZqlResult<ConnectionProfile> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let id = self.insert_connection(&tx, req)?;
        let profile = query_connection_by_id(&tx, id)?;
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.bump_connections_version();
        Ok(profile)
    }

    fn insert_connection(
        &self,
        conn: &rusqlite::Connection,
        req: &ConnectionRequest,
    ) -> ZqlResult<i64> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request("Connection name cannot be empty"));
        }
        if req.jdbc_url.trim().is_empty() {
            return Err(ZqlError::bad_request("Connection URL cannot be empty"));
        }

        let now = Utc::now().to_rfc3339();
        let enc_pw = encrypt_new_secret(self.crypto(), req.password.as_deref())?;
        let ssh = req.ssh.clone().unwrap_or_default();
        let ssh_enc_pw = encrypt_new_secret(self.crypto(), ssh.password.as_deref())?;
        let ssh_enc_pk = encrypt_new_secret(self.crypto(), ssh.private_key.as_deref())?;
        let ssh_enc_pp = encrypt_new_secret(self.crypto(), ssh.passphrase.as_deref())?;

        conn.execute(
                "INSERT INTO db_connection (
                    name, db_type, jdbc_url, username, encrypted_password,
                    environment, readonly, driver_mode, group_name, tags, default_schema, init_sql, description,
                    ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                    ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                    ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16, ?17, ?18,
                    ?19, ?20, ?21,
                    ?22, ?23, ?24, ?25
                )",
                params![
                    name,
                    req.db_type.code(),
                    req.jdbc_url.trim(),
                    req.username.trim(),
                    enc_pw,
                    env_to_str(req.environment),
                    bool_to_int(req.readonly),
                    req.driver_mode.code(),
                    opt_trimmed(req.group_name.as_deref()),
                    opt_trimmed(req.tags.as_deref()),
                    opt_trimmed(req.default_schema.as_deref()),
                    opt_trimmed(req.init_sql.as_deref()),
                    opt_trimmed(req.description.as_deref()),
                    bool_to_int(ssh.enabled),
                    opt_trimmed(Some(ssh.host.as_str())),
                    i64::from(if ssh.port == 0 { 22 } else { ssh.port }),
                    opt_trimmed(Some(ssh.username.as_str())),
                    ssh_auth_to_str(ssh.auth_mode),
                    ssh_enc_pw,
                    ssh_enc_pk,
                    ssh_enc_pp,
                    opt_trimmed(ssh.server_fingerprint.as_deref()),
                    bool_to_int(ssh.skip_host_key_check),
                    &now,
                    &now,
                ],
            )
            .map_err(|e| map_unique_conn_err(e, name))?;
        Ok(conn.last_insert_rowid())
    }

    pub fn update_connection(
        &self,
        id: i64,
        req: &ConnectionRequest,
    ) -> ZqlResult<ConnectionProfile> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request("Connection name cannot be empty"));
        }
        if req.jdbc_url.trim().is_empty() {
            return Err(ZqlError::bad_request("Connection URL cannot be empty"));
        }

        // Perform read-existing-secrets -> merge/encrypt -> UPDATE -> read-back atomically in one
        // SQLite transaction so concurrent metadata updates and password rotations cannot clobber each other.
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        let old_profile = query_connection_by_id(&tx, id)?;
        let existing_secrets: (Option<String>, Option<String>, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT encrypted_password, ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase
                 FROM db_connection WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found"))
            })?;

        let enc_pw =
            resolve_secret_update(self.crypto(), req.password.as_deref(), existing_secrets.0)?;
        let now = Utc::now().to_rfc3339();

        if let Some(ssh) = req.ssh.as_ref() {
            let ssh_enc_pw =
                resolve_secret_update(self.crypto(), ssh.password.as_deref(), existing_secrets.1)?;
            let ssh_enc_pk = resolve_secret_update(
                self.crypto(),
                ssh.private_key.as_deref(),
                existing_secrets.2,
            )?;
            let ssh_enc_pp = resolve_secret_update(
                self.crypto(),
                ssh.passphrase.as_deref(),
                existing_secrets.3,
            )?;

            tx.execute(
                "UPDATE db_connection SET
                    name = ?1, db_type = ?2, jdbc_url = ?3, username = ?4, encrypted_password = ?5,
                    environment = ?6, readonly = ?7, driver_mode = ?8, group_name = ?9, tags = ?10,
                    default_schema = ?11, init_sql = ?12, description = ?13,
                    ssh_enabled = ?14, ssh_host = ?15, ssh_port = ?16, ssh_username = ?17,
                    ssh_auth_mode = ?18, ssh_encrypted_password = ?19, ssh_encrypted_private_key = ?20,
                    ssh_encrypted_passphrase = ?21, ssh_server_fingerprint = ?22,
                    ssh_skip_host_key_check = ?23, updated_at = ?24
                 WHERE id = ?25",
                params![
                    name,
                    req.db_type.code(),
                    req.jdbc_url.trim(),
                    req.username.trim(),
                    enc_pw,
                    env_to_str(req.environment),
                    bool_to_int(req.readonly),
                    req.driver_mode.code(),
                    opt_trimmed(req.group_name.as_deref()),
                    opt_trimmed(req.tags.as_deref()),
                    opt_trimmed(req.default_schema.as_deref()),
                    opt_trimmed(req.init_sql.as_deref()),
                    opt_trimmed(req.description.as_deref()),
                    bool_to_int(ssh.enabled),
                    opt_trimmed(Some(ssh.host.as_str())),
                    i64::from(if ssh.port == 0 { 22 } else { ssh.port }),
                    opt_trimmed(Some(ssh.username.as_str())),
                    ssh_auth_to_str(ssh.auth_mode),
                    ssh_enc_pw,
                    ssh_enc_pk,
                    ssh_enc_pp,
                    opt_trimmed(ssh.server_fingerprint.as_deref()),
                    bool_to_int(ssh.skip_host_key_check),
                    &now,
                    id,
                ],
            )
            .map_err(|e| map_unique_conn_err(e, name))?;
        } else {
            // Preserve existing SSH configuration & secrets when req.ssh is None
            tx.execute(
                "UPDATE db_connection SET
                    name = ?1, db_type = ?2, jdbc_url = ?3, username = ?4, encrypted_password = ?5,
                    environment = ?6, readonly = ?7, driver_mode = ?8, group_name = ?9, tags = ?10,
                    default_schema = ?11, init_sql = ?12, description = ?13,
                    updated_at = ?14
                 WHERE id = ?15",
                params![
                    name,
                    req.db_type.code(),
                    req.jdbc_url.trim(),
                    req.username.trim(),
                    enc_pw,
                    env_to_str(req.environment),
                    bool_to_int(req.readonly),
                    req.driver_mode.code(),
                    opt_trimmed(req.group_name.as_deref()),
                    opt_trimmed(req.tags.as_deref()),
                    opt_trimmed(req.default_schema.as_deref()),
                    opt_trimmed(req.init_sql.as_deref()),
                    opt_trimmed(req.description.as_deref()),
                    &now,
                    id,
                ],
            )
            .map_err(|e| map_unique_conn_err(e, name))?;
        }

        let updated = query_connection_by_id(&tx, id)?;
        let invalidated_schedules =
            invalidate_scheduled_queries_if_identity_changed(&tx, &old_profile, &updated, &now)?;
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.bump_connections_version();
        if invalidated_schedules > 0 {
            self.bump_schedule_revision();
        }
        Ok(updated)
    }

    pub fn clone_connection(
        &self,
        id: i64,
        new_name: Option<&str>,
    ) -> ZqlResult<ConnectionProfile> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let orig = query_connection_by_id(&tx, id)?;
        let secrets = query_connection_secrets(&tx, self.crypto(), id)?;
        let candidate = match new_name.and_then(|s| {
            let t = s.trim();
            (!t.is_empty()).then_some(t.to_string())
        }) {
            Some(n) => n,
            None => next_clone_name_in_tx(&tx, &orig.name)?,
        };
        let req = ConnectionRequest {
            name: candidate,
            db_type: orig.db_type,
            jdbc_url: orig.jdbc_url,
            username: orig.username,
            password: secrets.password,
            environment: orig.environment,
            readonly: orig.readonly,
            driver_mode: orig.driver_mode,
            group_name: orig.group_name,
            tags: if orig.tags.is_empty() {
                None
            } else {
                Some(orig.tags.join(","))
            },
            default_schema: orig.default_schema,
            init_sql: orig.init_sql,
            description: orig.description,
            ssh: Some(SshTunnelConfig {
                enabled: orig.ssh.enabled,
                host: orig.ssh.host,
                port: orig.ssh.port,
                username: orig.ssh.username,
                auth_mode: orig.ssh.auth_mode,
                password: secrets.ssh_password,
                private_key: secrets.ssh_private_key,
                passphrase: secrets.ssh_passphrase,
                server_fingerprint: orig.ssh.server_fingerprint,
                skip_host_key_check: orig.ssh.skip_host_key_check,
            }),
        };
        let new_id = self.insert_connection(&tx, &req)?;
        let cloned = query_connection_by_id(&tx, new_id)?;
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.bump_connections_version();
        Ok(cloned)
    }

    pub fn delete_connection(&self, id: i64, force: bool) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        if !force {
            let backup_count: i64 = conn
                .query_row(
                    "SELECT COUNT(1) FROM backup_task WHERE connection_id = ?1",
                    params![id],
                    |r| r.get(0),
                )
                .map_err(sqlite_err)?;
            if backup_count > 0 {
                return Err(ZqlError::conflict(
                    ErrorCode::ConnectionHasBackupTasks,
                    format!("Connection {id} still has {backup_count} backup task(s)"),
                ));
            }
        }
        let affected = conn
            .execute("DELETE FROM db_connection WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Connection {id} not found"),
            ));
        }
        self.bump_connections_version();
        Ok(())
    }

    pub fn get_remote_pool_settings(&self) -> ZqlResult<RemotePoolSettings> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT maximum_pool_size, updated_at FROM remote_pool_settings WHERE id = 1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row([], |r| {
            Ok(RemotePoolSettings {
                maximum_pool_size: r.get(0)?,
                updated_at: r.get(1)?,
            })
        })
        .map_err(sqlite_err)
    }

    pub fn update_remote_pool_settings(
        &self,
        maximum_pool_size: i32,
    ) -> ZqlResult<RemotePoolSettings> {
        if !(1..=200).contains(&maximum_pool_size) {
            return Err(ZqlError::bad_request(
                "maximum_pool_size must be between 1 and 200",
            ));
        }
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE remote_pool_settings SET maximum_pool_size = ?1, updated_at = ?2 WHERE id = 1",
            params![maximum_pool_size, &now],
        )
        .map_err(sqlite_err)?;
        Ok(RemotePoolSettings {
            maximum_pool_size,
            updated_at: now,
        })
    }

    /// Export connections (with decrypted credentials) into a PBKDF2 + AES-256-GCM config archive.
    pub fn export_config_archive(
        &self,
        passphrase: &str,
        connection_ids: Option<&[i64]>,
    ) -> ZqlResult<EncryptedConfigArchive> {
        self.export_config_archive_with_options(
            passphrase,
            &ConfigArchiveExportOptions {
                connection_ids: connection_ids.map(|ids| ids.to_vec()),
                include_mcp: false,
                actor: None,
            },
        )
    }

    /// Export connections (and optionally MCP settings / origins / agents) into a PBKDF2 + AES-256-GCM
    /// config archive, appending a `CONNECTION_ARCHIVE_EXPORT` audit event.
    pub fn export_config_archive_with_options(
        &self,
        passphrase: &str,
        options: &ConfigArchiveExportOptions,
    ) -> ZqlResult<EncryptedConfigArchive> {
        let (exported, exported_ids) =
            self.archive_connections(options.connection_ids.as_deref())?;
        let mcp = if options.include_mcp {
            Some(self.archive_mcp_payload(options.connection_ids.as_deref())?)
        } else {
            None
        };
        let agent_count = mcp.as_ref().map_or(0, |m| m.agents.len());
        let origin_count = mcp.as_ref().map_or(0, |m| m.allowed_origins.len());
        let payload = ConfigArchivePayload {
            exported_at: Utc::now().to_rfc3339(),
            connections: exported,
            mcp,
        };
        let json = serde_json::to_string(&payload).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Archive serialize: {e}"),
            )
        })?;
        let archive = ConfigArchiveCrypto::encrypt(&json, passphrase, None)?;

        let actor = normalize_archive_actor(options.actor.as_deref());
        let single_conn_id = (exported_ids.len() == 1).then(|| exported_ids[0]);
        self.append_audit_log(&NewAuditEvent {
            actor: actor.to_string(),
            action: "CONNECTION_ARCHIVE_EXPORT".into(),
            connection_id: single_conn_id,
            target: Some("config_archive".into()),
            detail: Some(format!(
                "connections={}, includeMcp={}, mcpAgents={}, mcpOrigins={}",
                exported_ids.len(),
                options.include_mcp,
                agent_count,
                origin_count
            )),
            ..Default::default()
        })?;
        Ok(archive)
    }

    fn archive_connections(
        &self,
        connection_ids: Option<&[i64]>,
    ) -> ZqlResult<(Vec<ExportedConnectionPayload>, Vec<i64>)> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                        group_name, tags, default_schema, init_sql, description,
                        ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                        ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                        ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                        driver_mode, encrypted_password
                 FROM db_connection
                 ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |row| {
                let profile = map_connection_row(row)?;
                let enc_pw: Option<String> = row.get(25)?;
                let ssh_enc_pw: Option<String> = row.get(17)?;
                let ssh_enc_pk: Option<String> = row.get(18)?;
                let ssh_enc_pp: Option<String> = row.get(19)?;
                Ok((profile, enc_pw, ssh_enc_pw, ssh_enc_pk, ssh_enc_pp))
            })
            .map_err(sqlite_err)?;

        let mut exported = Vec::new();
        let mut exported_ids = Vec::new();
        for r in rows {
            let (profile, enc_pw, ssh_enc_pw, ssh_enc_pk, ssh_enc_pp) = r.map_err(sqlite_err)?;
            if let Some(ids) = connection_ids
                && !ids.contains(&profile.id)
            {
                continue;
            }
            exported_ids.push(profile.id);
            exported.push(ExportedConnectionPayload {
                name: profile.name,
                db_type: profile.db_type,
                jdbc_url: profile.jdbc_url,
                username: profile.username,
                password: self.crypto().decrypt_opt(enc_pw.as_deref())?,
                environment: profile.environment,
                readonly: profile.readonly,
                driver_mode: profile.driver_mode,
                group_name: profile.group_name,
                tags: if profile.tags.is_empty() {
                    None
                } else {
                    Some(profile.tags.join(","))
                },
                default_schema: profile.default_schema,
                init_sql: profile.init_sql,
                description: profile.description,
                ssh: Some(SshTunnelConfig {
                    enabled: profile.ssh.enabled,
                    host: profile.ssh.host,
                    port: profile.ssh.port,
                    username: profile.ssh.username,
                    auth_mode: profile.ssh.auth_mode,
                    password: self.crypto().decrypt_opt(ssh_enc_pw.as_deref())?,
                    private_key: self.crypto().decrypt_opt(ssh_enc_pk.as_deref())?,
                    passphrase: self.crypto().decrypt_opt(ssh_enc_pp.as_deref())?,
                    server_fingerprint: profile.ssh.server_fingerprint,
                    skip_host_key_check: profile.ssh.skip_host_key_check,
                }),
            });
        }
        Ok((exported, exported_ids))
    }

    fn archive_mcp_payload(&self, connection_ids: Option<&[i64]>) -> ZqlResult<ExportedMcpPayload> {
        let settings = self.get_mcp_settings()?;
        // Security boundary (R-15): never export `mcp_allowed_origin` so CORS/Origin allowlists
        // remain strictly host-local and cannot propagate across environments via config archives.
        let allowed_origins = Vec::new();
        let conn = self.lock_conn()?;
        let mut agent_stmt = conn
            .prepare(
                "SELECT agent_id, key_hash, enabled, allow_production, allow_connection_management
                 FROM mcp_agent ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let agent_rows = agent_stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    int_to_bool(r.get(2)?),
                    int_to_bool(r.get(3)?),
                    int_to_bool(r.get(4)?),
                ))
            })
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;

        let mut grant_stmt = conn
            .prepare(
                "SELECT c.name, mac.connection_id, mac.access_level
                 FROM mcp_agent_connection mac
                 JOIN db_connection c ON c.id = mac.connection_id
                 WHERE mac.agent_id = ?1
                 ORDER BY mac.connection_id ASC",
            )
            .map_err(sqlite_err)?;

        let mut agents = Vec::with_capacity(agent_rows.len());
        for (agent_id, key_hash, enabled, allow_production, allow_connection_management) in
            agent_rows
        {
            let grant_rows = grant_stmt
                .query_map(params![&agent_id], |r| {
                    let conn_name: String = r.get(0)?;
                    let conn_id: i64 = r.get(1)?;
                    let level_str: String = r.get(2)?;
                    Ok((conn_name, conn_id, str_to_mcp_level(&level_str)))
                })
                .map_err(sqlite_err)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sqlite_err)?;

            let connections = grant_rows
                .into_iter()
                .filter(|(_, conn_id, _)| connection_ids.is_none_or(|ids| ids.contains(conn_id)))
                .map(
                    |(connection_name, _, access_level)| ExportedMcpAgentConnectionPayload {
                        connection_name,
                        access_level,
                    },
                )
                .collect();

            agents.push(ExportedMcpAgentPayload {
                agent_id,
                key_hash,
                enabled,
                allow_production,
                allow_connection_management,
                connections,
            });
        }

        Ok(ExportedMcpPayload {
            settings,
            allowed_origins,
            agents,
        })
    }

    /// Decrypt and import a config archive into `db_connection` atomically in a single SQLite transaction,
    /// appending tamper-evident audit events (`CONNECTION_ARCHIVE_IMPORT` per imported/updated connection
    /// and summary `CONFIG_ARCHIVE_IMPORT`).
    pub fn import_config_archive(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        overwrite: bool,
    ) -> ZqlResult<ConfigArchiveImportSummary> {
        let strategy = if overwrite {
            ConfigArchiveConflictStrategy::Overwrite
        } else {
            ConfigArchiveConflictStrategy::Skip
        };
        self.import_config_archive_with_options(
            archive,
            passphrase,
            &ConfigArchiveImportOptions {
                conflict_strategy: strategy,
                include_mcp: true,
                actor: None,
            },
        )
    }

    /// Decrypt and import a config archive with conflict strategy (`skip` / `rename` / `overwrite`),
    /// optional MCP payload restoration (remapping `mcp_agent_connection` by connection name),
    /// caller `actor`, and per-connection `CONNECTION_ARCHIVE_IMPORT` + summary `CONFIG_ARCHIVE_IMPORT` audit events.
    pub fn import_config_archive_with_options(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        options: &ConfigArchiveImportOptions,
    ) -> ZqlResult<ConfigArchiveImportSummary> {
        self.import_config_archive_tracking_overwrites(archive, passphrase, options)
            .map(|(summary, _)| summary)
    }

    /// 仅在导入事务提交后返回被覆盖的连接，供运行时精确失效旧会话和缓存。
    pub fn import_config_archive_tracking_overwrites(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        options: &ConfigArchiveImportOptions,
    ) -> ZqlResult<(ConfigArchiveImportSummary, Vec<i64>)> {
        let mut overwritten = Vec::new();
        let json = ConfigArchiveCrypto::decrypt(archive, passphrase)?;
        let payload: ConfigArchivePayload = serde_json::from_str(&json).map_err(|e| {
            ZqlError::bad_request(format!("Invalid config archive payload JSON: {e}"))
        })?;

        // Validate all entries before mutating database
        for item in &payload.connections {
            if item.name.trim().is_empty() {
                return Err(ZqlError::bad_request("Connection name cannot be empty"));
            }
            if item.jdbc_url.trim().is_empty() {
                return Err(ZqlError::bad_request("Connection URL cannot be empty"));
            }
        }
        if options.include_mcp
            && let Some(ref mcp) = payload.mcp
        {
            validate_mcp_settings(&mcp.settings)?;
            for agent in &mcp.agents {
                if agent.agent_id.trim().is_empty() {
                    return Err(ZqlError::bad_request("MCP agent_id cannot be empty"));
                }
                if agent.key_hash.trim().is_empty() {
                    return Err(ZqlError::bad_request(format!(
                        "MCP agent '{}' key_hash cannot be empty",
                        agent.agent_id.trim()
                    )));
                }
            }
        }

        let actor = normalize_archive_actor(options.actor.as_deref());
        let strategy = options.conflict_strategy;
        let now = Utc::now().to_rfc3339();
        let mut summary = ConfigArchiveImportSummary::default();
        // Maps archived connection names ONLY to connections created/overwritten/renamed by THIS
        // import. Skipped local connections are intentionally omitted so external MCP agent grants
        // can never silently bind to pre-existing local connections with the same name.
        let mut connection_name_to_id: HashMap<String, i64> = HashMap::new();
        let mut emitted_audits = Vec::new();
        let mut invalidated_schedules = 0usize;

        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;

            for item in payload.connections {
                let orig_name = item.name.trim().to_string();
                let existing_id: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM db_connection WHERE name = ?1",
                        params![&orig_name],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(sqlite_err)?;

                if let Some(id) = existing_id {
                    match strategy {
                        ConfigArchiveConflictStrategy::Skip => {
                            summary.skipped += 1;
                        }
                        ConfigArchiveConflictStrategy::Overwrite => {
                            let old_profile = query_connection_by_id(&tx, id)?;
                            // Archive Overwrite MUST replace credentials unconditionally (never
                            // retain stale secrets via `resolve_secret_update` when archive has `None`).
                            let enc_pw =
                                encrypt_new_secret(self.crypto(), item.password.as_deref())?;
                            let ssh = item.ssh.clone().unwrap_or_default();
                            let ssh_enc_pw =
                                encrypt_new_secret(self.crypto(), ssh.password.as_deref())?;
                            let ssh_enc_pk =
                                encrypt_new_secret(self.crypto(), ssh.private_key.as_deref())?;
                            let ssh_enc_pp =
                                encrypt_new_secret(self.crypto(), ssh.passphrase.as_deref())?;
                            tx.execute(
                                "UPDATE db_connection SET
                                    name = ?1, db_type = ?2, jdbc_url = ?3, username = ?4, encrypted_password = ?5,
                                    environment = ?6, readonly = ?7, driver_mode = ?8, group_name = ?9, tags = ?10,
                                    default_schema = ?11, init_sql = ?12, description = ?13,
                                    ssh_enabled = ?14, ssh_host = ?15, ssh_port = ?16, ssh_username = ?17,
                                    ssh_auth_mode = ?18, ssh_encrypted_password = ?19, ssh_encrypted_private_key = ?20,
                                    ssh_encrypted_passphrase = ?21, ssh_server_fingerprint = ?22,
                                    ssh_skip_host_key_check = ?23, updated_at = ?24
                                 WHERE id = ?25",
                                params![
                                    &orig_name,
                                    item.db_type.code(),
                                    item.jdbc_url.trim(),
                                    item.username.trim(),
                                    enc_pw,
                                    env_to_str(item.environment),
                                    bool_to_int(item.readonly),
                                    item.driver_mode.code(),
                                    opt_trimmed(item.group_name.as_deref()),
                                    opt_trimmed(item.tags.as_deref()),
                                    opt_trimmed(item.default_schema.as_deref()),
                                    opt_trimmed(item.init_sql.as_deref()),
                                    opt_trimmed(item.description.as_deref()),
                                    bool_to_int(ssh.enabled),
                                    opt_trimmed(Some(ssh.host.as_str())),
                                    i64::from(if ssh.port == 0 { 22 } else { ssh.port }),
                                    opt_trimmed(Some(ssh.username.as_str())),
                                    ssh_auth_to_str(ssh.auth_mode),
                                    ssh_enc_pw,
                                    ssh_enc_pk,
                                    ssh_enc_pp,
                                    opt_trimmed(ssh.server_fingerprint.as_deref()),
                                    bool_to_int(ssh.skip_host_key_check),
                                    &now,
                                    id,
                                ],
                            )
                            .map_err(|e| map_unique_conn_err(e, &orig_name))?;
                            let new_profile = query_connection_by_id(&tx, id)?;
                            invalidated_schedules +=
                                invalidate_scheduled_queries_if_identity_changed(
                                    &tx,
                                    &old_profile,
                                    &new_profile,
                                    &now,
                                )?;
                            summary.updated += 1;
                            overwritten.push(id);
                            connection_name_to_id.insert(orig_name.clone(), id);
                            emitted_audits.push(append_audit_log_in_tx(
                                &tx,
                                &NewAuditEvent {
                                    actor: actor.to_string(),
                                    action: "CONNECTION_ARCHIVE_IMPORT".into(),
                                    connection_id: Some(id),
                                    target: Some(orig_name),
                                    detail: Some("strategy=overwrite".into()),
                                    ..Default::default()
                                },
                            )?);
                        }
                        ConfigArchiveConflictStrategy::Rename => {
                            let final_name = next_import_connection_name(&tx, &orig_name)?;
                            let new_id = insert_archived_connection(
                                &tx,
                                self.crypto(),
                                &final_name,
                                &item,
                                &now,
                            )?;
                            summary.imported += 1;
                            summary.renamed += 1;
                            connection_name_to_id.insert(orig_name.clone(), new_id);
                            emitted_audits.push(append_audit_log_in_tx(
                                &tx,
                                &NewAuditEvent {
                                    actor: actor.to_string(),
                                    action: "CONNECTION_ARCHIVE_IMPORT".into(),
                                    connection_id: Some(new_id),
                                    target: Some(final_name),
                                    detail: Some(format!(
                                        "strategy=rename, originalName={orig_name}"
                                    )),
                                    ..Default::default()
                                },
                            )?);
                        }
                    }
                } else {
                    let new_id =
                        insert_archived_connection(&tx, self.crypto(), &orig_name, &item, &now)?;
                    summary.imported += 1;
                    connection_name_to_id.insert(orig_name.clone(), new_id);
                    emitted_audits.push(append_audit_log_in_tx(
                        &tx,
                        &NewAuditEvent {
                            actor: actor.to_string(),
                            action: "CONNECTION_ARCHIVE_IMPORT".into(),
                            connection_id: Some(new_id),
                            target: Some(orig_name),
                            detail: Some("strategy=create".into()),
                            ..Default::default()
                        },
                    )?);
                }
            }

            if options.include_mcp
                && let Some(mcp) = payload.mcp
            {
                tx.execute(
                    "UPDATE mcp_settings SET
                        enabled = ?1, default_query_rows = ?2, max_query_rows = ?3, max_result_cells = ?4,
                        max_result_text_chars = ?5, max_cell_text_chars = ?6, max_sql_chars = ?7,
                        query_timeout_seconds = ?8, execute_timeout_seconds = ?9, export_max_kilobytes = ?10,
                        script_max_concurrent_per_connection = ?11, metadata_page_size = ?12,
                        max_metadata_page_size = ?13, table_page_size = ?14, max_table_page_size = ?15,
                        session_ttl_minutes = ?16, updated_at = ?17
                     WHERE id = 1",
                    params![
                        bool_to_int(mcp.settings.enabled),
                        mcp.settings.default_query_rows,
                        mcp.settings.max_query_rows,
                        mcp.settings.max_result_cells,
                        mcp.settings.max_result_text_chars,
                        mcp.settings.max_cell_text_chars,
                        mcp.settings.max_sql_chars,
                        mcp.settings.query_timeout_seconds,
                        mcp.settings.execute_timeout_seconds,
                        mcp.settings.export_max_kilobytes,
                        mcp.settings.script_max_concurrent_per_connection,
                        mcp.settings.metadata_page_size,
                        mcp.settings.max_metadata_page_size,
                        mcp.settings.table_page_size,
                        mcp.settings.max_table_page_size,
                        mcp.settings.session_ttl_minutes,
                        &now,
                    ],
                )
                .map_err(sqlite_err)?;
                summary.mcp_settings_imported = true;

                // Security boundary (R-15): deliberately ignore any `allowed_origins` present in
                // legacy archives so imported archives cannot expand local MCP Origin allowlists.
                let _ = mcp.allowed_origins;

                for agent in mcp.agents {
                    let orig_agent_id = agent.agent_id.trim().to_string();
                    let exists: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM mcp_agent WHERE agent_id = ?1)",
                            params![&orig_agent_id],
                            |r| r.get::<_, i64>(0),
                        )
                        .map_err(sqlite_err)?
                        != 0;

                    let target_agent_id = if exists {
                        match strategy {
                            ConfigArchiveConflictStrategy::Skip => {
                                summary.mcp_agents_skipped += 1;
                                continue;
                            }
                            ConfigArchiveConflictStrategy::Overwrite => {
                                tx.execute(
                                    "UPDATE mcp_agent
                                     SET key_hash = ?1, enabled = ?2, allow_production = ?3,
                                         allow_connection_management = ?4, updated_at = ?5
                                     WHERE agent_id = ?6",
                                    params![
                                        agent.key_hash.trim(),
                                        bool_to_int(agent.enabled),
                                        bool_to_int(agent.allow_production),
                                        bool_to_int(agent.allow_connection_management),
                                        &now,
                                        &orig_agent_id,
                                    ],
                                )
                                .map_err(sqlite_err)?;
                                tx.execute(
                                    "DELETE FROM mcp_agent_connection WHERE agent_id = ?1",
                                    params![&orig_agent_id],
                                )
                                .map_err(sqlite_err)?;
                                summary.mcp_agents_updated += 1;
                                orig_agent_id
                            }
                            ConfigArchiveConflictStrategy::Rename => {
                                let renamed_id = next_import_agent_id(&tx, &orig_agent_id)?;
                                tx.execute(
                                    "INSERT INTO mcp_agent (
                                        agent_id, key_hash, enabled, allow_production,
                                        allow_connection_management, created_at, updated_at
                                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                                    params![
                                        &renamed_id,
                                        agent.key_hash.trim(),
                                        bool_to_int(agent.enabled),
                                        bool_to_int(agent.allow_production),
                                        bool_to_int(agent.allow_connection_management),
                                        &now,
                                    ],
                                )
                                .map_err(sqlite_err)?;
                                summary.mcp_agents_imported += 1;
                                renamed_id
                            }
                        }
                    } else {
                        tx.execute(
                            "INSERT INTO mcp_agent (
                                agent_id, key_hash, enabled, allow_production,
                                allow_connection_management, created_at, updated_at
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                            params![
                                &orig_agent_id,
                                agent.key_hash.trim(),
                                bool_to_int(agent.enabled),
                                bool_to_int(agent.allow_production),
                                bool_to_int(agent.allow_connection_management),
                                &now,
                            ],
                        )
                        .map_err(sqlite_err)?;
                        summary.mcp_agents_imported += 1;
                        orig_agent_id
                    };

                    let mut resolved_grants = Vec::new();
                    for grant in agent.connections {
                        let conn_name = grant.connection_name.trim();
                        // Security boundary (R-15): only remap to connections actually imported or
                        // overwritten in this archive; never fall back to `WHERE name = ?1` on
                        // pre-existing local connections.
                        if let Some(conn_id) = connection_name_to_id.get(conn_name).copied() {
                            resolved_grants.push((conn_id, grant.access_level));
                        }
                    }
                    validate_mcp_agent_grants_in_tx(&tx, &resolved_grants)?;
                    for (conn_id, access_level) in resolved_grants {
                        tx.execute(
                            "INSERT OR REPLACE INTO mcp_agent_connection (agent_id, connection_id, access_level)
                             VALUES (?1, ?2, ?3)",
                            params![&target_agent_id, conn_id, mcp_level_to_str(access_level)],
                        )
                        .map_err(sqlite_err)?;
                        summary.mcp_agent_grants_remapped += 1;
                    }
                }
            }

            emitted_audits.push(append_audit_log_in_tx(
                &tx,
                &NewAuditEvent {
                    actor: actor.to_string(),
                    action: "CONFIG_ARCHIVE_IMPORT".into(),
                    connection_id: None,
                    target: Some("config_archive".into()),
                    detail: Some(format!(
                        "imported={}, updated={}, skipped={}, renamed={}, strategy={}, mcpAgentsImported={}, mcpAgentsUpdated={}",
                        summary.imported,
                        summary.updated,
                        summary.skipped,
                        summary.renamed,
                        strategy.as_str(),
                        summary.mcp_agents_imported,
                        summary.mcp_agents_updated
                    )),
                    ..Default::default()
                },
            )?);

            tx.commit().map_err(sqlite_err)?;
        }

        if summary.imported > 0 || summary.updated > 0 || summary.renamed > 0 {
            self.bump_connections_version();
        }
        if invalidated_schedules > 0 {
            self.bump_schedule_revision();
        }
        if summary.mcp_settings_imported || summary.mcp_origins_imported > 0 {
            self.bump_mcp_config_version();
        }
        for entry in &emitted_audits {
            self.dispatch_audit_alert(entry);
        }
        Ok((summary, overwritten))
    }
}

/// Deterministic SHA-256 fingerprint of a connection's identity, target endpoint, environment,
/// and SSH tunnel target. Used to bind scheduled production confirmations so renaming, redirecting,
/// or changing environment invalidates stale confirmations while harmless metadata edits do not.
pub fn connection_confirmation_fingerprint(profile: &ConnectionProfile) -> String {
    let ssh_enabled = if profile.ssh.enabled { "1" } else { "0" };
    let ssh_port = if profile.ssh.port == 0 {
        22u16
    } else {
        profile.ssh.port
    }
    .to_string();
    let fields: [&str; 8] = [
        profile.name.trim(),
        profile.db_type.code(),
        profile.jdbc_url.trim(),
        profile.username.trim(),
        env_to_str(profile.environment),
        ssh_enabled,
        profile.ssh.host.trim(),
        &ssh_port,
    ];
    let mut hasher = Sha256::new();
    for field in fields {
        let bytes = field.as_bytes();
        hasher.update((bytes.len() as u32).to_be_bytes());
        hasher.update(bytes);
    }
    hex_encode(&hasher.finalize())
}

fn invalidate_scheduled_queries_if_identity_changed(
    tx: &Transaction<'_>,
    old_profile: &ConnectionProfile,
    new_profile: &ConnectionProfile,
    now: &str,
) -> ZqlResult<usize> {
    if connection_confirmation_fingerprint(old_profile)
        == connection_confirmation_fingerprint(new_profile)
    {
        return Ok(0);
    }
    if old_profile.environment != Environment::Prod && new_profile.environment != Environment::Prod
    {
        return Ok(0);
    }
    let changed = tx
        .execute(
            "UPDATE scheduled_query
             SET enabled = 0,
                 production_confirmed = 0,
                 confirmed_connection_name = NULL,
                 confirmed_config_fingerprint = NULL,
                 updated_at = ?1
             WHERE connection_id = ?2
               AND (enabled != 0 OR production_confirmed != 0 OR confirmed_connection_name IS NOT NULL OR confirmed_config_fingerprint IS NOT NULL)",
            params![now, new_profile.id],
        )
        .map_err(sqlite_err)?;
    Ok(changed)
}

pub(crate) fn query_connection_by_id(
    conn: &rusqlite::Connection,
    id: i64,
) -> ZqlResult<ConnectionProfile> {
    conn.query_row(
        "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                group_name, tags, default_schema, init_sql, description,
                ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                driver_mode
         FROM db_connection WHERE id = ?1",
        params![id],
        map_connection_row,
    )
    .optional()
    .map_err(sqlite_err)?
    .ok_or_else(|| ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found")))
}

fn query_connection_secrets(
    conn: &rusqlite::Connection,
    crypto: &crate::crypto::CryptoService,
    id: i64,
) -> ZqlResult<ConnectionSecrets> {
    type EncryptedSecretRow = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let row: Option<EncryptedSecretRow> = conn
        .query_row(
            "SELECT encrypted_password, ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase
             FROM db_connection WHERE id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .map_err(sqlite_err)?;
    let (pw, ssh_pw, ssh_pk, ssh_pp) = row.ok_or_else(|| {
        ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found"))
    })?;
    Ok(ConnectionSecrets {
        password: crypto.decrypt_opt(pw.as_deref())?,
        ssh_password: crypto.decrypt_opt(ssh_pw.as_deref())?,
        ssh_private_key: crypto.decrypt_opt(ssh_pk.as_deref())?,
        ssh_passphrase: crypto.decrypt_opt(ssh_pp.as_deref())?,
    })
}

fn next_clone_name_in_tx(tx: &Transaction<'_>, base: &str) -> ZqlResult<String> {
    for i in 1..=1000 {
        let candidate = if i == 1 {
            format!("{base} (Copy)")
        } else {
            format!("{base} (Copy {i})")
        };
        let exists: i64 = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM db_connection WHERE name = ?1)",
                params![&candidate],
                |r| r.get(0),
            )
            .map_err(sqlite_err)?;
        if exists == 0 {
            return Ok(candidate);
        }
    }
    Ok(format!("{base}-{}", uuid::Uuid::new_v4()))
}

fn normalize_archive_actor(actor: Option<&str>) -> &str {
    actor
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("desktop")
}

fn insert_archived_connection(
    tx: &Transaction<'_>,
    crypto: &crate::crypto::CryptoService,
    name: &str,
    item: &ExportedConnectionPayload,
    now: &str,
) -> ZqlResult<i64> {
    let enc_pw = encrypt_new_secret(crypto, item.password.as_deref())?;
    let ssh = item.ssh.clone().unwrap_or_default();
    let ssh_enc_pw = encrypt_new_secret(crypto, ssh.password.as_deref())?;
    let ssh_enc_pk = encrypt_new_secret(crypto, ssh.private_key.as_deref())?;
    let ssh_enc_pp = encrypt_new_secret(crypto, ssh.passphrase.as_deref())?;
    tx.execute(
        "INSERT INTO db_connection (
            name, db_type, jdbc_url, username, encrypted_password,
            environment, readonly, driver_mode, group_name, tags, default_schema, init_sql, description,
            ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
            ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
            ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5,
            ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18,
            ?19, ?20, ?21,
            ?22, ?23, ?24, ?25
        )",
        params![
            name,
            item.db_type.code(),
            item.jdbc_url.trim(),
            item.username.trim(),
            enc_pw,
            env_to_str(item.environment),
            bool_to_int(item.readonly),
            item.driver_mode.code(),
            opt_trimmed(item.group_name.as_deref()),
            opt_trimmed(item.tags.as_deref()),
            opt_trimmed(item.default_schema.as_deref()),
            opt_trimmed(item.init_sql.as_deref()),
            opt_trimmed(item.description.as_deref()),
            bool_to_int(ssh.enabled),
            opt_trimmed(Some(ssh.host.as_str())),
            i64::from(if ssh.port == 0 { 22 } else { ssh.port }),
            opt_trimmed(Some(ssh.username.as_str())),
            ssh_auth_to_str(ssh.auth_mode),
            ssh_enc_pw,
            ssh_enc_pk,
            ssh_enc_pp,
            opt_trimmed(ssh.server_fingerprint.as_deref()),
            bool_to_int(ssh.skip_host_key_check),
            now,
            now,
        ],
    )
    .map_err(|e| map_unique_conn_err(e, name))?;
    Ok(tx.last_insert_rowid())
}

fn next_import_connection_name(tx: &Transaction<'_>, base: &str) -> ZqlResult<String> {
    let locale = zql_core::i18n::current_locale();
    for i in 1..=1000 {
        let candidate = crate::i18n::format_import_rename(base, i, locale);
        let exists: i64 = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM db_connection WHERE name = ?1)",
                params![&candidate],
                |r| r.get(0),
            )
            .map_err(sqlite_err)?;
        if exists == 0 {
            return Ok(candidate);
        }
    }
    Ok(crate::i18n::format_import_rename_uuid(
        base,
        uuid::Uuid::new_v4(),
        locale,
    ))
}

fn next_import_agent_id(tx: &Transaction<'_>, base: &str) -> ZqlResult<String> {
    let locale = zql_core::i18n::current_locale();
    for i in 1..=1000 {
        let candidate = crate::i18n::format_import_rename(base, i, locale);
        let exists: i64 = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM mcp_agent WHERE agent_id = ?1)",
                params![&candidate],
                |r| r.get(0),
            )
            .map_err(sqlite_err)?;
        if exists == 0 {
            return Ok(candidate);
        }
    }
    Ok(crate::i18n::format_import_rename_uuid(
        base,
        uuid::Uuid::new_v4(),
        locale,
    ))
}

fn map_connection_row(row: &Row<'_>) -> rusqlite::Result<ConnectionProfile> {
    let db_type_str: String = row.get(2)?;
    let db_type = DbType::from_str(&db_type_str).unwrap_or(DbType::MySql);
    let env_str: String = row.get(5)?;
    let environment = str_to_env(&env_str);
    let tags_raw: Option<String> = row.get(8)?;
    let tags = tags_raw
        .map(|s| {
            s.split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let ssh_auth_str: Option<String> = row.get(16)?;
    let ssh_enc_pw: Option<String> = row.get(17)?;
    let ssh_enc_pk: Option<String> = row.get(18)?;
    let ssh_enc_pp: Option<String> = row.get(19)?;
    let driver_mode_str: Option<String> = row.get(24)?;
    let driver_mode = driver_mode_str
        .as_deref()
        .and_then(|s| DriverMode::from_str(s).ok())
        .unwrap_or_default();

    Ok(ConnectionProfile {
        id: row.get(0)?,
        name: row.get(1)?,
        db_type,
        jdbc_url: row.get(3)?,
        username: row.get(4)?,
        environment,
        readonly: int_to_bool(row.get(6)?),
        driver_mode,
        group_name: row.get(7)?,
        tags,
        default_schema: row.get(9)?,
        init_sql: row.get(10)?,
        description: row.get(11)?,
        ssh: SshTunnelSummary {
            enabled: int_to_bool(row.get(12)?),
            host: row.get::<_, Option<String>>(13)?.unwrap_or_default(),
            port: row.get::<_, Option<i64>>(14)?.unwrap_or(22).clamp(1, 65535) as u16,
            username: row.get::<_, Option<String>>(15)?.unwrap_or_default(),
            auth_mode: str_to_ssh_auth(ssh_auth_str.as_deref()),
            has_password: ssh_enc_pw.as_deref().is_some_and(|s| !s.is_empty()),
            has_private_key: ssh_enc_pk.as_deref().is_some_and(|s| !s.is_empty()),
            has_passphrase: ssh_enc_pp.as_deref().is_some_and(|s| !s.is_empty()),
            server_fingerprint: row.get(20)?,
            skip_host_key_check: int_to_bool(row.get(21)?),
        },
        created_at: row.get(22)?,
        updated_at: row.get(23)?,
    })
}

pub(crate) fn encrypt_new_secret(
    crypto: &crate::crypto::CryptoService,
    incoming: Option<&str>,
) -> ZqlResult<Option<String>> {
    match incoming {
        Some(s) if !s.is_empty() && s != PASSWORD_MASK => Ok(Some(crypto.encrypt(s)?)),
        _ => Ok(None),
    }
}

/// Preserve existing encrypted secret when `incoming` is `None` or `PASSWORD_MASK` (`"******"`).
/// Empty string `Some("")` explicitly clears the stored secret.
pub(crate) fn resolve_secret_update(
    crypto: &crate::crypto::CryptoService,
    incoming: Option<&str>,
    existing_encrypted: Option<String>,
) -> ZqlResult<Option<String>> {
    match incoming {
        None => Ok(existing_encrypted),
        Some(s) if s == PASSWORD_MASK => Ok(existing_encrypted),
        Some("") => Ok(None),
        Some(s) => Ok(Some(crypto.encrypt(s)?)),
    }
}

fn opt_trimmed(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn env_to_str(env: Environment) -> &'static str {
    match env {
        Environment::Dev => "dev",
        Environment::Test => "test",
        Environment::Prod => "prod",
    }
}

fn str_to_env(s: &str) -> Environment {
    match s.trim().to_ascii_lowercase().as_str() {
        "prod" | "production" => Environment::Prod,
        "test" | "staging" => Environment::Test,
        _ => Environment::Dev,
    }
}

fn ssh_auth_to_str(mode: SshAuthMode) -> &'static str {
    match mode {
        SshAuthMode::Password => "PASSWORD",
        SshAuthMode::PrivateKey => "PRIVATE_KEY",
    }
}

fn str_to_ssh_auth(s: Option<&str>) -> SshAuthMode {
    match s.unwrap_or("PASSWORD").trim().to_ascii_uppercase().as_str() {
        "PRIVATE_KEY" => SshAuthMode::PrivateKey,
        _ => SshAuthMode::Password,
    }
}

fn map_unique_conn_err(err: rusqlite::Error, name: &str) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return ZqlError::conflict(
            ErrorCode::BadRequest,
            format!("Connection name '{name}' already exists"),
        );
    }
    sqlite_err(err)
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn update_connection_with_none_ssh_preserves_existing_ssh_config_and_secrets() {
        let store = Store::open_in_memory("conn-ssh-preserve-key").unwrap();
        let created = store
            .create_connection(&ConnectionRequest {
                name: "bastion-pg".into(),
                db_type: DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://10.0.0.5:5432/app".into(),
                username: "app".into(),
                password: Some("db-pass".into()),
                environment: Environment::Prod,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("public".into()),
                init_sql: None,
                description: None,
                ssh: Some(SshTunnelConfig {
                    enabled: true,
                    host: "bastion.corp".into(),
                    port: 2222,
                    username: "ops".into(),
                    auth_mode: SshAuthMode::Password,
                    password: Some("ssh-secret".into()),
                    private_key: None,
                    passphrase: None,
                    server_fingerprint: Some("SHA256:abc".into()),
                    skip_host_key_check: false,
                }),
            })
            .unwrap();

        let updated = store
            .update_connection(
                created.id,
                &ConnectionRequest {
                    name: "bastion-pg".into(),
                    db_type: DbType::PostgreSql,
                    jdbc_url: "jdbc:postgresql://10.0.0.5:5432/app".into(),
                    username: "app".into(),
                    password: Some(PASSWORD_MASK.into()),
                    environment: Environment::Prod,
                    readonly: true,
                    driver_mode: DriverMode::JdbcAgent,
                    group_name: Some("core".into()),
                    tags: None,
                    default_schema: Some("public".into()),
                    init_sql: None,
                    description: Some("updated".into()),
                    ssh: None,
                },
            )
            .unwrap();

        assert!(updated.readonly);
        assert_eq!(updated.driver_mode, DriverMode::JdbcAgent);
        assert!(updated.ssh.enabled);
        assert_eq!(updated.ssh.host, "bastion.corp");
        assert_eq!(updated.ssh.port, 2222);
        assert_eq!(updated.ssh.username, "ops");
        assert!(updated.ssh.has_password);
        let secrets = store.get_connection_secrets(created.id).unwrap();
        assert_eq!(secrets.password.as_deref(), Some("db-pass"));
        assert_eq!(secrets.ssh_password.as_deref(), Some("ssh-secret"));
    }

    #[test]
    fn import_config_archive_is_atomic_and_writes_audit_log() {
        let store = Store::open_in_memory("conn-archive-atomic-key").unwrap();
        // Build an archive with 1 valid connection + 1 invalid (empty URL) connection
        let bad_payload = ConfigArchivePayload {
            exported_at: Utc::now().to_rfc3339(),
            connections: vec![
                ExportedConnectionPayload {
                    name: "valid-first".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "jdbc:sqlite::memory:".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
                ExportedConnectionPayload {
                    name: "broken-second".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "   ".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Dev,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: None,
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
            ],
            mcp: None,
        };
        let bad_archive = ConfigArchiveCrypto::encrypt(
            &serde_json::to_string(&bad_payload).unwrap(),
            "archive-passphrase-1234",
            None,
        )
        .unwrap();
        assert!(
            store
                .import_config_archive(&bad_archive, "archive-passphrase-1234", true)
                .is_err()
        );
        // Zero connections committed on failure
        assert!(store.list_connections().unwrap().is_empty());

        // Valid archive commits and appends CONFIG_ARCHIVE_IMPORT audit event with valid hash chain
        let good_payload = ConfigArchivePayload {
            exported_at: Utc::now().to_rfc3339(),
            connections: vec![bad_payload.connections[0].clone()],
            mcp: None,
        };
        let good_archive = ConfigArchiveCrypto::encrypt(
            &serde_json::to_string(&good_payload).unwrap(),
            "archive-passphrase-1234",
            None,
        )
        .unwrap();
        let summary = store
            .import_config_archive(&good_archive, "archive-passphrase-1234", true)
            .unwrap();
        assert_eq!(summary.imported, 1);
        assert_eq!(store.list_connections().unwrap().len(), 1);
        let logs = store
            .query_audit_logs(&crate::audit::AuditLogQuery {
                action: Some("CONFIG_ARCHIVE_IMPORT".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(
            store.verify_audit_chain().unwrap().status,
            crate::audit::AuditChainStatus::Valid
        );
    }

    #[test]
    fn v5_retention_days_cursor_schedule_anchor_and_sql_file_committing_handoff() {
        let store = Store::open_in_memory("v5-store-fixes-key").unwrap();
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "prod-orders".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite:/tmp/prod-orders.db".into(),
                username: String::new(),
                password: None,
                environment: Environment::Prod,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        // 1. Backup task retention_days persistence & keyset cursor pagination
        let task = store
            .create_backup_task(&crate::BackupTaskRequest {
                name: "daily".into(),
                connection_id: conn.id,
                scope: "DATABASE".into(),
                backup_method: "LOGICAL".into(),
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(task.retention_days, None);
        assert!(
            store
                .set_backup_task_retention_days(task.id, Some(0))
                .is_err()
        );
        let updated = store
            .set_backup_task_retention_days(task.id, Some(45))
            .unwrap();
        assert_eq!(updated.retention_days, Some(45));
        assert_eq!(
            store.get_backup_task(task.id).unwrap().retention_days,
            Some(45)
        );

        let mut ids = Vec::new();
        for i in 0..5 {
            let rec = store
                .insert_backup_history(&crate::BackupHistoryRecord {
                    id: 0,
                    task_id: task.id,
                    connection_id: conn.id,
                    status: "SUCCESS".into(),
                    message: Some(format!("run-{i}")),
                    file_path: None,
                    remote_path: None,
                    storage_profile_id: None,
                    staging_file_path: None,
                    upload_status: None,
                    file_size: Some(1),
                    checksum_sha256: None,
                    cancel_requested: false,
                    started_at: Utc::now().to_rfc3339(),
                    finished_at: Some(Utc::now().to_rfc3339()),
                })
                .unwrap();
            ids.push(rec.id);
        }
        let page1 = store
            .list_backup_history_before_id(task.id, None, 2)
            .unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].id, ids[4]);
        assert_eq!(page1[1].id, ids[3]);
        // Delete row from page1 and scan next page -> cursor never skips or duplicates
        store.delete_backup_history(task.id, ids[3]).unwrap();
        let page2 = store
            .list_backup_history_before_id(task.id, Some(page1[1].id), 2)
            .unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].id, ids[2]);
        assert_eq!(page2[1].id, ids[1]);

        // 2. Scheduled query confirmation anchor invalidates on rename/redirect, survives metadata edit
        let sq = store
            .create_scheduled_query(
                conn.id,
                "export-orders",
                "SELECT 1",
                "csv",
                "0 * * * *",
                "UTC",
                true,
                true,
            )
            .unwrap();
        let anchor = store
            .get_scheduled_query_confirmation_anchor(sq.id)
            .unwrap();
        assert!(anchor.enabled && anchor.production_confirmed);
        assert_eq!(
            anchor.confirmed_connection_name.as_deref(),
            Some("prod-orders")
        );
        assert_eq!(
            anchor.confirmed_config_fingerprint.as_deref(),
            Some(connection_confirmation_fingerprint(&conn).as_str())
        );

        // Description-only change preserves enabled & anchor
        store
            .update_connection(
                conn.id,
                &ConnectionRequest {
                    name: "prod-orders".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "jdbc:sqlite:/tmp/prod-orders.db".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Prod,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: Some("tier1".into()),
                    default_schema: Some("main".into()),
                    init_sql: None,
                    description: Some("harmless note".into()),
                    ssh: None,
                },
            )
            .unwrap();
        let after_meta = store
            .get_scheduled_query_confirmation_anchor(sq.id)
            .unwrap();
        assert!(after_meta.enabled && after_meta.production_confirmed);

        // Rename pauses task & clears confirmation anchor
        store
            .update_connection(
                conn.id,
                &ConnectionRequest {
                    name: "prod-orders-renamed".into(),
                    db_type: DbType::Sqlite,
                    jdbc_url: "jdbc:sqlite:/tmp/prod-orders.db".into(),
                    username: String::new(),
                    password: None,
                    environment: Environment::Prod,
                    readonly: false,
                    driver_mode: DriverMode::Auto,
                    group_name: None,
                    tags: None,
                    default_schema: Some("main".into()),
                    init_sql: None,
                    description: None,
                    ssh: None,
                },
            )
            .unwrap();
        let after_rename = store
            .get_scheduled_query_confirmation_anchor(sq.id)
            .unwrap();
        assert!(!after_rename.enabled);
        assert!(!after_rename.production_confirmed);
        assert_eq!(after_rename.confirmed_connection_name, None);
        assert_eq!(after_rename.confirmed_config_fingerprint, None);

        // 3. SQL file committing handoff race: cancel before committing wins; once committing, phase holds
        let file1 = store
            .create_sql_file_execution(&crate::SqlFileExecutionRecord {
                connection_id: conn.id,
                connection_name: "prod-orders-renamed".into(),
                target_db_type: "sqlite".into(),
                file_name: "a.sql".into(),
                file_path: "/tmp/a.sql".into(),
                file_size: 10,
                checksum_sha256: "abc".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "SCRIPT".into(),
                end_of_file_action: "COMMIT".into(),
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                actor: "tester".into(),
                created_at: Utc::now().to_rfc3339(),
                ..Default::default()
            })
            .unwrap();
        store.request_sql_file_cancel(file1.id).unwrap();
        assert!(
            !store.mark_sql_file_execution_committing(file1.id).unwrap(),
            "cancel persisted before COMMITTING must prevent entering COMMITTING"
        );

        let file2 = store
            .create_sql_file_execution(&crate::SqlFileExecutionRecord {
                connection_id: conn.id,
                connection_name: "prod-orders-renamed".into(),
                target_db_type: "sqlite".into(),
                file_name: "b.sql".into(),
                file_path: "/tmp/b.sql".into(),
                file_size: 10,
                checksum_sha256: "def".into(),
                detected_charset: "UTF-8".into(),
                transaction_mode: "SCRIPT".into(),
                end_of_file_action: "COMMIT".into(),
                status: "RUNNING".into(),
                phase: Some("EXECUTING".into()),
                actor: "tester".into(),
                created_at: Utc::now().to_rfc3339(),
                ..Default::default()
            })
            .unwrap();
        assert!(store.mark_sql_file_execution_committing(file2.id).unwrap());
        store.request_sql_file_cancel(file2.id).unwrap();
        let reloaded = store.get_sql_file_execution(file2.id).unwrap();
        assert_eq!(reloaded.phase.as_deref(), Some("COMMITTING"));
        assert!(reloaded.cancel_requested);
    }
}
