use crate::i18n::coordinator as i18n;
use crate::i18n::coordinator::CoordMsg;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast};
use tokio_util::sync::CancellationToken;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_store::Store;

/// Default worker pool bounds (matching ZQL's bounded background executors).
pub const DEFAULT_BACKUP_WORKERS: usize = 2;
pub const DEFAULT_SQL_FILE_WORKERS: usize = 4;
pub const DEFAULT_MIGRATION_WORKERS: usize = 4;
pub const MAX_MIGRATION_WORKERS: usize = 8;
const PROGRESS_BROADCAST_INTERVAL: Duration = Duration::from_millis(150);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OperationKind {
    Backup,
    Restore,
    SqlFile,
    CommandWindow,
    ScheduledQuery,
    DataTransfer,
    Migration,
    DriverInstall,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationItem {
    pub id: String,
    pub kind: OperationKind,
    pub connection_id: Option<i64>,
    pub title: String,
    pub status: String,
    pub phase: Option<String>,
    pub progress_current: u64,
    pub progress_total: u64,
    pub started_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActiveOperationsSnapshot {
    pub total: usize,
    pub backups: usize,
    pub restores: usize,
    pub sql_files: usize,
    pub scheduled_queries: usize,
    pub migrations: usize,
    pub items: Vec<ActiveOperationItem>,
}

/// Real-time backend events pushed to GPUI desktop UI and SSE clients.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", content = "payload", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BackendEvent {
    OperationsChanged(ActiveOperationsSnapshot),
    CommandLogAppended {
        job_id: i64,
        statement_index: i64,
        status: String,
        message: Option<String>,
    },
    MigrationProgress {
        job_id: i64,
        phase: String,
        completed_items: i64,
        total_items: i64,
        migrated_rows: i64,
    },
}

struct TrackedOp {
    item: ActiveOperationItem,
    related_connection_ids: Vec<i64>,
    cancel: CancellationToken,
    last_broadcast_at: Instant,
}

impl TrackedOp {
    fn involves_connection(&self, connection_id: i64) -> bool {
        self.item.connection_id == Some(connection_id)
            || self.related_connection_ids.contains(&connection_id)
    }
}

/// RAII guard for a registered background operation. Automatically releases both the active
/// registry slot and the bounded concurrency semaphore permit on `Drop`, guaranteeing zero leaks
/// on early `?` errors or panics.
pub struct OperationGuard {
    coordinator: Arc<BackgroundTaskCoordinator>,
    id: String,
    cancel: CancellationToken,
    permit: Option<OwnedSemaphorePermit>,
    finished: bool,
}

impl OperationGuard {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub async fn update_progress(&self, phase: Option<&str>, current: u64, total: Option<u64>) {
        self.coordinator
            .update_progress(&self.id, phase, current, total)
            .await;
    }

    /// Explicitly finish and release the slot and concurrency permit before the guard goes out of scope.
    pub fn finish(mut self) {
        if !self.finished {
            self.finished = true;
            self.coordinator.finish_sync(&self.id);
            self.permit = None;
        }
    }
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finished = true;
            self.coordinator.finish_sync(&self.id);
            self.permit = None;
        }
    }
}

/// Coordinates bounded background task execution, per-connection script concurrency,
/// cancellation tokens, graceful-quit checks, and real-time progress broadcasts.
pub struct BackgroundTaskCoordinator {
    store: Arc<Store>,
    active: RwLock<HashMap<String, TrackedOp>>,
    backup_sem: Arc<Semaphore>,
    sql_file_sem: Arc<Semaphore>,
    migration_sem: Arc<Semaphore>,
    driver_install_sem: Arc<Semaphore>,
    events: broadcast::Sender<BackendEvent>,
}

impl BackgroundTaskCoordinator {
    pub fn new(store: Arc<Store>, events: broadcast::Sender<BackendEvent>) -> Self {
        Self::with_worker_limits(
            store,
            events,
            DEFAULT_BACKUP_WORKERS,
            DEFAULT_SQL_FILE_WORKERS,
            DEFAULT_MIGRATION_WORKERS,
        )
    }

