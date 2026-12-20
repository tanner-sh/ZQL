use chrono::{DateTime, Utc};
use zql_core::cron_eval::{CronSchedule, parse_timezone};
use std::collections::HashMap;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_ops::AppServices;
use zql_server::{ZqlServer, ServerHandle};
use zql_store::{AppHome, ScheduledQueryRecord, SchemaSnapshotTargetRecord};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

const DEFAULT_DESKTOP_PORT: u16 = 15173;
const CRON_SWEEP_INTERVAL_SECS: u64 = 30;
const STAGING_CLEANUP_INTERVAL_SECS: i64 = 3600;

static LOGGING_INIT: OnceLock<()> = OnceLock::new();

/// Initialize `tracing_subscriber` logging to `<home>/logs/zql.log` and `stderr`.
pub fn init_logging(home: &AppHome) {
    LOGGING_INIT.get_or_init(|| {
        let _ = home.ensure_dirs();
        let filter = EnvFilter::try_from_env("ZQL_LOG")
            .or_else(|_| EnvFilter::try_from_default_env())
            .unwrap_or_else(|_| {
                EnvFilter::new("info,zql_app=info,zql_server=info,zql_engine=info,zql_ops=info")
            });

        let log_path = home.log_path();
        let file_writer = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok()
            .map(Mutex::new);

        let stderr_layer = fmt::layer()
            .with_target(true)
            .with_writer(std::io::stderr);

        if let Some(file_mutex) = file_writer {
            let file_layer = fmt::layer()
                .with_ansi(false)
                .with_target(true)
                .with_writer(file_mutex);
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(crate::log_filter::DesktopLogFilter)
                .with(stderr_layer)
                .with(file_layer)
                .try_init();
        } else {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(crate::log_filter::DesktopLogFilter)
                .with(stderr_layer)
                .try_init();
        }
    });
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct InstanceLockPayload {
    pid: u32,
    started_at: String,
    home: String,
}

/// Scoped advisory single-instance lockfile at `<home>/runtime/app.lock`.
/// Because it is scoped to `AppHome`, isolated `ZQL_HOME` test homes run in parallel.
pub struct InstanceLock {
    path: PathBuf,
    owned: bool,
}

impl InstanceLock {
    pub fn acquire(home: &AppHome) -> ZqlResult<Self> {
        home.ensure_dirs()?;
        let lock_path = home.app_lock_path();
        let allow_multi = std::env::var("ZQL_ALLOW_MULTI_INSTANCE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        if let Some(existing) = Self::read_payload(&lock_path) {
            let same_pid = existing.pid == std::process::id();
            if !same_pid && is_process_alive(existing.pid) {
                if allow_multi {
                    tracing::warn!(
                        target: "zql_app",
                        existing_pid = existing.pid,
                        "Another ZQL instance is running in this home, continuing due to ZQL_ALLOW_MULTI_INSTANCE"
                    );
                    return Ok(Self {
                        path: lock_path,
                        owned: false,
                    });
                }
                return Err(ZqlError::new(
                    409,
                    ErrorCode::InternalError,
                    format!(
                        "ZQL 已在当前数据目录运行中 (PID {})，请切换至已打开窗口或退出后再试。",
                        existing.pid
                    ),
                ));
            }
            // Stale lockfile from crashed process — remove cleanly before re-acquiring
            let _ = std::fs::remove_file(&lock_path);
        }

        let payload = InstanceLockPayload {
            pid: std::process::id(),
            started_at: Utc::now().to_rfc3339(),
            home: home.root().display().to_string(),
        };
        let bytes = serde_json::to_vec_pretty(&payload)
            .map_err(|e| ZqlError::internal(format!("序列化实例锁失败: {e}")))?;

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut f) => {
                let _ = f.write_all(&bytes);
                let _ = f.sync_all();
                Ok(Self {
                    path: lock_path,
                    owned: true,
                })
            }
            Err(e) if allow_multi => {
                tracing::warn!(target: "zql_app", "Instance lock race ignored: {e}");
                Ok(Self {
                    path: lock_path,
                    owned: false,
                })
            }
            Err(e) => Err(ZqlError::new(
                409,
                ErrorCode::InternalError,
                format!("无法获取 ZQL 实例锁 ({}): {e}", lock_path.display()),
            )),
        }
    }

    fn read_payload(path: &Path) -> Option<InstanceLockPayload> {
        let mut f = File::open(path).ok()?;
        let mut s = String::new();
        std::io::Read::read_to_string(&mut f, &mut s).ok()?;
        serde_json::from_str(&s).ok()
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// Complete desktop backend runtime: shared Tokio pool, `AppServices`, embedded `ZqlServer`,
/// background cron scheduler, and single-instance advisory lock.
pub struct DesktopRuntime {
    pub home: AppHome,
    pub tokio_rt: Arc<Runtime>,
    pub services: Arc<AppServices>,
    pub server_base_url: String,
    #[allow(dead_code)]
    pub server_port: u16,
    server_handle: Arc<Mutex<Option<ServerHandle>>>,
    cron_cancel: CancellationToken,
    instance_lock: Arc<Mutex<Option<InstanceLock>>>,
}

impl DesktopRuntime {
    pub fn boot() -> ZqlResult<Self> {
        let home = AppHome::resolve()?;
        home.ensure_dirs()?;
        init_logging(&home);

        let instance_lock = InstanceLock::acquire(&home)?;

        let tokio_rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("zql-desktop-rt")
                .build()
                .map_err(|e| ZqlError::internal(format!("启动 Tokio 运行时失败: {e}")))?,
        );

        let services = AppServices::open(home.clone())?;

        // 启动时回收异常重启残留的僵尸后台任务与暂存文件
        match services.recover_interrupted_jobs() {
            Ok(report) => {
                if report.has_recovered() || !report.residual_file_paths.is_empty() {
                    tracing::warn!(
                        target: "zql_app",
                        total_recovered = report.total_recovered,
                        backup_tasks = report.backup_tasks,
                        backup_histories = report.backup_histories,
                        restore_jobs = report.restore_jobs,
                        scheduled_query_runs = report.scheduled_query_runs,
                        sql_file_executions = report.sql_file_executions,
                        sql_command_jobs = report.sql_command_jobs,
                        migration_jobs = report.migration_jobs,
                        migration_items = report.migration_items,
                        residual_files = report.residual_file_paths.len(),
                        "桌面端启动恢复完成：已回收异常中断的后台任务与残留文件"
                    );
                } else {
                    tracing::info!(
                        target: "zql_app",
                        "桌面端启动恢复检查完成：无残留中断任务"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "桌面端启动回收异常中断任务失败，将继续启动"
                );
            }
        }

        // Start embedded HTTP + MCP loopback server on ZQL_PORT (default 15173) with :0 fallback
        let preferred_port = std::env::var("ZQL_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(DEFAULT_DESKTOP_PORT);

        let server_handle = tokio_rt.block_on(async {
            let preferred_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, preferred_port));
            match ZqlServer::start(services.clone(), preferred_addr).await {
                Ok(handle) => Ok(handle),
                Err(first_err) => {
                    tracing::warn!(
                        target: "zql_app",
                        port = preferred_port,
                        error = %first_err,
                        "Preferred loopback port unavailable, falling back to ephemeral port"
                    );
                    let fallback_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
                    ZqlServer::start(services.clone(), fallback_addr).await
                }
            }
        })?;

        let server_port = server_handle.port();
        let server_base_url = server_handle.base_url().to_string();
        tracing::info!(
            target: "zql_app",
            home = %home.root().display(),
            url = %server_base_url,
            "ZQL desktop runtime booted"
        );

        let cron_cancel = CancellationToken::new();
        spawn_cron_scheduler(&tokio_rt, services.clone(), cron_cancel.clone());

        let rt = Self {
            home,
            tokio_rt,
            services,
            server_base_url,
            server_port,
            server_handle: Arc::new(Mutex::new(Some(server_handle))),
            cron_cancel,
            instance_lock: Arc::new(Mutex::new(Some(instance_lock))),
        };
        spawn_signal_handler(&rt.tokio_rt, rt.shutdown_handle(), rt.cron_cancel.clone());
        Ok(rt)
    }

    pub fn shutdown_handle(&self) -> DesktopShutdownHandle {
        DesktopShutdownHandle {
            tokio_rt: self.tokio_rt.clone(),
            server_handle: self.server_handle.clone(),
            cron_cancel: self.cron_cancel.clone(),
            instance_lock: self.instance_lock.clone(),
        }
    }

    /// Gracefully stop cron scheduler and embedded HTTP server (removing `cli-endpoint.json`).
    pub fn shutdown(&self) {
        self.shutdown_handle().shutdown();
    }
}

