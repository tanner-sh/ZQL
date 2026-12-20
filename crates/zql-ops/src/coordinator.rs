use chrono::Utc;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_store::Store;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use tokio::sync::{Semaphore, broadcast};
use tokio_util::sync::CancellationToken;

/// Default worker pool bounds (matching ZQL's bounded background executors).
pub const DEFAULT_BACKUP_WORKERS: usize = 2;
pub const DEFAULT_SQL_FILE_WORKERS: usize = 4;
pub const DEFAULT_MIGRATION_WORKERS: usize = 4;
pub const MAX_MIGRATION_WORKERS: usize = 8;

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
    cancel: CancellationToken,
}

/// RAII guard for a registered background operation. Automatically releases the active slot
/// and broadcasts `OperationsChanged` on `Drop`, guaranteeing zero leaks on early `?` errors or panics.
pub struct OperationGuard {
    coordinator: Arc<BackgroundTaskCoordinator>,
    id: String,
    cancel: CancellationToken,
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

    /// Explicitly finish and release the slot before the guard goes out of scope.
    pub fn finish(mut self) {
        if !self.finished {
            self.finished = true;
            self.coordinator.finish_sync(&self.id);
        }
    }
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finished = true;
            self.coordinator.finish_sync(&self.id);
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
    events: broadcast::Sender<BackendEvent>,
}

impl BackgroundTaskCoordinator {
    pub fn new(store: Arc<Store>, events: broadcast::Sender<BackendEvent>) -> Self {
        Self {
            store,
            active: RwLock::new(HashMap::new()),
            backup_sem: Arc::new(Semaphore::new(DEFAULT_BACKUP_WORKERS)),
            sql_file_sem: Arc::new(Semaphore::new(DEFAULT_SQL_FILE_WORKERS)),
            migration_sem: Arc::new(Semaphore::new(DEFAULT_MIGRATION_WORKERS)),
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

    /// Configured per-connection script concurrency limit (1..=16) from `mcp_settings`.
    pub fn script_concurrency_limit(&self) -> usize {
        self.store
            .get_mcp_settings()
            .map(|s| s.script_max_concurrent_per_connection.clamp(1, 16) as usize)
            .unwrap_or(1)
    }

    /// Register a new running operation, returning an RAII `OperationGuard` that automatically
    /// unregisters the task on drop so early `?` errors can never leak active slots.
    pub async fn register_guarded(
        self: &Arc<Self>,
        id: impl Into<String>,
        kind: OperationKind,
        connection_id: Option<i64>,
        title: impl Into<String>,
        progress_total: u64,
    ) -> ZqlResult<OperationGuard> {
        let id = id.into();
        let cancel = self
            .register(id.clone(), kind, connection_id, title, progress_total)
            .await?;
        Ok(OperationGuard {
            coordinator: Arc::clone(self),
            id,
            cancel,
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
        let id = id.into();
        let mut guard = self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if guard.contains_key(&id) {
            return Err(ZqlError::conflict(
                ErrorCode::ExportAlreadyRunning,
                "该任务已经在运行。",
            ));
        }
        if let Some(cid) = connection_id {
            let same_conn_count = guard
                .values()
                .filter(|op| op.item.connection_id == Some(cid) && op.item.kind == kind)
                .count();
            match kind {
                OperationKind::SqlFile
                | OperationKind::CommandWindow
                | OperationKind::DataTransfer => {
                    let limit = self.script_concurrency_limit();
                    if same_conn_count >= limit {
                        return Err(ZqlError::conflict(
                            ErrorCode::SqlFileQueueFull,
                            format!(
                                "当前连接已有 {same_conn_count} 个脚本任务运行中（同连接并发上限 {limit}），请等待完成后再提交。"
                            ),
                        ));
                    }
                }
                OperationKind::Backup if same_conn_count >= 1 => {
                    return Err(ZqlError::conflict(
                        ErrorCode::BackupAlreadyRunning,
                        "当前连接已有备份任务正在运行。",
                    ));
                }
                OperationKind::Restore if same_conn_count >= 1 => {
                    return Err(ZqlError::conflict(
                        ErrorCode::RestoreAlreadyRunning,
                        "当前连接已有恢复任务正在运行。",
                    ));
                }
                _ => {}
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
                    title: title.into(),
                    status: "RUNNING".into(),
                    phase: Some("PREPARING".into()),
                    progress_current: 0,
                    progress_total,
                    started_at: Utc::now().to_rfc3339(),
                },
                cancel: cancel.clone(),
            },
        );
        let snap = build_snapshot(&guard, None);
        drop(guard);
        let _ = self.events.send(BackendEvent::OperationsChanged(snap));
        Ok(cancel)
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
            if let Some(p) = phase {
                op.item.phase = Some(p.to_string());
            }
            op.item.progress_current = current;
            if let Some(t) = total {
                op.item.progress_total = t;
            }
            let snap = build_snapshot(&guard, None);
            drop(guard);
            let _ = self.events.send(BackendEvent::OperationsChanged(snap));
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
}

fn build_snapshot(
    map: &HashMap<String, TrackedOp>,
    filter_conn: Option<i64>,
) -> ActiveOperationsSnapshot {
    let mut items: Vec<ActiveOperationItem> = map
        .values()
        .filter(|op| filter_conn.is_none() || op.item.connection_id == filter_conn)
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
                OperationKind::SqlFile | OperationKind::CommandWindow | OperationKind::DataTransfer => {
                    snap.sql_files += 1
                }
                OperationKind::ScheduledQuery => snap.scheduled_queries += 1,
                OperationKind::Migration => snap.migrations += 1,
            }
        }
        snap.items = items;
        snap
    }
}
