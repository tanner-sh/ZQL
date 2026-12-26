use crate::{
    db::{Store, bool_to_int, clamp_sqlite_limit, clamp_sqlite_offset, int_to_bool, sqlite_err},
    i18n::StoreMsg,
};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use zql_core::{ErrorCode, ZqlError, ZqlResult};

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

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableRelationRecord {
    pub id: i64,
    pub connection_id: i64,
    pub relation_key: String,
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
    pub status: String, // CONFIRMED | REJECTED
    pub source: String,
    pub decided_by: Option<String>,
    pub decided_at: String,
}

pub const DEFAULT_MAX_SQL_HISTORY_ROWS: usize = 5_000;
pub const DEFAULT_MAX_COMPLETED_COMMAND_LOG_JOBS: usize = 50;

impl Store {
    // ── SQL History ──────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn insert_sql_history(
        &self,
        connection_id: i64,
        sql_text: &str,
        sql_type: &str,
        status: &str,
        elapsed_ms: i64,
        error_message: Option<&str>,
        actor: &str,
    ) -> ZqlResult<SqlHistoryRecord> {
        let conn = self.lock_conn()?;
        insert_sql_history_on_conn(
            &conn,
            connection_id,
            sql_text,
            sql_type,
            status,
            elapsed_ms,
            error_message,
            actor,
        )
    }

    /// Atomically persist both a `sql_history` entry and a chained `audit_log` event in a single
    /// SQLite transaction, cutting write commits in half while preserving the 11-field SHA-256
    /// audit hash chain byte-for-byte.
    #[allow(clippy::too_many_arguments)]
    pub fn record_sql_history_and_audit(
        &self,
        connection_id: i64,
        sql_text: &str,
        sql_type: &str,
        status: &str,
        elapsed_ms: i64,
        error_message: Option<&str>,
        actor: &str,
        audit_event: &crate::audit::NewAuditEvent,
    ) -> ZqlResult<(SqlHistoryRecord, zql_core::AuditLogEntry)> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let history = insert_sql_history_on_conn(
            &tx,
            connection_id,
            sql_text,
            sql_type,
            status,
            elapsed_ms,
            error_message,
            actor,
        )?;
        let audit_entry = crate::audit::append_audit_log_in_tx(&tx, audit_event)?;
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.dispatch_audit_alert(&audit_entry);
        Ok((history, audit_entry))
    }

    /// Prune older `sql_history` rows beyond `max_history_rows` and `sql_command_log` rows
    /// belonging to completed `sql_file_execution` jobs beyond `max_completed_command_jobs`.
    /// Never touches `audit_log` so the 11-field SHA-256 audit hash chain stays intact.
    pub fn prune_local_history(
        &self,
        max_history_rows: usize,
        max_completed_command_jobs: usize,
    ) -> ZqlResult<(usize, usize)> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let keep_hist = max_history_rows.clamp(100, i64::MAX as usize) as i64;
        let pruned_history = tx
            .execute(
                "DELETE FROM sql_history
                 WHERE id <= COALESCE(
                     (SELECT id FROM sql_history ORDER BY id DESC LIMIT 1 OFFSET ?1),
                     0
                 )",
                params![keep_hist],
            )
            .map_err(sqlite_err)?;

        let keep_jobs = max_completed_command_jobs.clamp(5, i64::MAX as usize) as i64;
        let cutoff_job_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM sql_file_execution
                 WHERE UPPER(status) NOT IN ('RUNNING', 'READY', 'QUEUED')
                 ORDER BY id DESC
                 LIMIT 1 OFFSET ?1",
                params![keep_jobs],
                |r| r.get(0),
            )
            .optional()
            .map_err(sqlite_err)?;

        let pruned_cmd_logs = if let Some(cutoff) = cutoff_job_id {
            let removed = tx
                .execute(
                    "DELETE FROM sql_command_log
                     WHERE job_id <= ?1
                       AND job_id IN (
                           SELECT id FROM sql_file_execution
                           WHERE id <= ?1 AND UPPER(status) NOT IN ('RUNNING', 'READY', 'QUEUED')
                       )",
                    params![cutoff],
                )
                .map_err(sqlite_err)?;
            if removed > 0 {
                tx.execute(
                    "UPDATE sql_command_job SET log_truncated = 1
                     WHERE job_id <= ?1
                       AND job_id IN (
                           SELECT id FROM sql_file_execution
                           WHERE id <= ?1 AND UPPER(status) NOT IN ('RUNNING', 'READY', 'QUEUED')
                       )",
                    params![cutoff],
                )
                .map_err(sqlite_err)?;
            }
            removed
        } else {
            0
        };

        tx.commit().map_err(sqlite_err)?;
        Ok((pruned_history, pruned_cmd_logs))
    }

    pub fn list_sql_history(&self, query: &SqlHistoryQuery) -> ZqlResult<Vec<SqlHistoryRecord>> {
        let conn = self.lock_read_conn()?;
        let (sql, bind_values) = build_sql_history_query_sql(query);
        let mut stmt = conn.prepare_cached(&sql).map_err(sqlite_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_values), map_history_row)
            .map_err(sqlite_err)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(sqlite_err)?);
        }
        Ok(out)
    }

    pub fn sql_history_stats(
        &self,
        connection_id: Option<i64>,
        top_n: usize,
    ) -> ZqlResult<SqlHistoryStats> {
        let conn = self.lock_read_conn()?;
        let top_n = top_n.clamp(1, 50) as i64;

        let (total_count, success_count, failed_count): (i64, i64, i64) = match connection_id {
            Some(cid) => {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT COUNT(1),
                                COALESCE(SUM(CASE WHEN UPPER(status) = 'SUCCESS' THEN 1 ELSE 0 END), 0),
                                COALESCE(SUM(CASE WHEN UPPER(status) != 'SUCCESS' THEN 1 ELSE 0 END), 0)
                         FROM sql_history
                         WHERE connection_id = ?1",
                    )
                    .map_err(sqlite_err)?;
                stmt.query_row(params![cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(sqlite_err)?
            }
            None => {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT COUNT(1),
                                COALESCE(SUM(CASE WHEN UPPER(status) = 'SUCCESS' THEN 1 ELSE 0 END), 0),
                                COALESCE(SUM(CASE WHEN UPPER(status) != 'SUCCESS' THEN 1 ELSE 0 END), 0)
                         FROM sql_history",
                    )
                    .map_err(sqlite_err)?;
                stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .map_err(sqlite_err)?
            }
        };

        let slowest = match connection_id {
            Some(cid) => {
                let mut slow_stmt = conn
                    .prepare_cached(
                        "SELECT id, connection_id, sql_text, sql_type, status, elapsed_ms, error_message, actor, created_at
                         FROM sql_history
                         WHERE connection_id = ?1 AND UPPER(status) != 'FAILED'
                         ORDER BY elapsed_ms DESC, id DESC
                         LIMIT ?2",
                    )
                    .map_err(sqlite_err)?;
                slow_stmt
                    .query_map(params![cid, top_n], map_history_row)
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
            None => {
                let mut slow_stmt = conn
                    .prepare_cached(
                        "SELECT id, connection_id, sql_text, sql_type, status, elapsed_ms, error_message, actor, created_at
                         FROM sql_history
                         WHERE UPPER(status) != 'FAILED'
                         ORDER BY elapsed_ms DESC, id DESC
                         LIMIT ?1",
                    )
                    .map_err(sqlite_err)?;
                slow_stmt
                    .query_map(params![top_n], map_history_row)
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
        };

        let most_failed = match connection_id {
            Some(cid) => {
                let mut fail_stmt = conn
                    .prepare_cached(
                        "SELECT sql_text, COUNT(1) AS cnt, MAX(error_message)
                         FROM sql_history
                         WHERE connection_id = ?1 AND UPPER(status) != 'SUCCESS'
                         GROUP BY sql_text
                         ORDER BY cnt DESC
                         LIMIT ?2",
                    )
                    .map_err(sqlite_err)?;
                fail_stmt
                    .query_map(params![cid, top_n], |r| {
                        Ok(FailedSqlStat {
                            sql_text: r.get(0)?,
                            fail_count: r.get(1)?,
                            last_error: r.get(2)?,
                        })
                    })
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
            None => {
                let mut fail_stmt = conn
                    .prepare_cached(
                        "SELECT sql_text, COUNT(1) AS cnt, MAX(error_message)
                         FROM sql_history
                         WHERE UPPER(status) != 'SUCCESS'
                         GROUP BY sql_text
                         ORDER BY cnt DESC
                         LIMIT ?1",
                    )
                    .map_err(sqlite_err)?;
                fail_stmt
                    .query_map(params![top_n], |r| {
                        Ok(FailedSqlStat {
                            sql_text: r.get(0)?,
                            fail_count: r.get(1)?,
                            last_error: r.get(2)?,
                        })
                    })
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
        };

        let top_actors = match connection_id {
            Some(cid) => {
                let mut actor_stmt = conn
                    .prepare_cached(
                        "SELECT actor, COUNT(1) AS cnt
                         FROM sql_history
                         WHERE connection_id = ?1
                         GROUP BY actor
                         ORDER BY cnt DESC, actor ASC
                         LIMIT ?2",
                    )
                    .map_err(sqlite_err)?;
                actor_stmt
                    .query_map(params![cid, top_n], |r| {
                        Ok(ActorStat {
                            actor: r.get(0)?,
                            count: r.get(1)?,
                        })
                    })
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
            None => {
                let mut actor_stmt = conn
                    .prepare_cached(
                        "SELECT actor, COUNT(1) AS cnt
                         FROM sql_history
                         GROUP BY actor
                         ORDER BY cnt DESC, actor ASC
                         LIMIT ?1",
                    )
                    .map_err(sqlite_err)?;
                actor_stmt
                    .query_map(params![top_n], |r| {
                        Ok(ActorStat {
                            actor: r.get(0)?,
                            count: r.get(1)?,
                        })
                    })
                    .map_err(sqlite_err)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(sqlite_err)?
            }
        };

        Ok(SqlHistoryStats {
            total_count,
            success_count,
            failed_count,
            slowest,
            most_failed,
            top_actors,
        })
    }

    pub fn delete_sql_history_by_connection(&self, connection_id: i64) -> ZqlResult<usize> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM sql_history WHERE connection_id = ?1",
            params![connection_id],
        )
        .map_err(sqlite_err)
    }

    // ── SQL Snippets ─────────────────────────────────────────────────────────────

    pub fn list_sql_snippets(
        &self,
        viewer_user_id: Option<i64>,
        keyword: Option<&str>,
    ) -> ZqlResult<Vec<SqlSnippetRecord>> {
        let conn = self.lock_read_conn()?;
        let kw = keyword
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(escape_like_pattern);
        let mut stmt = conn
            .prepare(
                "SELECT id, name, description, sql_text, db_type, tags, parameters_json,
                        visibility, owner_user_id, use_count, last_used_at, actor, created_at, updated_at
                 FROM sql_snippet
                 WHERE (?1 IS NULL OR UPPER(visibility) = 'SHARED' OR owner_user_id IS NULL OR owner_user_id = ?1)
                   AND (?2 IS NULL OR name LIKE ?2 ESCAPE '\\' OR COALESCE(description, '') LIKE ?2 ESCAPE '\\' OR sql_text LIKE ?2 ESCAPE '\\' OR COALESCE(tags, '') LIKE ?2 ESCAPE '\\')
                 ORDER BY use_count DESC, updated_at DESC, id DESC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![viewer_user_id, kw.as_deref()], map_snippet_row)
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn create_sql_snippet(&self, req: &SqlSnippetRequest) -> ZqlResult<SqlSnippetRecord> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::SnippetNameEmpty.text()));
        }
        if req.sql_text.trim().is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::SnippetSqlEmpty.text()));
        }
        let visibility =
            normalize_snippet_visibility(req.visibility.as_deref().unwrap_or("PRIVATE"))?;
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let now = Utc::now().to_rfc3339();

        let id = {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let dup: i64 = tx
                .query_row(
                    "SELECT COUNT(1) FROM sql_snippet WHERE LOWER(name) = LOWER(?1) AND COALESCE(owner_user_id, -1) = COALESCE(?2, -1)",
                    params![name, req.owner_user_id],
                    |r| r.get(0),
                )
                .map_err(sqlite_err)?;
            if dup > 0 {
                return Err(ZqlError::conflict(
                    ErrorCode::SnippetNameTaken,
                    format!("Snippet '{name}' already exists"),
                ));
            }
            tx.execute(
                "INSERT INTO sql_snippet (
                    name, description, sql_text, db_type, tags, parameters_json,
                    visibility, owner_user_id, use_count, last_used_at, actor, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, NULL, ?9, ?10, ?11)",
                params![
                    name,
                    req.description.as_deref(),
                    &req.sql_text,
                    req.db_type.as_deref(),
                    req.tags.as_deref(),
                    req.parameters_json.as_deref(),
                    visibility,
                    req.owner_user_id,
                    actor,
                    &now,
                    &now,
                ],
            )
            .map_err(sqlite_err)?;
            let new_id = tx.last_insert_rowid();
            tx.commit().map_err(sqlite_err)?;
            new_id
        };
        self.get_sql_snippet(id)
    }

    pub fn get_sql_snippet(&self, id: i64) -> ZqlResult<SqlSnippetRecord> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT id, name, description, sql_text, db_type, tags, parameters_json,
                    visibility, owner_user_id, use_count, last_used_at, actor, created_at, updated_at
             FROM sql_snippet WHERE id = ?1",
            params![id],
            map_snippet_row,
        )
        .optional()
        .map_err(sqlite_err)?
        .ok_or_else(|| ZqlError::not_found(ErrorCode::NotFound, format!("Snippet {id} not found")))
    }

    pub fn update_sql_snippet(
        &self,
        id: i64,
        req: &SqlSnippetRequest,
    ) -> ZqlResult<SqlSnippetRecord> {
        let name = req.name.trim();
        if name.is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::SnippetNameEmpty.text()));
        }
        if req.sql_text.trim().is_empty() {
            return Err(ZqlError::bad_request(StoreMsg::SnippetSqlEmpty.text()));
        }
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let existing: (String, Option<i64>) = tx
            .query_row(
                "SELECT visibility, owner_user_id FROM sql_snippet WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(ErrorCode::NotFound, format!("Snippet {id} not found"))
            })?;
        let visibility =
            normalize_snippet_visibility(req.visibility.as_deref().unwrap_or(existing.0.as_str()))?;
        let dup: i64 = tx
            .query_row(
                "SELECT COUNT(1) FROM sql_snippet
                 WHERE LOWER(name) = LOWER(?1)
                   AND COALESCE(owner_user_id, -1) = COALESCE(?2, -1)
                   AND id <> ?3",
                params![name, existing.1, id],
                |r| r.get(0),
            )
            .map_err(sqlite_err)?;
        if dup > 0 {
            return Err(ZqlError::conflict(
                ErrorCode::SnippetNameTaken,
                format!("Snippet '{name}' already exists"),
            ));
        }
        tx.execute(
            "UPDATE sql_snippet SET
                name = ?1, description = ?2, sql_text = ?3, db_type = ?4, tags = ?5,
                parameters_json = ?6, visibility = ?7, updated_at = ?8
             WHERE id = ?9",
            params![
                name,
                req.description.as_deref(),
                &req.sql_text,
                req.db_type.as_deref(),
                req.tags.as_deref(),
                req.parameters_json.as_deref(),
                visibility,
                &now,
                id
            ],
        )
        .map_err(sqlite_err)?;
        let updated = tx
            .query_row(
                "SELECT id, name, description, sql_text, db_type, tags, parameters_json,
                        visibility, owner_user_id, use_count, last_used_at, actor, created_at, updated_at
                 FROM sql_snippet WHERE id = ?1",
                params![id],
                map_snippet_row,
            )
            .map_err(sqlite_err)?;
        tx.commit().map_err(sqlite_err)?;
        Ok(updated)
    }

    pub fn mark_sql_snippet_used(&self, id: i64) -> ZqlResult<SqlSnippetRecord> {
        let now = Utc::now().to_rfc3339();
        {
            let conn = self.lock_conn()?;
            let affected = conn
                .execute(
                    "UPDATE sql_snippet SET use_count = use_count + 1, last_used_at = ?1, updated_at = ?1 WHERE id = ?2",
                    params![&now, id],
                )
                .map_err(sqlite_err)?;
            if affected == 0 {
                return Err(ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("Snippet {id} not found"),
                ));
            }
        }
        self.get_sql_snippet(id)
    }

    pub fn delete_sql_snippet(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute("DELETE FROM sql_snippet WHERE id = ?1", params![id])
            .map_err(sqlite_err)?;
        if affected == 0 {
            return Err(ZqlError::not_found(
                ErrorCode::NotFound,
                format!("Snippet {id} not found"),
            ));
        }
        Ok(())
    }

    // ── SQL File Executions & Command Window ────────────────────────────────────

    pub fn create_sql_file_execution(
        &self,
        rec: &SqlFileExecutionRecord,
    ) -> ZqlResult<SqlFileExecutionRecord> {
        let now = if rec.created_at.is_empty() {
            Utc::now().to_rfc3339()
        } else {
            rec.created_at.clone()
        };
        let id = {
            let conn = self.lock_conn()?;
            conn.execute(
                "INSERT INTO sql_file_execution (
                    connection_id, connection_name, target_db_type, file_name, file_path,
                    file_size, checksum_sha256, detected_charset, statement_delimiter,
                    transaction_mode, end_of_file_action, transaction_control_count, opaque_count,
                    commit_count, rollback_count, last_commit_index, transaction_outcome,
                    status, phase, processed_bytes, statement_total, statement_done,
                    failed_start_line, failed_end_line, failed_sql, compilation_errors, message,
                    cancel_requested, actor, owner_agent_id, started_at, finished_at, created_at
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5,
                    ?6, ?7, ?8, ?9,
                    ?10, ?11, ?12, ?13,
                    ?14, ?15, ?16, ?17,
                    ?18, ?19, ?20, ?21, ?22,
                    ?23, ?24, ?25, ?26, ?27,
                    ?28, ?29, ?30, ?31, ?32, ?33
                )",
                params![
                    rec.connection_id,
                    &rec.connection_name,
                    &rec.target_db_type,
                    &rec.file_name,
                    &rec.file_path,
                    rec.file_size,
                    &rec.checksum_sha256,
                    &rec.detected_charset,
                    rec.statement_delimiter.as_deref(),
                    &rec.transaction_mode,
                    &rec.end_of_file_action,
                    rec.transaction_control_count,
                    rec.opaque_count,
                    rec.commit_count,
                    rec.rollback_count,
                    rec.last_commit_index,
                    rec.transaction_outcome.as_deref(),
                    &rec.status,
                    rec.phase.as_deref(),
                    rec.processed_bytes,
                    rec.statement_total,
                    rec.statement_done,
                    rec.failed_start_line,
                    rec.failed_end_line,
                    rec.failed_sql.as_deref(),
                    rec.compilation_errors.as_deref(),
                    rec.message.as_deref(),
                    bool_to_int(rec.cancel_requested),
                    &rec.actor,
                    rec.owner_agent_id.as_deref(),
                    rec.started_at.as_deref(),
                    rec.finished_at.as_deref(),
                    &now,
                ],
            )
            .map_err(sqlite_err)?;
            conn.last_insert_rowid()
        };
        self.get_sql_file_execution(id)
    }

    /// 只有已完成分析且尚未开始的文件可以被领取，避免重复执行。
    pub fn claim_sql_file_execution(&self, rec: &SqlFileExecutionRecord) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        let changed=conn.execute(
            "UPDATE sql_file_execution SET status='RUNNING',phase='EXECUTING',started_at=?1,
                transaction_mode=?2,end_of_file_action=?3,statement_total=?4
             WHERE id=?5 AND status='READY' AND connection_id=?6 AND checksum_sha256=?7 AND actor=?8",
            params![rec.started_at,rec.transaction_mode,rec.end_of_file_action,rec.statement_total,rec.id,rec.connection_id,rec.checksum_sha256,rec.actor]
        ).map_err(sqlite_err)?;
        if changed != 1 {
            return Err(ZqlError::conflict(
                ErrorCode::SqlFileNotReady,
                crate::i18n::StoreMsg::SqlFileCannotReexecute.text(),
            ));
        }
        Ok(())
    }

    pub fn request_sql_file_cancel(&self, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE sql_file_execution SET cancel_requested=1,
              phase=CASE
                WHEN status='READY' THEN 'CANCELLED'
                WHEN UPPER(COALESCE(phase, ''))='COMMITTING' THEN phase
                ELSE phase
              END,
              finished_at=CASE WHEN status='READY' THEN ?2 ELSE finished_at END,
              status=CASE WHEN status='READY' THEN 'CANCELLED' ELSE status END
              WHERE id=?1 AND status IN ('RUNNING','READY')",
            params![id, Utc::now().to_rfc3339()],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }

    /// Update the `phase` of a running SQL file execution (`ROLLING_BACK`, etc.).
    pub fn update_sql_file_phase(&self, id: i64, phase: &str) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE sql_file_execution SET phase = ?2
                 WHERE id = ?1 AND status = 'RUNNING'",
                params![id, phase.trim()],
            )
            .map_err(sqlite_err)?;
        Ok(affected == 1)
    }

    /// Atomically transition a running SQL file execution into `COMMITTING` only when no
    /// cancellation has been recorded (`cancel_requested = 0`). Returns `false` if cancellation
    /// won the race so the caller must roll back instead of committing.
    pub fn mark_sql_file_execution_committing(&self, id: i64) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE sql_file_execution SET phase = 'COMMITTING'
                 WHERE id = ?1 AND status = 'RUNNING' AND cancel_requested = 0",
                params![id],
            )
            .map_err(sqlite_err)?;
        Ok(affected == 1)
    }

    pub fn sql_command_job(&self, id: i64) -> ZqlResult<Option<SqlCommandJobRecord>> {
        let conn = self.lock_read_conn()?;
        conn.query_row(
            "SELECT job_id,on_error,failed_count,first_failed_index,log_count,log_truncated
             FROM sql_command_job WHERE job_id=?1",
            params![id],
            |r| {
                Ok(SqlCommandJobRecord {
                    job_id: r.get(0)?,
                    on_error: r.get(1)?,
                    failed_count: r.get(2)?,
                    first_failed_index: r.get(3)?,
                    log_count: r.get(4)?,
                    log_truncated: r.get(5)?,
                })
            },
        )
        .optional()
        .map_err(sqlite_err)
    }

    /// Update a running SQL file execution record; guarded by `AND status = 'RUNNING'` so
    /// already-finalized terminal rows (`SUCCESS` / `FAILED` / `CANCELLED` / `PARTIAL_SUCCESS`)
    /// can never be overwritten by a late progress or completion write.
    pub fn update_sql_file_execution(&self, rec: &SqlFileExecutionRecord) -> ZqlResult<()> {
        let _ = self.update_sql_file_execution_checked(rec)?;
        Ok(())
    }

    /// Like [`Self::update_sql_file_execution`], returning `true` if the guarded `RUNNING` row
    /// was updated and `false` if the record was missing or already in a terminal state.
    pub fn update_sql_file_execution_checked(
        &self,
        rec: &SqlFileExecutionRecord,
    ) -> ZqlResult<bool> {
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE sql_file_execution SET
                    status = ?1, phase = ?2, processed_bytes = ?3, statement_total = ?4, statement_done = ?5,
                    transaction_control_count = ?6, opaque_count = ?7, commit_count = ?8, rollback_count = ?9,
                    last_commit_index = ?10, transaction_outcome = ?11,
                    failed_start_line = ?12, failed_end_line = ?13, failed_sql = ?14,
                    compilation_errors = ?15, message = ?16, cancel_requested = MAX(cancel_requested, ?17),
                    started_at = ?18, finished_at = ?19
                 WHERE id = ?20 AND status = 'RUNNING'",
                params![
                    &rec.status,
                    rec.phase.as_deref(),
                    rec.processed_bytes,
                    rec.statement_total,
                    rec.statement_done,
                    rec.transaction_control_count,
                    rec.opaque_count,
                    rec.commit_count,
                    rec.rollback_count,
                    rec.last_commit_index,
                    rec.transaction_outcome.as_deref(),
                    rec.failed_start_line,
                    rec.failed_end_line,
                    rec.failed_sql.as_deref(),
                    rec.compilation_errors.as_deref(),
                    rec.message.as_deref(),
                    bool_to_int(rec.cancel_requested),
                    rec.started_at.as_deref(),
                    rec.finished_at.as_deref(),
                    rec.id,
                ],
            )
            .map_err(sqlite_err)?;
        Ok(affected == 1)
    }

    pub fn get_sql_file_execution(&self, id: i64) -> ZqlResult<SqlFileExecutionRecord> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, connection_id, connection_name, target_db_type, file_name, file_path,
                        file_size, checksum_sha256, detected_charset, statement_delimiter,
                        transaction_mode, end_of_file_action, transaction_control_count, opaque_count,
                        commit_count, rollback_count, last_commit_index, transaction_outcome,
                        status, phase, processed_bytes, statement_total, statement_done,
                        failed_start_line, failed_end_line, failed_sql, compilation_errors, message,
                        cancel_requested, actor, owner_agent_id, started_at, finished_at, created_at
                 FROM sql_file_execution WHERE id = ?1",
            )
            .map_err(sqlite_err)?;
        stmt.query_row(params![id], map_sql_file_exec_row)
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::NotFound,
                    format!("SQL file execution {id} not found"),
                )
            })
    }

    pub fn list_sql_file_executions(
        &self,
        connection_id: Option<i64>,
        limit: usize,
    ) -> ZqlResult<Vec<SqlFileExecutionRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, connection_name, target_db_type, file_name, file_path,
                        file_size, checksum_sha256, detected_charset, statement_delimiter,
                        transaction_mode, end_of_file_action, transaction_control_count, opaque_count,
                        commit_count, rollback_count, last_commit_index, transaction_outcome,
                        status, phase, processed_bytes, statement_total, statement_done,
                        failed_start_line, failed_end_line, failed_sql, compilation_errors, message,
                        cancel_requested, actor, owner_agent_id, started_at, finished_at, created_at
                 FROM sql_file_execution
                 WHERE (?1 IS NULL OR connection_id = ?1)
                 ORDER BY id DESC
                 LIMIT ?2",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![connection_id, clamp_sqlite_limit(limit, 10_001)],
                map_sql_file_exec_row,
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn create_sql_command_job(
        &self,
        job_id: i64,
        on_error: &str,
    ) -> ZqlResult<SqlCommandJobRecord> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO sql_command_job (job_id, on_error, failed_count, first_failed_index, log_count, log_truncated)
             VALUES (?1, ?2, 0, NULL, 0, 0)",
            params![job_id, on_error],
        )
        .map_err(sqlite_err)?;
        Ok(SqlCommandJobRecord {
            job_id,
            on_error: on_error.to_string(),
            failed_count: 0,
            first_failed_index: None,
            log_count: 0,
            log_truncated: false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_sql_command_log(
        &self,
        job_id: i64,
        kind: &str,
        statement_index: Option<i64>,
        start_line: Option<i64>,
        end_line: Option<i64>,
        elapsed_ms: Option<i64>,
        text: &str,
    ) -> ZqlResult<SqlCommandLogRecord> {
        let entry = NewSqlCommandLog {
            kind,
            statement_index,
            start_line,
            end_line,
            elapsed_ms,
            text,
        };
        let mut records = self.append_sql_command_logs_batch(job_id, &[entry])?;
        Ok(records.pop().expect("single log batch returns 1 record"))
    }

    /// Atomically append a batch of command-window log entries in a single SQLite transaction
    /// with a single `UPDATE sql_command_job`, minimizing IOPS during large script runs.
    pub fn append_sql_command_logs_batch(
        &self,
        job_id: i64,
        entries: &[NewSqlCommandLog<'_>],
    ) -> ZqlResult<Vec<SqlCommandLogRecord>> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let now = Utc::now().to_rfc3339();
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let mut next_seq: i64 = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM sql_command_log WHERE job_id = ?1",
                )
                .map_err(sqlite_err)?;
            stmt.query_row(params![job_id], |r| r.get(0))
                .map_err(sqlite_err)?
        };

        let mut out = Vec::with_capacity(entries.len());
        let mut failed_delta: i64 = 0;
        let mut first_failed_index: Option<i64> = None;

        {
            let mut insert_stmt = tx
                .prepare_cached(
                    "INSERT INTO sql_command_log (job_id, seq, kind, statement_index, start_line, end_line, elapsed_ms, text, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .map_err(sqlite_err)?;
            for entry in entries {
                let seq = next_seq;
                next_seq += 1;
                insert_stmt
                    .execute(params![
                        job_id,
                        seq,
                        entry.kind,
                        entry.statement_index,
                        entry.start_line,
                        entry.end_line,
                        entry.elapsed_ms,
                        entry.text,
                        &now
                    ])
                    .map_err(sqlite_err)?;
                if entry.kind == "ERROR" {
                    failed_delta += 1;
                    if first_failed_index.is_none() {
                        first_failed_index = entry.statement_index;
                    }
                }
                out.push(SqlCommandLogRecord {
                    job_id,
                    seq,
                    kind: entry.kind.to_string(),
                    statement_index: entry.statement_index,
                    start_line: entry.start_line,
                    end_line: entry.end_line,
                    elapsed_ms: entry.elapsed_ms,
                    text: entry.text.to_string(),
                    created_at: now.clone(),
                });
            }
        }

        {
            let mut upd_stmt = tx
                .prepare_cached(
                    "UPDATE sql_command_job SET
                        log_count = log_count + ?2,
                        failed_count = failed_count + ?3,
                        first_failed_index = CASE
                            WHEN ?4 IS NOT NULL THEN COALESCE(first_failed_index, ?4)
                            ELSE first_failed_index
                        END
                     WHERE job_id = ?1",
                )
                .map_err(sqlite_err)?;
            upd_stmt
                .execute(params![
                    job_id,
                    entries.len() as i64,
                    failed_delta,
                    first_failed_index
                ])
                .map_err(sqlite_err)?;
        }

        tx.commit().map_err(sqlite_err)?;
        Ok(out)
    }

    pub fn list_sql_command_logs(
        &self,
        job_id: i64,
        after_seq: i64,
        limit: usize,
    ) -> ZqlResult<Vec<SqlCommandLogRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT job_id, seq, kind, statement_index, start_line, end_line, elapsed_ms, text, created_at
                 FROM sql_command_log
                 WHERE job_id = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![job_id, after_seq, clamp_sqlite_limit(limit, 10_001)],
                |r| {
                    Ok(SqlCommandLogRecord {
                        job_id: r.get(0)?,
                        seq: r.get(1)?,
                        kind: r.get(2)?,
                        statement_index: r.get(3)?,
                        start_line: r.get(4)?,
                        end_line: r.get(5)?,
                        elapsed_ms: r.get(6)?,
                        text: r.get(7)?,
                        created_at: r.get(8)?,
                    })
                },
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    // ── Table Relations (CONFIRMED / REJECTED) ──────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_table_relation(
        &self,
        connection_id: i64,
        left_table: &str,
        left_column: &str,
        right_table: &str,
        right_column: &str,
        status: &str,
        source: &str,
        decided_by: Option<&str>,
    ) -> ZqlResult<TableRelationRecord> {
        let status_up = status.trim().to_ascii_uppercase();
        if status_up != "CONFIRMED" && status_up != "REJECTED" {
            return Err(ZqlError::bad_request(
                "Table relation status must be CONFIRMED or REJECTED",
            ));
        }
        let relation_key =
            canonical_relation_key(left_table, left_column, right_table, right_column);
        let now = Utc::now().to_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO table_relation (
                connection_id, relation_key, left_table, left_column, right_table, right_column,
                status, source, decided_by, decided_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
            ON CONFLICT(connection_id, relation_key) DO UPDATE SET
                status = excluded.status,
                source = excluded.source,
                decided_by = excluded.decided_by,
                decided_at = excluded.decided_at",
            params![
                connection_id,
                &relation_key,
                left_table,
                left_column,
                right_table,
                right_column,
                &status_up,
                source,
                decided_by,
                &now
            ],
        )
        .map_err(sqlite_err)?;
        conn.query_row(
            "SELECT id, connection_id, relation_key, left_table, left_column, right_table, right_column, status, source, decided_by, decided_at
             FROM table_relation WHERE connection_id = ?1 AND relation_key = ?2",
            params![connection_id, &relation_key],
            map_relation_row,
        )
        .map_err(sqlite_err)
    }

    pub fn list_table_relations(
        &self,
        connection_id: i64,
        status: Option<&str>,
    ) -> ZqlResult<Vec<TableRelationRecord>> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, relation_key, left_table, left_column, right_table, right_column, status, source, decided_by, decided_at
                 FROM table_relation
                 WHERE connection_id = ?1 AND (?2 IS NULL OR UPPER(status) = UPPER(?2))
                 ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(params![connection_id, status], map_relation_row)
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn delete_table_relation(&self, connection_id: i64, id: i64) -> ZqlResult<()> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM table_relation WHERE id = ?1 AND connection_id = ?2",
            params![id, connection_id],
        )
        .map_err(sqlite_err)?;
        Ok(())
    }
}

