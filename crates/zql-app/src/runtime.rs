use crate::i18n::{self, AppMsg};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};
use zql_core::cron_eval::CronSchedule;
use zql_core::i18n::{Locale, current_locale, with_locale};
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_ops::{AppServices, InterruptedRecoveryReport, parse_timezone};
use zql_server::{ServerHandle, ZqlServer};
use zql_store::{AppHome, ScheduledQueryRecord, SchemaSnapshotTargetRecord};

const DEFAULT_DESKTOP_PORT: u16 = 15173;
const CRON_SWEEP_INTERVAL_SECS: u64 = 30;
const STAGING_CLEANUP_INTERVAL_SECS: i64 = 3600;
const DESKTOP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(6);
const SERVER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(4);
const ENGINE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_LOG_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ROTATED_LOG_FILES: usize = 3;

static LOGGING_INIT: OnceLock<()> = OnceLock::new();

/// Size-bounded rotating log file writer (`zql.log` -> `zql.log.1` .. `zql.log.3`).
struct RotatingLogFile {
    path: PathBuf,
    file: Option<File>,
    current_bytes: u64,
    max_bytes: u64,
    max_backups: usize,
}

impl RotatingLogFile {
    fn open(path: PathBuf, max_bytes: u64, max_backups: usize) -> std::io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let current_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            path,
            file: Some(file),
            current_bytes,
            max_bytes: max_bytes.max(1024),
            max_backups,
        })
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        if self.max_backups == 0 {
            let _ = std::fs::remove_file(&self.path);
        } else {
            for idx in (1..=self.max_backups).rev() {
                let dst = Self::backup_path(&self.path, idx);
                if idx == self.max_backups {
                    let _ = std::fs::remove_file(&dst);
                }
                let src = if idx == 1 {
                    self.path.clone()
                } else {
                    Self::backup_path(&self.path, idx - 1)
                };
                if src.exists() {
                    let _ = std::fs::rename(&src, &dst);
                }
            }
        }
        let fresh = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&self.path)?;
        self.file = Some(fresh);
        self.current_bytes = 0;
        Ok(())
    }

    fn backup_path(base: &std::path::Path, index: usize) -> PathBuf {
        let mut os = base.as_os_str().to_os_string();
        os.push(format!(".{index}"));
        PathBuf::from(os)
    }
}

impl Write for RotatingLogFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.current_bytes > 0
            && self.current_bytes.saturating_add(buf.len() as u64) > self.max_bytes
        {
            let _ = self.rotate();
        }
        let Some(ref mut f) = self.file else {
            return Ok(buf.len());
        };
        let written = f.write(buf)?;
        self.current_bytes = self.current_bytes.saturating_add(written as u64);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(ref mut f) = self.file {
            f.flush()?;
        }
        Ok(())
    }
}

