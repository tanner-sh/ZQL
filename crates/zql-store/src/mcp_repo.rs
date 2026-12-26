use crate::{
    crypto::{CryptoService, hex_encode},
    db::{Store, bool_to_int, int_to_bool, sqlite_err},
    i18n::StoreMsg,
};
use chrono::Utc;
use rand::Rng;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use zql_core::{ErrorCode, McpAccessLevel, ZqlError, ZqlResult};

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
        return Err(ZqlError::bad_request(
            StoreMsg::McpSettingsOutOfRange.text(),
        ));
    }
    Ok(())
}

/// Validate MCP connection grants inside a transaction: reject duplicate connection IDs,
/// missing connections, and any non-`ReadOnly` grant targeting a `readonly` connection.
pub(crate) fn validate_mcp_agent_grants_in_tx(
    tx: &Transaction<'_>,
    grants: &[(i64, McpAccessLevel)],
) -> ZqlResult<()> {
    let mut seen = HashSet::with_capacity(grants.len());
    for &(conn_id, level) in grants {
        if !seen.insert(conn_id) {
            return Err(ZqlError::bad_request(
                StoreMsg::McpDuplicateConnectionGrant.text(),
            ));
        }
        let readonly_opt: Option<i64> = tx
            .query_row(
                "SELECT readonly FROM db_connection WHERE id = ?1",
                params![conn_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(sqlite_err)?;
        let Some(readonly) = readonly_opt else {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Connection {conn_id} not found"),
            ));
        };
        if int_to_bool(readonly) && level != McpAccessLevel::ReadOnly {
            return Err(ZqlError::bad_request(
                StoreMsg::McpReadonlyConnectionWriteDenied.text(),
            ));
        }
    }
    Ok(())
}

