use crate::{
    crypto::{CryptoService, hex_encode},
    db::{Store, sqlite_err},
};
use chrono::{DateTime, Utc};
use zql_core::{AuditLogEntry, ZqlResult};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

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

impl Store {
    /// Atomically append an audit event, linking `prev_hash` to `audit_chain_state.anchor_hash`.
    pub fn append_audit_log(&self, event: &NewAuditEvent) -> ZqlResult<AuditLogEntry> {
        let now: DateTime<Utc> = Utc::now();
        let created_at_ms = now.timestamp_millis();
        let created_at = now.to_rfc3339();
        let actor = if event.actor.trim().is_empty() {
            "desktop"
        } else {
            event.actor.trim()
        };

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(sqlite_err)?;

        let prev_hash: Option<String> = tx
            .query_row(
                "SELECT anchor_hash FROM audit_chain_state WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(sqlite_err)?;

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

        tx.execute(
            "INSERT INTO audit_log (
                actor, action, connection_id, target, detail,
                remote_address, forwarded_for, user_agent, request_id,
                prev_hash, event_hash, created_at_ms, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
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
            ],
        )
        .map_err(sqlite_err)?;
        let id = tx.last_insert_rowid();

        tx.execute(
            "INSERT INTO audit_chain_state (id, anchor_hash, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET anchor_hash = excluded.anchor_hash, updated_at = excluded.updated_at",
            params![&event_hash, &created_at],
        )
        .map_err(sqlite_err)?;

        tx.commit().map_err(sqlite_err)?;

        let entry=AuditLogEntry {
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
        };
        drop(conn);
        if let Some(settings)=self.alerts.get()
            && let Some(service)=settings.service.as_ref()
            && settings.status.actions.contains(&entry.action)
        {
            service.try_enqueue(entry.clone());
        }
        Ok(entry)
    }

