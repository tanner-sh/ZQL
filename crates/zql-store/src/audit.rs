use crate::{
    crypto::{CryptoService, hex_encode},
    db::{Store, clamp_sqlite_limit, clamp_sqlite_offset, sqlite_err},
    i18n::{self, StoreMsg},
};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
use zql_core::{AuditLogEntry, ZqlError, ZqlResult};

const AUDIT_VERIFY_BATCH_SIZE: usize = 500;

/// Tamper-evident SHA-256 audit hash chain with exact byte parity to `AuditChain.java`.
pub struct AuditChain;

impl AuditChain {
    /// Compute `hex(SHA-256(field_0 || ... || field_10))` where each optional field is:
    /// - `None` -> single byte `0xFF`
    /// - `Some(s)` -> `(s.len() as u32).to_be_bytes()` followed by `s.as_bytes()`
    #[allow(clippy::too_many_arguments)]
    pub fn compute_event_hash(
        previous_hash: Option<&str>,
        actor: &str,
        action: &str,
        connection_id: Option<i64>,
        target: Option<&str>,
        detail: Option<&str>,
        remote_address: Option<&str>,
        forwarded_for: Option<&str>,
        user_agent: Option<&str>,
        request_id: Option<&str>,
        created_at_ms: i64,
    ) -> String {
        let conn_str = connection_id.map(|id| id.to_string());
        let ts_str = created_at_ms.to_string();
        let fields: [Option<&str>; 11] = [
            previous_hash,
            Some(actor),
            Some(action),
            conn_str.as_deref(),
            target,
            detail,
            remote_address,
            forwarded_for,
            user_agent,
            request_id,
            Some(ts_str.as_str()),
        ];

        let mut hasher = Sha256::new();
        for field in fields {
            match field {
                None => hasher.update([0xFFu8]),
                Some(s) => {
                    let bytes = s.as_bytes();
                    hasher.update((bytes.len() as u32).to_be_bytes());
                    hasher.update(bytes);
                }
            }
        }
        hex_encode(&hasher.finalize())
    }
}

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

pub(crate) fn append_audit_log_in_tx(
    tx: &Transaction<'_>,
    event: &NewAuditEvent,
) -> ZqlResult<AuditLogEntry> {
    let now: DateTime<Utc> = Utc::now();
    let created_at_ms = now.timestamp_millis();
    let created_at = now.to_rfc3339();
    let actor = if event.actor.trim().is_empty() {
        "desktop"
    } else {
        event.actor.trim()
    };

    let prev_hash: Option<String> = {
        let mut stmt = tx
            .prepare_cached("SELECT anchor_hash FROM audit_chain_state WHERE id = 1")
            .map_err(sqlite_err)?;
        stmt.query_row([], |r| r.get(0))
            .optional()
            .map_err(sqlite_err)?
    };

    let event_hash = AuditChain::compute_event_hash(
        prev_hash.as_deref(),
        actor,
        &event.action,
        event.connection_id,
        event.target.as_deref(),
        event.detail.as_deref(),
        event.remote_address.as_deref(),
        event.forwarded_for.as_deref(),
        event.user_agent.as_deref(),
        event.request_id.as_deref(),
        created_at_ms,
    );

    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO audit_log (
                    actor, action, connection_id, target, detail,
                    remote_address, forwarded_for, user_agent, request_id,
                    prev_hash, event_hash, created_at_ms, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )
            .map_err(sqlite_err)?;
        stmt.execute(params![
            actor,
            &event.action,
            event.connection_id,
            event.target.as_deref(),
            event.detail.as_deref(),
            event.remote_address.as_deref(),
            event.forwarded_for.as_deref(),
            event.user_agent.as_deref(),
            event.request_id.as_deref(),
            prev_hash.as_deref(),
            &event_hash,
            created_at_ms,
            &created_at,
        ])
        .map_err(sqlite_err)?;
    }
    let id = tx.last_insert_rowid();

    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO audit_chain_state (id, anchor_hash, updated_at) VALUES (1, ?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET anchor_hash = excluded.anchor_hash, updated_at = excluded.updated_at",
            )
            .map_err(sqlite_err)?;
        stmt.execute(params![&event_hash, &created_at])
            .map_err(sqlite_err)?;
    }

    Ok(AuditLogEntry {
        id,
        actor: actor.to_string(),
        action: event.action.clone(),
        connection_id: event.connection_id,
        target: event.target.clone(),
        detail: event.detail.clone(),
        remote_address: event.remote_address.clone(),
        forwarded_for: event.forwarded_for.clone(),
        user_agent: event.user_agent.clone(),
        request_id: event.request_id.clone(),
        prev_hash,
        event_hash: Some(event_hash),
        created_at,
    })
}

impl Store {
    pub(crate) fn dispatch_audit_alert(&self, entry: &AuditLogEntry) {
        if let Some(settings) = self.alerts.get()
            && let Some(service) = settings.service.as_ref()
            && settings.status.actions.contains(&entry.action)
        {
            service.try_enqueue(entry.clone());
        }
    }