    pub fn with_worker_limits(
        store: Arc<Store>,
        events: broadcast::Sender<BackendEvent>,
        backup_workers: usize,
        sql_file_workers: usize,
        migration_workers: usize,
    ) -> Self {
        Self {
            store,
            active: RwLock::new(HashMap::new()),
            backup_sem: Arc::new(Semaphore::new(backup_workers.max(1))),
            sql_file_sem: Arc::new(Semaphore::new(sql_file_workers.max(1))),
            migration_sem: Arc::new(Semaphore::new(
                migration_workers.clamp(1, MAX_MIGRATION_WORKERS),
            )),
            driver_install_sem: Arc::new(Semaphore::new(1)),
            events,
        }
    }

    pub fn events(&self) -> &broadcast::Sender<BackendEvent> {
        &self.events
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.events.subscribe()
    }

    pub fn backup_semaphore(&self) -> Arc<Semaphore> {
        self.backup_sem.clone()
    }

    pub fn sql_file_semaphore(&self) -> Arc<Semaphore> {
        self.sql_file_sem.clone()
    }

    pub fn migration_semaphore(&self) -> Arc<Semaphore> {
        self.migration_sem.clone()
    }

    /// Number of currently available global concurrency permits for `kind`.
    pub fn available_permits(&self, kind: OperationKind) -> usize {
        self.semaphore_for(kind).available_permits()
    }

    fn semaphore_for(&self, kind: OperationKind) -> &Arc<Semaphore> {
        match kind {
            OperationKind::Backup | OperationKind::Restore | OperationKind::ScheduledQuery => {
                &self.backup_sem
            }
            OperationKind::SqlFile | OperationKind::CommandWindow | OperationKind::DataTransfer => {
                &self.sql_file_sem
            }
            OperationKind::Migration => &self.migration_sem,
            OperationKind::DriverInstall => &self.driver_install_sem,
        }
    }

    /// Non-blocking acquisition of the global concurrency permit for `kind`.
    /// Returns HTTP `429` with the domain-specific `*_QUEUE_FULL` code when saturated.
    pub fn try_acquire_permit(&self, kind: OperationKind) -> ZqlResult<OwnedSemaphorePermit> {
        self.semaphore_for(kind)
            .clone()
            .try_acquire_owned()
            .map_err(|_| queue_full_error(kind))
    }