fn normalize_snippet_visibility(raw: &str) -> ZqlResult<&'static str> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "PRIVATE" => Ok("PRIVATE"),
        "SHARED" => Ok("SHARED"),
        _ => Err(ZqlError::bad_request(
            StoreMsg::SnippetVisibilityInvalid.text(),
        )),
    }
}

pub(crate) fn escape_like_pattern(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len() + 2);
    escaped.push('%');
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push('%');
    escaped
}

pub fn canonical_relation_key(
    left_table: &str,
    left_column: &str,
    right_table: &str,
    right_column: &str,
) -> String {
    let a = format!(
        "{}.{}",
        left_table.trim().to_ascii_lowercase(),
        left_column.trim().to_ascii_lowercase()
    );
    let b = format!(
        "{}.{}",
        right_table.trim().to_ascii_lowercase(),
        right_column.trim().to_ascii_lowercase()
    );
    if a <= b {
        format!("{a}={b}")
    } else {
        format!("{b}={a}")
    }
}

fn map_history_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SqlHistoryRecord> {
    Ok(SqlHistoryRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        sql_text: r.get(2)?,
        sql_type: r.get(3)?,
        status: r.get(4)?,
        elapsed_ms: r.get(5)?,
        error_message: r.get(6)?,
        actor: r.get(7)?,
        created_at: r.get(8)?,
    })
}