impl Store {
    pub fn get_mcp_settings(&self) -> ZqlResult<McpSettings> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT enabled, default_query_rows, max_query_rows, max_result_cells,
                        max_result_text_chars, max_cell_text_chars, max_sql_chars,
                        query_timeout_seconds, execute_timeout_seconds, export_max_kilobytes,
                        script_max_concurrent_per_connection, metadata_page_size, max_metadata_page_size,
                        table_page_size, max_table_page_size, session_ttl_minutes, created_at, updated_at
                 FROM mcp_settings WHERE id = 1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row([], |r| {
            Ok(McpSettings {
                enabled: int_to_bool(r.get(0)?),
                default_query_rows: r.get(1)?,
                max_query_rows: r.get(2)?,
                max_result_cells: r.get(3)?,
                max_result_text_chars: r.get(4)?,
                max_cell_text_chars: r.get(5)?,
                max_sql_chars: r.get(6)?,
                query_timeout_seconds: r.get(7)?,
                execute_timeout_seconds: r.get(8)?,
                export_max_kilobytes: r.get(9)?,
                script_max_concurrent_per_connection: r.get(10)?,
                metadata_page_size: r.get(11)?,
                max_metadata_page_size: r.get(12)?,
                table_page_size: r.get(13)?,
                max_table_page_size: r.get(14)?,
                session_ttl_minutes: r.get(15)?,
                created_at: r.get(16)?,
                updated_at: r.get(17)?,
            })
        })
        .map_err(sqlite_err)
    }

    pub fn update_mcp_settings(&self, settings: &McpSettings) -> ZqlResult<McpSettings> {
        self.save_mcp_configuration(settings, None)
    }

    pub fn save_mcp_configuration(
        &self,
        settings: &McpSettings,
        origins: Option<&[String]>,
    ) -> ZqlResult<McpSettings> {
        validate_mcp_settings(settings)?;
        let now = Utc::now().to_rfc3339();
        {
            let mut guard = self.lock_conn()?;
            let conn = guard.transaction().map_err(sqlite_err)?;
            conn.execute(
                "UPDATE mcp_settings SET
                    enabled = ?1, default_query_rows = ?2, max_query_rows = ?3, max_result_cells = ?4,
                    max_result_text_chars = ?5, max_cell_text_chars = ?6, max_sql_chars = ?7,
                    query_timeout_seconds = ?8, execute_timeout_seconds = ?9, export_max_kilobytes = ?10,
                    script_max_concurrent_per_connection = ?11, metadata_page_size = ?12,
                    max_metadata_page_size = ?13, table_page_size = ?14, max_table_page_size = ?15,
                    session_ttl_minutes = ?16, updated_at = ?17
                 WHERE id = 1",
                params![
                    bool_to_int(settings.enabled),
                    settings.default_query_rows,
                    settings.max_query_rows,
                    settings.max_result_cells,
                    settings.max_result_text_chars,
                    settings.max_cell_text_chars,
                    settings.max_sql_chars,
                    settings.query_timeout_seconds,
                    settings.execute_timeout_seconds,
                    settings.export_max_kilobytes,
                    settings.script_max_concurrent_per_connection,
                    settings.metadata_page_size,
                    settings.max_metadata_page_size,
                    settings.table_page_size,
                    settings.max_table_page_size,
                    settings.session_ttl_minutes,
                    &now,
                ],
            )
            .map_err(sqlite_err)?;
            if let Some(origins) = origins {
                conn.execute("DELETE FROM mcp_allowed_origin", [])
                    .map_err(sqlite_err)?;
                for origin in origins {
                    conn.execute(
                        "INSERT OR IGNORE INTO mcp_allowed_origin(origin) VALUES (?1)",
                        [origin],
                    )
                    .map_err(sqlite_err)?;
                }
            }
            conn.commit().map_err(sqlite_err)?;
        }
        self.bump_mcp_config_version();
        self.get_mcp_settings()
    }

    pub fn create_mcp_agent(
        &self,
        agent_id: &str,
        allow_production: bool,
        allow_connection_management: bool,
        grants: &[(i64, McpAccessLevel)],
    ) -> ZqlResult<McpAgentCreated> {
        let agent_id = agent_id.trim();
        if agent_id.is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::McpAgentIdEmpty.text()));
        }
        let api_key = generate_mcp_key();
        let key_hash = CryptoService::sha256_hex(api_key.as_bytes());
        let now = Utc::now().to_rfc3339();
        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            validate_mcp_agent_grants_in_tx(&tx, grants)?;
            tx.execute(
                "INSERT INTO mcp_agent (agent_id, key_hash, enabled, allow_production, allow_connection_management, created_at, updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?5)",
                params![
                    agent_id,
                    &key_hash,
                    bool_to_int(allow_production),
                    bool_to_int(allow_connection_management),
                    &now
                ],
            )
            .map_err(map_unique_agent_err)?;
            for &(conn_id, level) in grants {
                tx.execute(
                    "INSERT INTO mcp_agent_connection (agent_id, connection_id, access_level) VALUES (?1, ?2, ?3)",
                    params![agent_id, conn_id, mcp_level_to_str(level)],
                )
                .map_err(sqlite_err)?;
            }
            tx.commit().map_err(sqlite_err)?;
        }
        let agent = self.get_mcp_agent(agent_id)?;
        Ok(McpAgentCreated { agent, api_key })
    }

    pub fn get_mcp_agent(&self, agent_id: &str) -> ZqlResult<McpAgentRecord> {
        let conn = self.lock_read_conn()?;
        let base = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, agent_id, enabled, allow_production, allow_connection_management, created_at, updated_at
                     FROM mcp_agent WHERE agent_id = ?1",
                )
                .map_err(sqlite_err)?;
            stmt.query_row(params![agent_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    int_to_bool(r.get(2)?),
                    int_to_bool(r.get(3)?),
                    int_to_bool(r.get(4)?),
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("MCP agent '{agent_id}' not found"),
                )
            })?
        };
        let connections = load_agent_connections(&conn, &base.1)?;
        Ok(McpAgentRecord {
            id: base.0,
            agent_id: base.1,
            enabled: base.2,
            allow_production: base.3,
            allow_connection_management: base.4,
            connections,
            created_at: base.5,
            updated_at: base.6,
        })
    }

    pub fn list_mcp_agents(&self) -> ZqlResult<Vec<McpAgentRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, agent_id, enabled, allow_production, allow_connection_management, created_at, updated_at
                 FROM mcp_agent ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    int_to_bool(r.get(2)?),
                    int_to_bool(r.get(3)?),
                    int_to_bool(r.get(4)?),
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;

        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let connections = load_agent_connections(&conn, &row.1)?;
            out.push(McpAgentRecord {
                id: row.0,
                agent_id: row.1,
                enabled: row.2,
                allow_production: row.3,
                allow_connection_management: row.4,
                connections,
                created_at: row.5,
                updated_at: row.6,
            });
        }
        Ok(out)
    }

    pub fn rotate_mcp_agent_key(&self, agent_id: &str) -> ZqlResult<String> {
        let new_key = generate_mcp_key();
        let key_hash = CryptoService::sha256_hex(new_key.as_bytes());
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE mcp_agent SET key_hash = ?1, updated_at = ?2 WHERE agent_id = ?3",
                params![&key_hash, &now, agent_id],
            )
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("MCP agent '{agent_id}' not found"),
            ));
        }
        Ok(new_key)
    }

    pub fn verify_mcp_agent_key(&self, api_key: &str) -> ZqlResult<Option<McpAgentRecord>> {
        let trimmed = api_key.trim();
        let (expected, secret) = match trimmed.rsplit_once('.') {
            Some((agent, key)) => (Some(agent), key),
            None => (None, trimmed),
        };
        let key_hash = CryptoService::sha256_hex(secret.as_bytes());
        let conn = self.lock_read_conn()?;
        let base = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, agent_id, enabled, allow_production, allow_connection_management, created_at, updated_at
                     FROM mcp_agent
                     WHERE key_hash = ?1 AND enabled = 1 AND (?2 IS NULL OR agent_id = ?2)",
                )
                .map_err(sqlite_err)?;
            stmt.query_row(params![&key_hash, expected], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    int_to_bool(r.get(2)?),
                    int_to_bool(r.get(3)?),
                    int_to_bool(r.get(4)?),
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .optional()
            .map_err(sqlite_err)?
        };
        let Some(row) = base else {
            return Ok(None);
        };
        let connections = load_agent_connections(&conn, &row.1)?;
        Ok(Some(McpAgentRecord {
            id: row.0,
            agent_id: row.1,
            enabled: row.2,
            allow_production: row.3,
            allow_connection_management: row.4,
            connections,
            created_at: row.5,
            updated_at: row.6,
        }))
    }

    pub fn set_mcp_agent_connections(
        &self,
        agent_id: &str,
        grants: &[(i64, McpAccessLevel)],
    ) -> ZqlResult<McpAgentRecord> {
        self.save_mcp_agent(agent_id, grants, None)
    }

    pub fn save_mcp_agent(
        &self,
        agent_id: &str,
        grants: &[(i64, McpAccessLevel)],
        flags: Option<(bool, bool, bool)>,
    ) -> ZqlResult<McpAgentRecord> {
        let now = Utc::now().to_rfc3339();
        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let exists: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM mcp_agent WHERE agent_id = ?1)",
                    params![agent_id],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(sqlite_err)?
                != 0;
            if !exists {
                return Err(ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("MCP agent '{agent_id}' not found"),
                ));
            }
            validate_mcp_agent_grants_in_tx(&tx, grants)?;
            if let Some((enabled, production, management)) = flags {
                tx.execute(
                    "UPDATE mcp_agent SET enabled=?1, allow_production=?2,
                     allow_connection_management=?3, updated_at=?4 WHERE agent_id=?5",
                    params![
                        bool_to_int(enabled),
                        bool_to_int(production),
                        bool_to_int(management),
                        &now,
                        agent_id
                    ],
                )
                .map_err(sqlite_err)?;
            } else {
                tx.execute(
                    "UPDATE mcp_agent SET updated_at = ?1 WHERE agent_id = ?2",
                    params![&now, agent_id],
                )
                .map_err(sqlite_err)?;
            }
            tx.execute(
                "DELETE FROM mcp_agent_connection WHERE agent_id = ?1",
                params![agent_id],
            )
            .map_err(sqlite_err)?;
            for &(conn_id, level) in grants {
                tx.execute(
                    "INSERT INTO mcp_agent_connection (agent_id, connection_id, access_level) VALUES (?1, ?2, ?3)",
                    params![agent_id, conn_id, mcp_level_to_str(level)],
                )
                .map_err(sqlite_err)?;
            }
            tx.commit().map_err(sqlite_err)?;
        }
        self.get_mcp_agent(agent_id)
    }

    pub fn update_mcp_agent_flags(
        &self,
        agent_id: &str,
        enabled: bool,
        allow_production: bool,
        allow_connection_management: bool,
    ) -> ZqlResult<McpAgentRecord> {
        let now = Utc::now().to_rfc3339();
        {
            let conn = self.lock_conn()?;
            let affected = conn
                .execute(
                    "UPDATE mcp_agent SET enabled = ?1, allow_production = ?2, allow_connection_management = ?3, updated_at = ?4 WHERE agent_id = ?5",
                    params![
                        bool_to_int(enabled),
                        bool_to_int(allow_production),
                        bool_to_int(allow_connection_management),
                        &now,
                        agent_id
                    ],
                )
                .map_err(sqlite_err)?;
            if affected == 0 {
                return Err(ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("MCP agent '{agent_id}' not found"),
                ));
            }
        }
        self.get_mcp_agent(agent_id)
    }

    pub fn delete_mcp_agent(&self, agent_id: &str) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM mcp_agent WHERE agent_id = ?1",
            params![agent_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    // ── Allowed Origins ──────────────────────────────────────────────────────────

    pub fn list_mcp_allowed_origins(&self) -> ZqlResult<Vec<String>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached("SELECT origin FROM mcp_allowed_origin ORDER BY origin ASC")
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn add_mcp_allowed_origin(&self, origin: &str) -> ZqlResult<()> {
        let origin = origin.trim();
        if origin.is_empty() {
            return Err(ZqlError::bad_request("Origin cannot be empty"));
        }
        {
            let conn = self.lock_conn()?;
            conn.execute(
                "INSERT OR IGNORE INTO mcp_allowed_origin (origin) VALUES (?1)",
                params![origin],
            )
            .map_err(sqlite_err)?;
        }
        self.bump_mcp_config_version();
        Ok(())
    }

    pub fn remove_mcp_allowed_origin(&self, origin: &str) -> ZqlResult<()> {
        {
            let conn = self.lock_conn()?;
            conn.execute(
                "DELETE FROM mcp_allowed_origin WHERE origin = ?1",
                params![origin.trim()],
            )
            .map_err(sqlite_err)?;
        }
        self.bump_mcp_config_version();
        Ok(())
    }
}