impl Drop for DesktopRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Cloneable shutdown handle passed into GPUI window-close / quit callbacks.
#[derive(Clone)]
pub struct DesktopShutdownHandle {
    tokio_rt: Arc<Runtime>,
    server_handle: Arc<Mutex<Option<ServerHandle>>>,
    cron_cancel: CancellationToken,
    instance_lock: Arc<Mutex<Option<InstanceLock>>>,
}

impl DesktopShutdownHandle {
    pub fn shutdown(&self) {
        self.cron_cancel.cancel();
        let handle = self
            .server_handle
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(handle) = handle {
            tracing::info!(target: "zql_app", port = handle.port(), "Shutting down embedded HTTP/MCP server");
            let rt = self.tokio_rt.clone();
            // Avoid block_on panic if called inside entered Tokio context by running shutdown
            // synchronously on a scoped OS thread if needed, ensuring cli-endpoint.json is removed.
            if tokio::runtime::Handle::try_current().is_ok() {
                let _ = std::thread::spawn(move || {
                    rt.block_on(handle.shutdown());
                })
                .join();
            } else {
                rt.block_on(handle.shutdown());
            }
        }
        // Explicitly release single-instance lock before OS-level process termination (`cx.quit()`)
        if let Ok(mut guard) = self.instance_lock.lock() {
            let _ = guard.take();
        }
    }
}