    /// Async acquisition of the global concurrency permit for `kind`, waiting for a slot to open.
    pub async fn acquire_permit(&self, kind: OperationKind) -> ZqlResult<OwnedSemaphorePermit> {
        self.semaphore_for(kind)
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ZqlError::internal(CoordMsg::SemaphoreClosed.text()))
    }

    /// Configured per-connection script concurrency limit (1..=16) from `mcp_settings`.
    pub fn script_concurrency_limit(&self) -> usize {
        self.store
            .get_mcp_settings()
            .map(|s| s.script_max_concurrent_per_connection.clamp(1, 16) as usize)
            .unwrap_or(1)
    }

    /// Returns `true` if the operation with `id` is currently active.
    pub fn is_active(&self, id: &str) -> bool {
        self.active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(id)
    }

    /// Register a new running operation, acquiring the matching global concurrency semaphore permit
    /// and enforcing per-connection heavy-op mutual exclusion & shared script concurrency quotas.
    /// Returns an RAII `OperationGuard` that automatically releases both the active slot and permit on drop.
    pub async fn register_guarded(
        self: &Arc<Self>,
        id: impl Into<String>,
        kind: OperationKind,
        connection_id: Option<i64>,
        title: impl Into<String>,
        progress_total: u64,
    ) -> ZqlResult<OperationGuard> {
        self.register_guarded_for_connections(id, kind, connection_id, &[], title, progress_total)
            .await
    }

    /// Like [`Self::register_guarded`], also associating additional connection IDs (e.g. source
    /// connection in direct migration or data transfer) so connection modification/deletion checks
    /// detect in-flight multi-connection tasks (R-11).
    pub async fn register_guarded_for_connections(
        self: &Arc<Self>,
        id: impl Into<String>,
        kind: OperationKind,
        connection_id: Option<i64>,
        extra_connection_ids: &[i64],
        title: impl Into<String>,
        progress_total: u64,
    ) -> ZqlResult<OperationGuard> {
        let id = id.into();
        let (cancel, permit) = self.register_inner(
            id.clone(),
            kind,
            connection_id,
            extra_connection_ids,
            title.into(),
            progress_total,
            true,
        )?;
        Ok(OperationGuard {
            coordinator: Arc::clone(self),
            id,
            cancel,
            permit,
            finished: false,
        })
    }

    /// Register a new running operation, enforcing per-connection concurrency caps for scripts/backups.
    pub async fn register(
        &self,
        id: impl Into<String>,
        kind: OperationKind,
        connection_id: Option<i64>,
        title: impl Into<String>,
        progress_total: u64,
    ) -> ZqlResult<CancellationToken> {
        let (cancel, _permit) = self.register_inner(
            id.into(),
            kind,
            connection_id,
            &[],
            title.into(),
            progress_total,
            false,
        )?;
        Ok(cancel)
    }

    #[allow(clippy::too_many_arguments)]
    fn register_inner(
        &self,
        id: String,
        kind: OperationKind,
        connection_id: Option<i64>,
        extra_connection_ids: &[i64],
        title: String,
        progress_total: u64,
        acquire_permit: bool,
    ) -> ZqlResult<(CancellationToken, Option<OwnedSemaphorePermit>)> {
        let mut guard = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // 共享同一份 Java 运行时，非守卫注册也必须遵守单安装限制。
        if kind == OperationKind::DriverInstall && guard.values().any(|op| op.item.kind == kind) {
            return Err(queue_full_error(kind));
        }
        if guard.contains_key(&id) {
            return Err(ZqlError::conflict(
                ErrorCode::ExportAlreadyRunning,
                CoordMsg::TaskAlreadyRunning.text(),
            ));
        }

        if let Some(cid) = connection_id {
            if is_heavy_connection_op(kind) {
                if let Some(existing) = guard.values().find(|op| {
                    op.item.connection_id == Some(cid) && is_heavy_connection_op(op.item.kind)
                }) {
                    return Err(heavy_op_conflict_error(kind, &existing.item));
                }
            } else if is_script_op(kind) {
                let same_conn_scripts = guard
                    .values()
                    .filter(|op| op.item.connection_id == Some(cid) && is_script_op(op.item.kind))
                    .count();
                let limit = self.script_concurrency_limit();
                if same_conn_scripts >= limit {
                    return Err(ZqlError::new(
                        429,
                        ErrorCode::SqlFileQueueFull,
                        i18n::format_script_concurrency_limit(same_conn_scripts, limit),
                    ));
                }
            }
        }

        let permit = if acquire_permit {
            Some(self.try_acquire_permit(kind)?)
        } else {
            None
        };

        let mut related_connection_ids = Vec::new();
        if let Some(cid) = connection_id {
            related_connection_ids.push(cid);
        }
        for &cid in extra_connection_ids {
            if !related_connection_ids.contains(&cid) {
                related_connection_ids.push(cid);
            }
        }

        let cancel = CancellationToken::new();
        guard.insert(
            id.clone(),
            TrackedOp {
                item: ActiveOperationItem {
                    id,
                    kind,
                    connection_id,
                    title,
                    status: "RUNNING".into(),
                    phase: Some("PREPARING".into()),
                    progress_current: 0,
                    progress_total,
                    started_at: Utc::now().to_rfc3339(),
                },
                related_connection_ids,
                cancel: cancel.clone(),
                last_broadcast_at: Instant::now(),
            },
        );
        let snap = build_snapshot(&guard, None);
        drop(guard);
        let _ = self.events.send(BackendEvent::OperationsChanged(snap));
        Ok((cancel, permit))
    }

    pub async fn update_progress(
        &self,
        id: &str,
        phase: Option<&str>,
        current: u64,
        total: Option<u64>,
    ) {
        let mut guard = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(op) = guard.get_mut(id) {
            let phase_changed = phase.is_some_and(|p| op.item.phase.as_deref() != Some(p));
            if let Some(p) = phase
                && phase_changed
            {
                op.item.phase = Some(p.to_string());
            }
            op.item.progress_current = current;
            if let Some(t) = total {
                op.item.progress_total = t;
            }
            let now = Instant::now();
            let reached_total = op.item.progress_total > 0 && current >= op.item.progress_total;
            let should_broadcast = phase_changed
                || reached_total
                || now.saturating_duration_since(op.last_broadcast_at)
                    >= PROGRESS_BROADCAST_INTERVAL;
            if should_broadcast {
                op.last_broadcast_at = now;
                let snap = build_snapshot(&guard, None);
                drop(guard);
                let _ = self.events.send(BackendEvent::OperationsChanged(snap));
            }
        }
    }

    pub fn finish_sync(&self, id: &str) {
        let mut guard = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.remove(id).is_some() {
            let snap = build_snapshot(&guard, None);
            drop(guard);
            let _ = self.events.send(BackendEvent::OperationsChanged(snap));
        }
    }

    pub async fn finish(&self, id: &str) {
        self.finish_sync(id);
    }

    pub async fn cancel(&self, id: &str) -> bool {
        let guard = self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(op) = guard.get(id) {
            op.cancel.cancel();
            true
        } else {
            false
        }
    }

    pub async fn snapshot(&self, connection_id: Option<i64>) -> ActiveOperationsSnapshot {
        let guard = self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        build_snapshot(&guard, connection_id)
    }

    pub async fn has_active_tasks(&self) -> bool {
        !self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_empty()
    }

    /// Returns `true` if any active background operation currently uses `connection_id`
    /// (as primary, source, or target connection) (R-11).
    pub async fn has_active_tasks_for_connection(&self, connection_id: i64) -> bool {
        self.active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .any(|op| op.involves_connection(connection_id))
    }

    /// Returns all active background operations currently using `connection_id`,
    /// sorted by `started_at` (R-11).
    pub async fn active_tasks_for_connection(
        &self,
        connection_id: i64,
    ) -> Vec<ActiveOperationItem> {
        let guard = self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut items: Vec<ActiveOperationItem> = guard
            .values()
            .filter(|op| op.involves_connection(connection_id))
            .map(|op| op.item.clone())
            .collect();
        items.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        items
    }

    /// Cancel all active operations whose ID starts with `prefix`, returning the number cancelled.
    pub(crate) async fn cancel_by_prefix(&self, prefix: &str) -> usize {
        let guard = self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut count = 0usize;
        for (id, op) in guard.iter() {
            if id.starts_with(prefix) {
                op.cancel.cancel();
                count += 1;
            }
        }
        count
    }
}