fn load_agent_connections(
    conn: &rusqlite::Connection,
    agent_id: &str,
) -> ZqlResult<Vec<McpAgentConnectionGrant>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT agent_id, connection_id, access_level
             FROM mcp_agent_connection WHERE agent_id = ?1 ORDER BY connection_id ASC",
        )
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map(params![agent_id], |r| {
            let lvl: String = r.get(2)?;
            Ok(McpAgentConnectionGrant {
                agent_id: r.get(0)?,
                connection_id: r.get(1)?,
                access_level: str_to_mcp_level(&lvl),
            })
        })
        .map_err(sqlite_err)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
}

fn generate_mcp_key() -> String {
    let mut raw = [0u8; 24];
    rand::rng().fill_bytes(&mut raw);
    format!("zql_mcp_{}", hex_encode(&raw))
}

pub(crate) fn mcp_level_to_str(level: McpAccessLevel) -> &'static str {
    match level {
        McpAccessLevel::ReadOnly => "READ_ONLY",
        McpAccessLevel::DataWrite => "DATA_WRITE",
        McpAccessLevel::Full => "FULL",
    }
}

fn map_unique_agent_err(err: rusqlite::Error) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::ConstraintViolation
    {
        return ZqlError::conflict(ErrorCode::BadRequest, StoreMsg::McpAgentIdTaken.text());
    }
    sqlite_err(err)
}

pub(crate) fn str_to_mcp_level(s: &str) -> McpAccessLevel {
    match s.trim().to_ascii_uppercase().as_str() {
        "FULL" => McpAccessLevel::Full,
        "DATA_WRITE" => McpAccessLevel::DataWrite,
        _ => McpAccessLevel::ReadOnly,
    }
}
