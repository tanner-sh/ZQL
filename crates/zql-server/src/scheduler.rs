use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zql_core::cron_eval::CronSchedule;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_ops::{AppServices, parse_timezone};
use zql_store::{AppUserRecord, NewAuditEvent, Store};

use crate::i18n::web::WebMsg;

pub const ADMIN_USERNAME_ENV: &str = "ZQL_ADMIN_USERNAME";
pub const ADMIN_PASSWORD_ENV: &str = "ZQL_ADMIN_PASSWORD";
pub const WEB_CRON_SWEEP_INTERVAL_SECS: u64 = 30;
const STAGING_CLEANUP_EVERY_TICKS: u64 = 20; // ~10 minutes at 30s ticks

/// Bootstrap the initial local `ADMIN` account when the user table is empty.
///
/// Reads `ZQL_ADMIN_USERNAME` (default `"admin"`) and `ZQL_ADMIN_PASSWORD` (must be >= 12 chars).
/// If users already exist, this is a no-op returning `Ok(None)`.
pub fn bootstrap_initial_admin_from_env(store: &Store) -> ZqlResult<Option<AppUserRecord>> {
    let username = std::env::var(ADMIN_USERNAME_ENV)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "admin".to_string());
    let password = std::env::var(ADMIN_PASSWORD_ENV).ok();
    bootstrap_initial_admin(store, &username, password.as_deref())
}

/// Deterministic testable helper for first-boot local admin creation.
pub fn bootstrap_initial_admin(
    store: &Store,
    username: &str,
    password: Option<&str>,
) -> ZqlResult<Option<AppUserRecord>> {
    if !store.list_users()?.is_empty() {
        return Ok(None);
    }
    let Some(raw_pw) = password.map(str::trim).filter(|s| !s.is_empty()) else {
        tracing::warn!(
            target: "zql_web",
            "User table is empty and ZQL_ADMIN_PASSWORD is not configured; skipping initial admin bootstrap"
        );
        return Ok(None);
    };
    if raw_pw.chars().count() < 12 {
        return Err(ZqlError::bad_request(WebMsg::AdminPasswordTooShort.text()));
    }
    let uname = username.trim();
    if uname.is_empty()
        || uname.len() > 120
        || !uname
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err(ZqlError::bad_request(WebMsg::AdminUsernameInvalid.text()));
    }
    let user = store.create_local_user(uname, "Administrator", raw_pw, "ADMIN")?;
    let _ = store.append_audit_log(&NewAuditEvent {
        actor: "system".into(),
        action: "ADMIN_BOOTSTRAP".into(),
        target: Some(format!("user:{} ({})", user.id, user.username)),
        detail: Some("reason=initial_admin_bootstrap".into()),
        ..Default::default()
    });
    tracing::info!(
        target: "zql_web",
        username = %user.username,
        user_id = user.id,
        "Initial local admin account bootstrapped"
    );
    Ok(Some(user))
}

/// Pure cron due-check helper matching `zql-app`'s schedule evaluation semantics.
pub fn is_cron_due(
    expr: &str,
    zone: Option<&str>,
    last_run_at: Option<&str>,
    scheduler_started_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> bool {
    let Ok(schedule) = CronSchedule::parse(expr) else {
        return false;
    };
    let Ok(tz) = parse_timezone(zone).or_else(|_| parse_timezone(None)) else {
        return false;
    };
    let last = last_run_at
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| scheduler_started_at.min(now - chrono::Duration::seconds(60)));
    schedule.is_due(&tz, Some(last), now)
}

struct ActiveScheduledRun {
    handle: JoinHandle<bool>,
    fired_at: DateTime<Utc>,
    previous_fired: Option<DateTime<Utc>>,
}

/// Returns `true` when a scheduled task was rejected before execution due to transient
/// queue saturation, pool exhaustion, or per-connection background busy/conflict state,
/// meaning the cron window should remain eligible for retry on the next sweep tick (R-20).
fn should_rollback_fired_on_error(err: &ZqlError) -> bool {
    matches!(
        err.code,
        ErrorCode::ConnectionBackgroundBusy
            | ErrorCode::ConnectionRestoreRunning
            | ErrorCode::BackupAlreadyRunning
            | ErrorCode::RestoreAlreadyRunning
            | ErrorCode::ExportAlreadyRunning
            | ErrorCode::ExportConnectionBusy
            | ErrorCode::BackupQueueFull
            | ErrorCode::ExportQueueFull
            | ErrorCode::RestoreQueueFull
            | ErrorCode::SqlFileQueueFull
            | ErrorCode::MigrationQueueFull
            | ErrorCode::RemotePoolExhausted
    )
}