/// Initialize `tracing_subscriber` logging to `<home>/logs/zql.log` (size-rotated) and `stderr`.
pub fn init_logging(home: &AppHome) {
    LOGGING_INIT.get_or_init(|| {
        let _ = home.ensure_dirs();
        let filter = EnvFilter::try_from_env("ZQL_LOG")
            .or_else(|_| EnvFilter::try_from_default_env())
            .unwrap_or_else(|_| {
                EnvFilter::new("info,zql_app=info,zql_server=info,zql_engine=info,zql_ops=info")
            });

        let log_path = home.log_path();
        let file_writer =
            RotatingLogFile::open(log_path, MAX_LOG_FILE_BYTES, MAX_ROTATED_LOG_FILES)
                .ok()
                .map(Mutex::new);

        let stderr_layer = fmt::layer().with_target(true).with_writer(std::io::stderr);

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

/// 进程持有 runtime/app.guard 的独占锁，并在 runtime/app.lock 中记录实例信息。
/// 不同 AppHome 下的进程彼此独立。
pub struct InstanceLock {
    path: PathBuf,
    guard: Option<File>,
}

impl InstanceLock {
    pub fn acquire(home: &AppHome) -> ZqlResult<Self> {
        home.ensure_dirs()?;
        let lock_path = home.app_lock_path();
        let allow_multi = std::env::var("ZQL_ALLOW_MULTI_INSTANCE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        // 固定的锁文件只用于进程互斥，避免删除并重建文件时两个进程锁住不同的 inode。
        // app.lock 仅记录持有者信息，崩溃遗留或写入中断均不影响下次获取。
        let guard = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path.with_extension("guard"))
            .map_err(|err| {
                ZqlError::internal(i18n::format_runtime_open_lock_failed(err, current_locale()))
            })?;
        match guard.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) if allow_multi => {
                tracing::warn!(
                    target: "zql_app",
                    "Allowing multiple instances in the same data directory per ZQL_ALLOW_MULTI_INSTANCE"
                );
                return Ok(Self {
                    path: lock_path,
                    guard: None,
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(ZqlError::new(
                    409,
                    ErrorCode::InternalError,
                    AppMsg::RuntimeAlreadyRunning.text(),
                ));
            }
            Err(std::fs::TryLockError::Error(err)) => {
                return Err(ZqlError::internal(
                    i18n::format_runtime_acquire_lock_failed(err, current_locale()),
                ));
            }
        }

        let payload = InstanceLockPayload {
            pid: std::process::id(),
            started_at: Utc::now().to_rfc3339(),
            home: home.root().display().to_string(),
        };
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|e| {
            ZqlError::internal(i18n::format_runtime_serialize_lock_failed(
                e,
                current_locale(),
            ))
        })?;

        if let Err(err) = std::fs::remove_file(&lock_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(ZqlError::internal(i18n::format_runtime_clean_lock_failed(
                err,
                current_locale(),
            )));
        }
        File::create_new(&lock_path)
            .and_then(|mut f| f.write_all(&bytes))
            .map_err(|err| {
                ZqlError::internal(i18n::format_runtime_write_lock_failed(
                    err,
                    current_locale(),
                ))
            })?;
        Ok(Self {
            path: lock_path,
            guard: Some(guard),
        })
    }

    #[cfg(test)]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        if self.guard.is_some() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Complete desktop backend runtime: shared Tokio pool, `AppServices`, embedded `ZqlServer`,
/// background cron scheduler, and single-instance advisory lock.
pub struct DesktopRuntime {
    pub home: AppHome,
    pub tokio_rt: Arc<Runtime>,
    pub services: Arc<AppServices>,
    pub server_base_url: String,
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

        let worker_threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 4))
            .unwrap_or(4);
        let tokio_rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(worker_threads)
                .max_blocking_threads(16)
                .enable_all()
                .thread_name("zql-desktop-rt")
                .build()
                .map_err(|e| {
                    ZqlError::internal(i18n::format_runtime_tokio_init_failed(e, current_locale()))
                })?,
        );

        let services = AppServices::open(home.clone())?;

        // 启动阶段 1（轻量同步）：仅恢复 SQLite 中 8 张后台任务表的僵尸 RUNNING/QUEUED 状态，
        // 保证数据库状态立即可靠；耗时的递归磁盘孤儿文件清扫延后至后台 Tokio spawn_blocking 执行，不阻塞首屏 TTI。
        let recovery_report = match services.recover_interrupted_jobs_db() {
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
                        "Desktop startup DB recovery completed: reclaimed interrupted background job records; scheduling async artifact sweep"
                    );
                } else {
                    tracing::info!(
                        target: "zql_app",
                        "Desktop startup DB recovery check completed: no interrupted jobs found"
                    );
                }
                report
            }
            Err(err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "Failed to recover interrupted background jobs during desktop startup; continuing boot"
                );
                InterruptedRecoveryReport::default()
            }
        };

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

        let server_base_url = server_handle.base_url().to_string();
        tracing::info!(
            target: "zql_app",
            home = %home.root().display(),
            url = %server_base_url,
            "ZQL desktop runtime booted"
        );

        let cron_cancel = CancellationToken::new();
        // 启动阶段 2（后台异步）：在 Tokio 阻塞线程池执行孤儿暂存文件与缓存清扫，并透传当前 Locale，彻底移出首屏启动关键路径。
        drop(spawn_startup_artifact_sweep(
            &tokio_rt,
            services.clone(),
            recovery_report,
            cron_cancel.clone(),
            current_locale(),
        ));
        spawn_cron_scheduler(&tokio_rt, services.clone(), cron_cancel.clone());

        let rt = Self {
            home,
            tokio_rt,
            services,
            server_base_url,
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
            services: self.services.clone(),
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
    services: Arc<AppServices>,
    server_handle: Arc<Mutex<Option<ServerHandle>>>,
    cron_cancel: CancellationToken,
    instance_lock: Arc<Mutex<Option<InstanceLock>>>,
}