fn build_snapshot(
    map: &HashMap<String, TrackedOp>,
    filter_conn: Option<i64>,
) -> ActiveOperationsSnapshot {
    let mut items: Vec<ActiveOperationItem> = map
        .values()
        .filter(|op| filter_conn.is_none_or(|cid| op.involves_connection(cid)))
        .map(|op| op.item.clone())
        .collect();
    items.sort_by(|a, b| a.started_at.cmp(&b.started_at));
    ActiveOperationsSnapshot::from_items(items)
}

impl ActiveOperationsSnapshot {
    pub fn from_items(items: Vec<ActiveOperationItem>) -> Self {
        let mut snap = ActiveOperationsSnapshot {
            total: items.len(),
            ..Default::default()
        };
        for it in &items {
            match it.kind {
                OperationKind::Backup => snap.backups += 1,
                OperationKind::Restore => snap.restores += 1,
                OperationKind::SqlFile
                | OperationKind::CommandWindow
                | OperationKind::DataTransfer => snap.sql_files += 1,
                OperationKind::ScheduledQuery => snap.scheduled_queries += 1,
                OperationKind::Migration => snap.migrations += 1,
                // 驱动安装只计入总数和任务列表，保留现有快照字段。
                OperationKind::DriverInstall => {}
            }
        }
        snap.items = items;
        snap
    }
}

fn is_heavy_connection_op(kind: OperationKind) -> bool {
    matches!(
        kind,
        OperationKind::Backup | OperationKind::Restore | OperationKind::ScheduledQuery
    )
}

fn is_script_op(kind: OperationKind) -> bool {
    matches!(
        kind,
        OperationKind::SqlFile | OperationKind::CommandWindow | OperationKind::DataTransfer
    )
}