/// Listen for `SIGINT` (Ctrl+C) and Unix `SIGTERM`, cleaning up `cli-endpoint.json` and `app.lock`
/// before terminating cleanly. Exits silently if `cancel` fires during normal window close.
fn spawn_signal_handler(
    rt: &Runtime,
    shutdown_handle: DesktopShutdownHandle,
    cancel: CancellationToken,
) {
    rt.spawn(async move {
        let triggered: Option<&'static str> = {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{SignalKind, signal};
                let mut sigterm = signal(SignalKind::terminate()).ok();
                tokio::select! {
                    _ = cancel.cancelled() => None,
                    _ = tokio::signal::ctrl_c() => Some("SIGINT"),
                    _ = async {
                        if let Some(ref mut s) = sigterm {
                            s.recv().await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => Some("SIGTERM"),
                }
            }
            #[cfg(not(unix))]
            {
                tokio::select! {
                    _ = cancel.cancelled() => None,
                    _ = tokio::signal::ctrl_c() => Some("SIGINT"),
                }
            }
        };

        if let Some(sig_name) = triggered {
            tracing::info!(
                target: "zql_app",
                signal = sig_name,
                "Received termination signal; cleaning up server, cli-endpoint.json, and app.lock"
            );
            shutdown_handle.shutdown();
            std::process::exit(0);
        }
    });
}

/// Pure cron due-check helper: returns `true` when `expr` (5- or 6-field) in `zone` has at least
/// one scheduled fire timestamp strictly after `reference_start` and `<= now`.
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
    schedule.is_due(tz, Some(last), now)
}