#[derive(Default)]
pub struct WebScheduleSweep {
    active: HashMap<(&'static str, i64), ActiveScheduledRun>,
    fired: HashMap<(&'static str, i64), DateTime<Utc>>,
}

impl WebScheduleSweep {
    fn due(
        &self,
        key: (&'static str, i64),
        expr: &str,
        zone: Option<&str>,
        last: Option<&str>,
        now: DateTime<Utc>,
    ) -> bool {
        if self.active.contains_key(&key) {
            return false;
        }
        let previous = self.fired.get(&key).copied();
        let latest = last
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|v| v.with_timezone(&Utc))
            .max(previous);
        let text = latest.map(|dt| dt.to_rfc3339());
        is_cron_due(expr, zone, text.as_deref(), now, now)
    }

    fn start(
        &mut self,
        key: (&'static str, i64),
        now: DateTime<Utc>,
        task: impl Future<Output = bool> + Send + 'static,
    ) {
        let previous_fired = self.fired.insert(key, now);
        self.active.insert(
            key,
            ActiveScheduledRun {
                handle: tokio::spawn(task),
                fired_at: now,
                previous_fired,
            },
        );
    }

    fn apply_rollback(
        &mut self,
        key: (&'static str, i64),
        fired_at: DateTime<Utc>,
        previous_fired: Option<DateTime<Utc>>,
    ) {
        if self.fired.get(&key) == Some(&fired_at) {
            match previous_fired {
                Some(prev) => {
                    self.fired.insert(key, prev);
                }
                None => {
                    self.fired.remove(&key);
                }
            }
        }
    }

    async fn reap_finished(&mut self) {
        let finished_keys: Vec<(&'static str, i64)> = self
            .active
            .iter()
            .filter(|(_, run)| run.handle.is_finished())
            .map(|(k, _)| *k)
            .collect();
        for key in finished_keys {
            if let Some(run) = self.active.remove(&key)
                && matches!(run.handle.await, Ok(true))
            {
                self.apply_rollback(key, run.fired_at, run.previous_fired);
            }
        }
    }

    pub async fn drain_active(&mut self) {
        let drained: Vec<_> = self.active.drain().collect();
        for (key, run) in drained {
            if matches!(run.handle.await, Ok(true)) {
                self.apply_rollback(key, run.fired_at, run.previous_fired);
            }
        }
    }
}

/// Evaluate all enabled scheduled backups, scheduled query exports, and schema snapshot targets.
pub async fn sweep_due_schedules(
    services: &Arc<AppServices>,
    sweep: &mut WebScheduleSweep,
    now: DateTime<Utc>,
) {
    sweep.reap_finished().await;
    let mut known = HashSet::new();

    // Load all enabled schedules off Tokio's async worker threads in one blocking batch,
    // using single-SQL `list_enabled_snapshot_targets()` instead of N+1 per-connection queries.
    let svc_for_load = services.clone();
    let locale = zql_core::i18n::current_locale();
    let (backup_tasks, scheduled_queries, snapshot_targets) =
        match tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                if !svc_for_load
                    .store
                    .has_any_enabled_schedules()
                    .unwrap_or(true)
                {
                    return (Vec::new(), Vec::new(), Vec::new());
                }
                let backups = svc_for_load.ops.backup.list_tasks(None).unwrap_or_default();
                let queries = svc_for_load
                    .store
                    .list_scheduled_queries(None)
                    .unwrap_or_default();
                let targets = svc_for_load
                    .store
                    .list_enabled_snapshot_targets()
                    .unwrap_or_default();
                (backups, queries, targets)
            })
        })
        .await
        {
            Ok(loaded) => loaded,
            Err(_) => return,
        };

    // 1. Scheduled backup tasks
    for task in backup_tasks {
        if !task.enabled {
            continue;
        }
        let Some(cron_expr) = task.cron.as_deref() else {
            continue;
        };
        let key = ("backup", task.id);
        known.insert(key);
        if sweep.due(
            key,
            cron_expr,
            task.schedule_zone.as_deref(),
            task.last_run_at.as_deref(),
            now,
        ) {
            let svc = services.clone();
            let tid = task.id;
            let tname = task.name.clone();
            sweep.start(key, now, async move {
                tracing::info!(
                    target: "zql_web",
                    task_id = tid,
                    task = %tname,
                    "Executing scheduled backup task"
                );
                match svc.ops.backup.run_task(tid, "scheduler").await {
                    Ok(_) => false,
                    Err(err) => {
                        let retryable = should_rollback_fired_on_error(&err);
                        tracing::warn!(
                            target: "zql_web",
                            task_id = tid,
                            error = %err,
                            retryable,
                            "Scheduled backup task failed"
                        );
                        retryable
                    }
                }
            });
        }
    }

    // 2. Scheduled query exports
    for sq in scheduled_queries.into_iter().filter(|q| q.enabled) {
        let key = ("query", sq.id);
        known.insert(key);
        if sweep.due(
            key,
            &sq.cron,
            Some(&sq.schedule_zone),
            sq.last_run_at.as_deref(),
            now,
        ) {
            let svc = services.clone();
            sweep.start(key, now, async move {
                tracing::info!(
                    target: "zql_web",
                    task_id = sq.id,
                    task = %sq.name,
                    "Executing scheduled query export task"
                );
                match svc.ops.scheduled_query.run_now(&sq, "scheduler").await {
                    Ok(_) => false,
                    Err(err) => {
                        let retryable = should_rollback_fired_on_error(&err);
                        tracing::warn!(
                            target: "zql_web",
                            task_id = sq.id,
                            error = %err,
                            retryable,
                            "Scheduled query export task failed"
                        );
                        retryable
                    }
                }
            });
        }
    }

    // 3. Scheduled schema snapshot targets (single SQL query across all connections)
    for target in snapshot_targets {
        let key = ("snapshot", target.id);
        known.insert(key);
        if sweep.due(
            key,
            &target.cron,
            Some(&target.schedule_zone),
            target.last_run_at.as_deref(),
            now,
        ) {
            let svc = services.clone();
            sweep.start(key, now, async move {
                tracing::info!(
                    target: "zql_web",
                    target_id = target.id,
                    connection_id = target.connection_id,
                    schema = %target.schema_name,
                    "Executing scheduled schema snapshot"
                );
                match svc.ops.snapshots.run_target(&target, "scheduler").await {
                    Ok(_) => false,
                    Err(err) => {
                        let retryable = should_rollback_fired_on_error(&err);
                        tracing::warn!(
                            target: "zql_web",
                            target_id = target.id,
                            error = %err,
                            retryable,
                            "Scheduled schema snapshot failed"
                        );
                        retryable
                    }
                }
            });
        }
    }

    sweep.fired.retain(|key, _| known.contains(key));
}

/// Spawn the 30-second periodic background scheduler for standalone `zql-web`.
pub fn spawn_web_scheduler(
    services: Arc<AppServices>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut sweep = WebScheduleSweep::default();
        let mut interval = tokio::time::interval(Duration::from_secs(WEB_CRON_SWEEP_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Skip immediate startup tick
        interval.tick().await;
        let mut tick_count: u64 = 0;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::info!(target: "zql_web", "Background web scheduler loop stopped");
                    break;
                }
                _ = interval.tick() => {
                    tick_count = tick_count.wrapping_add(1);
                    sweep_due_schedules(&services, &mut sweep, Utc::now()).await;
                    if tick_count.is_multiple_of(STAGING_CLEANUP_EVERY_TICKS) {
                        let svc = services.clone();
                        let locale = zql_core::i18n::current_locale();
                        if let Ok(Ok(report)) = tokio::task::spawn_blocking(move || {
                            zql_core::i18n::with_locale(locale, || {
                                svc.cleanup_expired_staging_and_uploads()
                            })
                        })
                        .await
                            && report.total_removed > 0
                        {
                            tracing::info!(
                                target: "zql_web",
                                removed = report.total_removed,
                                "Periodic cleanup of expired staging and upload files completed"
                            );
                        }
                    }
                }
            }
        }
    })
}
