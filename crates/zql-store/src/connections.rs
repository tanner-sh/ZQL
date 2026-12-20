pub mod archive;
use crate::{
    audit::{NewAuditEvent, append_audit_log_in_tx},
    crypto::{ConfigArchiveCrypto, EncryptedConfigArchive},
    db::{Store, bool_to_int, int_to_bool, sqlite_err},
};
use chrono::Utc;
use zql_core::{
    ConnectionProfile, ConnectionRequest, DbType, DriverMode, Environment, ErrorCode, ZqlError,
    ZqlResult, PASSWORD_MASK, SshAuthMode, SshTunnelConfig, SshTunnelSummary,
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::str::FromStr;

/// Decrypted credentials for opening a real database connection or SSH tunnel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectionSecrets {
    pub password: Option<String>,
    pub ssh_password: Option<String>,
    pub ssh_private_key: Option<String>,
    pub ssh_passphrase: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemotePoolSettings {
    pub maximum_pool_size: i32,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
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

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
struct ConfigArchivePayload {
    exported_at: String,
    connections: Vec<ExportedConnectionPayload>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigArchiveImportSummary {
    pub imported: usize,
    pub updated: usize,
    pub skipped: usize,
}

impl Store {
    pub fn list_connections(&self) -> ZqlResult<Vec<ConnectionProfile>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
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
        let rows = stmt
            .query_map([], map_connection_row)
            .map_err(sqlite_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(sqlite_err)?);
        }
        Ok(out)
    }

    pub fn get_connection(&self, id: i64) -> ZqlResult<ConnectionProfile> {
        let conn = self.lock_conn()?;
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

    pub fn get_connection_by_name(&self, name: &str) -> ZqlResult<Option<ConnectionProfile>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT id, name, db_type, jdbc_url, username, environment, readonly,
                    group_name, tags, default_schema, init_sql, description,
                    ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_mode,
                    ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase,
                    ssh_server_fingerprint, ssh_skip_host_key_check, created_at, updated_at,
                    driver_mode
             FROM db_connection WHERE name = ?1",
            params![name.trim()],
            map_connection_row,
        )
        .optional()
        .map_err(sqlite_err)
    }

    pub fn get_connection_secrets(&self, id: i64) -> ZqlResult<ConnectionSecrets> {
        type EncryptedSecretRow = (Option<String>, Option<String>, Option<String>, Option<String>);
        let conn = self.lock_conn()?;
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
            password: self.crypto().decrypt_opt(pw.as_deref())?,
            ssh_password: self.crypto().decrypt_opt(ssh_pw.as_deref())?,
            ssh_private_key: self.crypto().decrypt_opt(ssh_pk.as_deref())?,
            ssh_passphrase: self.crypto().decrypt_opt(ssh_pp.as_deref())?,
        })
    }

    pub fn create_connection(&self, req: &ConnectionRequest) -> ZqlResult<ConnectionProfile> {
        let id = self.insert_connection(&*self.lock_conn()?,req)?;
        self.get_connection(id)
    }

    fn insert_connection(&self,conn:&rusqlite::Connection,req:&ConnectionRequest)->ZqlResult<i64>{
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

    pub fn update_connection(&self, id: i64, req: &ConnectionRequest) -> ZqlResult<ConnectionProfile> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request("Connection name cannot be empty"));
        }
        if req.jdbc_url.trim().is_empty() {
            return Err(ZqlError::bad_request("Connection URL cannot be empty"));
        }

        let existing_secrets: (Option<String>, Option<String>, Option<String>, Option<String>) = {
            let conn = self.lock_conn()?;
            conn.query_row(
                "SELECT encrypted_password, ssh_encrypted_password, ssh_encrypted_private_key, ssh_encrypted_passphrase
                 FROM db_connection WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Connection {id} not found"))
            })?
        };

        let enc_pw = resolve_secret_update(self.crypto(), req.password.as_deref(), existing_secrets.0)?;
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

            let conn = self.lock_conn()?;
            conn.execute(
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
            let conn = self.lock_conn()?;
            conn.execute(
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

        self.get_connection(id)
    }

    pub fn clone_connection(&self, id: i64, new_name: Option<&str>) -> ZqlResult<ConnectionProfile> {
        let orig = self.get_connection(id)?;
        let secrets = self.get_connection_secrets(id)?;
        let candidate = match new_name.and_then(|s| {
            let t = s.trim();
            (!t.is_empty()).then_some(t.to_string())
        }) {
            Some(n) => n,
            None => self.next_clone_name(&orig.name)?,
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
        self.create_connection(&req)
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
        Ok(())
    }

    fn next_clone_name(&self, base: &str) -> ZqlResult<String> {
        for i in 1..=1000 {
            let candidate = if i == 1 {
                format!("{base} (Copy)")
            } else {
                format!("{base} (Copy {i})")
            };
            if self.get_connection_by_name(&candidate)?.is_none() {
                return Ok(candidate);
            }
        }
        Ok(format!("{base}-{}", uuid::Uuid::new_v4()))
    }

    pub fn get_remote_pool_settings(&self) -> ZqlResult<RemotePoolSettings> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT maximum_pool_size, updated_at FROM remote_pool_settings WHERE id = 1",
            [],
            |r| {
                Ok(RemotePoolSettings {
                    maximum_pool_size: r.get(0)?,
                    updated_at: r.get(1)?,
                })
            },
        )
        .map_err(sqlite_err)
    }

    pub fn update_remote_pool_settings(&self, maximum_pool_size: i32) -> ZqlResult<RemotePoolSettings> {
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
        let exported=self.archive_connections(connection_ids)?;
        let payload = ConfigArchivePayload {
            exported_at: Utc::now().to_rfc3339(),
            connections: exported,
        };
        let json = serde_json::to_string(&payload).map_err(|e| {
            ZqlError::new(500, ErrorCode::InternalError, format!("Archive serialize: {e}"))
        })?;
        ConfigArchiveCrypto::encrypt(&json, passphrase, None)
    }

    fn archive_connections(&self,connection_ids:Option<&[i64]>)->ZqlResult<Vec<ExportedConnectionPayload>>{
        let all = self.list_connections()?;
        let mut exported = Vec::new();
        for profile in all {
            if let Some(ids) = connection_ids
                && !ids.contains(&profile.id)
            {
                continue;
            }
            let secrets = self.get_connection_secrets(profile.id)?;
            exported.push(ExportedConnectionPayload {
                name: profile.name,
                db_type: profile.db_type,
                jdbc_url: profile.jdbc_url,
                username: profile.username,
                password: secrets.password,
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
                    password: secrets.ssh_password,
                    private_key: secrets.ssh_private_key,
                    passphrase: secrets.ssh_passphrase,
                    server_fingerprint: profile.ssh.server_fingerprint,
                    skip_host_key_check: profile.ssh.skip_host_key_check,
                }),
            });
        }
        Ok(exported)
    }

    /// Decrypt and import a config archive into `db_connection` atomically in a single SQLite transaction,
    /// appending a tamper-evident `CONFIG_ARCHIVE_IMPORT` audit event.
    pub fn import_config_archive(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        overwrite: bool,
    ) -> ZqlResult<ConfigArchiveImportSummary> {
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

        let now = Utc::now().to_rfc3339();
        let mut summary = ConfigArchiveImportSummary {
            imported: 0,
            updated: 0,
            skipped: 0,
        };

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        for item in payload.connections {
            let name = item.name.trim();
            type ExistingRow = (
                i64,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            );
            let existing: Option<ExistingRow> = tx
                .query_row(
                    "SELECT id, encrypted_password, ssh_encrypted_password,
                            ssh_encrypted_private_key, ssh_encrypted_passphrase
                     FROM db_connection WHERE name = ?1",
                    params![name],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(sqlite_err)?;

            if let Some((id, ex_pw, ex_ssh_pw, ex_ssh_pk, ex_ssh_pp)) = existing {
                if overwrite {
                    let enc_pw = resolve_secret_update(self.crypto(), item.password.as_deref(), ex_pw)?;
                    if let Some(ssh) = item.ssh.as_ref() {
                        let ssh_enc_pw = resolve_secret_update(
                            self.crypto(),
                            ssh.password.as_deref(),
                            ex_ssh_pw,
                        )?;
                        let ssh_enc_pk = resolve_secret_update(
                            self.crypto(),
                            ssh.private_key.as_deref(),
                            ex_ssh_pk,
                        )?;
                        let ssh_enc_pp = resolve_secret_update(
                            self.crypto(),
                            ssh.passphrase.as_deref(),
                            ex_ssh_pp,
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
                        .map_err(|e| map_unique_conn_err(e, name))?;
                    } else {
                        tx.execute(
                            "UPDATE db_connection SET
                                name = ?1, db_type = ?2, jdbc_url = ?3, username = ?4, encrypted_password = ?5,
                                environment = ?6, readonly = ?7, driver_mode = ?8, group_name = ?9, tags = ?10,
                                default_schema = ?11, init_sql = ?12, description = ?13,
                                updated_at = ?14
                             WHERE id = ?15",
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
                                &now,
                                id,
                            ],
                        )
                        .map_err(|e| map_unique_conn_err(e, name))?;
                    }
                    summary.updated += 1;
                } else {
                    summary.skipped += 1;
                }
            } else {
                let enc_pw = encrypt_new_secret(self.crypto(), item.password.as_deref())?;
                let ssh = item.ssh.unwrap_or_default();
                let ssh_enc_pw = encrypt_new_secret(self.crypto(), ssh.password.as_deref())?;
                let ssh_enc_pk = encrypt_new_secret(self.crypto(), ssh.private_key.as_deref())?;
                let ssh_enc_pp = encrypt_new_secret(self.crypto(), ssh.passphrase.as_deref())?;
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
                        &now,
                        &now,
                    ],
                )
                .map_err(|e| map_unique_conn_err(e, name))?;
                summary.imported += 1;
            }
        }

        append_audit_log_in_tx(
            &tx,
            &NewAuditEvent {
                actor: "desktop".into(),
                action: "CONFIG_ARCHIVE_IMPORT".into(),
                connection_id: None,
                target: Some("config_archive".into()),
                detail: Some(format!(
                    "imported={}, updated={}, skipped={}, overwrite={overwrite}",
                    summary.imported, summary.updated, summary.skipped
                )),
                ..Default::default()
            },
        )?;

        tx.commit().map_err(sqlite_err)?;
        Ok(summary)
    }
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
}