    /// Atomically append an audit event, linking `prev_hash` to `audit_chain_state.anchor_hash`.
    pub fn append_audit_log(&self, event: &NewAuditEvent) -> ZqlResult<AuditLogEntry> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;
        let entry = append_audit_log_in_tx(&tx, event)?;
        tx.commit().map_err(sqlite_err)?;
        drop(conn);
        self.dispatch_audit_alert(&entry);
        Ok(entry)
    }

    /// Verify the entire audit log SHA-256 hash chain from oldest to newest and against `audit_chain_state`.
    pub fn verify_audit_chain(&self) -> ZqlResult<AuditChainVerification> {
        self.verify_audit_chain_from(None)
    }

    /// Verify the audit log SHA-256 hash chain starting from `from_id` (inclusive).
    /// When `from_id` is `Some(id)`, the immediately preceding row (`id < from_id`) seeds the
    /// expected `prev_hash` so incremental verification validates linkage and tail anchor integrity.
    ///
    /// Reads `audit_log` in cursor-paginated batches, holding the SQLite connection lock only
    /// briefly per batch and computing SHA-256 hashes outside the lock so concurrent writers are
    /// not blocked on large audit tables.
    pub fn verify_audit_chain_from(
        &self,
        from_id: Option<i64>,
    ) -> ZqlResult<AuditChainVerification> {
        self.verify_audit_chain_from_with_batch_size(from_id, AUDIT_VERIFY_BATCH_SIZE)
    }

    pub(crate) fn verify_audit_chain_from_with_batch_size(
        &self,
        from_id: Option<i64>,
        batch_size: usize,
    ) -> ZqlResult<AuditChainVerification> {
        type AuditVerifyRow = (
            i64,
            String,
            String,
            Option<i64>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
        );

        let batch_limit = batch_size.clamp(1, 5_000) as i64;
        let mut expected_prev: Option<String> = None;
        let mut checked_count = 0usize;
        let mut unchained_count = 0usize;
        let mut seen_chained = false;

        // Snapshot anchor, current max id, and optional predecessor inside a single brief
        // read-only WAL transaction so concurrent appends (`id > snapshot_max_id`) never race
        // with anchor verification AND writers are never blocked.
        let (anchor_hash, snapshot_max_id) = {
            let mut conn = self.lock_read_conn()?;
            let tx = conn.transaction().map_err(sqlite_err)?;
            let anchor_hash: Option<String> = tx
                .query_row(
                    "SELECT anchor_hash FROM audit_chain_state WHERE id = 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sqlite_err)?;

            let snapshot_max_id: Option<i64> = tx
                .query_row("SELECT MAX(id) FROM audit_log", [], |r| r.get(0))
                .map_err(sqlite_err)?;

            if let Some(start_id) = from_id {
                let predecessor: Option<Option<String>> = tx
                    .query_row(
                        "SELECT event_hash FROM audit_log WHERE id < ?1 ORDER BY id DESC LIMIT 1",
                        params![start_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(sqlite_err)?;
                if let Some(prev_event_hash) = predecessor {
                    if let Some(h) = prev_event_hash {
                        seen_chained = true;
                        expected_prev = Some(h);
                    } else {
                        let prior_chained: i64 = tx
                            .query_row(
                                "SELECT COUNT(1) FROM audit_log WHERE id < ?1 AND event_hash IS NOT NULL",
                                params![start_id],
                                |r| r.get(0),
                            )
                            .map_err(sqlite_err)?;
                        if prior_chained > 0 {
                            return Ok(AuditChainVerification {
                                status: AuditChainStatus::Invalid,
                                checked_count: 0,
                                unchained_count: 1,
                                first_invalid_id: Some(start_id),
                                anchor_hash,
                                message: i18n::format_audit_preceding_missing_hash(start_id),
                            });
                        }
                    }
                }
            }

            (anchor_hash, snapshot_max_id)
        };

        if let Some(max_id) = snapshot_max_id {
            let mut next_min_id: i64 = from_id.unwrap_or(i64::MIN);
            while next_min_id <= max_id {
                // Hold the WAL read-pool lock only long enough to copy a single batch into memory.
                let batch: Vec<AuditVerifyRow> = {
                    let conn = self.lock_read_conn()?;
                    let mut stmt = conn
                        .prepare_cached(
                            "SELECT id, actor, action, connection_id, target, detail,
                                    remote_address, forwarded_for, user_agent, request_id,
                                    prev_hash, event_hash, created_at_ms
                             FROM audit_log
                             WHERE id >= ?1 AND id <= ?2
                             ORDER BY id ASC
                             LIMIT ?3",
                        )
                        .map_err(sqlite_err)?;
                    let rows = stmt
                        .query_map(params![next_min_id, max_id, batch_limit], |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, Option<i64>>(3)?,
                                r.get::<_, Option<String>>(4)?,
                                r.get::<_, Option<String>>(5)?,
                                r.get::<_, Option<String>>(6)?,
                                r.get::<_, Option<String>>(7)?,
                                r.get::<_, Option<String>>(8)?,
                                r.get::<_, Option<String>>(9)?,
                                r.get::<_, Option<String>>(10)?,
                                r.get::<_, Option<String>>(11)?,
                                r.get::<_, i64>(12)?,
                            ))
                        })
                        .map_err(sqlite_err)?;
                    rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)?
                };

                if batch.is_empty() {
                    break;
                }
                let last_id = batch.last().map(|r| r.0).unwrap_or(max_id);

                // Perform SHA-256 verification outside the SQLite lock.
                for (
                    id,
                    actor,
                    action,
                    connection_id,
                    target,
                    detail,
                    remote_address,
                    forwarded_for,
                    user_agent,
                    request_id,
                    prev_hash,
                    event_hash,
                    created_at_ms,
                ) in batch
                {
                    let Some(stored_hash) = event_hash else {
                        if seen_chained {
                            return Ok(AuditChainVerification {
                                status: AuditChainStatus::Invalid,
                                checked_count,
                                unchained_count: unchained_count + 1,
                                first_invalid_id: Some(id),
                                anchor_hash,
                                message: i18n::format_audit_row_missing_hash(id),
                            });
                        }
                        unchained_count += 1;
                        continue;
                    };

                    if !seen_chained && prev_hash.is_some() {
                        return Ok(AuditChainVerification {
                            status: AuditChainStatus::Invalid,
                            checked_count,
                            unchained_count,
                            first_invalid_id: Some(id),
                            anchor_hash,
                            message: i18n::format_audit_first_row_non_null_prev(id),
                        });
                    }

                    if seen_chained && prev_hash != expected_prev {
                        return Ok(AuditChainVerification {
                            status: AuditChainStatus::Invalid,
                            checked_count,
                            unchained_count,
                            first_invalid_id: Some(id),
                            anchor_hash,
                            message: i18n::format_audit_prev_hash_mismatch(id),
                        });
                    }

                    let recomputed = AuditChain::compute_event_hash(
                        prev_hash.as_deref(),
                        &actor,
                        &action,
                        connection_id,
                        target.as_deref(),
                        detail.as_deref(),
                        remote_address.as_deref(),
                        forwarded_for.as_deref(),
                        user_agent.as_deref(),
                        request_id.as_deref(),
                        created_at_ms,
                    );
                    if recomputed != stored_hash {
                        return Ok(AuditChainVerification {
                            status: AuditChainStatus::Invalid,
                            checked_count,
                            unchained_count,
                            first_invalid_id: Some(id),
                            anchor_hash,
                            message: i18n::format_audit_event_hash_mismatch(id),
                        });
                    }

                    seen_chained = true;
                    checked_count += 1;
                    expected_prev = Some(stored_hash);
                }

                match last_id.checked_add(1) {
                    Some(next) if last_id < max_id => next_min_id = next,
                    _ => break,
                }
            }

            // Fail-Closed when `audit_log` is non-empty yet `audit_chain_state` anchor is missing/cleared.
            let Some(ref anchor) = anchor_hash else {
                return Ok(AuditChainVerification {
                    status: AuditChainStatus::Invalid,
                    checked_count,
                    unchained_count,
                    first_invalid_id: None,
                    anchor_hash: None,
                    message: StoreMsg::AuditChainAnchorMissing.text().to_string(),
                });
            };
            if expected_prev.as_deref() != Some(anchor.as_str()) {
                return Ok(AuditChainVerification {
                    status: AuditChainStatus::Invalid,
                    checked_count,
                    unchained_count,
                    first_invalid_id: None,
                    anchor_hash,
                    message: StoreMsg::AuditChainHeadAnchorMismatch.text().to_string(),
                });
            }
        } else if anchor_hash.is_some() {
            // `audit_log` is empty while an anchor still exists -> full table truncation detected.
            return Ok(AuditChainVerification {
                status: AuditChainStatus::Invalid,
                checked_count: 0,
                unchained_count: 0,
                first_invalid_id: None,
                anchor_hash,
                message: StoreMsg::AuditChainHeadAnchorMismatch.text().to_string(),
            });
        }

        let status = if unchained_count > 0 {
            AuditChainStatus::Partial
        } else {
            AuditChainStatus::Valid
        };
        let message = match status {
            AuditChainStatus::Valid => i18n::format_audit_verified_valid(checked_count),
            AuditChainStatus::Partial => {
                i18n::format_audit_verified_partial(checked_count, unchained_count)
            }
            AuditChainStatus::Invalid => unreachable!(),
        };

        Ok(AuditChainVerification {
            status,
            checked_count,
            unchained_count,
            first_invalid_id: None,
            anchor_hash,
            message,
        })
    }

    pub fn audit_facets(&self) -> ZqlResult<(Vec<String>, Vec<String>)> {
        let conn = self.lock_read_conn()?;
        let values = |sql: &str| -> ZqlResult<Vec<String>> {
            let mut stmt = conn.prepare_cached(sql).map_err(sqlite_err)?;
            stmt.query_map([], |r| r.get(0))
                .map_err(sqlite_err)?
                .collect::<Result<_, _>>()
                .map_err(sqlite_err)
        };
        Ok((
            values("SELECT DISTINCT actor FROM audit_log ORDER BY actor")?,
            values("SELECT DISTINCT action FROM audit_log ORDER BY action")?,
        ))
    }

    pub fn audit_detail(&self, id: i64) -> ZqlResult<String> {
        let conn = self.lock_read_conn()?;
        let mut stmt = conn
            .prepare_cached("SELECT COALESCE(detail, '') FROM audit_log WHERE id = ?1")
            .map_err(sqlite_err)?;
        stmt.query_row([id], |r| r.get(0))
            .optional()
            .map_err(sqlite_err)?
            .ok_or_else(|| {
                zql_core::ZqlError::not_found(
                    zql_core::ErrorCode::NotFound,
                    StoreMsg::AuditNotFound.text(),
                )
            })
    }

    pub fn query_audit_logs(&self, query: &AuditLogQuery) -> ZqlResult<Vec<AuditLogEntry>> {
        self.query_audit_logs_capped(query, 100, 5000)
    }

    fn query_audit_logs_capped(
        &self,
        query: &AuditLogQuery,
        default_limit: usize,
        max_limit: usize,
    ) -> ZqlResult<Vec<AuditLogEntry>> {
        let conn = self.lock_read_conn()?;
        let (sql, bind_values) = build_audit_log_query_sql(query, default_limit, max_limit);
        let mut stmt = conn.prepare_cached(&sql).map_err(sqlite_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_values), |r| {
                Ok(AuditLogEntry {
                    id: r.get(0)?,
                    actor: r.get(1)?,
                    action: r.get(2)?,
                    connection_id: r.get(3)?,
                    target: r.get(4)?,
                    detail: r.get(5)?,
                    remote_address: r.get(6)?,
                    forwarded_for: r.get(7)?,
                    user_agent: r.get(8)?,
                    request_id: r.get(9)?,
                    prev_hash: r.get(10)?,
                    event_hash: r.get(11)?,
                    created_at: r.get(12)?,
                })
            })
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn export_audit_logs_csv(&self, query: &AuditLogQuery) -> ZqlResult<String> {
        let entries = self.query_audit_logs_capped(query, 10_000, 10_000)?;
        Ok(render_audit_csv(&entries, false))
    }

    /// 导出带 UTF-8 BOM (`\u{FEFF}`) 与防 Excel 公式注入转义的审计 CSV 字节流，并返回行数与截断标记。
    pub fn export_audit_csv(&self, query: &AuditLogQuery) -> ZqlResult<AuditCsvExport> {
        const MAX_EXPORT_ROWS: usize = 10_000;
        let effective_limit = query.limit.unwrap_or(MAX_EXPORT_ROWS).min(MAX_EXPORT_ROWS);
        let mut probe_query = query.clone();
        probe_query.limit = Some(effective_limit + 1);
        let mut entries =
            self.query_audit_logs_capped(&probe_query, MAX_EXPORT_ROWS + 1, MAX_EXPORT_ROWS + 1)?;
        let capped = entries.len() > effective_limit;
        if capped {
            entries.truncate(effective_limit);
        }
        let row_count = entries.len();
        let csv = render_audit_csv(&entries, true);
        Ok(AuditCsvExport {
            csv_bytes: csv.into_bytes(),
            row_count,
            capped,
        })
    }
}