fn map_snippet_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SqlSnippetRecord> {
    Ok(SqlSnippetRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        sql_text: r.get(3)?,
        db_type: r.get(4)?,
        tags: r.get(5)?,
        parameters_json: r.get(6)?,
        visibility: r.get(7)?,
        owner_user_id: r.get(8)?,
        use_count: r.get(9)?,
        last_used_at: r.get(10)?,
        actor: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
    })
}

fn map_sql_file_exec_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<SqlFileExecutionRecord> {
    Ok(SqlFileExecutionRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        connection_name: r.get(2)?,
        target_db_type: r.get(3)?,
        file_name: r.get(4)?,
        file_path: r.get(5)?,
        file_size: r.get(6)?,
        checksum_sha256: r.get(7)?,
        detected_charset: r.get(8)?,
        statement_delimiter: r.get(9)?,
        transaction_mode: r.get(10)?,
        end_of_file_action: r.get(11)?,
        transaction_control_count: r.get(12)?,
        opaque_count: r.get(13)?,
        commit_count: r.get(14)?,
        rollback_count: r.get(15)?,
        last_commit_index: r.get(16)?,
        transaction_outcome: r.get(17)?,
        status: r.get(18)?,
        phase: r.get(19)?,
        processed_bytes: r.get(20)?,
        statement_total: r.get(21)?,
        statement_done: r.get(22)?,
        failed_start_line: r.get(23)?,
        failed_end_line: r.get(24)?,
        failed_sql: r.get(25)?,
        compilation_errors: r.get(26)?,
        message: r.get(27)?,
        cancel_requested: int_to_bool(r.get(28)?),
        actor: r.get(29)?,
        owner_agent_id: r.get(30)?,
        started_at: r.get(31)?,
        finished_at: r.get(32)?,
        created_at: r.get(33)?,
    })
}