fn kind_msg(kind: OperationKind) -> CoordMsg {
    match kind {
        OperationKind::Backup => CoordMsg::KindBackup,
        OperationKind::Restore => CoordMsg::KindRestore,
        OperationKind::ScheduledQuery => CoordMsg::KindScheduledQuery,
        OperationKind::SqlFile => CoordMsg::KindSqlFile,
        OperationKind::CommandWindow => CoordMsg::KindCommandWindow,
        OperationKind::DataTransfer => CoordMsg::KindDataTransfer,
        OperationKind::Migration => CoordMsg::KindMigration,
        OperationKind::DriverInstall => CoordMsg::KindDriverInstall,
    }
}

fn queue_full_error(kind: OperationKind) -> ZqlError {
    match kind {
        OperationKind::Backup => ZqlError::new(
            429,
            ErrorCode::BackupQueueFull,
            CoordMsg::QueueFullBackupRestore.text(),
        ),
        OperationKind::Restore => ZqlError::new(
            429,
            ErrorCode::RestoreQueueFull,
            CoordMsg::QueueFullBackupRestore.text(),
        ),
        OperationKind::ScheduledQuery => ZqlError::new(
            429,
            ErrorCode::ExportQueueFull,
            CoordMsg::QueueFullScheduledQuery.text(),
        ),
        OperationKind::SqlFile | OperationKind::CommandWindow | OperationKind::DataTransfer => {
            ZqlError::new(
                429,
                ErrorCode::SqlFileQueueFull,
                CoordMsg::QueueFullScript.text(),
            )
        }
        OperationKind::Migration => ZqlError::new(
            429,
            ErrorCode::MigrationQueueFull,
            CoordMsg::QueueFullMigration.text(),
        ),
        OperationKind::DriverInstall => ZqlError::new(
            429,
            ErrorCode::ArtifactInUse,
            CoordMsg::QueueFullDriverInstall.text(),
        ),
    }
}