/// Execute a desktop shutdown future on `rt` with a hard timeout fallback (`P-04`), safe whether
/// called from outside Tokio or inside an entered Tokio runtime (avoiding `block_on` panic and
/// unbounded `.join()` stalls on hung requests or child-process teardown).
/// Returns `true` if `fut` finished before `timeout`, or `false` if the hard timeout tripped.
pub(crate) fn run_shutdown_with_hard_timeout<F>(rt: Arc<Runtime>, timeout: Duration, fut: F) -> bool
where
    F: Future<Output = ()> + Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        let (tx, rx) = std::sync::mpsc::channel();
        let spawn_res = std::thread::Builder::new()
            .name("zql-desktop-shutdown".into())
            .spawn(move || {
                let completed =
                    rt.block_on(async move { tokio::time::timeout(timeout, fut).await.is_ok() });
                let _ = tx.send(completed);
            });
        match spawn_res {
            Ok(_) => rx
                .recv_timeout(timeout.saturating_add(Duration::from_millis(500)))
                .unwrap_or(false),
            Err(err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "Failed to spawn desktop shutdown thread; proceeding with best-effort cleanup"
                );
                false
            }
        }
    } else {
        rt.block_on(async move { tokio::time::timeout(timeout, fut).await.is_ok() })
    }
}

impl DesktopShutdownHandle {
    /// Immediately invalidate all active MCP sessions on the embedded loopback server.
    pub fn invalidate_mcp_sessions(&self) {
        if let Ok(guard) = self.server_handle.lock()
            && let Some(ref handle) = *guard
        {
            handle.invalidate_mcp_sessions();
        }
    }