#[derive(Default)]
struct ScheduleSweep {
    active: HashMap<(&'static str, i64), tokio::task::JoinHandle<()>>,
    fired: HashMap<(&'static str, i64), DateTime<Utc>>,
    last_staging_cleanup_at: Option<DateTime<Utc>>,
    staging_cleanup_worker: Option<tokio::task::JoinHandle<()>>,
}

impl ScheduleSweep {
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
        task: impl Future<Output = ()> + Send + 'static,
    ) {
        self.fired.insert(key, now);
        self.active.insert(key, tokio::spawn(task));
    }

    fn staging_cleanup_due(&self, now: DateTime<Utc>) -> bool {
        if self
            .staging_cleanup_worker
            .as_ref()
            .is_some_and(|w| !w.is_finished())
        {
            return false;
        }
        match self.last_staging_cleanup_at {
            None => true,
            Some(prev) => (now - prev).num_seconds() >= STAGING_CLEANUP_INTERVAL_SECS,
        }
    }
}

fn spawn_cron_scheduler(rt: &Runtime, services: Arc<AppServices>, cancel: CancellationToken) {
    rt.spawn(async move {
        let mut sweep = ScheduleSweep {
            // Boot recovery already ran staging cleanup; schedule next periodic sweep after interval
            last_staging_cleanup_at: Some(Utc::now()),
            ..Default::default()
        };
        let mut interval = tokio::time::interval(Duration::from_secs(CRON_SWEEP_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume immediate initial tick so startup doesn't fire jobs instantaneously
        interval.tick().await;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::info!(target: "zql_app", "Cron scheduler stopped");
                    break;
                }
                _ = interval.tick() => {
                    let now = Utc::now();
                    sweep_due_schedules(&services, &mut sweep, now).await;
                    maybe_schedule_staging_cleanup(&services, &mut sweep, now);
                }
            }
        }
    });
}

fn maybe_schedule_staging_cleanup(
    services: &Arc<AppServices>,
    sweep: &mut ScheduleSweep,
    now: DateTime<Utc>,
) -> bool {
    if !sweep.staging_cleanup_due(now) {
        return false;
    }
    sweep.last_staging_cleanup_at = Some(now);
    let svc = services.clone();
    sweep.staging_cleanup_worker = Some(tokio::spawn(async move {
        match tokio::task::spawn_blocking(move || svc.cleanup_expired_staging_and_uploads()).await {
            Ok(Ok(report)) => {
                if report.total_removed > 0 {
                    tracing::info!(
                        target: "zql_app",
                        total_removed = report.total_removed,
                        removed_part_files = report.removed_part_files,
                        removed_restore_uploads = report.removed_restore_uploads,
                        removed_restore_cache = report.removed_restore_cache,
                        removed_failed_staging = report.removed_failed_staging,
                        "定时维护清理完成：已清理过期暂存与恢复缓存"
                    );
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "定时维护清理过期暂存与恢复缓存失败"
                );
            }
            Err(join_err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %join_err,
                    "定时维护清理任务异常中断"
                );
            }
        }
    }));
    true
}

async fn sweep_due_schedules(
    services: &Arc<AppServices>,
    sweep: &mut ScheduleSweep,
    now: DateTime<Utc>,
) {
    sweep.active.retain(|_, worker| !worker.is_finished());
    let mut known = std::collections::HashSet::new();
    // 1. Scheduled backup tasks
    if let Ok(tasks) = services.ops.backup.list_tasks(None) {
        for task in tasks {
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
                sweep.start(key,now,async move {
                    tracing::info!(target: "zql_app", task_id = tid, task = %tname, "Running scheduled backup task");
                    if let Err(err) = svc.ops.backup.run_task(tid, "scheduler").await {
                        tracing::warn!(target: "zql_app", task_id = tid, error = %err, "Scheduled backup failed");
                    }
                });
            }
        }
    }

    // 2. Scheduled query exports
    if let Ok(queries) = list_enabled_scheduled_queries(&services.store) {
        for sq in queries {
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
                sweep.start(key,now,async move {
                    tracing::info!(target: "zql_app", task_id = sq.id, task = %sq.name, "Running scheduled query export");
                    if let Err(err) = svc.ops.scheduled_query.run_now(&sq, "scheduler").await {
                        tracing::warn!(target: "zql_app", task_id = sq.id, error = %err, "Scheduled query failed");
                    }
                });
            }
        }
    }

    // 3. Scheduled schema snapshot targets
    if let Ok(targets) = list_enabled_snapshot_targets(&services.store) {
        for target in targets {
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
                        target: "zql_app",
                        target_id = target.id,
                        connection_id = target.connection_id,
                        schema = %target.schema_name,
                        keep_snapshots = target.keep_snapshots,
                        "Running scheduled schema snapshot target"
                    );
                    match svc.ops.snapshots.run_target(&target, "scheduler").await {
                        Ok((cap, _, pruned)) => {
                            tracing::info!(
                                target: "zql_app",
                                target_id = target.id,
                                snapshot_id = cap.snapshot.id,
                                deduplicated = cap.deduplicated,
                                pruned = pruned,
                                "Scheduled schema snapshot completed"
                            );
                        }
                        Err(err) => {
                            tracing::warn!(
                                target: "zql_app",
                                target_id = target.id,
                                error = %err,
                                "Scheduled schema snapshot failed"
                            );
                        }
                    }
                });
            }
        }
    }
    sweep.fired.retain(|key, _| known.contains(key));
}