fn heavy_op_conflict_error(incoming: OperationKind, existing: &ActiveOperationItem) -> ZqlError {
    match (incoming, existing.kind) {
        (OperationKind::Backup, OperationKind::Backup) => ZqlError::conflict(
            ErrorCode::BackupAlreadyRunning,
            CoordMsg::ConflictBackupRunning.text(),
        ),
        (OperationKind::Restore, OperationKind::Restore) => ZqlError::conflict(
            ErrorCode::RestoreAlreadyRunning,
            CoordMsg::ConflictRestoreRunning.text(),
        ),
        (OperationKind::ScheduledQuery, OperationKind::ScheduledQuery) => ZqlError::conflict(
            ErrorCode::ExportAlreadyRunning,
            CoordMsg::ConflictScheduledQueryRunning.text(),
        ),
        (_, OperationKind::Restore) => ZqlError::conflict(
            ErrorCode::ConnectionRestoreRunning,
            i18n::format_conflict_with_restore(&existing.title, kind_msg(incoming)),
        ),
        (OperationKind::ScheduledQuery, _) => ZqlError::conflict(
            ErrorCode::ExportConnectionBusy,
            i18n::format_conflict_scheduled_query_busy(kind_msg(existing.kind), &existing.title),
        ),
        _ => ZqlError::conflict(
            ErrorCode::ConnectionBackgroundBusy,
            i18n::format_conflict_heavy_op_busy(kind_msg(existing.kind), &existing.title),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_store::{AppHome, CryptoService};

    fn test_coordinator(backup: usize, sql: usize, mig: usize) -> Arc<BackgroundTaskCoordinator> {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AppHome::new(dir.keep());
        let crypto = Arc::new(CryptoService::new("coord-test-master-key"));
        let store = Arc::new(Store::open_with_crypto(home, crypto).expect("open store"));
        let (tx, _) = broadcast::channel(16);
        Arc::new(BackgroundTaskCoordinator::with_worker_limits(
            store, tx, backup, sql, mig,
        ))
    }

    #[tokio::test]
    async fn semaphores_enforce_429_and_release_on_raii_drop() {
        let coord = test_coordinator(2, 2, 1);
        assert_eq!(coord.available_permits(OperationKind::Backup), 2);
        assert_eq!(coord.available_permits(OperationKind::SqlFile), 2);
        assert_eq!(coord.available_permits(OperationKind::Migration), 1);

        {
            let _b1 = coord
                .register_guarded("b1", OperationKind::Backup, Some(1), "backup 1", 10)
                .await
                .unwrap();
            let _b2 = coord
                .register_guarded("b2", OperationKind::Restore, Some(2), "restore 2", 10)
                .await
                .unwrap();
            assert_eq!(coord.available_permits(OperationKind::Backup), 0);

            // 3rd heavy op across different connection hits backup_sem -> 429
            let err = coord
                .register_guarded("b3", OperationKind::ScheduledQuery, Some(3), "sched 3", 10)
                .await
                .err()
                .expect("should hit backup_sem");
            assert_eq!(err.status, 429);
            assert_eq!(err.code, ErrorCode::ExportQueueFull);

            // Migration semaphore = 1 -> 2nd migration returns 429
            let _m1 = coord
                .register_guarded("m1", OperationKind::Migration, Some(10), "mig 1", 10)
                .await
                .unwrap();
            let merr = coord
                .register_guarded("m2", OperationKind::Migration, Some(11), "mig 2", 10)
                .await
                .err()
                .expect("should hit migration_sem");
            assert_eq!(merr.status, 429);
            assert_eq!(merr.code, ErrorCode::MigrationQueueFull);
        }

        // Dropping guards restores all permits
        assert_eq!(coord.available_permits(OperationKind::Backup), 2);
        assert_eq!(coord.available_permits(OperationKind::Migration), 1);
    }

    #[tokio::test]
    async fn driver_install_is_exclusive_cancellable_and_independent_of_sql_tasks() {
        let coord = test_coordinator(1, 1, 1);
        let kind = OperationKind::DriverInstall;
        let install = coord
            .register_guarded("driver-1", kind, None, "安装 H2 驱动", 0)
            .await
            .unwrap();
        assert!(coord.has_active_tasks().await);
        assert_eq!(coord.available_permits(kind), 0);
        assert_eq!(coord.available_permits(OperationKind::SqlFile), 1);
        let snap = coord.snapshot(None).await;
        assert_eq!(snap.total, 1);
        assert_eq!(snap.sql_files, 0);
        assert_eq!(snap.items[0].kind, kind);
        assert_eq!(coord.snapshot(Some(1)).await.total, 0);

        let err = coord
            .register_guarded("driver-2", kind, None, "安装 Oracle 驱动", 0)
            .await
            .err()
            .expect("同一时间只允许一个安装任务");
        assert_eq!(err.status, 429);
        assert_eq!(err.code, ErrorCode::ArtifactInUse);
        assert!(
            coord
                .register("driver-3", kind, None, "安装达梦驱动", 0)
                .await
                .is_err()
        );
        assert!(coord.cancel(install.id()).await);
        assert!(install.is_cancelled());
        drop(install);
        assert_eq!(coord.available_permits(kind), 1);
        assert!(!coord.has_active_tasks().await);
    }

    #[tokio::test]
    async fn cross_type_heavy_ops_exclude_each_other_on_same_connection() {
        let coord = test_coordinator(4, 4, 2);
        let g = coord
            .register_guarded("b1", OperationKind::Backup, Some(7), "nightly", 100)
            .await
            .unwrap();

        let restore_err = coord
            .register_guarded("r1", OperationKind::Restore, Some(7), "restore", 100)
            .await
            .err()
            .expect("restore on same conn as backup must fail");
        assert_eq!(restore_err.status, 409);
        assert_eq!(restore_err.code, ErrorCode::ConnectionBackgroundBusy);

        let sched_err = coord
            .register_guarded("s1", OperationKind::ScheduledQuery, Some(7), "export", 100)
            .await
            .err()
            .expect("scheduled query on same conn as backup must fail");
        assert_eq!(sched_err.status, 409);
        assert_eq!(sched_err.code, ErrorCode::ExportConnectionBusy);

        // Different connection is allowed
        let g2 = coord
            .register_guarded("r2", OperationKind::Restore, Some(8), "other", 100)
            .await
            .unwrap();
        // Backup on conn 8 while Restore is running -> ConnectionRestoreRunning
        let b_err = coord
            .register_guarded("b2", OperationKind::Backup, Some(8), "backup8", 100)
            .await
            .err()
            .expect("backup on conn with restore must fail");
        assert_eq!(b_err.code, ErrorCode::ConnectionRestoreRunning);

        g.finish();
        g2.finish();
    }

    #[tokio::test]
    async fn sql_file_and_command_window_share_per_connection_script_quota() {
        let coord = test_coordinator(2, 4, 2);
        // Default script_max_concurrent_per_connection is 1
        assert_eq!(coord.script_concurrency_limit(), 1);

        let g1 = coord
            .register_guarded("sf1", OperationKind::SqlFile, Some(99), "file.sql", 10)
            .await
            .unwrap();
        // CommandWindow on same connection shares the quota -> blocked with 429
        let cw_err = coord
            .register_guarded("cw1", OperationKind::CommandWindow, Some(99), "cmd", 10)
            .await
            .err()
            .expect("command window should share SqlFile per-connection quota");
        assert_eq!(cw_err.status, 429);
        assert_eq!(cw_err.code, ErrorCode::SqlFileQueueFull);

        g1.finish();
        // Now CommandWindow succeeds
        let g2 = coord
            .register_guarded("cw2", OperationKind::CommandWindow, Some(99), "cmd", 10)
            .await
            .unwrap();
        g2.finish();
    }

    #[tokio::test]
    async fn update_progress_throttles_same_phase_and_flushes_on_phase_or_interval() {
        let store = Arc::new(Store::open_in_memory("test-master-key").unwrap());
        let (tx, mut rx) = broadcast::channel(64);
        let coord = Arc::new(BackgroundTaskCoordinator::with_worker_limits(
            store, tx, 2, 4, 2,
        ));
        let guard = coord
            .register_guarded(
                "op-throttle",
                OperationKind::SqlFile,
                Some(1),
                "big.sql",
                1000,
            )
            .await
            .unwrap();

        // Drain initial registration broadcast
        assert!(rx.try_recv().is_ok());

        // Phase change from PREPARING -> STREAMING broadcasts immediately
        guard
            .update_progress(Some("STREAMING"), 1, Some(1000))
            .await;
        assert!(rx.try_recv().is_ok());

        // Rapid same-phase updates within 150ms update in-memory state without broadcasting
        for i in 2..=50 {
            guard
                .update_progress(Some("STREAMING"), i, Some(1000))
                .await;
        }
        assert!(
            rx.try_recv().is_err(),
            "same-phase updates <150ms must be throttled"
        );
        let snap = coord.snapshot(None).await;
        assert_eq!(snap.items[0].progress_current, 50);

        // After 150ms window, next update broadcasts immediately
        tokio::time::sleep(Duration::from_millis(160)).await;
        guard
            .update_progress(Some("STREAMING"), 51, Some(1000))
            .await;
        assert!(rx.try_recv().is_ok());

        // Phase change broadcasts immediately even right after a broadcast
        guard
            .update_progress(Some("COMMITTING"), 51, Some(1000))
            .await;
        assert!(rx.try_recv().is_ok());

        // Reaching progress_total broadcasts immediately
        guard
            .update_progress(Some("COMMITTING"), 1000, Some(1000))
            .await;
        assert!(rx.try_recv().is_ok());

        guard.finish();
        assert!(rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn tracks_active_tasks_across_primary_and_secondary_connections() {
        let coord = test_coordinator(2, 4, 2);
        assert!(!coord.has_active_tasks_for_connection(10).await);
        assert!(!coord.has_active_tasks_for_connection(20).await);

        let g = coord
            .register_guarded_for_connections(
                "mig:1",
                OperationKind::Migration,
                Some(10),
                &[20],
                "migrate 10->20",
                100,
            )
            .await
            .unwrap();

        assert!(coord.has_active_tasks_for_connection(10).await);
        assert!(coord.has_active_tasks_for_connection(20).await);
        assert!(!coord.has_active_tasks_for_connection(30).await);

        let src_tasks = coord.active_tasks_for_connection(10).await;
        let dst_tasks = coord.active_tasks_for_connection(20).await;
        assert_eq!(src_tasks.len(), 1);
        assert_eq!(dst_tasks.len(), 1);
        assert_eq!(src_tasks[0].id, "mig:1");
        assert_eq!(dst_tasks[0].id, "mig:1");

        g.finish();
        assert!(!coord.has_active_tasks_for_connection(10).await);
        assert!(!coord.has_active_tasks_for_connection(20).await);
        assert!(coord.active_tasks_for_connection(10).await.is_empty());
    }
}