    pub fn shutdown(&self) {
        self.cron_cancel.cancel();
        let handle = self
            .server_handle
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(handle) = handle {
            let port = handle.port();
            let endpoint_path = handle
                .endpoint_file_path()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| self.services.store.home().cli_endpoint_path());
            tracing::info!(target: "zql_app", port, "Shutting down embedded HTTP/MCP server");
            let rt = self.tokio_rt.clone();
            let svc = self.services.clone();
            // Run shutdown with a bounded hard timeout so hung requests, SSH tunnels, or external
            // driver agents can never deadlock desktop exit, and always ensure cli-endpoint.json
            // is cleaned up afterwards (P-04).
            let shutdown_fut = async move {
                handle.shutdown_with_timeout(SERVER_SHUTDOWN_TIMEOUT).await;
                if tokio::time::timeout(
                    ENGINE_SHUTDOWN_TIMEOUT,
                    svc.engine.shutdown_all_resources(),
                )
                .await
                .is_err()
                {
                    tracing::warn!(
                        target: "zql_app",
                        timeout_ms = ENGINE_SHUTDOWN_TIMEOUT.as_millis() as u64,
                        "Desktop engine resource shutdown timed out; continuing exit"
                    );
                }
            };
            let completed =
                run_shutdown_with_hard_timeout(rt, DESKTOP_SHUTDOWN_TIMEOUT, shutdown_fut);
            if !completed {
                tracing::warn!(
                    target: "zql_app",
                    port,
                    timeout_ms = DESKTOP_SHUTDOWN_TIMEOUT.as_millis() as u64,
                    "Desktop graceful shutdown exceeded hard timeout; forcing cleanup"
                );
            }
            if endpoint_path.exists() {
                let _ = std::fs::remove_file(&endpoint_path);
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
    schedule.is_due(&tz, Some(last), now)
}

struct ActiveScheduledRun {
    handle: tokio::task::JoinHandle<bool>,
    fired_at: DateTime<Utc>,
    previous_fired: Option<DateTime<Utc>>,
}

/// Returns `true` when a scheduled task was rejected before execution due to transient
/// queue saturation, pool exhaustion, or per-connection background busy/conflict state,
/// meaning `sweep.fired` must be rolled back so the cron window is retried on the next tick (R-20).
/// Mirrors `zql-server/src/scheduler.rs::should_rollback_fired_on_error`.
pub(crate) fn should_rollback_fired_on_error(err: &ZqlError) -> bool {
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
struct ScheduleSweep {
    active: HashMap<(&'static str, i64), ActiveScheduledRun>,
    fired: HashMap<(&'static str, i64), DateTime<Utc>>,
    empty_schedule_revision: Option<u64>,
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

    #[cfg(test)]
    async fn drain_active(&mut self) {
        let drained: Vec<_> = self.active.drain().collect();
        for (key, run) in drained {
            if matches!(run.handle.await, Ok(true)) {
                self.apply_rollback(key, run.fired_at, run.previous_fired);
            }
        }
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

fn spawn_startup_artifact_sweep(
    rt: &Runtime,
    services: Arc<AppServices>,
    report: InterruptedRecoveryReport,
    cancel: CancellationToken,
    locale: Locale,
) -> tokio::task::JoinHandle<()> {
    rt.spawn(async move {
        if cancel.is_cancelled() {
            return;
        }
        match tokio::task::spawn_blocking(move || {
            with_locale(locale, || services.sweep_interrupted_job_artifacts(&report))
        })
        .await
        {
            Ok(Ok(cleanup)) => {
                if cleanup.total_removed > 0
                    || cleanup.pruned_sql_history_rows > 0
                    || cleanup.pruned_command_log_rows > 0
                {
                    tracing::info!(
                        target: "zql_app",
                        total_removed = cleanup.total_removed,
                        removed_part_files = cleanup.removed_part_files,
                        removed_restore_uploads = cleanup.removed_restore_uploads,
                        removed_restore_cache = cleanup.removed_restore_cache,
                        removed_failed_staging = cleanup.removed_failed_staging,
                        pruned_sql_history_rows = cleanup.pruned_sql_history_rows,
                        pruned_command_log_rows = cleanup.pruned_command_log_rows,
                        "Async desktop startup artifact sweep completed"
                    );
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "Async desktop startup artifact sweep failed"
                );
            }
            Err(join_err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %join_err,
                    "Async desktop startup artifact sweep task terminated unexpectedly"
                );
            }
        }
    })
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
    let locale = current_locale();
    sweep.staging_cleanup_worker = Some(tokio::spawn(async move {
        match tokio::task::spawn_blocking(move || {
            with_locale(locale, || svc.cleanup_expired_staging_and_uploads())
        })
        .await
        {
            Ok(Ok(report)) => {
                if report.total_removed > 0 {
                    tracing::info!(
                        target: "zql_app",
                        total_removed = report.total_removed,
                        removed_part_files = report.removed_part_files,
                        removed_restore_uploads = report.removed_restore_uploads,
                        removed_restore_cache = report.removed_restore_cache,
                        removed_failed_staging = report.removed_failed_staging,
                        "Periodic maintenance cleanup completed: removed expired staging and restore cache files"
                    );
                }
            }
            Ok(Err(err)) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %err,
                    "Periodic maintenance cleanup of expired staging and restore cache failed"
                );
            }
            Err(join_err) => {
                tracing::warn!(
                    target: "zql_app",
                    error = %join_err,
                    "Periodic maintenance cleanup task terminated unexpectedly"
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
    sweep.reap_finished().await;
    let current_rev = services.store.schedule_revision();
    if sweep.active.is_empty() && sweep.empty_schedule_revision == Some(current_rev) {
        return;
    }
    match services.store.has_any_enabled_schedules() {
        Ok(false) => {
            sweep.empty_schedule_revision = Some(current_rev);
            sweep.fired.clear();
            return;
        }
        Ok(true) => {
            sweep.empty_schedule_revision = None;
        }
        Err(_) => {
            sweep.empty_schedule_revision = None;
        }
    }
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
                sweep.start(key, now, async move {
                    tracing::info!(target: "zql_app", task_id = tid, task = %tname, "Running scheduled backup task");
                    match svc.ops.backup.run_task(tid, "scheduler").await {
                        Ok(_) => false,
                        Err(err) => {
                            let retryable = should_rollback_fired_on_error(&err);
                            tracing::warn!(
                                target: "zql_app",
                                task_id = tid,
                                error = %err,
                                retryable,
                                "Scheduled backup failed"
                            );
                            retryable
                        }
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
                sweep.start(key, now, async move {
                    tracing::info!(target: "zql_app", task_id = sq.id, task = %sq.name, "Running scheduled query export");
                    match svc.ops.scheduled_query.run_now(&sq, "scheduler").await {
                        Ok(_) => false,
                        Err(err) => {
                            let retryable = should_rollback_fired_on_error(&err);
                            tracing::warn!(
                                target: "zql_app",
                                task_id = sq.id,
                                error = %err,
                                retryable,
                                "Scheduled query failed"
                            );
                            retryable
                        }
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
                            false
                        }
                        Err(err) => {
                            let retryable = should_rollback_fired_on_error(&err);
                            tracing::warn!(
                                target: "zql_app",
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
        sweep.drain_active().await;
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
        sweep.drain_active().await;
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
        sweep.drain_active().await;

        let remaining = services
            .ops
            .snapshots
            .timeline(db.id, Some("main"), 10)
            .unwrap();
        assert_eq!(
            remaining.len(),
            1,
            "run_target 应按 keep_snapshots=1 自动裁剪旧快照"
        );
        let updated_target = services
            .store
            .get_schema_snapshot_target(target.id)
            .unwrap();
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

    #[test]
    fn rotating_log_writer_caps_file_size_and_retains_bounded_backups() {
        let dir = std::env::temp_dir().join(format!("zql-log-rot-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("zql.log");
        let mut writer = RotatingLogFile::open(log_path.clone(), 1024, 2).unwrap();
        let line = vec![b'x'; 600];
        // Write 5 chunks of 600 bytes -> triggers rotations while keeping at most .1 and .2
        for _ in 0..5 {
            writer.write_all(&line).unwrap();
        }
        writer.flush().unwrap();
        assert!(log_path.exists());
        assert!(std::fs::metadata(&log_path).unwrap().len() <= 1024);
        assert!(dir.join("zql.log.1").exists());
        assert!(dir.join("zql.log.2").exists());
        assert!(!dir.join("zql.log.3").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn sweep_caches_empty_schedule_revision_and_wakes_on_task_creation() {
        let dir = std::env::temp_dir().join(format!("zql-idle-cron-{}", uuid::Uuid::new_v4()));
        let services = AppServices::from_store(Arc::new(
            Store::open_with_crypto(
                AppHome::new(dir.clone()),
                Arc::new(CryptoService::new("idle-cron-test-key")),
            )
            .unwrap(),
        ));
        let mut sweep = ScheduleSweep::default();
        sweep_due_schedules(&services, &mut sweep, Utc::now()).await;
        assert_eq!(
            sweep.empty_schedule_revision,
            Some(services.store.schedule_revision()),
            "zero-schedule desktop should cache schedule_revision and skip future DB scans"
        );

        // Creating an enabled scheduled query bumps schedule_revision and wakes the next sweep
        let db = services
            .store
            .create_connection(&ConnectionRequest {
                name: "wake-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", dir.join("wake.sqlite").display()),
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
        let _task = services
            .ops
            .scheduled_query
            .create(&zql_ops::ScheduledQueryCreateRequest {
                connection_id: db.id,
                name: "wake-export".into(),
                sql_text: "SELECT 1".into(),
                export_format: ExportFormat::Csv,
                cron: "0 * * * * *".into(),
                schedule_zone: Some("UTC".into()),
                enabled: true,
                production_confirmation: None,
                actor: None,
            })
            .unwrap();
        assert_ne!(
            sweep.empty_schedule_revision,
            Some(services.store.schedule_revision()),
            "creating a schedule must invalidate cached empty revision"
        );
        sweep_due_schedules(&services, &mut sweep, Utc::now()).await;
        assert!(sweep.empty_schedule_revision.is_none());
        sweep.drain_active().await;
        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn spawn_startup_artifact_sweep_cleans_orphans_async_and_honors_cancel() {
        let dir = std::env::temp_dir().join(format!("zql-async-sweep-{}", uuid::Uuid::new_v4()));
        let home = AppHome::new(dir.clone());
        home.ensure_dirs().unwrap();
        let services = AppServices::from_store(Arc::new(
            Store::open_with_crypto(
                home.clone(),
                Arc::new(CryptoService::new("async-sweep-key")),
            )
            .unwrap(),
        ));

        let orphan_part = home.backups_dir().join("orphan.part");
        let keep_file = home.backups_dir().join("keep.sql");
        std::fs::write(&orphan_part, "part").unwrap();
        std::fs::write(&keep_file, "keep").unwrap();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // Pre-cancelled token skips sweep without touching disk.
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let skipped_handle = spawn_startup_artifact_sweep(
            &rt,
            services.clone(),
            InterruptedRecoveryReport::default(),
            cancelled,
            Locale::En,
        );
        rt.block_on(skipped_handle).unwrap();
        assert!(orphan_part.exists(), "cancelled sweep must not touch files");

        // Active sweep removes orphan temp files asynchronously while preserving valid files.
        let report = services.recover_interrupted_jobs_db().unwrap();
        let active_handle = spawn_startup_artifact_sweep(
            &rt,
            services.clone(),
            report,
            CancellationToken::new(),
            Locale::En,
        );
        rt.block_on(active_handle).unwrap();
        assert!(
            !orphan_part.exists(),
            "async sweep must remove orphan .part"
        );
        assert!(keep_file.exists(), "async sweep must preserve valid files");

        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn shutdown_hard_timeout_bounds_stalled_futures_outside_and_inside_tokio() {
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap(),
        );
        // Outside Tokio context: fast future succeeds, pending future hits timeout cleanly
        assert!(run_shutdown_with_hard_timeout(
            rt.clone(),
            Duration::from_millis(120),
            async {},
        ));
        let start = std::time::Instant::now();
        assert!(!run_shutdown_with_hard_timeout(
            rt.clone(),
            Duration::from_millis(80),
            std::future::pending::<()>(),
        ));
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "hard timeout must return promptly instead of hanging"
        );

        // Inside entered Tokio context (matching GPUI main thread): must not panic and must time out cleanly
        let _enter = rt.enter();
        assert!(run_shutdown_with_hard_timeout(
            rt.clone(),
            Duration::from_millis(120),
            async {},
        ));
        let start_entered = std::time::Instant::now();
        assert!(!run_shutdown_with_hard_timeout(
            rt.clone(),
            Duration::from_millis(80),
            std::future::pending::<()>(),
        ));
        assert!(
            start_entered.elapsed() < Duration::from_secs(2),
            "entered-runtime hard timeout must return promptly instead of deadlocking"
        );
    }

    #[test]
    fn should_rollback_fired_on_error_matches_all_transient_busy_and_queue_full_codes() {
        let retryable = [
            ErrorCode::ConnectionBackgroundBusy,
            ErrorCode::ConnectionRestoreRunning,
            ErrorCode::BackupAlreadyRunning,
            ErrorCode::RestoreAlreadyRunning,
            ErrorCode::ExportAlreadyRunning,
            ErrorCode::ExportConnectionBusy,
            ErrorCode::BackupQueueFull,
            ErrorCode::ExportQueueFull,
            ErrorCode::RestoreQueueFull,
            ErrorCode::SqlFileQueueFull,
            ErrorCode::MigrationQueueFull,
            ErrorCode::RemotePoolExhausted,
        ];
        for code in retryable {
            assert!(
                should_rollback_fired_on_error(&ZqlError::new(409, code, "transient busy")),
                "{code:?} must roll back sweep.fired"
            );
        }
        let non_retryable = [
            ErrorCode::BadRequest,
            ErrorCode::AccessDenied,
            ErrorCode::ReadonlyConnection,
            ErrorCode::NotFound,
            ErrorCode::ConnectionTestFailed,
            ErrorCode::InternalError,
        ];
        for code in non_retryable {
            assert!(
                !should_rollback_fired_on_error(&ZqlError::new(400, code, "permanent error")),
                "{code:?} must NOT roll back sweep.fired"
            );
        }
    }

    #[tokio::test]
    async fn scheduled_query_rolls_back_fired_when_connection_is_busy_and_retries_next_tick() {
        let dir = std::env::temp_dir().join(format!("zql-r20-retry-{}", uuid::Uuid::new_v4()));
        let services = AppServices::from_store(Arc::new(
            Store::open_with_crypto(
                AppHome::new(dir.clone()),
                Arc::new(CryptoService::new("r20-retry-test-key")),
            )
            .unwrap(),
        ));
        let db = services
            .store
            .create_connection(&ConnectionRequest {
                name: "busy-db".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", dir.join("busy.sqlite").display()),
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
                name: "retry-on-busy".into(),
                sql_text: "SELECT 1 AS ok".into(),
                export_format: ExportFormat::Csv,
                cron: "0 * * * * *".into(),
                schedule_zone: Some("UTC".into()),
                enabled: true,
                production_confirmation: None,
                actor: None,
            })
            .unwrap();

        // Hold an active heavy op on `db.id` so the scheduled query hits ConnectionBackgroundBusy
        let blocker = services
            .ops
            .coordinator
            .register_guarded(
                "backup:blocker",
                zql_ops::OperationKind::Backup,
                Some(db.id),
                "blocking-backup",
                100,
            )
            .await
            .unwrap();

        let mut sweep = ScheduleSweep::default();
        let now = Utc::now();
        sweep_due_schedules(&services, &mut sweep, now).await;
        assert_eq!(sweep.active.len(), 1);
        sweep.drain_active().await;

        assert!(
            !sweep.fired.contains_key(&("query", task.id)),
            "R-20: transient busy rejection must roll back sweep.fired to prevent missed window"
        );
        assert!(
            services
                .store
                .list_scheduled_query_runs(task.id, 10)
                .unwrap()
                .is_empty(),
            "rejected busy task should not have recorded a completed run"
        );

        // Release blocker: the very next sweep at the same `now` window must retry and succeed
        blocker.finish();
        sweep_due_schedules(&services, &mut sweep, now).await;
        assert_eq!(
            sweep.active.len(),
            1,
            "R-20: rolled-back cron window must re-fire once connection is no longer busy"
        );
        sweep.drain_active().await;

        let runs = services
            .store
            .list_scheduled_query_runs(task.id, 10)
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "SUCCESS");
        assert!(sweep.fired.contains_key(&("query", task.id)));

        drop(services);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn sweep_preserves_fired_on_non_retryable_failure_and_restores_previous_on_retryable() {
        let mut sweep = ScheduleSweep::default();
        let key = ("backup", 77);
        let t0 = Utc::now() - chrono::Duration::minutes(5);
        let t1 = Utc::now();
        sweep.fired.insert(key, t0);

        // Retryable failure restores previous `t0` instead of keeping `t1`
        sweep.start(key, t1, async { true });
        sweep.drain_active().await;
        assert_eq!(sweep.fired.get(&key), Some(&t0));

        // Non-retryable failure retains `t1` so the same window is not hammered repeatedly
        sweep.start(key, t1, async { false });
        sweep.drain_active().await;
        assert_eq!(sweep.fired.get(&key), Some(&t1));
    }
}