fn map_relation_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TableRelationRecord> {
    Ok(TableRelationRecord {
        id: r.get(0)?,
        connection_id: r.get(1)?,
        relation_key: r.get(2)?,
        left_table: r.get(3)?,
        left_column: r.get(4)?,
        right_table: r.get(5)?,
        right_column: r.get(6)?,
        status: r.get(7)?,
        source: r.get(8)?,
        decided_by: r.get(9)?,
        decided_at: r.get(10)?,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySummary {
    pub total: i64,
    pub failed: i64,
    pub average_ms: i64,
    pub slowest_ms: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryGroup {
    pub text: String,
    pub hits: i64,
    pub average_ms: i64,
    pub last_seen_at: String,
}

pub struct HistoryWindow {
    pub summary: HistorySummary,
    pub slowest: Vec<SqlHistoryRecord>,
    pub failures: Vec<HistoryGroup>,
    pub busiest: Vec<HistoryGroup>,
}

pub(crate) fn build_sql_history_query_sql(
    query: &SqlHistoryQuery,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;

    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut push_param = |v: Value| -> usize {
        values.push(v);
        values.len()
    };

    if let Some(conn_id) = query.connection_id {
        let p = push_param(Value::Integer(conn_id));
        clauses.push(format!("connection_id = ?{p}"));
    }
    if let Some(status) = query.status.as_deref() {
        let p = push_param(Value::Text(status.to_string()));
        clauses.push(format!("status = ?{p}"));
    }
    if let Some(actor) = query.actor.as_deref() {
        let p = push_param(Value::Text(actor.to_string()));
        clauses.push(format!("actor = ?{p}"));
    }
    if let Some(kw) = query
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(escape_like_pattern)
    {
        let p = push_param(Value::Text(kw));
        clauses.push(format!(
            "(sql_text LIKE ?{p} ESCAPE '\\' OR COALESCE(error_message, '') LIKE ?{p} ESCAPE '\\')"
        ));
    }

    let limit = clamp_sqlite_limit(query.limit.unwrap_or(100), 1000);
    let offset = clamp_sqlite_offset(query.offset.unwrap_or(0));
    let p_limit = push_param(Value::Integer(limit));
    let p_offset = push_param(Value::Integer(offset));

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT id, connection_id, sql_text, sql_type, status, elapsed_ms, error_message, actor, created_at
         FROM sql_history{where_sql}
         ORDER BY id DESC
         LIMIT ?{p_limit} OFFSET ?{p_offset}"
    );
    (sql, values)
}

pub(crate) fn build_history_window_scope(
    connection_id: i64,
    actor: Option<&str>,
    since: &str,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;

    // All `sql_history.created_at` rows are persisted via `Utc::now().to_rfc3339()` (`+00:00`),
    // where ASCII `'+' (43) < '.' (46) < '0'..'9' (48..57)` preserves exact chronological order.
    // Normalizing RFC3339 `since` to UTC `+00:00` lets SQLite use `idx_sql_history_conn_created`
    // directly instead of applying `julianday(created_at)` per row.
    let mut values = vec![Value::Integer(connection_id)];
    let time_clause = match chrono::DateTime::parse_from_rfc3339(since) {
        Ok(dt) => {
            values.push(Value::Text(dt.with_timezone(&Utc).to_rfc3339()));
            "created_at >= ?2"
        }
        Err(_) => {
            values.push(Value::Text(since.to_string()));
            "julianday(created_at) >= julianday(?2)"
        }
    };
    let scope = if let Some(a) = actor {
        values.push(Value::Text(a.to_string()));
        format!("FROM sql_history WHERE connection_id = ?1 AND {time_clause} AND actor = ?3")
    } else {
        format!("FROM sql_history WHERE connection_id = ?1 AND {time_clause}")
    };
    (scope, values)
}

impl Store {
    /// 各项排行使用相同时间窗口和账号范围，避免泄露其他用户的 SQL。
    pub fn history_window(
        &self,
        connection_id: i64,
        actor: Option<&str>,
        since: &str,
    ) -> ZqlResult<HistoryWindow> {
        let conn = self.lock_read_conn()?;
        let (scope, args) = build_history_window_scope(connection_id, actor, since);
        let summary_sql = format!(
            "SELECT COUNT(*), COUNT(*) FILTER (WHERE UPPER(status)='FAILED'),
                COALESCE(ROUND(AVG(elapsed_ms)),0),
                COALESCE(MAX(elapsed_ms) FILTER (WHERE UPPER(status) != 'FAILED'),0) {scope}"
        );
        let summary = {
            let mut stmt = conn.prepare_cached(&summary_sql).map_err(sqlite_err)?;
            stmt.query_row(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(HistorySummary {
                    total: r.get(0)?,
                    failed: r.get(1)?,
                    average_ms: r.get::<_, f64>(2)? as i64,
                    slowest_ms: r.get(3)?,
                })
            })
            .map_err(sqlite_err)?
        };
        let slow_sql = format!(
            "SELECT id, connection_id, sql_text, sql_type, status, elapsed_ms, error_message, actor, created_at
             {scope} AND UPPER(status) != 'FAILED' ORDER BY elapsed_ms DESC, id DESC LIMIT 10"
        );
        let mut slow = conn.prepare_cached(&slow_sql).map_err(sqlite_err)?;
        let slowest = slow
            .query_map(rusqlite::params_from_iter(args.iter()), map_history_row)
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)?;
        let groups = |column: &str, filter: &str| -> ZqlResult<Vec<HistoryGroup>> {
            let group_sql = format!(
                "SELECT {column}, COUNT(*), ROUND(AVG(elapsed_ms)), MAX(created_at)
                 {scope} {filter} GROUP BY {column} ORDER BY 2 DESC, 4 DESC, 1 LIMIT 10"
            );
            let mut stmt = conn.prepare_cached(&group_sql).map_err(sqlite_err)?;
            stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(HistoryGroup {
                    text: r.get(0)?,
                    hits: r.get(1)?,
                    average_ms: r.get::<_, f64>(2)? as i64,
                    last_seen_at: r.get(3)?,
                })
            })
            .map_err(sqlite_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite_err)
        };
        Ok(HistoryWindow {
            summary,
            slowest,
            failures: groups("sql_text", "AND UPPER(status)='FAILED'")?,
            busiest: groups("actor", "")?,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_sql_history_on_conn(
    conn: &rusqlite::Connection,
    connection_id: i64,
    sql_text: &str,
    sql_type: &str,
    status: &str,
    elapsed_ms: i64,
    error_message: Option<&str>,
    actor: &str,
) -> ZqlResult<SqlHistoryRecord> {
    let now = Utc::now().to_rfc3339();
    {
        let mut stmt = conn
            .prepare_cached(
                "INSERT INTO sql_history (connection_id, sql_text, sql_type, status, elapsed_ms, error_message, actor, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(sqlite_err)?;
        stmt.execute(params![
            connection_id,
            sql_text,
            sql_type,
            status,
            elapsed_ms,
            error_message,
            actor,
            &now
        ])
        .map_err(sqlite_err)?;
    }
    let id = conn.last_insert_rowid();
    if id > DEFAULT_MAX_SQL_HISTORY_ROWS as i64 && id % 256 == 0 {
        let _ = conn.execute(
            "DELETE FROM sql_history
             WHERE id <= COALESCE(
                 (SELECT id FROM sql_history ORDER BY id DESC LIMIT 1 OFFSET ?1),
                 0
             )",
            params![DEFAULT_MAX_SQL_HISTORY_ROWS as i64],
        );
    }
    Ok(SqlHistoryRecord {
        id,
        connection_id,
        sql_text: sql_text.to_string(),
        sql_type: sql_type.to_string(),
        status: status.to_string(),
        elapsed_ms,
        error_message: error_message.map(ToString::to_string),
        actor: actor.to_string(),
        created_at: now,
    })
}