pub(crate) fn build_audit_log_query_sql(
    query: &AuditLogQuery,
    default_limit: usize,
    max_limit: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;

    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let mut push_param = |v: Value| -> usize {
        values.push(v);
        values.len()
    };

    if let Some(actor) = query.actor.as_deref() {
        let p = push_param(Value::Text(actor.to_string()));
        clauses.push(format!("actor = ?{p}"));
    }
    if let Some(action) = query.action.as_deref() {
        let p = push_param(Value::Text(action.to_string()));
        clauses.push(format!("action = ?{p}"));
    }
    if let Some(conn_id) = query.connection_id {
        let p = push_param(Value::Integer(conn_id));
        clauses.push(format!("connection_id = ?{p}"));
    }
    if let Some(from_ms) = query.from_ms {
        let p = push_param(Value::Integer(from_ms));
        clauses.push(format!("created_at_ms >= ?{p}"));
    }
    if let Some(to_ms) = query.to_ms {
        let p = push_param(Value::Integer(to_ms));
        clauses.push(format!("created_at_ms <= ?{p}"));
    }
    if let Some(kw) = query
        .keyword
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(crate::sql_dev::escape_like_pattern)
    {
        let p = push_param(Value::Text(kw));
        clauses.push(format!(
            "(COALESCE(target, '') LIKE ?{p} ESCAPE '\\' OR COALESCE(detail, '') LIKE ?{p} ESCAPE '\\' OR action LIKE ?{p} ESCAPE '\\')"
        ));
    }

    let limit = clamp_sqlite_limit(query.limit.unwrap_or(default_limit), max_limit);
    let offset = clamp_sqlite_offset(query.offset.unwrap_or(0));
    let p_limit = push_param(Value::Integer(limit));
    let p_offset = push_param(Value::Integer(offset));

    let where_sql = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let order_by = if query.from_ms.is_some() || query.to_ms.is_some() {
        "created_at_ms DESC, id DESC"
    } else {
        "id DESC"
    };
    let sql = format!(
        "SELECT id, actor, action, connection_id, target, detail,
                remote_address, forwarded_for, user_agent, request_id,
                prev_hash, event_hash, created_at
         FROM audit_log{where_sql}
         ORDER BY {order_by}
         LIMIT ?{p_limit} OFFSET ?{p_offset}"
    );
    (sql, values)
}