fn list_enabled_scheduled_queries(
    store: &zql_store::Store,
) -> ZqlResult<Vec<ScheduledQueryRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                        enabled, production_confirmed, last_run_at, last_status, last_message,
                        last_file, created_at, updated_at
                 FROM scheduled_query WHERE enabled = 1",
            )
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ScheduledQueryRecord {
                    id: r.get(0)?,
                    connection_id: r.get(1)?,
                    name: r.get(2)?,
                    sql_text: r.get(3)?,
                    export_format: r.get(4)?,
                    cron: r.get(5)?,
                    schedule_zone: r.get(6)?,
                    enabled: r.get::<_, i64>(7)? != 0,
                    production_confirmed: r.get::<_, i64>(8)? != 0,
                    last_run_at: r.get(9)?,
                    last_status: r.get(10)?,
                    last_message: r.get(11)?,
                    last_file: r.get(12)?,
                    created_at: r.get(13)?,
                    updated_at: r.get(14)?,
                })
            })
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| ZqlError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

fn list_enabled_snapshot_targets(
    store: &zql_store::Store,
) -> ZqlResult<Vec<SchemaSnapshotTargetRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                        last_run_at, last_status, last_message, created_at, updated_at
                 FROM schema_snapshot_target WHERE enabled = 1",
            )
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SchemaSnapshotTargetRecord {
                    id: r.get(0)?,
                    connection_id: r.get(1)?,
                    schema_name: r.get(2)?,
                    cron: r.get(3)?,
                    schedule_zone: r.get(4)?,
                    enabled: r.get::<_, i64>(5)? != 0,
                    keep_snapshots: r.get(6)?,
                    last_run_at: r.get(7)?,
                    last_status: r.get(8)?,
                    last_message: r.get(9)?,
                    created_at: r.get(10)?,
                    updated_at: r.get(11)?,
                })
            })
            .map_err(|e| ZqlError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| ZqlError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

#[cfg(test)]
mod schedule_tests {
    use super::*;
    use zql_core::{ConnectionRequest, DbType, Environment, ExportFormat};
    use zql_store::{CryptoService, Store};

    #[tokio::test]
    async fn sweep_rereads_history_after_restart_and_collapses_missed_windows() {
        let dir = std::env::temp_dir().join(format!("zql-schedule-{}", uuid::Uuid::new_v4()));
        let open = || {
            AppServices::from_store(Arc::new(
                Store::open_with_crypto(
                    AppHome::new(dir.clone()),
                    Arc::new(CryptoService::new("schedule-test-key")),
                )
                .unwrap(),
            ))
        };
        let services = open();
        let db = services
            .store
            .create_connection(&ConnectionRequest {
                name: "scheduled".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", dir.join("test.sqlite").display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let task = services
            .ops
            .scheduled_query
            .create(&zql_ops::ScheduledQueryCreateRequest {
                connection_id: db.id,
                name: "reload".into(),
                sql_text: "SELECT 42 AS n".into(),
                export_format: ExportFormat::Csv,
                cron: "0 * * * * *".into(),
                schedule_zone: Some("UTC".into()),
                enabled: true,
                production_confirmation: None,
                actor: None,
            })
            .unwrap();
        let mut sweep = ScheduleSweep::default();
        let now = Utc::now();
        sweep_due_schedules(&services, &mut sweep, now).await;
        sweep_due_schedules(&services, &mut sweep, now).await;
        assert_eq!(sweep.active.len(), 1);
        for (_, worker) in sweep.active.drain() {
            worker.await.unwrap();
        }
        let runs = services
            .store
            .list_scheduled_query_runs(task.id, 10)
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "SUCCESS");
        let finished = services
            .store
            .get_scheduled_query(task.id)
            .unwrap()
            .last_run_at
            .unwrap();
        let last = DateTime::parse_from_rfc3339(&finished)
            .unwrap()
            .with_timezone(&Utc);
        drop(sweep);
        drop(services);
        let services = open();
        let mut sweep = ScheduleSweep::default();
        sweep_due_schedules(&services, &mut sweep, last).await;
        assert!(sweep.active.is_empty());
        let later = last + chrono::Duration::hours(2);
        sweep_due_schedules(&services, &mut sweep, later).await;
        for (_, worker) in sweep.active.drain() {
            worker.await.unwrap();
        }
        sweep_due_schedules(&services, &mut sweep, later).await;
        assert!(sweep.active.is_empty());
        assert_eq!(
            services
                .store
                .list_scheduled_query_runs(task.id, 10)
                .unwrap()
                .len(),
            2
        );
        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn scheduled_snapshot_target_runs_and_prunes_via_run_target() {
        let dir = std::env::temp_dir().join(format!("zql-snap-sched-{}", uuid::Uuid::new_v4()));
        let sqlite_path = dir.join("snap.sqlite");
        std::fs::create_dir_all(&dir).unwrap();
        {
            let conn = rusqlite::Connection::open(&sqlite_path).unwrap();
            conn.execute_batch("CREATE TABLE t1 (id INTEGER PRIMARY KEY, name TEXT);")
                .unwrap();
        }
        let services = AppServices::from_store(Arc::new(
            Store::open_with_crypto(
                AppHome::new(dir.clone()),
                Arc::new(CryptoService::new("snap-sched-test-key")),
            )
            .unwrap(),
        ));
        let db = services
            .store
            .create_connection(&ConnectionRequest {
                name: "snap-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", sqlite_path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        // Seed 2 distinct prior snapshots before saving a keep_snapshots=1 target
        services
            .store
            .capture_schema_snapshot(db.id, "main", Some("old-1"), 1, "hash-old-1", "[]", "test")
            .unwrap();
        services
            .store
            .capture_schema_snapshot(db.id, "main", Some("old-2"), 1, "hash-old-2", "[]", "test")
            .unwrap();

        let target = services
            .ops
            .snapshots
            .save_target(db.id, "main", "0 * * * * *", "UTC", true, 1, "test")
            .unwrap();

        let mut sweep = ScheduleSweep::default();
        sweep_due_schedules(&services, &mut sweep, Utc::now()).await;
        assert_eq!(sweep.active.len(), 1);
        for (_, worker) in sweep.active.drain() {
            worker.await.unwrap();
        }

        let remaining = services.ops.snapshots.timeline(db.id, Some("main"), 10).unwrap();
        assert_eq!(remaining.len(), 1, "run_target 应按 keep_snapshots=1 自动裁剪旧快照");
        let updated_target = services.store.get_schema_snapshot_target(target.id).unwrap();
        assert_eq!(updated_target.last_status.as_deref(), Some("SUCCESS"));
        assert!(updated_target.last_run_at.is_some());

        // Also verify periodic staging cleanup scheduling cadence
        let now = Utc::now();
        sweep.last_staging_cleanup_at = Some(now);
        assert!(!maybe_schedule_staging_cleanup(&services, &mut sweep, now));
        let later = now + chrono::Duration::seconds(STAGING_CLEANUP_INTERVAL_SECS);
        assert!(maybe_schedule_staging_cleanup(&services, &mut sweep, later));
        if let Some(worker) = sweep.staging_cleanup_worker.take() {
            worker.await.unwrap();
        }

        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }
}