    /// Verify the entire audit log SHA-256 hash chain from oldest to newest and against `audit_chain_state`.
    pub fn verify_audit_chain(&self) -> ZqlResult<AuditChainVerification> {
        let conn = self.lock_conn()?;
        let anchor_hash: Option<String> = conn
            .query_row(
                "SELECT anchor_hash FROM audit_chain_state WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(sqlite_err)?;

        let mut stmt = conn
            .prepare(
                "SELECT id, actor, action, connection_id, target, detail,
                        remote_address, forwarded_for, user_agent, request_id,
                        prev_hash, event_hash, created_at_ms
                 FROM audit_log ORDER BY id ASC",
            )
            .map_err(sqlite_err)?;

        let rows = stmt
            .query_map([], |r| {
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

        let mut expected_prev: Option<String> = None;
        let mut checked_count = 0usize;
        let mut unchained_count = 0usize;
        let mut seen_chained = false;

        for row in rows {
            let (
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
            ) = row.map_err(sqlite_err)?;

            let Some(stored_hash) = event_hash else {
                if seen_chained {
                    return Ok(AuditChainVerification {
                        status: AuditChainStatus::Invalid,
                        checked_count,
                        unchained_count: unchained_count + 1,
                        first_invalid_id: Some(id),
                        anchor_hash,
                        message: format!("Audit row #{id} is missing event_hash after chained rows"),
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
                    message: format!(
                        "First chained audit row #{id} has non-null prev_hash (possible head deletion tampering)"
                    ),
                });
            }

            if seen_chained && prev_hash != expected_prev {
                return Ok(AuditChainVerification {
                    status: AuditChainStatus::Invalid,
                    checked_count,
                    unchained_count,
                    first_invalid_id: Some(id),
                    anchor_hash,
                    message: format!("Audit row #{id} prev_hash does not match preceding event_hash"),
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
                    message: format!("Audit row #{id} event_hash mismatch (tampering detected)"),
                });
            }

            seen_chained = true;
            checked_count += 1;
            expected_prev = Some(stored_hash);
        }

        if let Some(ref anchor) = anchor_hash
            && expected_prev.as_deref() != Some(anchor.as_str())
        {
            return Ok(AuditChainVerification {
                status: AuditChainStatus::Invalid,
                checked_count,
                unchained_count,
                first_invalid_id: None,
                anchor_hash,
                message: "Audit chain head does not match audit_chain_state.anchor_hash (possible tail truncation)".to_string(),
            });
        }

        let status = if unchained_count > 0 {
            AuditChainStatus::Partial
        } else {
            AuditChainStatus::Valid
        };
        let message = match status {
            AuditChainStatus::Valid => format!("Verified {checked_count} chained audit event(s)"),
            AuditChainStatus::Partial => {
                format!("Verified {checked_count} chained event(s); {unchained_count} legacy unchained row(s) precede chain start")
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
        let conn = self.lock_conn()?;
        let values = |sql: &str| -> ZqlResult<Vec<String>> {
            let mut stmt = conn.prepare(sql).map_err(sqlite_err)?;
            stmt.query_map([], |r| r.get(0)).map_err(sqlite_err)?
                .collect::<Result<_, _>>().map_err(sqlite_err)
        };
        Ok((values("SELECT DISTINCT actor FROM audit_log ORDER BY actor")?,
            values("SELECT DISTINCT action FROM audit_log ORDER BY action")?))
    }

    pub fn audit_detail(&self, id: i64) -> ZqlResult<String> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT COALESCE(detail, '') FROM audit_log WHERE id = ?1", [id], |r| r.get(0))
            .optional().map_err(sqlite_err)?
            .ok_or_else(|| zql_core::ZqlError::not_found(zql_core::ErrorCode::NotFound, "审计记录不存在。"))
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
        let conn = self.lock_conn()?;
        let limit = query.limit.unwrap_or(default_limit).min(max_limit) as i64;
        let offset = query.offset.unwrap_or(0) as i64;
        let kw = query
            .keyword
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{s}%"));

        let mut stmt = conn
            .prepare(
                "SELECT id, actor, action, connection_id, target, detail,
                        remote_address, forwarded_for, user_agent, request_id,
                        prev_hash, event_hash, created_at
                 FROM audit_log
                 WHERE (?1 IS NULL OR actor = ?1)
                   AND (?2 IS NULL OR action = ?2)
                   AND (?3 IS NULL OR connection_id = ?3)
                   AND (?4 IS NULL OR created_at_ms >= ?4)
                   AND (?5 IS NULL OR created_at_ms <= ?5)
                   AND (?6 IS NULL OR COALESCE(target, '') LIKE ?6 OR COALESCE(detail, '') LIKE ?6 OR action LIKE ?6)
                 ORDER BY id DESC
                 LIMIT ?7 OFFSET ?8",
            )
            .map_err(sqlite_err)?;
        let rows = stmt
            .query_map(
                params![
                    query.actor.as_deref(),
                    query.action.as_deref(),
                    query.connection_id,
                    query.from_ms,
                    query.to_ms,
                    kw.as_deref(),
                    limit,
                    offset
                ],
                |r| {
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
                },
            )
            .map_err(sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(sqlite_err)
    }

    pub fn export_audit_logs_csv(&self, query: &AuditLogQuery) -> ZqlResult<String> {
        let entries = self.query_audit_logs_capped(query, 10_000, 10_000)?;
        let mut out = String::from(
            "id,createdAt,actor,action,connectionId,target,detail,remoteAddress,requestId,eventHash\n",
        );
        for e in entries {
            let conn_id = e.connection_id.map(|v| v.to_string()).unwrap_or_default();
            let fields = [
                e.id.to_string(),
                e.created_at,
                e.actor,
                e.action,
                conn_id,
                e.target.unwrap_or_default(),
                e.detail.unwrap_or_default(),
                e.remote_address.unwrap_or_default(),
                e.request_id.unwrap_or_default(),
                e.event_hash.unwrap_or_default(),
            ];
            for (idx, field) in fields.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&csv_escape(field));
            }
            out.push('\n');
        }
        Ok(out)
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

// ── Async Audit Webhook Service ──────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct AuditWebhookConfig {
    pub url: String,
    pub hmac_secret: Option<String>,
    pub queue_capacity: usize,
    pub cooldown: Duration,
    pub max_per_minute: usize,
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
/// per-action 30-second cooldown, and 60/minute sliding-window rate limit.
pub struct AuditWebhookService {
    config: AuditWebhookConfig,
    limiter: Mutex<RateLimiterState>,
    tx: mpsc::Sender<AuditLogEntry>,
}

/// Alias matching `docs/ARCHITECTURE.md` naming.
pub type AuditAlertDispatcher = AuditWebhookService;

impl AuditWebhookService {
    /// Start a background tokio worker dispatching webhooks via `reqwest` (pure-Rust `rustls`).
    pub fn start(config: AuditWebhookConfig) -> Self {
        let cap = config.queue_capacity.max(1);
        let (tx, mut rx) = mpsc::channel::<AuditLogEntry>(cap);
        let worker_cfg = config.clone();

        if !worker_cfg.url.trim().is_empty()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(async move {
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(10))
                    .build()
                    .ok();
                while let Some(entry) = rx.recv().await {
                    let Some(ref client) = client else { continue };
                    let Ok(body) = serde_json::to_vec(&serde_json::json!({
                        "type":"mydatadev.audit","occurredAt":entry.created_at,"actor":entry.actor,
                        "action":entry.action,"target":entry.target,"detail":entry.detail,"requestId":entry.request_id,
                        "remoteAddress":entry.remote_address,"eventHash":entry.event_hash
                    })) else {
                        continue;
                    };
                    let mut req = client
                        .post(&worker_cfg.url)
                        .header("Content-Type", "application/json")
                        .header("User-Agent", "ZQL-AuditWebhook/1.0")
                        .body(body.clone());
                    if let Some(ref secret) = worker_cfg.hmac_secret
                        && !secret.is_empty()
                    {
                        let sig = Self::sign_payload(secret, &body);
                        req = req.header("X-ZQL-Signature", &sig)
                            .header("X-MyDataDev-Signature-256",sig);
                    }
                    if let Err(err) = req.send().await.and_then(|r|r.error_for_status()) {
                        tracing::warn!(target: "zql_store::audit", "审计告警发送失败：{}",err.without_url());
                    }
                }
            });
        }

        Self {
            config,
            limiter: Mutex::new(RateLimiterState {
                last_by_key: HashMap::new(),
                recent_window: VecDeque::new(),
            }),
            tx,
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

    pub fn try_enqueue_at(&self, entry: AuditLogEntry, now: Instant) -> bool {
        let key = format!(
            "{}:{}",
            entry.action,
            entry.connection_id.map(|c| c.to_string()).unwrap_or_default()
        );
        {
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
            if state.recent_window.len() >= self.config.max_per_minute {
                return false;
            }
            if let Some(&last) = state.last_by_key.get(&key)
                && now.saturating_duration_since(last) < self.config.cooldown
            {
                return false;
            }
            state.last_by_key.retain(|_,last| now.saturating_duration_since(*last)<self.config.cooldown);
            if state.last_by_key.len() >= 2000 { return false; }
            state.last_by_key.insert(key, now);
            state.recent_window.push_back(now);
        }

        self.tx.try_send(entry).is_ok()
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

        assert_eq!(store.verify_audit_chain().unwrap().status, AuditChainStatus::Valid);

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
        let csv = store2.export_audit_logs_csv(&AuditLogQuery::default()).unwrap();
        // 1 header line + 120 data lines
        assert_eq!(csv.lines().count(), 121);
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
impl Store {
    pub fn configure_alerts_from_env(&self) {
        let var = |key: &str| {
            std::env::var(format!("ZQL_AUDIT_ALERT_{key}"))
                .or_else(|_| std::env::var(format!("APP_AUDIT_ALERT_{key}")))
                .unwrap_or_default()
        };
        let enabled = matches!(var("ENABLED").to_ascii_lowercase().as_str(), "true" | "1");
        let secret = var("SIGNING_SECRET");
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
        self.configure_alerts(enabled, config);
    }

    pub fn configure_alerts(&self, enabled: bool, config: AuditWebhookConfig) {
        self.alerts.get_or_init(|| {
            let mut status = Self::default_alert_status();
            status.webhook_configured = !config.url.trim().is_empty();
            status.signed = config
                .hmac_secret
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            status.cooldown_seconds = config.cooldown.as_secs();
            status.enabled = enabled
                && tokio::runtime::Handle::try_current().is_ok()
                && reqwest::Url::parse(&config.url).is_ok_and(|u| {
                    matches!(u.scheme(), "http" | "https")
                        && u.has_host()
                        && u.username().is_empty()
                        && u.password().is_none()
                });
            let service = status.enabled.then(|| AuditWebhookService::start(config));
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