fn render_audit_csv(entries: &[AuditLogEntry], with_utf8_bom: bool) -> String {
    let mut out = String::new();
    if with_utf8_bom {
        out.push('\u{FEFF}');
    }
    out.push_str(
        "id,createdAt,actor,action,connectionId,target,detail,remoteAddress,requestId,eventHash\n",
    );
    for e in entries {
        let conn_id = e.connection_id.map(|v| v.to_string()).unwrap_or_default();
        let fields = [
            e.id.to_string(),
            e.created_at.clone(),
            e.actor.clone(),
            e.action.clone(),
            conn_id,
            e.target.clone().unwrap_or_default(),
            e.detail.clone().unwrap_or_default(),
            e.remote_address.clone().unwrap_or_default(),
            e.request_id.clone().unwrap_or_default(),
            e.event_hash.clone().unwrap_or_default(),
        ];
        for (idx, field) in fields.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape(field));
        }
        out.push('\n');
    }
    out
}

fn csv_escape(s: &str) -> String {
    let guarded = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        std::borrow::Cow::Owned(format!("'{s}"))
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded.into_owned()
    }
}

// ── Async Audit Webhook Service ──────────────────────────────────────────────

#[derive(Clone)]
pub struct AuditWebhookConfig {
    pub url: String,
    pub hmac_secret: Option<String>,
    pub queue_capacity: usize,
    pub cooldown: Duration,
    pub max_per_minute: usize,
}

impl std::fmt::Debug for AuditWebhookConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuditWebhookConfig")
            .field("url", &self.url)
            .field(
                "hmac_secret",
                &self.hmac_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("queue_capacity", &self.queue_capacity)
            .field("cooldown", &self.cooldown)
            .field("max_per_minute", &self.max_per_minute)
            .finish()
    }
}

impl Default for AuditWebhookConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            hmac_secret: None,
            queue_capacity: 256,
            cooldown: Duration::from_secs(30),
            max_per_minute: 60,
        }
    }
}

struct RateLimiterState {
    last_by_key: HashMap<String, Instant>,
    recent_window: VecDeque<Instant>,
}

/// Asynchronous audit alert webhook dispatcher with bounded queue, HMAC-SHA256 signing,
/// SSRF protection, no-redirect HTTP delivery, per-action 30-second cooldown, and 60/minute rate limit.
pub struct AuditWebhookService {
    config: AuditWebhookConfig,
    limiter: Mutex<RateLimiterState>,
    tx: mpsc::Sender<AuditLogEntry>,
    enabled: bool,
}

/// Alias matching `docs/ARCHITECTURE.md` naming.
pub type AuditAlertDispatcher = AuditWebhookService;

const MAX_COOLDOWN_KEYS_BEFORE_PRUNE: usize = 128;

fn allow_private_webhook_from_env() -> bool {
    std::env::var("ZQL_ALLOW_PRIVATE_WEBHOOK")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn extract_nat64_v4(v6: std::net::Ipv6Addr) -> Option<Ipv4Addr> {
    let segs = v6.segments();
    // Well-known NAT64 prefix 64:ff9b::/96 (RFC 6052)
    if segs[0] == 0x0064
        && segs[1] == 0xff9b
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0
    {
        return Some(Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        ));
    }
    None
}

