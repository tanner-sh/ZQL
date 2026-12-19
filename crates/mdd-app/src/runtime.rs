use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use mdd_core::{ErrorCode, MddError, MddResult};
use mdd_ops::AppServices;
use mdd_server::{MddServer, ServerHandle};
use mdd_store::{AppHome, ScheduledQueryRecord, SchemaSnapshotTargetRecord};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, fmt};

const DEFAULT_DESKTOP_PORT: u16 = 5173;
const CRON_SWEEP_INTERVAL_SECS: u64 = 30;

static LOGGING_INIT: OnceLock<()> = OnceLock::new();

/// Initialize `tracing_subscriber` logging to `<home>/logs/mydatadev.log` and `stderr`.
pub fn init_logging(home: &AppHome) {
    LOGGING_INIT.get_or_init(|| {
        let _ = home.ensure_dirs();
        let filter = EnvFilter::try_from_env("MYDATADEV_LOG")
            .or_else(|_| EnvFilter::try_from_default_env())
            .unwrap_or_else(|_| {
                EnvFilter::new("info,mdd_app=info,mdd_server=info,mdd_engine=info,mdd_ops=info")
            });

        let log_path = home.logs_dir().join("mydatadev.log");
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
                .with(stderr_layer)
                .with(file_layer)
                .try_init();
        } else {
            let _ = tracing_subscriber::registry()
                .with(filter)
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
/// Because it is scoped to `AppHome`, isolated `MYDATADEV_DESKTOP_HOME` test homes run in parallel.
pub struct InstanceLock {
    path: PathBuf,
    owned: bool,
}

impl InstanceLock {
    pub fn acquire(home: &AppHome) -> MddResult<Self> {
        home.ensure_dirs()?;
        let lock_path = home.runtime_dir().join("app.lock");
        let allow_multi = std::env::var("MYDATADEV_ALLOW_MULTI_INSTANCE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        if let Some(existing) = Self::read_payload(&lock_path) {
            let same_pid = existing.pid == std::process::id();
            if !same_pid && is_process_alive(existing.pid) {
                if allow_multi {
                    tracing::warn!(
                        target: "mdd_app",
                        existing_pid = existing.pid,
                        "Another MyDataDev instance is running in this home, continuing due to MYDATADEV_ALLOW_MULTI_INSTANCE"
                    );
                    return Ok(Self {
                        path: lock_path,
                        owned: false,
                    });
                }
                return Err(MddError::new(
                    409,
                    ErrorCode::InternalError,
                    format!(
                        "MyDataDev 已在当前数据目录运行中 (PID {})，请切换至已打开窗口或退出后再试。",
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
            .map_err(|e| MddError::internal(format!("序列化实例锁失败: {e}")))?;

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
                tracing::warn!(target: "mdd_app", "Instance lock race ignored: {e}");
                Ok(Self {
                    path: lock_path,
                    owned: false,
                })
            }
            Err(e) => Err(MddError::new(
                409,
                ErrorCode::InternalError,
                format!("无法获取 MyDataDev 实例锁 ({}): {e}", lock_path.display()),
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

/// Complete desktop backend runtime: shared Tokio pool, `AppServices`, embedded `MddServer`,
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
    pub fn boot() -> MddResult<Self> {
        let home = AppHome::resolve()?;
        home.ensure_dirs()?;
        init_logging(&home);

        let instance_lock = InstanceLock::acquire(&home)?;

        let tokio_rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("mdd-desktop-rt")
                .build()
                .map_err(|e| MddError::internal(format!("启动 Tokio 运行时失败: {e}")))?,
        );

        let services = AppServices::open(home.clone())?;

        // Start embedded HTTP + MCP loopback server on MYDATADEV_PORT (default 5173) with :0 fallback
        let preferred_port = std::env::var("MYDATADEV_PORT")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .unwrap_or(DEFAULT_DESKTOP_PORT);

        let server_handle = tokio_rt.block_on(async {
            let preferred_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, preferred_port));
            match MddServer::start(services.clone(), preferred_addr).await {
                Ok(handle) => Ok(handle),
                Err(first_err) => {
                    tracing::warn!(
                        target: "mdd_app",
                        port = preferred_port,
                        error = %first_err,
                        "Preferred loopback port unavailable, falling back to ephemeral port"
                    );
                    let fallback_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
                    MddServer::start(services.clone(), fallback_addr).await
                }
            }
        })?;

        let server_port = server_handle.port();
        let server_base_url = server_handle.base_url().to_string();
        tracing::info!(
            target: "mdd_app",
            home = %home.root().display(),
            url = %server_base_url,
            "MyDataDev desktop runtime booted"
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
            tracing::info!(target: "mdd_app", port = handle.port(), "Shutting down embedded HTTP/MCP server");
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
                target: "mdd_app",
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
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = {
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() == 5 {
            format!("0 {}", parts.join(" "))
        } else {
            trimmed.to_string()
        }
    };
    let Ok(schedule) = cron::Schedule::from_str(&normalized) else {
        return false;
    };
    let tz: Tz = zone
        .filter(|z| !z.trim().is_empty())
        .and_then(|z| z.parse::<Tz>().ok())
        .unwrap_or(chrono_tz::UTC);

    let last_dt = last_run_at
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    let reference = match last_dt {
        Some(prev) if prev > scheduler_started_at => prev,
        Some(prev) => prev,
        None => scheduler_started_at,
    };

    if reference >= now {
        return false;
    }
    let ref_tz = reference.with_timezone(&tz);
    let now_tz = now.with_timezone(&tz);
    schedule
        .after(&ref_tz)
        .next()
        .is_some_and(|next_fire| next_fire <= now_tz)
}

fn spawn_cron_scheduler(rt: &Runtime, services: Arc<AppServices>, cancel: CancellationToken) {
    rt.spawn(async move {
        let started_at = Utc::now();
        let mut last_tick = started_at;
        let mut interval = tokio::time::interval(Duration::from_secs(CRON_SWEEP_INTERVAL_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume immediate initial tick so startup doesn't fire jobs instantaneously
        interval.tick().await;

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    tracing::info!(target: "mdd_app", "Cron scheduler stopped");
                    break;
                }
                _ = interval.tick() => {
                    let now = Utc::now();
                    sweep_due_schedules(&services, last_tick, now).await;
                    last_tick = now;
                }
            }
        }
    });
}

async fn sweep_due_schedules(
    services: &Arc<AppServices>,
    window_start: DateTime<Utc>,
    now: DateTime<Utc>,
) {
    // 1. Scheduled backup tasks
    if let Ok(tasks) = services.ops.backup.list_tasks(None) {
        for task in tasks {
            if !task.enabled {
                continue;
            }
            let Some(cron_expr) = task.cron.as_deref() else {
                continue;
            };
            if is_cron_due(
                cron_expr,
                task.schedule_zone.as_deref(),
                task.last_run_at.as_deref(),
                window_start,
                now,
            ) {
                let svc = services.clone();
                let tid = task.id;
                let tname = task.name.clone();
                tokio::spawn(async move {
                    tracing::info!(target: "mdd_app", task_id = tid, task = %tname, "Running scheduled backup task");
                    if let Err(err) = svc.ops.backup.run_task(tid, "scheduler").await {
                        tracing::warn!(target: "mdd_app", task_id = tid, error = %err, "Scheduled backup failed");
                    }
                });
            }
        }
    }

    // 2. Scheduled query exports
    if let Ok(queries) = list_enabled_scheduled_queries(&services.store) {
        for sq in queries {
            if is_cron_due(
                &sq.cron,
                Some(&sq.schedule_zone),
                sq.last_run_at.as_deref(),
                window_start,
                now,
            ) {
                let svc = services.clone();
                tokio::spawn(async move {
                    tracing::info!(target: "mdd_app", task_id = sq.id, task = %sq.name, "Running scheduled query export");
                    if let Err(err) = svc.ops.scheduled_query.run_now(&sq, "scheduler").await {
                        tracing::warn!(target: "mdd_app", task_id = sq.id, error = %err, "Scheduled query failed");
                    }
                });
            }
        }
    }

    // 3. Scheduled schema snapshot targets
    if let Ok(targets) = list_enabled_snapshot_targets(&services.store) {
        for target in targets {
            if is_cron_due(
                &target.cron,
                Some(&target.schedule_zone),
                target.last_run_at.as_deref(),
                window_start,
                now,
            ) {
                let svc = services.clone();
                tokio::spawn(async move {
                    tracing::info!(
                        target: "mdd_app",
                        target_id = target.id,
                        connection_id = target.connection_id,
                        schema = %target.schema_name,
                        "Running scheduled schema snapshot"
                    );
                    let res = svc
                        .ops
                        .snapshots
                        .capture(
                            target.connection_id,
                            &target.schema_name,
                            Some("定时快照"),
                            "scheduler",
                        )
                        .await;
                    let (status, msg) = match res {
                        Ok((cap, _)) => (
                            "SUCCESS".to_string(),
                            if cap.deduplicated {
                                "结构无变更（已去重）".to_string()
                            } else {
                                format!("快照 #{} 采集完成", cap.snapshot.id)
                            },
                        ),
                        Err(e) => ("FAILED".to_string(), e.message),
                    };
                    let _ = update_snapshot_target_run(&svc.store, target.id, &status, &msg);
                });
            }
        }
    }
}

fn list_enabled_scheduled_queries(
    store: &mdd_store::Store,
) -> MddResult<Vec<ScheduledQueryRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, name, sql_text, export_format, cron, schedule_zone,
                        enabled, production_confirmed, last_run_at, last_status, last_message,
                        last_file, created_at, updated_at
                 FROM scheduled_query WHERE enabled = 1",
            )
            .map_err(|e| MddError::internal(e.to_string()))?;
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
            .map_err(|e| MddError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| MddError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

fn list_enabled_snapshot_targets(
    store: &mdd_store::Store,
) -> MddResult<Vec<SchemaSnapshotTargetRecord>> {
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT id, connection_id, schema_name, cron, schedule_zone, enabled, keep_snapshots,
                        last_run_at, last_status, last_message, created_at, updated_at
                 FROM schema_snapshot_target WHERE enabled = 1",
            )
            .map_err(|e| MddError::internal(e.to_string()))?;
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
            .map_err(|e| MddError::internal(e.to_string()))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| MddError::internal(e.to_string()))?);
        }
        Ok(out)
    })
}

fn update_snapshot_target_run(
    store: &mdd_store::Store,
    target_id: i64,
    status: &str,
    message: &str,
) -> MddResult<()> {
    let now = Utc::now().to_rfc3339();
    store.with_conn(|conn| {
        conn.execute(
            "UPDATE schema_snapshot_target
             SET last_run_at = ?1, last_status = ?2, last_message = ?3, updated_at = ?1
             WHERE id = ?4",
            rusqlite::params![now, status, message, target_id],
        )
        .map_err(|e| MddError::internal(e.to_string()))?;
        Ok(())
    })
}