fn extract_ipv4_compat_v4(v6: std::net::Ipv6Addr) -> Option<Ipv4Addr> {
    let segs = v6.segments();
    // Deprecated IPv4-compatible IPv6 ::/96 excluding :: and ::1
    if segs[0] == 0
        && segs[1] == 0
        && segs[2] == 0
        && segs[3] == 0
        && segs[4] == 0
        && segs[5] == 0
        && !(segs[6] == 0 && segs[7] <= 1)
    {
        return Some(Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        ));
    }
    None
}

fn is_cloud_metadata_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            // AWS/GCP/Azure link-local metadata 169.254.0.0/16 or Alibaba Cloud 100.100.100.200
            v4.is_link_local() || (oct[0] == 100 && oct[1] == 100 && oct[2] == 100 && oct[3] == 200)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6
                .to_ipv4_mapped()
                .or_else(|| extract_nat64_v4(v6))
                .or_else(|| extract_ipv4_compat_v4(v6))
            {
                return is_cloud_metadata_ip(IpAddr::V4(v4));
            }
            // fe80::/10 link-local or fd00:ec2::254 (AWS IMDSv2 IPv6)
            (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254]
        }
    }
}

fn is_forbidden_ssrf_ip(ip: IpAddr, allow_private: bool) -> bool {
    if is_cloud_metadata_ip(ip) {
        return true;
    }
    if allow_private {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            let is_this_network = oct[0] == 0; // 0.0.0.0/8 ("this host / this network")
            let is_cgnat = oct[0] == 100 && (oct[1] & 0b1100_0000) == 64; // 100.64.0.0/10
            let is_benchmark = oct[0] == 198 && (oct[1] == 18 || oct[1] == 19); // 198.18.0.0/15
            let is_reserved = oct[0] >= 240; // 240.0.0.0/4
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || is_this_network
                || is_cgnat
                || is_benchmark
                || is_reserved
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_forbidden_ssrf_ip(IpAddr::V4(v4), allow_private);
            }
            let segs = v6.segments();
            // NAT64 well-known 64:ff9b::/96 (RFC 6052) and local-use 64:ff9b:1::/48 (RFC 8215)
            let is_nat64 = (segs[0] == 0x0064
                && segs[1] == 0xff9b
                && segs[2] == 0
                && segs[3] == 0
                && segs[4] == 0
                && segs[5] == 0)
                || (segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001);
            if let Some(v4) = extract_ipv4_compat_v4(v6)
                && is_forbidden_ssrf_ip(IpAddr::V4(v4), allow_private)
            {
                return true;
            }
            let is_unique_local = (segs[0] & 0xfe00) == 0xfc00;
            let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
            let is_discard = segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0;
            let is_doc = segs[0] == 0x2001 && segs[1] == 0x0db8;
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || is_unique_local
                || is_link_local
                || is_nat64
                || is_discard
                || is_doc
        }
    }
}

/// Resolve a webhook host once and validate every resolved IP against the SSRF policy.
/// Fail-Closed: DNS lookup errors, empty address lists, or any forbidden IP reject delivery.
pub(crate) async fn resolve_and_validate_webhook_addrs(
    clean_host: &str,
    port: u16,
    allow_private: bool,
) -> Result<Vec<SocketAddr>, String> {
    if let Ok(ip) = clean_host.parse::<IpAddr>() {
        if is_forbidden_ssrf_ip(ip, allow_private) {
            return Err(format!(
                "IP literal {clean_host} violates audit webhook SSRF policy"
            ));
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    if is_forbidden_ssrf_hostname(clean_host, allow_private) {
        return Err(format!(
            "hostname {clean_host} violates audit webhook SSRF policy"
        ));
    }

    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((clean_host, port))
        .await
        .map_err(|e| format!("DNS lookup failed for {clean_host}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "DNS lookup returned zero addresses for {clean_host}"
        ));
    }
    for addr in &addrs {
        if is_forbidden_ssrf_ip(addr.ip(), allow_private) {
            return Err(format!(
                "resolved IP {} for {clean_host} violates audit webhook SSRF policy",
                addr.ip()
            ));
        }
    }
    Ok(addrs)
}

fn is_forbidden_ssrf_hostname(host: &str, allow_private: bool) -> bool {
    let norm = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if norm.is_empty() {
        return true;
    }
    if matches!(
        norm.as_str(),
        "metadata.google.internal" | "metadata.goog" | "metadata" | "instance-data"
    ) {
        return true;
    }
    if !allow_private && (norm == "localhost" || norm.ends_with(".localhost")) {
        return true;
    }
    false
}

impl AuditWebhookService {
    /// Validate a webhook URL against scheme and SSRF rules (blocks non-http/https, loopback,
    /// private networks, and cloud metadata endpoints by default).
    pub fn validate_webhook_url(raw_url: &str) -> ZqlResult<()> {
        Self::validate_webhook_url_with_options(raw_url, false)
    }

    /// Validate a webhook URL with explicit control over whether private/loopback targets are permitted.
    /// Non-HTTP(S) schemes and cloud metadata targets are always blocked.
    pub fn validate_webhook_url_with_options(raw_url: &str, allow_private: bool) -> ZqlResult<()> {
        let trimmed = raw_url.trim();
        let parsed = reqwest::Url::parse(trimmed)
            .map_err(|e| ZqlError::bad_request(i18n::format_audit_webhook_invalid_url(e)))?;
        match parsed.scheme() {
            "http" | "https" => {}
            other => {
                return Err(ZqlError::bad_request(
                    i18n::format_audit_webhook_scheme_rejected(other),
                ));
            }
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(ZqlError::bad_request(
                StoreMsg::AuditWebhookEmbeddedCredentials.text(),
            ));
        }
        let Some(host) = parsed.host_str() else {
            return Err(ZqlError::bad_request(
                StoreMsg::AuditWebhookMissingHost.text(),
            ));
        };
        let clean_host = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = clean_host.parse::<IpAddr>() {
            if is_forbidden_ssrf_ip(ip, allow_private) {
                return Err(ZqlError::bad_request(
                    i18n::format_audit_webhook_ip_blocked(clean_host),
                ));
            }
        } else if is_forbidden_ssrf_hostname(clean_host, allow_private) {
            return Err(ZqlError::bad_request(
                i18n::format_audit_webhook_host_blocked(clean_host),
            ));
        }
        Ok(())
    }

    /// Start a background tokio worker dispatching webhooks via `reqwest` (pure-Rust `rustls`).
    /// Enforces SSRF validation and disables HTTP redirects so `X-ZQL-Signature` is never leaked cross-origin.
    pub fn start(config: AuditWebhookConfig) -> Self {
        Self::start_with_private_policy(config, allow_private_webhook_from_env())
    }

    /// Start a background webhook worker allowing private/loopback endpoints (e.g., for controlled local tests).
    /// Non-HTTP(S) schemes and cloud metadata endpoints remain blocked, and redirects remain disabled.
    pub fn start_allow_private(config: AuditWebhookConfig) -> Self {
        Self::start_with_private_policy(config, true)
    }

    fn start_with_private_policy(config: AuditWebhookConfig, allow_private: bool) -> Self {
        let cap = config.queue_capacity.max(1);
        let (tx, mut rx) = mpsc::channel::<AuditLogEntry>(cap);
        let worker_cfg = config.clone();
        let trimmed_url = worker_cfg.url.trim().to_string();

        let mut enabled = false;
        if !trimmed_url.is_empty() {
            if let Err(err) = Self::validate_webhook_url_with_options(&trimmed_url, allow_private) {
                tracing::warn!(
                    target: "zql_store::audit",
                    "Audit webhook disabled due to URL policy rejection: {}",
                    err.message
                );
            } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
                enabled = true;
                handle.spawn(async move {
                    while let Some(entry) = rx.recv().await {
                        let Ok(parsed) = reqwest::Url::parse(&trimmed_url) else {
                            continue;
                        };
                        let (Some(host), Some(port)) =
                            (parsed.host_str(), parsed.port_or_known_default())
                        else {
                            continue;
                        };
                        let clean_host = host.trim_start_matches('[').trim_end_matches(']');
                        let validated_addrs = match resolve_and_validate_webhook_addrs(
                            clean_host,
                            port,
                            allow_private,
                        )
                        .await
                        {
                            Ok(addrs) => addrs,
                            Err(reason) => {
                                tracing::warn!(
                                    target: "zql_store::audit",
                                    "Audit webhook delivery blocked (Fail-Closed): {reason}"
                                );
                                continue;
                            }
                        };
                        // Pin the already-validated IP addresses on the client so reqwest does not
                        // perform a second DNS lookup (prevents DNS Rebinding TOCTOU).
                        let mut builder = reqwest::Client::builder()
                            .timeout(Duration::from_secs(10))
                            .redirect(reqwest::redirect::Policy::none());
                        if clean_host.parse::<IpAddr>().is_err() {
                            builder = builder.resolve_to_addrs(clean_host, &validated_addrs);
                        }
                        let Ok(client) = builder.build() else {
                            continue;
                        };
                        let Ok(body) = serde_json::to_vec(&serde_json::json!({
                            "type": "zql.audit",
                            "occurredAt": entry.created_at,
                            "actor": entry.actor,
                            "action": entry.action,
                            "target": entry.target,
                            "detail": entry.detail,
                            "requestId": entry.request_id,
                            "remoteAddress": entry.remote_address,
                            "eventHash": entry.event_hash
                        })) else {
                            continue;
                        };
                        let mut req = client
                            .post(&trimmed_url)
                            .header("Content-Type", "application/json")
                            .header("User-Agent", "ZQL-AuditWebhook/1.0")
                            .body(body.clone());
                        if let Some(ref secret) = worker_cfg.hmac_secret
                            && !secret.is_empty()
                        {
                            let sig = Self::sign_payload(secret, &body);
                            req = req.header("X-ZQL-Signature", sig);
                        }
                        if let Err(err) = req.send().await.and_then(|r| r.error_for_status()) {
                            tracing::warn!(
                                target: "zql_store::audit",
                                "Audit alert delivery failed: {}",
                                err.without_url()
                            );
                        }
                    }
                });
            } else {
                tracing::warn!(
                    target: "zql_store::audit",
                    "Audit webhook disabled: no active Tokio runtime when starting dispatcher"
                );
            }
        }

        Self {
            config,
            limiter: Mutex::new(RateLimiterState {
                last_by_key: HashMap::new(),
                recent_window: VecDeque::new(),
            }),
            tx,
            enabled,
        }
    }

    /// Construct a service exposing its receiver channel for deterministic unit testing.
    pub fn with_channel(config: AuditWebhookConfig) -> (Self, mpsc::Receiver<AuditLogEntry>) {
        let cap = config.queue_capacity.max(1);
        let (tx, rx) = mpsc::channel(cap);
        (
            Self {
                config,
                limiter: Mutex::new(RateLimiterState {
                    last_by_key: HashMap::new(),
                    recent_window: VecDeque::new(),
                }),
                tx,
                enabled: true,
            },
            rx,
        )
    }

    /// Compute `sha256=<hex(HMAC-SHA256(secret, body))>` signature header value.
    pub fn sign_payload(secret: &str, body: &[u8]) -> String {
        format!("sha256={}", CryptoService::hmac_sha256_hex(secret, body))
    }

    /// Enqueue an audit event if cooldown & 60/min rate limits pass and queue has capacity.
    /// Returns `true` if queued, `false` if suppressed/dropped.
    pub fn try_enqueue(&self, entry: AuditLogEntry) -> bool {
        self.try_enqueue_at(entry, Instant::now())
    }

    /// Compute the per-event cooldown bucket key:
    /// - `AUTH_LOGIN_FAILED`: bucket by `remote_address` (fallback `actor`)
    /// - Events with `connection_id`: bucket by `connection_id`
    /// - Other events without `connection_id`: bucket by `target`
    pub fn cooldown_key(entry: &AuditLogEntry) -> String {
        if entry.action == "AUTH_LOGIN_FAILED" {
            let bucket = entry
                .remote_address
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| entry.actor.trim());
            return format!("{}:auth:{bucket}", entry.action);
        }
        if let Some(conn_id) = entry.connection_id {
            return format!("{}:conn:{conn_id}", entry.action);
        }
        let target = entry.target.as_deref().map(str::trim).unwrap_or("");
        format!("{}:target:{target}", entry.action)
    }

    pub fn try_enqueue_at(&self, entry: AuditLogEntry, now: Instant) -> bool {
        if !self.enabled {
            return false;
        }
        let key = Self::cooldown_key(&entry);
        let Ok(mut state) = self.limiter.lock() else {
            return false;
        };
        // Drop timestamps older than 60s
        while let Some(&front) = state.recent_window.front() {
            if now.saturating_duration_since(front) >= Duration::from_secs(60) {
                state.recent_window.pop_front();
            } else {
                break;
            }
        }
        // Periodically prune expired cooldown keys to prevent unbounded growth
        if state.last_by_key.len() >= MAX_COOLDOWN_KEYS_BEFORE_PRUNE {
            let cooldown = self.config.cooldown;
            state
                .last_by_key
                .retain(|_, ts| now.saturating_duration_since(*ts) < cooldown);
        }
        if state.recent_window.len() >= self.config.max_per_minute {
            return false;
        }
        if let Some(&last) = state.last_by_key.get(&key)
            && now.saturating_duration_since(last) < self.config.cooldown
        {
            return false;
        }
        if state.last_by_key.len() >= 2000 {
            let cooldown = self.config.cooldown;
            state
                .last_by_key
                .retain(|_, last| now.saturating_duration_since(*last) < cooldown);
            if state.last_by_key.len() >= 2000 {
                return false;
            }
        }
        // Only record cooldown & rate-limit timestamps AFTER channel send succeeds
        if self.tx.try_send(entry).is_ok() {
            state.last_by_key.insert(key, now);
            state.recent_window.push_back(now);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn cooldown_key_count(&self) -> usize {
        self.limiter
            .lock()
            .map(|g| g.last_by_key.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn verify_audit_chain_flags_head_deletion_and_csv_exports_up_to_10000_rows() {
        let store = Store::open_in_memory("audit-regression-master-key").unwrap();
        let first = store
            .append_audit_log(&NewAuditEvent {
                actor: "admin".into(),
                action: "LOGIN".into(),
                ..Default::default()
            })
            .unwrap();
        let second = store
            .append_audit_log(&NewAuditEvent {
                actor: "admin".into(),
                action: "SQL_QUERY".into(),
                ..Default::default()
            })
            .unwrap();

        assert_eq!(
            store.verify_audit_chain().unwrap().status,
            AuditChainStatus::Valid
        );

        // Simulate head-deletion tampering (delete first chained row)
        {
            let conn = store.lock_conn().unwrap();
            conn.execute("DELETE FROM audit_log WHERE id = ?1", params![first.id])
                .unwrap();
        }
        let report = store.verify_audit_chain().unwrap();
        assert_eq!(report.status, AuditChainStatus::Invalid);
        assert_eq!(report.first_invalid_id, Some(second.id));

        // CSV export supports > 100 default query limit (up to 10,000 rows)
        let store2 = Store::open_in_memory("audit-csv-cap-key").unwrap();
        for i in 0..120 {
            store2
                .append_audit_log(&NewAuditEvent {
                    actor: "bot".into(),
                    action: format!("EV_{i}"),
                    ..Default::default()
                })
                .unwrap();
        }
        let csv = store2
            .export_audit_logs_csv(&AuditLogQuery::default())
            .unwrap();
        // 1 header line + 120 data lines
        assert_eq!(csv.lines().count(), 121);
    }

    #[test]
    fn webhook_validates_ssrf_and_avoids_queue_full_cooldown_pollution() {
        // Non-http/https, loopback, private, and cloud metadata endpoints must be rejected by default
        assert!(AuditWebhookService::validate_webhook_url("file:///etc/passwd").is_err());
        assert!(AuditWebhookService::validate_webhook_url("ftp://example.com/hook").is_err());
        assert!(AuditWebhookService::validate_webhook_url("http://127.0.0.1:8080/hook").is_err());
        assert!(AuditWebhookService::validate_webhook_url("http://localhost:8080/hook").is_err());
        assert!(AuditWebhookService::validate_webhook_url("http://[::1]:8080/hook").is_err());
        assert!(
            AuditWebhookService::validate_webhook_url("http://169.254.169.254/latest/meta-data/")
                .is_err()
        );
        assert!(
            AuditWebhookService::validate_webhook_url("http://100.100.100.200/latest/meta-data/")
                .is_err()
        );
        assert!(
            AuditWebhookService::validate_webhook_url(
                "http://metadata.google.internal/computeMetadata/v1/"
            )
            .is_err()
        );
        assert!(AuditWebhookService::validate_webhook_url("http://10.0.0.1/internal").is_err());
        // Cloud metadata remains blocked even with allow_private=true
        assert!(
            AuditWebhookService::validate_webhook_url_with_options(
                "http://169.254.169.254/latest/meta-data/",
                true
            )
            .is_err()
        );
        assert!(
            AuditWebhookService::validate_webhook_url_with_options(
                "http://127.0.0.1:9999/hook",
                true
            )
            .is_ok()
        );
        // Public HTTPS endpoint passes
        assert!(
            AuditWebhookService::validate_webhook_url("https://hooks.example.com/zql-audit")
                .is_ok()
        );

        // Queue full must NOT pollute cooldown or rate limit window
        let (svc, mut rx) = AuditWebhookService::with_channel(AuditWebhookConfig {
            url: "https://hooks.example.com/zql".into(),
            hmac_secret: None,
            queue_capacity: 1,
            cooldown: Duration::from_secs(30),
            max_per_minute: 60,
        });
        let base_ev = |action: &str| AuditLogEntry {
            id: 1,
            actor: "admin".into(),
            action: action.into(),
            connection_id: Some(1),
            target: None,
            detail: None,
            remote_address: None,
            forwarded_for: None,
            user_agent: None,
            request_id: None,
            prev_hash: None,
            event_hash: None,
            created_at: "2026-01-01T00:00:00Z".into(),
        };
        let t0 = Instant::now();
        assert!(svc.try_enqueue_at(base_ev("A"), t0));
        // Queue is now full (cap=1); event B fails to enqueue and MUST NOT record cooldown
        assert!(!svc.try_enqueue_at(base_ev("B"), t0 + Duration::from_secs(1)));
        // Drain queue
        assert!(rx.try_recv().is_ok());
        // Event B must succeed immediately (within 30s!) because previous failure did not pollute cooldown
        assert!(svc.try_enqueue_at(base_ev("B"), t0 + Duration::from_secs(2)));
        assert!(rx.try_recv().is_ok());

        // Expired cooldown keys are periodically pruned so map never grows unbounded
        let (svc2, mut rx2) = AuditWebhookService::with_channel(AuditWebhookConfig {
            url: "https://hooks.example.com/zql".into(),
            hmac_secret: None,
            queue_capacity: 256,
            cooldown: Duration::from_secs(10),
            max_per_minute: 500,
        });
        for i in 0..150 {
            assert!(svc2.try_enqueue_at(base_ev(&format!("ACT_{i}")), t0));
            let _ = rx2.try_recv();
        }
        assert!(svc2.cooldown_key_count() >= 128);
        // After cooldown expires, next enqueue triggers pruning
        assert!(svc2.try_enqueue_at(base_ev("FRESH"), t0 + Duration::from_secs(20)));
        assert_eq!(svc2.cooldown_key_count(), 1);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertStatus {
    pub enabled: bool,
    pub webhook_configured: bool,
    pub signed: bool,
    pub cooldown_seconds: u64,
    pub actions: Vec<String>,
}
pub(crate) struct AlertSettings {
    status: AlertStatus,
    service: Option<AuditWebhookService>,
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

impl Store {
    pub fn configure_alerts_from_env(&self) {
        self.configure_alerts_from_lookup(|key| {
            std::env::var(format!("ZQL_AUDIT_ALERT_{key}"))
                .or_else(|_| std::env::var(format!("APP_AUDIT_ALERT_{key}")))
                .unwrap_or_default()
        });
    }

    pub(crate) fn configure_alerts_from_lookup(&self, var: impl Fn(&str) -> String) {
        let enabled = matches!(var("ENABLED").to_ascii_lowercase().as_str(), "true" | "1");
        let secret = var("SIGNING_SECRET");
        let parsed_actions = parse_alert_actions(&var("ACTIONS"));
        let actions = (!parsed_actions.is_empty()).then_some(parsed_actions);
        let config = AuditWebhookConfig {
            url: var("WEBHOOK_URL").trim().into(),
            hmac_secret: (!secret.trim().is_empty()).then_some(secret),
            queue_capacity: var("QUEUE_CAPACITY")
                .parse::<usize>()
                .unwrap_or(100)
                .clamp(1, 4096),
            cooldown: Duration::from_secs(var("COOLDOWN_SECONDS").parse::<u64>().unwrap_or(30)),
            max_per_minute: var("MAX_EVENTS_PER_MINUTE")
                .parse::<usize>()
                .unwrap_or(60)
                .clamp(1, 2000),
        };
        self.configure_alerts_with_private_policy(
            enabled,
            config,
            actions,
            allow_private_webhook_from_env(),
        );
    }

    pub fn configure_alerts(&self, enabled: bool, config: AuditWebhookConfig) {
        self.configure_alerts_with_private_policy(
            enabled,
            config,
            None,
            allow_private_webhook_from_env(),
        );
    }

    pub fn configure_alerts_with_actions(
        &self,
        enabled: bool,
        config: AuditWebhookConfig,
        actions: Option<Vec<String>>,
    ) {
        self.configure_alerts_with_private_policy(
            enabled,
            config,
            actions,
            allow_private_webhook_from_env(),
        );
    }

    /// Configure audit alerts allowing private/loopback webhook endpoints (for controlled local tests).
    pub fn configure_alerts_allow_private(&self, enabled: bool, config: AuditWebhookConfig) {
        self.configure_alerts_with_private_policy(enabled, config, None, true);
    }

    fn configure_alerts_with_private_policy(
        &self,
        enabled: bool,
        config: AuditWebhookConfig,
        actions: Option<Vec<String>>,
        allow_private: bool,
    ) {
        self.alerts.get_or_init(|| {
            let mut status = Self::default_alert_status();
            if let Some(custom_actions) = actions
                && !custom_actions.is_empty()
            {
                status.actions = custom_actions;
            }
            status.webhook_configured = !config.url.trim().is_empty();
            status.signed = config
                .hmac_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            status.cooldown_seconds = config.cooldown.as_secs();
            status.enabled = enabled
                && tokio::runtime::Handle::try_current().is_ok()
                && AuditWebhookService::validate_webhook_url_with_options(
                    &config.url,
                    allow_private,
                )
                .is_ok();
            let service = status
                .enabled
                .then(|| AuditWebhookService::start_with_private_policy(config, allow_private));
            AlertSettings { status, service }
        });
    }
    fn default_alert_status() -> AlertStatus {
        AlertStatus {
            enabled: false,
            webhook_configured: false,
            signed: false,
            cooldown_seconds: 30,
            actions: [
                "AUTH_LOGIN_FAILED",
                "AUTHORIZATION_DENIED",
                "CONNECTION_ACCESS_DENIED",
                "USER_ROLE_CHANGE",
                "USER_DISABLE",
                "CONNECTION_ACCESS_UPDATE",
                "AUDIT_ALERT_TEST",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        }
    }
    pub fn alert_status(&self) -> AlertStatus {
        self.alerts
            .get()
            .map_or_else(Self::default_alert_status, |s| s.status.clone())
    }
}
