use crate::coordinator::{BackgroundTaskCoordinator, OperationKind};
use crate::i18n::backup_restore as i18n;
use crate::i18n::backup_restore::BackupRestoreMsg;
use crate::native_tools::{
    MAX_NATIVE_STDERR_BYTES, NativeToolKind, NativeToolLocator, OracleParfile, finish_stderr_drain,
    open_native_ssh_tunnel, parse_and_validate_extra_args, redact_secrets,
    spawn_bounded_stderr_drain, validate_native_positional_arg, validate_oracle_parfile_token,
};
use crate::storage::BackupStorageRegistry;
use crate::timezone::parse_timezone;
use base64::Engine as _;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::cron_eval::CronSchedule;
use zql_core::schema_export_order::{ExportOrderEdge, ExportOrderNode, order_schema_export};
use zql_core::{
    BackupTask, CellValue, DbType, ErrorCode, ObjectDetail, ResultColumn, ZqlError, ZqlResult,
};
use zql_dialects::DialectRegistry;
use zql_engine::{
    EngineHub, QueryBatch, sanitize_jdbc_url_for_display, uses_postgres_wire_protocol,
};
use zql_store::{BackupHistoryRecord, BackupTaskRequest, NewAuditEvent, Store};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupVerificationResponse {
    pub history_id: i64,
    pub valid: bool,
    pub expected_size: Option<i64>,
    pub actual_size: u64,
    pub expected_checksum: Option<String>,
    pub actual_checksum: String,
    pub tail_hint: Option<String>,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CronPreviewResponse {
    pub cron: String,
    pub zone_id: String,
    pub next_runs: Vec<String>,
}

/// 远端文件只在读取期间保留暂存副本，本地文件始终归备份历史所有。
pub struct BackupFile {
    pub path: PathBuf,
    temporary: bool,
}

impl Drop for BackupFile {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

struct BackupRun {
    task: BackupTask,
    profile: zql_core::ConnectionProfile,
    op_id: String,
    guard: crate::OperationGuard,
    history: BackupHistoryRecord,
}

pub struct BackupService {
    store: Arc<Store>,
    engine: Arc<EngineHub>,
    dialects: Arc<DialectRegistry>,
    coordinator: Arc<BackgroundTaskCoordinator>,
    native_tools: Arc<NativeToolLocator>,
}

impl BackupService {
    pub fn new(
        store: Arc<Store>,
        engine: Arc<EngineHub>,
        dialects: Arc<DialectRegistry>,
        coordinator: Arc<BackgroundTaskCoordinator>,
        native_tools: Arc<NativeToolLocator>,
    ) -> Self {
        Self {
            store,
            engine,
            dialects,
            coordinator,
            native_tools,
        }
    }

    pub fn preview_cron(
        &self,
        cron: &str,
        zone: Option<&str>,
        count: usize,
    ) -> ZqlResult<CronPreviewResponse> {
        let sched = CronSchedule::parse(cron)?;
        let tz = parse_timezone(zone)?;
        let runs = sched.preview_runs(Utc::now(), &tz, count.clamp(1, 20));
        Ok(CronPreviewResponse {
            cron: cron.trim().to_string(),
            zone_id: tz.name().to_string(),
            next_runs: runs,
        })
    }

    pub fn create_task(&self, req: &BackupTaskRequest, actor: &str) -> ZqlResult<BackupTask> {
        self.save_task(None, req, actor)
    }

    pub fn save_task(
        &self,
        existing: Option<i64>,
        req: &BackupTaskRequest,
        actor: &str,
    ) -> ZqlResult<BackupTask> {
        if req.name.trim().is_empty() {
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::BackupNameEmpty.text(),
            ));
        }
        if matches!(req.scope.to_ascii_uppercase().as_str(), "TABLE" | "TABLES")
            && req.table_names.is_empty()
            && req
                .table_name
                .as_deref()
                .is_none_or(|n| n.trim().is_empty())
        {
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::BackupTableRequired.text(),
            ));
        }
        if let Some(c) = req.cron.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            CronSchedule::parse(c)?;
            parse_timezone(req.schedule_zone.as_deref())?;
        }
        let task = self.store.save_backup_task(existing, req)?;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: if existing.is_some() {
                "BACKUP_TASK_UPDATE"
            } else {
                "BACKUP_TASK_CREATE"
            }
            .into(),
            connection_id: Some(task.connection_id),
            target: Some(format!(
                "connection:{} backup:{}",
                task.connection_id, task.name
            )),
            detail: Some(format!(
                "method={}, scope={}",
                task.backup_method, task.scope
            )),
            ..Default::default()
        });
        Ok(task)
    }

    pub fn list_tasks(&self, connection_id: Option<i64>) -> ZqlResult<Vec<BackupTask>> {
        self.store.list_backup_tasks(connection_id)
    }

    pub fn delete_task(&self, id: i64, actor: &str) -> ZqlResult<()> {
        let task = self.store.get_backup_task(id)?;
        self.store.delete_backup_task(id)?;
        remove_legacy_retention_days_entry(&legacy_retention_days_path(&self.store), id);
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_TASK_DELETE".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!(
                "connection:{} backup:{}",
                task.connection_id, task.name
            )),
            detail: None,
            ..Default::default()
        });
        Ok(())
    }

    /// Persist per-task retention days in SQLite and clear any legacy sidecar JSON entry for the task.
    pub fn set_task_retention_days(
        &self,
        task_id: i64,
        retention_days: Option<i32>,
    ) -> ZqlResult<BackupTask> {
        let updated = self
            .store
            .set_backup_task_retention_days(task_id, retention_days)?;
        remove_legacy_retention_days_entry(&legacy_retention_days_path(&self.store), task_id);
        Ok(updated)
    }

    /// Return the per-task retention days configured directly on `task` (SQLite column first,
    /// falling back to legacy `<home>/data/backup-retention-days.json` without env fallback).
    pub fn configured_retention_days(&self, task: &BackupTask) -> Option<u32> {
        if let Some(days) = task.retention_days.filter(|&d| d > 0) {
            return Some(days as u32);
        }
        load_legacy_retention_days_map(&legacy_retention_days_path(&self.store))
            .get(&task.id)
            .copied()
            .filter(|&d| d > 0)
    }

    /// Resolve effective retention days in authoritative priority order:
    /// 1) `backup_task.retention_days` (SQLite)
    /// 2) legacy `<home>/data/backup-retention-days.json` (read-only compatibility)
    /// 3) `ZQL_BACKUP_RETENTION_DAYS` global environment variable fallback.
    pub fn effective_retention_days(&self, task: &BackupTask) -> Option<u32> {
        self.configured_retention_days(task).or_else(|| {
            std::env::var("ZQL_BACKUP_RETENTION_DAYS")
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&d| d > 0)
        })
    }

    /// Prune expired/excess backup history for `task_id` once using unified service-layer policy.
    pub async fn prune_task_retention(&self, task_id: i64) -> ZqlResult<usize> {
        let task = self.store.get_backup_task(task_id)?;
        let keep_count = task.retention_count.filter(|&k| k > 0).map(|k| k as usize);
        let retention_days = self.effective_retention_days(&task);
        if keep_count.is_none() && retention_days.is_none() {
            return Ok(0);
        }
        Ok(self
            .prune_retention(task.id, keep_count, retention_days)
            .await)
    }

    pub fn list_history(
        &self,
        task_id: Option<i64>,
        limit: usize,
    ) -> ZqlResult<Vec<BackupHistoryRecord>> {
        self.store.list_backup_history(task_id, limit)
    }

    /// Execute a backup task (logical SQL or native CLI tool), compute SHA-256, upload to remote storage if configured,
    /// and prune old backups once according to unified per-task + global retention policy.
    pub async fn run_task(&self, task_id: i64, actor: &str) -> ZqlResult<BackupHistoryRecord> {
        let (rec, _) = self.run_task_with_prune_count(task_id, actor).await?;
        Ok(rec)
    }

    /// Like [`Self::run_task`], also returning how many old backup entries were pruned by the
    /// single service-layer retention pass.
    pub async fn run_task_with_prune_count(
        &self,
        task_id: i64,
        actor: &str,
    ) -> ZqlResult<(BackupHistoryRecord, usize)> {
        self.execute_run(self.prepare_run(task_id).await?, actor)
            .await
    }

    pub async fn submit(
        self: &Arc<Self>,
        task_id: i64,
        actor: String,
    ) -> ZqlResult<BackupHistoryRecord> {
        let run = self.prepare_run(task_id).await?;
        let service = self.clone();
        let history = run.history.clone();
        crate::i18n::spawn_with_current_locale(async move {
            if let Err(error) = service.execute_run(run, &actor).await {
                tracing::error!(
                    task_id,
                    "Failed to persist backup execution result: {}",
                    error.message
                );
            }
        });
        Ok(history)
    }

    pub async fn cancel_run(&self, rec: &BackupHistoryRecord) -> bool {
        let cancelled = self
            .coordinator
            .cancel(&format!("backup:{}:{}", rec.task_id, rec.started_at))
            .await;
        if cancelled
            || matches!(
                rec.status.to_ascii_uppercase().as_str(),
                "RUNNING" | "QUEUED"
            )
        {
            if rec.id > 0 {
                let _ = self.store.request_backup_history_cancel(rec.id);
            } else {
                let _ = self.store.request_backup_task_cancel(rec.task_id);
            }
        }
        cancelled
    }

    /// Persist `cancel_requested = 1` on active backup history rows for `task_id` and signal all
    /// in-flight coordinator handles for that task (P-08).
    pub async fn cancel_task_runs(&self, task_id: i64) -> ZqlResult<usize> {
        let persisted = self.store.request_backup_task_cancel(task_id)?;
        let cancelled = self
            .coordinator
            .cancel_by_prefix(&format!("backup:{task_id}:"))
            .await;
        Ok(persisted.max(cancelled))
    }

    async fn prepare_run(&self, task_id: i64) -> ZqlResult<BackupRun> {
        let task = self.store.get_backup_task(task_id)?;
        let profile = self.store.get_connection(task.connection_id)?;
        let started_at = Utc::now().to_rfc3339();
        let op_id = format!("backup:{task_id}:{started_at}");
        let op_guard = self
            .coordinator
            .register_guarded(
                &op_id,
                OperationKind::Backup,
                Some(task.connection_id),
                &task.name,
                100,
            )
            .await?;

        let pending = BackupHistoryRecord {
            id: 0,
            task_id: task.id,
            connection_id: task.connection_id,
            status: "RUNNING".into(),
            message: None,
            file_path: None,
            remote_path: None,
            storage_profile_id: task.storage_profile_id,
            staging_file_path: None,
            upload_status: None,
            file_size: None,
            checksum_sha256: None,
            cancel_requested: false,
            started_at,
            finished_at: None,
        };

        let history = self.store.insert_backup_history(&pending)?;
        Ok(BackupRun {
            task,
            profile,
            op_id,
            guard: op_guard,
            history,
        })
    }

    async fn execute_run(
        &self,
        run: BackupRun,
        actor: &str,
    ) -> ZqlResult<(BackupHistoryRecord, usize)> {
        let BackupRun {
            task,
            profile,
            op_id,
            guard: op_guard,
            mut history,
        } = run;
        let cancel = op_guard.cancel_token();
        let backup_dir = self.store.home().backups_dir();
        let ext = backup_file_extension(&task.backup_method, task.extra_args.as_deref());
        let file_name = format!(
            "backup_{}_{}_{}.{ext}",
            task.id,
            sanitize_filename(&task.name),
            Utc::now().format("%Y%m%d_%H%M%S_%9f")
        );
        let local_path = backup_dir.join(&file_name);

        history.file_path = Some(local_path.display().to_string());
        let run_res: ZqlResult<(u64, String)> = async {
            std::fs::create_dir_all(&backup_dir)
                .map_err(|e| ZqlError::internal(i18n::format_backup_create_dir_failed(e)))?;
            if task.backup_method.eq_ignore_ascii_case("SQL")
                || task.backup_method.eq_ignore_ascii_case("LOGICAL")
                || task.backup_method.is_empty()
            {
                self.write_logical_sql_backup(&task, &profile, &local_path, &op_id, cancel.clone())
                    .await
            } else {
                self.run_native_backup(&task, &profile, &local_path, cancel.clone())
                    .await
            }
        }
        .await;

        match run_res {
            Ok((size, sha256)) => {
                history.file_size = Some(size as i64);
                history.checksum_sha256 = Some(sha256);
                history.status = "SUCCESS".into();
                history.message = Some(BackupRestoreMsg::BackupCompleted.text().into());

                // Optional remote storage upload (local-first atomic rename + remote size verify; retain staging on failure)
                if let Some(sp_id) = task.storage_profile_id {
                    self.coordinator
                        .update_progress(&op_id, Some("UPLOADING"), 90, Some(100))
                        .await;
                    let upload = async {
                        let sp = self.store.get_storage_profile(sp_id)?;
                        let secrets = self.store.get_storage_profile_secrets(sp_id)?;
                        let storage = BackupStorageRegistry::for_profile(sp, secrets)?;
                        let (remote_path, remote_size) = storage
                            .upload_atomic_with_size(&local_path, &file_name)
                            .await?;
                        let reused = storage.reuses_staging(&local_path, &remote_path);
                        if remote_size != size {
                            if !reused {
                                let _ = storage.delete(&remote_path).await;
                            }
                            return Err(ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_backup_remote_size_mismatch(size, remote_size),
                            ));
                        }
                        Ok((remote_path, reused))
                    }
                    .await;
                    match upload {
                        Ok((remote_path, reused)) => {
                            history.remote_path = Some(remote_path);
                            history.upload_status = Some("UPLOADED".into());
                            if !reused {
                                let _ = std::fs::remove_file(&local_path);
                            }
                            history.file_path = None;
                        }
                        Err(up_err) => {
                            history.upload_status = Some("FAILED".into());
                            history.staging_file_path = Some(local_path.display().to_string());
                            history.message =
                                Some(i18n::format_backup_local_ok_upload_failed(&up_err.message));
                            let _ = self.store.append_audit_log(&NewAuditEvent {
                                actor: actor.into(),
                                action: "BACKUP_UPLOAD_FAILED".into(),
                                connection_id: Some(task.connection_id),
                                target: Some(format!("connection:{} backup:{}", task.connection_id, task.name)),
                                detail: Some(format!(
                                    "status=UPLOAD_FAILED, storageProfileId={sp_id}, errorCode={:?}",
                                    up_err.code
                                )),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
            Err(err) => {
                let _ = std::fs::remove_file(&local_path);
                history.status = if cancel.is_cancelled() {
                    "CANCELLED".into()
                } else {
                    "FAILED".into()
                };
                history.message = Some(err.message);
                history.file_path = None;
            }
        }

        history.cancel_requested = cancel.is_cancelled();
        history.finished_at = Some(Utc::now().to_rfc3339());
        let saved = self.store.insert_backup_history(&history)?;
        op_guard.finish();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_TASK_RUN".into(),
            connection_id: Some(task.connection_id),
            target: Some(format!(
                "connection:{} backup:{}",
                task.connection_id, task.name
            )),
            detail: Some(format!(
                "status={}, size={:?}",
                saved.status, saved.file_size
            )),
            ..Default::default()
        });

        // Retention pruning across local files, remote storage, staging files, and DB history.
        // Always resolved centrally (task SQLite setting -> legacy JSON -> env fallback) and run once.
        let keep_count = task.retention_count.filter(|&k| k > 0).map(|k| k as usize);
        let retention_days = self.effective_retention_days(&task);
        let pruned = if keep_count.is_some() || retention_days.is_some() {
            self.prune_retention(task.id, keep_count, retention_days)
                .await
        } else {
            0
        };

        Ok((saved, pruned))
    }

    async fn write_logical_sql_backup(
        &self,
        task: &BackupTask,
        profile: &zql_core::ConnectionProfile,
        dest: &Path,
        op_id: &str,
        cancel: CancellationToken,
    ) -> ZqlResult<(u64, String)> {
        self.engine.pools.ensure_current(profile)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let schema = task.schema_name.as_deref();
        let mut tables: Vec<String> = if !task.table_names.is_empty() {
            task.table_names.clone()
        } else if let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty()) {
            vec![t.to_string()]
        } else {
            self.engine
                .metadata
                .list_all_objects(profile.id, schema)
                .await?
                .into_iter()
                .filter(|o| o.object_type.eq_ignore_ascii_case("TABLE"))
                .map(|o| o.name)
                .collect()
        };

        // Pre-fetch table metadata (before borrowing any data session to avoid max_pool_size=1
        // self-deadlock) for FK topological ordering (P3-1), deterministic ORDER BY, and
        // declared column type hints (P1-6 / R-14).
        let mut table_details: HashMap<String, ObjectDetail> = HashMap::new();
        for table in &tables {
            if let Ok(detail) = self
                .engine
                .metadata
                .object_detail(profile.id, schema, table)
                .await
            {
                table_details.insert(table.to_ascii_lowercase(), detail);
            }
        }
        if tables.len() > 1 {
            let nodes: Vec<ExportOrderNode> = tables
                .iter()
                .map(|name| ExportOrderNode {
                    key: name.to_ascii_lowercase(),
                    kind: "TABLE".into(),
                    name: name.clone(),
                })
                .collect();
            let mut edges = Vec::new();
            for name in &tables {
                let dep_key = name.to_ascii_lowercase();
                if let Some(detail) = table_details.get(&dep_key) {
                    for fk in &detail.foreign_keys {
                        let ref_key = fk.referenced_table.to_ascii_lowercase();
                        if ref_key != dep_key && table_details.contains_key(&ref_key) {
                            edges.push(ExportOrderEdge {
                                dependent: dep_key.clone(),
                                dependency: ref_key,
                            });
                        }
                    }
                }
            }
            let ordered = order_schema_export(&nodes, &edges);
            tables = ordered.ordered.into_iter().map(|n| n.name).collect();
        }

        // Offload all disk writes + SHA-256 hashing to a dedicated blocking task backed by a
        // 256 KiB `BufWriter`, fed over a bounded channel while rows stream in 2,000-row batches.
        let dest_owned = dest.to_path_buf();
        let (chunk_tx, mut chunk_rx) = tokio::sync::mpsc::channel::<String>(8);
        let locale = zql_core::i18n::current_locale();
        let writer_handle = tokio::task::spawn_blocking(move || -> ZqlResult<(u64, String)> {
            zql_core::i18n::with_locale(locale, || {
                let file = std::fs::File::create(&dest_owned)
                    .map_err(|e| ZqlError::internal(i18n::format_backup_create_file_failed(e)))?;
                let mut writer = BufWriter::with_capacity(256 * 1024, file);
                let mut hasher = Sha256::new();
                let mut total_bytes = 0u64;
                while let Some(chunk) = chunk_rx.blocking_recv() {
                    let bytes = chunk.as_bytes();
                    writer.write_all(bytes).map_err(|e| {
                        ZqlError::internal(i18n::format_backup_write_file_failed(e))
                    })?;
                    hasher.update(bytes);
                    total_bytes += bytes.len() as u64;
                }
                writer
                    .flush()
                    .map_err(|e| ZqlError::internal(i18n::format_backup_flush_file_failed(e)))?;
                Ok((total_bytes, format!("{:x}", hasher.finalize())))
            })
        });

        let send_chunk = |tx: &tokio::sync::mpsc::Sender<String>, text: String| {
            let tx = tx.clone();
            async move {
                tx.send(text).await.map_err(|_| {
                    ZqlError::internal(i18n::format_backup_write_file_failed("writer closed"))
                })
            }
        };

        let stream_res: ZqlResult<()> = async {
            send_chunk(
                &chunk_tx,
                format!(
                    "-- ZQL Logical Backup\n-- Connection: {} ({:?})\n-- Generated: {}\n\n",
                    profile.name.replace(['\r', '\n'], " "),
                    profile.db_type,
                    Utc::now().to_rfc3339()
                ),
            )
            .await?;

            let sep = dialect.script_statement_separator();
            let insert_batch_size = if dialect.supports_multi_row_values() { 100 } else { 1 };
            const BACKUP_STREAM_BATCH_ROWS: usize = 2_000;

            for (idx, table) in tables.iter().enumerate() {
                if cancel.is_cancelled() {
                    return Err(ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        BackupRestoreMsg::BackupCancelled.text(),
                    ));
                }
                self.coordinator
                    .update_progress(
                        op_id,
                        Some(&format!("BACKUP {table}")),
                        idx as u64,
                        Some(tables.len().max(1) as u64),
                    )
                    .await;

                // DDL
                let ddl = self.engine.metadata.object_ddl(profile.id, schema, table).await?;
                let mut ddl_block = String::with_capacity(ddl.len() + 128);
                if uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url) {
                    for seq_sql in pg_sequence_create_statements(&ddl) {
                        ddl_block.push_str(&seq_sql);
                        ddl_block.push_str(sep);
                        ddl_block.push('\n');
                    }
                }
                ddl_block.push_str("-- Table: ");
                ddl_block.push_str(&table.replace(['\r', '\n'], " "));
                ddl_block.push('\n');
                ddl_block.push_str(ddl.trim_end_matches(';'));
                ddl_block.push('\n');
                ddl_block.push_str(sep);
                ddl_block.push_str("\n\n");
                send_chunk(&chunk_tx, ddl_block).await?;

                let detail_opt = table_details.get(&table.to_ascii_lowercase());
                let declared_col_types: HashMap<String, String> = detail_opt
                    .map(|d| {
                        d.columns
                            .iter()
                            .map(|c| (c.name.to_ascii_lowercase(), c.type_name.clone()))
                            .collect()
                    })
                    .unwrap_or_default();

                // 元数据读取也要借连接，等 DDL 读取结束再借数据会话。
                let pooled = self.engine.pools.borrow_for(profile).await?;
                let qualified = dialect.qualified_name(schema, table);
                let mut sqlite_cols = if profile.db_type == DbType::Sqlite {
                    pooled.session().inspect_columns(schema, table).await?
                } else {
                    Vec::new()
                };
                sqlite_cols.retain(|c| !zql_engine::data_edit::is_generated_column(c));
                let non_sqlite_projection: Option<String> = if profile.db_type != DbType::Sqlite {
                    detail_opt.and_then(|d| {
                        if d.columns
                            .iter()
                            .any(zql_engine::data_edit::is_generated_column)
                        {
                            let cols: Vec<String> = d
                                .columns
                                .iter()
                                .filter(|c| !zql_engine::data_edit::is_generated_column(c))
                                .map(|c| dialect.quote_identifier(&c.name))
                                .collect();
                            (!cols.is_empty()).then(|| cols.join(", "))
                        } else {
                            None
                        }
                    })
                } else {
                    None
                };
                let order_by_cols = build_backup_order_by_clause(
                    dialect.as_ref(),
                    profile.db_type,
                    detail_opt,
                    &sqlite_cols,
                );
                let select_sql = if profile.db_type == DbType::Sqlite && !sqlite_cols.is_empty() {
                    // SQLite 同列可混存文本和二进制，必须在驱动转成显示字符串之前逐值标记。
                    let projection = sqlite_cols
                        .iter()
                        .map(|column| {
                            let q = dialect.quote_identifier(&column.name);
                            format!(
                                "CASE typeof(_zql_bak.{q}) WHEN 'blob' THEN 'B'||hex(_zql_bak.{q}) WHEN 'text' THEN 'T'||_zql_bak.{q} ELSE _zql_bak.{q} END AS {q}"
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    if order_by_cols.is_empty() {
                        format!("SELECT {projection} FROM {qualified} AS _zql_bak")
                    } else {
                        let prefixed_order = order_by_cols
                            .iter()
                            .map(|q| format!("_zql_bak.{q}"))
                            .collect::<Vec<_>>()
                            .join(", ");
                        format!(
                            "SELECT {projection} FROM {qualified} AS _zql_bak ORDER BY {prefixed_order}"
                        )
                    }
                } else {
                    let projection = non_sqlite_projection.as_deref().unwrap_or("*");
                    if order_by_cols.is_empty() {
                        format!("SELECT {projection} FROM {qualified}")
                    } else {
                        format!(
                            "SELECT {projection} FROM {qualified} ORDER BY {}",
                            order_by_cols.join(", ")
                        )
                    }
                };

                export_table_rows_to_chunks(
                    pooled.session().as_ref(),
                    &chunk_tx,
                    &select_sql,
                    &qualified,
                    sep,
                    insert_batch_size,
                    BACKUP_STREAM_BATCH_ROWS,
                    profile.db_type,
                    dialect.as_ref(),
                    &declared_col_types,
                    cancel.clone(),
                )
                .await?;
            }

            send_chunk(&chunk_tx, "-- End of ZQL Logical Backup\n".to_string()).await?;
            Ok(())
        }
        .await;

        drop(chunk_tx);
        let writer_res = writer_handle
            .await
            .map_err(|e| ZqlError::internal(i18n::format_backup_write_file_failed(e)))?;

        stream_res?;
        writer_res
    }

    async fn run_native_backup(
        &self,
        task: &BackupTask,
        profile: &zql_core::ConnectionProfile,
        dest: &Path,
        cancel: CancellationToken,
    ) -> ZqlResult<(u64, String)> {
        let kind = match task.backup_method.to_ascii_uppercase().as_str() {
            "MYSQLDUMP" => NativeToolKind::Mysqldump,
            "PG_DUMP" => NativeToolKind::PgDump,
            "ORACLE_EXP" => NativeToolKind::OracleExp,
            other => {
                return Err(ZqlError::bad_request(
                    i18n::format_backup_unsupported_native_method(other),
                ));
            }
        };
        let extra_args = parse_and_validate_extra_args(kind, task.extra_args.as_deref())?;
        let bin = self
            .native_tools
            .resolve_or_err(kind, task.tool_path.as_deref())
            .await?;
        let ep =
            zql_engine::parse_endpoint(profile.db_type, &profile.jdbc_url).ok_or_else(|| {
                let safe_url = sanitize_jdbc_url_for_display(&profile.jdbc_url);
                ZqlError::bad_request(i18n::format_backup_parse_endpoint_failed(&safe_url))
            })?;
        let secrets = self.store.get_connection_secrets(profile.id)?;
        let password = secrets.password.clone().unwrap_or_default();
        let (eff_host, eff_port, _ssh_tunnel) =
            open_native_ssh_tunnel(profile, &secrets, &ep.host, ep.port).await?;

        let mut cmd = tokio::process::Command::new(&bin);
        cmd.kill_on_drop(true);
        cmd.stderr(std::process::Stdio::piped());

        // Held until child completes or errors/cancels, guaranteeing 0600 parfile cleanup on Drop
        let mut _oracle_parfile: Option<OracleParfile> = None;

        match kind {
            NativeToolKind::Mysqldump => {
                cmd.arg("-h")
                    .arg(&eff_host)
                    .arg("-P")
                    .arg(eff_port.to_string())
                    .arg("-u")
                    .arg(&profile.username)
                    .arg("--single-transaction")
                    .arg("--routines")
                    .arg("--triggers");
                if !password.is_empty() {
                    cmd.env("MYSQL_PWD", &password);
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                let db_name = task
                    .schema_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&ep.database);
                let mut positional: Vec<&str> = Vec::new();
                if !db_name.is_empty() {
                    validate_native_positional_arg("schemaName", db_name)?;
                    positional.push(db_name);
                }
                for tbl in &task.table_names {
                    validate_native_positional_arg("tableNames", tbl)?;
                    positional.push(tbl.as_str());
                }
                if task.table_names.is_empty()
                    && let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty())
                {
                    validate_native_positional_arg("tableName", t)?;
                    positional.push(t);
                }
                if !positional.is_empty() {
                    // Explicit `--` terminates option parsing to block CLI option injection (P1-2)
                    cmd.arg("--");
                    for pos in positional {
                        cmd.arg(pos);
                    }
                }
                let out_file = std::fs::File::create(dest).map_err(|e| {
                    ZqlError::internal(i18n::format_backup_create_native_file_failed(e))
                })?;
                cmd.stdout(std::process::Stdio::from(out_file));
            }
            NativeToolKind::PgDump => {
                cmd.arg("-h")
                    .arg(&eff_host)
                    .arg("-p")
                    .arg(eff_port.to_string())
                    .arg("-U")
                    .arg(&profile.username)
                    .arg("-d")
                    .arg(&ep.database)
                    .arg("-f")
                    .arg(dest);
                // Default to custom binary format (--format=custom -> .dump) unless caller explicitly chose another format
                if !pg_dump_has_explicit_format(&extra_args) {
                    cmd.arg("--format=custom");
                }
                if !password.is_empty() {
                    cmd.env("PGPASSWORD", &password);
                }
                if let Some(schema) = task.schema_name.as_deref().filter(|s| !s.is_empty()) {
                    validate_native_positional_arg("schemaName", schema)?;
                    cmd.arg("--schema").arg(schema);
                }
                for tbl in &task.table_names {
                    validate_native_positional_arg("tableNames", tbl)?;
                    cmd.arg("-t").arg(tbl);
                }
                if task.table_names.is_empty()
                    && let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty())
                {
                    validate_native_positional_arg("tableName", t)?;
                    cmd.arg("-t").arg(t);
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                cmd.stdout(std::process::Stdio::null());
            }
            NativeToolKind::OracleExp => {
                let connect_target = if _ssh_tunnel.is_some() {
                    format!("//{eff_host}:{eff_port}/{}", ep.database)
                } else {
                    task.native_connect_name
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("//{eff_host}:{eff_port}/{}", ep.database))
                };
                // Pass userid=user/pass@target via 0600 temporary parfile (never on argv!)
                let parfile = OracleParfile::create(
                    &self.store.home().backups_dir(),
                    &profile.username,
                    &password,
                    &connect_target,
                )?;
                cmd.arg(format!("parfile={}", parfile.path().display()));
                cmd.arg(format!("file={}", dest.display()));
                if let Some(schema) = task.schema_name.as_deref().filter(|s| !s.is_empty()) {
                    validate_oracle_parfile_token("schemaName", schema)?;
                    cmd.arg(format!("owner={schema}"));
                }
                if !task.table_names.is_empty() {
                    for tbl in &task.table_names {
                        validate_oracle_parfile_token("tableNames", tbl)?;
                    }
                    cmd.arg(format!("tables=({})", task.table_names.join(",")));
                } else if let Some(t) = task.table_name.as_deref().filter(|s| !s.is_empty()) {
                    validate_oracle_parfile_token("tableName", t)?;
                    cmd.arg(format!("tables=({t})"));
                }
                for arg in &extra_args {
                    cmd.arg(arg);
                }
                cmd.stdout(std::process::Stdio::null());
                _oracle_parfile = Some(parfile);
            }
            _ => {
                return Err(ZqlError::bad_request(
                    i18n::format_backup_unsupported_native_tool(kind.display_name()),
                ));
            }
        }

        self.engine.pools.ensure_current(profile)?;
        let mut child = cmd.spawn().map_err(|e| {
            ZqlError::internal(i18n::format_backup_spawn_native_failed(
                kind.display_name(),
                e,
            ))
        })?;
        // Concurrently drain piped stderr to EOF while child executes so verbose native tools
        // cannot deadlock on a full OS pipe buffer (P1-5).
        let stderr_drain = spawn_bounded_stderr_drain(child.stderr.take(), MAX_NATIVE_STDERR_BYTES);

        let status = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                stderr_drain.abort();
                return Err(ZqlError::new(
                    409,
                    zql_core::ErrorCode::SqlCancelled,
                    BackupRestoreMsg::NativeBackupCancelled.text(),
                ));
            }
            res = tokio::time::timeout(std::time::Duration::from_secs(3600), child.wait()) => {
                match res {
                    Ok(Ok(st)) => st,
                    Ok(Err(e)) => {
                        stderr_drain.abort();
                        return Err(ZqlError::internal(i18n::format_backup_wait_native_failed(e)));
                    }
                    Err(_) => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                        stderr_drain.abort();
                        return Err(ZqlError::new(
                            408,
                            zql_core::ErrorCode::SqlTimeout,
                            BackupRestoreMsg::NativeBackupTimeout.text(),
                        ));
                    }
                }
            }
        };

        let err_text = finish_stderr_drain(stderr_drain).await;
        if !status.success() {
            let secret_refs: Vec<&str> = [
                Some(password.as_str()),
                secrets.ssh_password.as_deref(),
                secrets.ssh_passphrase.as_deref(),
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
            let detail = redact_secrets(err_text.trim(), &secret_refs);
            return Err(ZqlError::internal(i18n::format_backup_native_exit_failed(
                kind.display_name(),
                status.code(),
                &detail,
            )));
        }

        // Stream SHA-256 & byte size of the generated backup file
        let (size, sha256, _, _) = stream_file_sha256_head_and_tail(dest).await?;
        Ok((size, sha256))
    }

    /// File-level backup integrity verification (streams full file in 64 KiB chunks, compares byte size & SHA-256, checks format/tail hint).
    pub async fn materialize(&self, history: &BackupHistoryRecord) -> ZqlResult<BackupFile> {
        let root = self.store.home().backups_dir();
        if let Some(lp) = history
            .file_path
            .as_deref()
            .or(history.staging_file_path.as_deref())
        {
            let path = std::fs::canonicalize(lp).map_err(|_| {
                ZqlError::not_found(
                    ErrorCode::ArtifactFileMissing,
                    BackupRestoreMsg::BackupFileMissing.text(),
                )
            })?;
            if !path.is_file() || path.parent() != root.canonicalize().ok().as_deref() {
                return Err(ZqlError::forbidden(
                    ErrorCode::AccessDenied,
                    BackupRestoreMsg::BackupFileOutOfScope.text(),
                ));
            }
            return Ok(BackupFile {
                path,
                temporary: false,
            });
        }
        let (Some(sp_id), Some(rp)) = (history.storage_profile_id, history.remote_path.as_deref())
        else {
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::BackupHistoryNoFile.text(),
            ));
        };
        let storage = BackupStorageRegistry::for_profile(
            self.store.get_storage_profile(sp_id)?,
            self.store.get_storage_profile_secrets(sp_id)?,
        )?;
        std::fs::create_dir_all(&root).map_err(|_| {
            ZqlError::internal(BackupRestoreMsg::BackupCreateStagingDirFailed.text())
        })?;
        let ext = Path::new(rp)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "sql" | "dump" | "dmp" | "tar"
                )
            })
            .unwrap_or("sql");
        let file = BackupFile {
            path: root.join(format!(".download-{}.{ext}", uuid::Uuid::new_v4())),
            temporary: true,
        };
        storage.download(rp, &file.path).await?;
        Ok(file)
    }

    pub async fn retry_upload(
        &self,
        history: &BackupHistoryRecord,
        actor: &str,
    ) -> ZqlResult<BackupHistoryRecord> {
        let profile = history
            .storage_profile_id
            .filter(|_| history.upload_status.as_deref() == Some("FAILED"))
            .ok_or_else(|| ZqlError::bad_request(BackupRestoreMsg::BackupRetryOnlyFailed.text()))?;
        let file = self.materialize(history).await?;
        let verified = self.verify_history(history, actor).await?;
        if !verified.valid {
            return Err(ZqlError::bad_request(
                BackupRestoreMsg::BackupStagingVerifyFailed.text(),
            ));
        }
        let storage = BackupStorageRegistry::for_profile(
            self.store.get_storage_profile(profile)?,
            self.store.get_storage_profile_secrets(profile)?,
        )?;
        let name = file
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| ZqlError::bad_request(BackupRestoreMsg::BackupInvalidFileName.text()))?;
        let (remote, remote_size) = storage.upload_atomic_with_size(&file.path, name).await?;
        let reused = storage.reuses_staging(&file.path, &remote);
        if remote_size != verified.actual_size {
            if !reused {
                let _ = storage.delete(&remote).await;
            }
            return Err(ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                i18n::format_backup_remote_size_mismatch(verified.actual_size, remote_size),
            ));
        }
        let result = self.store.backup_uploaded(history.id, &remote)?;
        if !reused {
            let _ = std::fs::remove_file(&file.path);
        }
        Ok(result)
    }

    /// Explicitly NOT a restore drill — verifies file existence, readability, and tamper/truncation integrity.
    pub async fn verify_history(
        &self,
        history: &BackupHistoryRecord,
        actor: &str,
    ) -> ZqlResult<BackupVerificationResponse> {
        let file = self.materialize(history).await?;
        let (actual_size, actual_checksum, head_bytes, tail_bytes) =
            stream_file_sha256_head_and_tail(&file.path).await?;
        let size_ok = history
            .file_size
            .map(|exp| u64::try_from(exp).is_ok_and(|u| u == actual_size))
            .unwrap_or(true);
        let hash_ok = history
            .checksum_sha256
            .as_deref()
            .map(|exp| exp.eq_ignore_ascii_case(&actual_checksum))
            .unwrap_or(true);

        let tail_hint = Some(detect_backup_tail_hint(
            &file.path,
            &head_bytes,
            &tail_bytes,
        ));

        let valid = size_ok && hash_ok;
        let message = if valid {
            BackupRestoreMsg::BackupVerifyPassed.text().into()
        } else {
            BackupRestoreMsg::BackupVerifyFailed.text().into()
        };

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "BACKUP_VERIFY".into(),
            connection_id: Some(history.connection_id),
            target: Some(format!(
                "connection:{} backup_history:{}",
                history.connection_id, history.id
            )),
            detail: Some(format!("valid={valid}, size={actual_size}")),
            ..Default::default()
        });

        Ok(BackupVerificationResponse {
            history_id: history.id,
            valid,
            expected_size: history.file_size,
            actual_size,
            expected_checksum: history.checksum_sha256.clone(),
            actual_checksum,
            tail_hint,
            message,
        })
    }

    /// Prune old backup history records according to both `keep_count` and `retention_days`,
    /// scanning across all history pages via stable `id` keyset cursors and retaining history rows
    /// whenever local or remote artifact deletion fails with a retryable error.
    pub async fn prune_retention(
        &self,
        task_id: i64,
        keep_count: Option<usize>,
        retention_days: Option<u32>,
    ) -> usize {
        const PRUNE_SCAN_BATCH_SIZE: usize = 200;
        let cutoff = retention_days
            .filter(|&d| d > 0)
            .map(|d| Utc::now() - Duration::days(i64::from(d)));

        let backups_root = std::fs::canonicalize(self.store.home().backups_dir()).ok();
        let mut pruned = 0usize;
        let mut completed_seen = 0usize;
        let mut before_id: Option<i64> = None;

        while let Ok(batch) =
            self.store
                .list_backup_history_before_id(task_id, before_id, PRUNE_SCAN_BATCH_SIZE)
        {
            if batch.is_empty() {
                break;
            }
            before_id = batch.last().map(|r| r.id);

            for old in batch {
                if matches!(
                    old.status.to_ascii_uppercase().as_str(),
                    "RUNNING" | "QUEUED"
                ) {
                    continue;
                }
                // 上传失败时的本地文件会按暂存策略过期，不能占用正常备份名额。
                let recoverable = old.status.eq_ignore_ascii_case("SUCCESS")
                    && !old.cancel_requested
                    && match old.upload_status.as_deref() {
                        Some("UPLOADED") => old.remote_path.is_some(),
                        None => old
                            .file_path
                            .as_deref()
                            .is_some_and(|p| Path::new(p).is_file()),
                        _ => false,
                    };
                if recoverable {
                    completed_seen += 1;
                }
                let exceeds_count =
                    recoverable && keep_count.is_some_and(|keep| completed_seen > keep);
                let exceeds_age = cutoff.is_some_and(|cut| {
                    let ts = old.finished_at.as_deref().unwrap_or(&old.started_at);
                    chrono::DateTime::parse_from_rfc3339(ts)
                        .map(|dt| dt.with_timezone(&Utc) < cut)
                        .unwrap_or(false)
                });
                if !exceeds_count && !exceeds_age {
                    continue;
                }

                let mut cleanup_ok = true;

                // Defense-in-depth (P2-15): only remove local backup/staging files confirmed inside `backups_dir`.
                if let Some(p) = old.file_path.as_deref() {
                    match remove_file_if_within_root(p, backups_root.as_deref()) {
                        LocalRemoveOutcome::Removed | LocalRemoveOutcome::AlreadyMissing => {}
                        LocalRemoveOutcome::OutOfScope => {
                            tracing::warn!(
                                task_id,
                                history_id = old.id,
                                "Retention cleanup refused to delete local backup file outside backups_dir"
                            );
                            cleanup_ok = false;
                        }
                        LocalRemoveOutcome::Failed(err) => {
                            tracing::warn!(
                                task_id,
                                history_id = old.id,
                                error = %err,
                                "Retention cleanup failed to delete local backup file; keeping history for retry"
                            );
                            cleanup_ok = false;
                        }
                    }
                }
                if let Some(sp) = old.staging_file_path.as_deref() {
                    match remove_file_if_within_root(sp, backups_root.as_deref()) {
                        LocalRemoveOutcome::Removed | LocalRemoveOutcome::AlreadyMissing => {}
                        LocalRemoveOutcome::OutOfScope => {
                            tracing::warn!(
                                task_id,
                                history_id = old.id,
                                "Retention cleanup refused to delete local staging file outside backups_dir"
                            );
                            cleanup_ok = false;
                        }
                        LocalRemoveOutcome::Failed(err) => {
                            tracing::warn!(
                                task_id,
                                history_id = old.id,
                                error = %err,
                                "Retention cleanup failed to delete local staging file; keeping history for retry"
                            );
                            cleanup_ok = false;
                        }
                    }
                }
                if let (Some(sp_id), Some(rp)) =
                    (old.storage_profile_id, old.remote_path.as_deref())
                {
                    let storage_res = self
                        .store
                        .get_storage_profile(sp_id)
                        .and_then(|profile| {
                            self.store
                                .get_storage_profile_secrets(sp_id)
                                .map(|secrets| (profile, secrets))
                        })
                        .and_then(|(profile, secrets)| {
                            BackupStorageRegistry::for_profile(profile, secrets)
                        });
                    match storage_res {
                        Ok(storage) => match storage.delete(rp).await {
                            Ok(()) => {}
                            Err(err) if crate::storage::is_storage_not_found(&err) => {
                                tracing::info!(
                                    task_id,
                                    history_id = old.id,
                                    "Remote backup file already missing; pruning history record"
                                );
                            }
                            Err(err) => {
                                tracing::warn!(
                                    task_id,
                                    history_id = old.id,
                                    status = err.status,
                                    code = ?err.code,
                                    "Retention cleanup failed to delete remote backup file (keeping history for retry): {}",
                                    err.message
                                );
                                cleanup_ok = false;
                            }
                        },
                        Err(err) => {
                            tracing::warn!(
                                task_id,
                                history_id = old.id,
                                status = err.status,
                                code = ?err.code,
                                "Retention cleanup could not load remote storage profile (keeping history for retry): {}",
                                err.message
                            );
                            cleanup_ok = false;
                        }
                    }
                }

                if cleanup_ok && self.store.delete_backup_history(task_id, old.id).is_ok() {
                    pruned += 1;
                }
            }
        }
        pruned
    }
}

enum LocalRemoveOutcome {
    Removed,
    AlreadyMissing,
    OutOfScope,
    Failed(String),
}

fn remove_file_if_within_root(raw_path: &str, root_canon: Option<&Path>) -> LocalRemoveOutcome {
    let Some(root) = root_canon else {
        return match std::fs::symlink_metadata(raw_path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                LocalRemoveOutcome::AlreadyMissing
            }
            _ => LocalRemoveOutcome::Failed("backups_dir could not be resolved".into()),
        };
    };
    let canon = match std::fs::canonicalize(raw_path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return LocalRemoveOutcome::AlreadyMissing;
        }
        Err(e) => return LocalRemoveOutcome::Failed(e.to_string()),
    };
    if !canon.starts_with(root) {
        return LocalRemoveOutcome::OutOfScope;
    }
    if !canon.is_file() {
        return LocalRemoveOutcome::Failed("target path is not a regular file".into());
    }
    match std::fs::remove_file(&canon) {
        Ok(()) => LocalRemoveOutcome::Removed,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => LocalRemoveOutcome::AlreadyMissing,
        Err(e) => LocalRemoveOutcome::Failed(e.to_string()),
    }
}

fn legacy_retention_days_path(store: &Store) -> PathBuf {
    store.home().data_dir().join("backup-retention-days.json")
}

fn load_legacy_retention_days_map(path: &Path) -> HashMap<i64, u32> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    serde_json::from_str::<HashMap<String, u32>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(k, v)| {
            let id = k.parse::<i64>().ok()?;
            (v > 0).then_some((id, v))
        })
        .collect()
}

fn remove_legacy_retention_days_entry(path: &Path, task_id: i64) {
    if !path.is_file() {
        return;
    }
    let mut map = load_legacy_retention_days_map(path);
    if map.remove(&task_id).is_none() {
        return;
    }
    let serializable: std::collections::BTreeMap<String, u32> = map
        .into_iter()
        .filter(|&(_, v)| v > 0)
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    if let Ok(payload) = serde_json::to_vec_pretty(&serializable) {
        let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4().simple()));
        if std::fs::write(&tmp, &payload).is_ok() && std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn export_table_rows_to_chunks(
    session: &dyn zql_engine::DbSession,
    chunk_tx: &tokio::sync::mpsc::Sender<String>,
    select_sql: &str,
    qualified: &str,
    sep: &str,
    insert_batch_size: usize,
    stream_batch_rows: usize,
    db_type: DbType,
    dialect_ref: &dyn zql_dialects::DatabaseDialect,
    declared_col_types: &HashMap<String, String>,
    cancel: CancellationToken,
) -> ZqlResult<()> {
    let page_size = stream_batch_rows.max(1);
    if session.supports_streaming_batches() {
        let (batch_tx, batch_rx) = tokio::sync::mpsc::channel::<QueryBatch>(4);
        let table_cancel = cancel.child_token();
        let producer = session.query_batches(
            select_sql,
            &[],
            0,
            page_size,
            3600,
            table_cancel.clone(),
            batch_tx,
        );
        let consumer = async {
            // Own `rx` inside consumer so any early error/cancel drops `rx` immediately,
            // unblocking `producer`'s bounded channel send instead of deadlocking `join!`.
            let mut rx = batch_rx;
            let cons_res: ZqlResult<()> = async {
                let mut col_list: Option<String> = None;
                let mut wrote_any = false;
                while let Some(batch) = rx.recv().await {
                    if cancel.is_cancelled() {
                        return Err(ZqlError::new(
                            409,
                            ErrorCode::SqlCancelled,
                            BackupRestoreMsg::BackupCancelled.text(),
                        ));
                    }
                    if batch.columns.is_empty() || batch.rows.is_empty() {
                        continue;
                    }
                    emit_backup_insert_chunks(
                        chunk_tx,
                        qualified,
                        sep,
                        insert_batch_size,
                        db_type,
                        dialect_ref,
                        declared_col_types,
                        &batch.columns,
                        &batch.rows,
                        &mut col_list,
                    )
                    .await?;
                    wrote_any = true;
                }
                if wrote_any {
                    chunk_tx.send("\n".to_string()).await.map_err(|_| {
                        ZqlError::internal(i18n::format_backup_write_file_failed("writer closed"))
                    })?;
                }
                Ok(())
            }
            .await;
            drop(rx);
            if cons_res.is_err() {
                table_cancel.cancel();
            }
            cons_res
        };

        let (prod_res, cons_res) = tokio::join!(producer, consumer);
        cons_res?;
        prod_res?;
    } else {
        // Non-streaming driver (ClickHouse / JDBC-Agent / Native-Agent): read in bounded pages
        // so logical backups never materialize the entire table in memory.
        let mut col_list: Option<String> = None;
        let mut wrote_any = false;
        let mut offset = 0usize;
        loop {
            if cancel.is_cancelled() {
                return Err(ZqlError::new(
                    409,
                    ErrorCode::SqlCancelled,
                    BackupRestoreMsg::BackupCancelled.text(),
                ));
            }
            let paged_sql = dialect_ref.page_query(select_sql, page_size, offset);
            let mut qr = session
                .execute_query(&paged_sql, &[], page_size, 3600, cancel.clone())
                .await?;
            crate::strip_pagination_helper_column(&mut qr, dialect_ref);
            let page_len = qr.rows.len();
            if page_len == 0 {
                break;
            }
            if !qr.columns.is_empty() {
                let rows = qr.rows.into_vec_rows();
                emit_backup_insert_chunks(
                    chunk_tx,
                    qualified,
                    sep,
                    insert_batch_size,
                    db_type,
                    dialect_ref,
                    declared_col_types,
                    &qr.columns,
                    &rows,
                    &mut col_list,
                )
                .await?;
                wrote_any = true;
            }
            if page_len < page_size {
                break;
            }
            offset = offset.saturating_add(page_len);
        }
        if wrote_any {
            chunk_tx.send("\n".to_string()).await.map_err(|_| {
                ZqlError::internal(i18n::format_backup_write_file_failed("writer closed"))
            })?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn emit_backup_insert_chunks(
    chunk_tx: &tokio::sync::mpsc::Sender<String>,
    qualified: &str,
    sep: &str,
    insert_batch_size: usize,
    db_type: DbType,
    dialect_ref: &dyn zql_dialects::DatabaseDialect,
    declared_col_types: &HashMap<String, String>,
    columns: &[ResultColumn],
    rows: &[Vec<CellValue>],
    col_list: &mut Option<String>,
) -> ZqlResult<()> {
    let cols_str = col_list.get_or_insert_with(|| {
        columns
            .iter()
            .map(|c| dialect_ref.quote_identifier(&c.label))
            .collect::<Vec<_>>()
            .join(", ")
    });
    let mut out_buf = String::with_capacity(64 * 1024);
    for chunk in rows.chunks(insert_batch_size) {
        out_buf.push_str("INSERT INTO ");
        out_buf.push_str(qualified);
        out_buf.push_str(" (");
        out_buf.push_str(cols_str);
        out_buf.push_str(") VALUES ");
        for (r_idx, r) in chunk.iter().enumerate() {
            if r_idx > 0 {
                out_buf.push_str(", ");
            }
            out_buf.push('(');
            for (i, col) in columns.iter().enumerate() {
                if i > 0 {
                    out_buf.push_str(", ");
                }
                let value = r.get(i).ok_or_else(|| {
                    ZqlError::internal(BackupRestoreMsg::BackupRowMissingColumn.text())
                })?;
                let effective_type = col
                    .type_name
                    .as_deref()
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| {
                        declared_col_types
                            .get(&col.label.to_ascii_lowercase())
                            .map(String::as_str)
                    });
                let lit = backup_literal(db_type, effective_type, value, dialect_ref)?;
                out_buf.push_str(&lit);
            }
            out_buf.push(')');
        }
        out_buf.push_str(sep);
        out_buf.push('\n');
        if out_buf.len() >= 128 * 1024 {
            let chunk_text = std::mem::replace(&mut out_buf, String::with_capacity(64 * 1024));
            chunk_tx.send(chunk_text).await.map_err(|_| {
                ZqlError::internal(i18n::format_backup_write_file_failed("writer closed"))
            })?;
        }
    }
    if !out_buf.is_empty() {
        chunk_tx.send(out_buf).await.map_err(|_| {
            ZqlError::internal(i18n::format_backup_write_file_failed("writer closed"))
        })?;
    }
    Ok(())
}

fn build_backup_order_by_clause(
    dialect: &dyn zql_dialects::DatabaseDialect,
    db_type: DbType,
    detail: Option<&ObjectDetail>,
    sqlite_cols: &[zql_core::ColumnInfo],
) -> Vec<String> {
    if let Some(d) = detail {
        if !d.primary_keys.is_empty() {
            return d
                .primary_keys
                .iter()
                .map(|c| dialect.quote_identifier(c))
                .collect();
        }
        let pk_from_cols: Vec<String> = d
            .columns
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| dialect.quote_identifier(&c.name))
            .collect();
        if !pk_from_cols.is_empty() {
            return pk_from_cols;
        }
        let non_lob: Vec<String> = d
            .columns
            .iter()
            .filter(|c| {
                !crate::diff::is_binary_or_lob(&c.type_name)
                    && !zql_engine::data_edit::is_generated_column(c)
            })
            .map(|c| dialect.quote_identifier(&c.name))
            .collect();
        if !non_lob.is_empty() {
            return non_lob;
        }
    }
    if db_type == DbType::Sqlite && !sqlite_cols.is_empty() {
        let pks: Vec<String> = sqlite_cols
            .iter()
            .filter(|c| c.primary_key)
            .map(|c| dialect.quote_identifier(&c.name))
            .collect();
        if !pks.is_empty() {
            return pks;
        }
    }
    Vec::new()
}

fn is_binary_column_type(type_name: &str) -> bool {
    let upper = type_name.trim().to_ascii_uppercase();
    let base = upper.split(['(', ' ']).next().unwrap_or("");
    matches!(
        base,
        "BLOB"
            | "TINYBLOB"
            | "MEDIUMBLOB"
            | "LONGBLOB"
            | "BINARY"
            | "VARBINARY"
            | "BYTEA"
            | "RAW"
            | "IMAGE"
    ) || upper.starts_with("BINARY LARGE OBJECT")
        || upper.starts_with("BINARY VARYING")
        || upper.starts_with("LONG RAW")
}

fn is_temporal_column_type(type_name: &str) -> bool {
    let upper = type_name.trim().to_ascii_uppercase();
    let base = upper.split(['(', ' ']).next().unwrap_or("");
    matches!(
        base,
        "DATE" | "TIME" | "DATETIME" | "DATETIME2" | "SMALLDATETIME" | "TIMESTAMP" | "TIMESTAMPTZ"
    ) || upper.starts_with("TIMESTAMP")
        || upper.starts_with("DATETIME")
}

fn decode_driver_binary_value(raw: &str) -> Option<Vec<u8>> {
    if let Some(b64) = raw.strip_prefix("base64:") {
        return base64::engine::general_purpose::STANDARD.decode(b64).ok();
    }
    let hex = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .or_else(|| raw.strip_prefix("\\x"))
        .or_else(|| raw.strip_prefix("\\X"))?;
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for chunk in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(chunk).ok()?;
        out.push(u8::from_str_radix(s, 16).ok()?);
    }
    Some(out)
}

fn backup_literal(
    db_type: DbType,
    type_name: Option<&str>,
    value: &CellValue,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> ZqlResult<String> {
    match (db_type, value) {
        (_, CellValue::Null) => Ok("NULL".into()),
        (DbType::Sqlite, CellValue::String(s)) => {
            if let Some(text) = s.strip_prefix('T') {
                if text.contains('\0') {
                    let hex: String = text.as_bytes().iter().map(|b| format!("{b:02X}")).collect();
                    return Ok(format!("CAST(X'{hex}' AS TEXT)"));
                }
                return Ok(dialect.script_literal(&CellValue::String(text.into())));
            }
            let hex = s
                .strip_prefix('B')
                .filter(|h| h.len().is_multiple_of(2) && h.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(|| {
                    ZqlError::bad_request(BackupRestoreMsg::BackupBinaryLiteralFailed.text())
                })?;
            Ok(format!("X'{hex}'"))
        }
        (_, CellValue::String(s)) if type_name.is_some_and(is_binary_column_type) => {
            let bytes = decode_driver_binary_value(s).ok_or_else(|| {
                ZqlError::bad_request(BackupRestoreMsg::BackupBinaryLiteralFailed.text())
            })?;
            Ok(crate::format_script_binary_literal(
                dialect, db_type, &bytes,
            ))
        }
        (_, _) if type_name.is_some_and(is_binary_column_type) => Err(ZqlError::bad_request(
            BackupRestoreMsg::BackupBinaryLiteralFailed.text(),
        )),
        (_, CellValue::String(s)) if type_name.is_some_and(is_temporal_column_type) => {
            Ok(dialect.script_temporal_literal(s))
        }
        _ => Ok(dialect.script_literal(value)),
    }
}

fn pg_dump_has_explicit_format(args: &[String]) -> bool {
    args.iter()
        .any(|a| a == "-F" || a == "--format" || a.starts_with("-F") || a.starts_with("--format="))
}

fn backup_file_extension(method: &str, extra_args: Option<&str>) -> &'static str {
    match method.to_ascii_uppercase().as_str() {
        "PG_DUMP" => {
            let tokens: Vec<String> = extra_args
                .unwrap_or("")
                .split_whitespace()
                .map(|s| s.to_ascii_lowercase())
                .collect();
            let is_plain = tokens.iter().enumerate().any(|(i, t)| {
                t == "-fp"
                    || t == "--format=plain"
                    || t == "--format=p"
                    || ((t == "-f" || t == "--format")
                        && tokens.get(i + 1).is_some_and(|v| v == "p" || v == "plain"))
            });
            let is_tar = tokens.iter().enumerate().any(|(i, t)| {
                t == "-ft"
                    || t == "--format=tar"
                    || t == "--format=t"
                    || ((t == "-f" || t == "--format")
                        && tokens.get(i + 1).is_some_and(|v| v == "t" || v == "tar"))
            });
            if is_plain {
                "sql"
            } else if is_tar {
                "tar"
            } else {
                "dump"
            }
        }
        "ORACLE_EXP" => "dmp",
        _ => "sql",
    }
}

fn detect_backup_tail_hint(path: &Path, head: &[u8], tail: &[u8]) -> String {
    if head.starts_with(b"PGDMP") {
        return BackupRestoreMsg::TailHintPgCustom.text().into();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let head_str = String::from_utf8_lossy(head);
    if ext == "dmp" || head_str.contains("EXPORT:") {
        return BackupRestoreMsg::TailHintOracleDmp.text().into();
    }
    if ext == "dump" {
        return BackupRestoreMsg::TailHintNativeDump.text().into();
    }
    let tail_str = String::from_utf8_lossy(tail);
    if tail_str.contains("-- End of ZQL Logical Backup") {
        BackupRestoreMsg::TailHintLogicalEnd.text().into()
    } else if tail_str.contains("Dump completed")
        || tail_str.contains("PostgreSQL database dump complete")
    {
        BackupRestoreMsg::TailHintNativeSqlEnd.text().into()
    } else {
        BackupRestoreMsg::TailHintNoMarker.text().into()
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    if cleaned.is_empty() {
        "task".into()
    } else {
        cleaned
    }
}

/// Stream a potentially multi-GB backup file in 64 KiB chunks to compute byte length, SHA-256,
/// the first 64 bytes (binary magic header), and the last 512 bytes (SQL tail marker) without loading the full file into RAM.
async fn stream_file_sha256_head_and_tail(
    path: &Path,
) -> ZqlResult<(u64, String, Vec<u8>, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| ZqlError::bad_request(i18n::format_backup_file_open_failed(e)))?;
    let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut total_size = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let mut head: Vec<u8> = Vec::with_capacity(64);
    let mut tail: Vec<u8> = Vec::with_capacity(512);
    loop {
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| ZqlError::bad_request(i18n::format_backup_file_read_failed(e)))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total_size += n as u64;
        if head.len() < 64 {
            let take = (64 - head.len()).min(n);
            head.extend_from_slice(&buf[..take]);
        }
        if n >= 512 {
            tail.clear();
            tail.extend_from_slice(&buf[n - 512..n]);
        } else {
            let excess = (tail.len() + n).saturating_sub(512);
            if excess > 0 {
                tail.drain(..excess);
            }
            tail.extend_from_slice(&buf[..n]);
        }
    }
    Ok((total_size, format!("{:x}", hasher.finalize()), head, tail))
}

/// Extract PostgreSQL `nextval('...seq'::regclass)` sequence references from table DDL
/// and synthesize idempotent `CREATE SEQUENCE IF NOT EXISTS` statements so restores into
/// clean databases never fail with `42P01`.
pub(crate) fn pg_sequence_create_statements(ddl: &str) -> Vec<String> {
    let mut seqs: Vec<String> = Vec::new();
    let lower = ddl.to_ascii_lowercase();
    let mut search_from = 0usize;

    while let Some(rel_pos) = lower[search_from..].find("nextval(") {
        let start = search_from + rel_pos + "nextval(".len();
        let after = ddl[start..].trim_start();
        if let Some(after_quote) = after.strip_prefix('\'') {
            let mut seq_raw = String::new();
            let mut chars = after_quote.chars().peekable();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '\'' {
                    if chars.peek() == Some(&'\'') {
                        chars.next();
                        seq_raw.push('\'');
                    } else {
                        closed = true;
                        break;
                    }
                } else {
                    seq_raw.push(c);
                }
            }
            if closed {
                let seq_trimmed = seq_raw.trim();
                if !seq_trimmed.is_empty() {
                    let formatted = format_pg_sequence_identifier(seq_trimmed);
                    let stmt = format!("CREATE SEQUENCE IF NOT EXISTS {formatted}");
                    if !seqs.contains(&stmt) {
                        seqs.push(stmt);
                    }
                }
            }
        }
        search_from = start;
    }
    seqs
}

fn format_pg_sequence_identifier(raw: &str) -> String {
    // Split optional schema.seq while respecting quoted identifiers like `"my.schema"."my_seq"`
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                chars.next();
                cur.push('"');
            } else {
                in_quotes = !in_quotes;
            }
        } else if c == '.' && !in_quotes {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    parts
        .into_iter()
        .map(|p| format!("\"{}\"", p.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pg_nextval_sequences_for_clean_restore() {
        let ddl = r#"CREATE TABLE "public"."orders" (
    "id" integer NOT NULL DEFAULT nextval('orders_id_seq'::regclass),
    "code" bigint NOT NULL DEFAULT nextval('"analytics"."order_code_seq"'::regclass),
    "dup" integer DEFAULT nextval('orders_id_seq'::regclass)
);"#;
        let stmts = pg_sequence_create_statements(ddl);
        assert_eq!(
            stmts,
            vec![
                "CREATE SEQUENCE IF NOT EXISTS \"orders_id_seq\"",
                "CREATE SEQUENCE IF NOT EXISTS \"analytics\".\"order_code_seq\"",
            ]
        );
    }

    #[test]
    fn backup_literal_handles_all_dialect_binaries_mysql_backslashes_and_oracle_temporals() {
        let reg = DialectRegistry::default();

        // MySQL: binary column + backslash escape safety (R-14)
        let mysql = reg.dialect_for(DbType::MySql, "");
        assert_eq!(
            backup_literal(
                DbType::MySql,
                Some("VARBINARY(16)"),
                &CellValue::String("0xDEADBEEF".into()),
                mysql.as_ref(),
            )
            .unwrap(),
            "X'DEADBEEF'"
        );
        let mysql_bs = backup_literal(
            DbType::MySql,
            Some("VARCHAR(64)"),
            &CellValue::String(r"C:\path\to\file".into()),
            mysql.as_ref(),
        )
        .unwrap();
        assert!(
            mysql_bs.starts_with("_utf8mb4 X'"),
            "MySQL backslash literal must be NO_BACKSLASH_ESCAPES-safe, got: {mysql_bs}"
        );

        // PostgreSQL BYTEA
        let pg = reg.dialect_for(DbType::PostgreSql, "");
        assert_eq!(
            backup_literal(
                DbType::PostgreSql,
                Some("bytea"),
                &CellValue::String("\\x0102ff".into()),
                pg.as_ref(),
            )
            .unwrap(),
            "E'\\\\x0102FF'::bytea"
        );

        // SQL Server VARBINARY
        let mssql = reg.dialect_for(DbType::SqlServer, "");
        assert_eq!(
            backup_literal(
                DbType::SqlServer,
                Some("VARBINARY"),
                &CellValue::String("0xCAFE".into()),
                mssql.as_ref(),
            )
            .unwrap(),
            "0xCAFE"
        );

        // Oracle RAW/BLOB (<= 2000B & > 2000B chunked) and DATE/TIMESTAMP/TIMESTAMPTZ
        let oracle = reg.dialect_for(DbType::Oracle, "");
        assert_eq!(
            backup_literal(
                DbType::Oracle,
                Some("BLOB"),
                &CellValue::String("0x0102".into()),
                oracle.as_ref(),
            )
            .unwrap(),
            "HEXTORAW('0102')"
        );
        let big_hex = format!("0x{}", "AA".repeat(2_500));
        let big_lit = backup_literal(
            DbType::Oracle,
            Some("BLOB"),
            &CellValue::from(big_hex),
            oracle.as_ref(),
        )
        .unwrap();
        assert!(
            big_lit.contains(" || "),
            "Oracle >2000B blob must chunk with ||"
        );
        assert_eq!(
            backup_literal(
                DbType::Oracle,
                Some("DATE"),
                &CellValue::String("2026-04-19".into()),
                oracle.as_ref(),
            )
            .unwrap(),
            "TO_DATE('2026-04-19', 'YYYY-MM-DD')"
        );
        let ts_lit = backup_literal(
            DbType::Oracle,
            Some("TIMESTAMP"),
            &CellValue::String("2026-04-19 12:34:56.789".into()),
            oracle.as_ref(),
        )
        .unwrap();
        assert!(ts_lit.starts_with("TO_TIMESTAMP("), "got: {ts_lit}");

        // ClickHouse binary
        let ch = reg.dialect_for(DbType::ClickHouse, "");
        assert_eq!(
            backup_literal(
                DbType::ClickHouse,
                Some("BINARY"),
                &CellValue::String("0xBEEF".into()),
                ch.as_ref(),
            )
            .unwrap(),
            "unhex('BEEF')"
        );
    }

    #[test]
    fn remove_file_if_within_root_blocks_out_of_scope_files() {
        let root_dir = tempfile::tempdir().unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let inside_file = root_dir.path().join("inside.sql");
        let outside_file = outside_dir.path().join("outside.sql");
        std::fs::write(&inside_file, b"ok").unwrap();
        std::fs::write(&outside_file, b"keep").unwrap();

        let root_canon = std::fs::canonicalize(root_dir.path()).unwrap();
        assert!(matches!(
            remove_file_if_within_root(outside_file.to_str().unwrap(), Some(&root_canon)),
            LocalRemoveOutcome::OutOfScope
        ));
        assert!(
            outside_file.exists(),
            "P2-15: must never delete file outside backups_dir"
        );

        assert!(matches!(
            remove_file_if_within_root(inside_file.to_str().unwrap(), Some(&root_canon)),
            LocalRemoveOutcome::Removed
        ));
        assert!(
            !inside_file.exists(),
            "file inside backups_dir should be removed"
        );

        assert!(matches!(
            remove_file_if_within_root(inside_file.to_str().unwrap(), Some(&root_canon)),
            LocalRemoveOutcome::AlreadyMissing
        ));
    }

    struct MockBackupSession {
        streaming: bool,
        total_rows: usize,
        executed_sqls: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl zql_engine::DbSession for MockBackupSession {
        async fn ping(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn server_info(&self) -> ZqlResult<zql_engine::DatabaseServerInfo> {
            Ok(zql_engine::DatabaseServerInfo {
                db_type: DbType::ClickHouse,
                product_name: "Mock".into(),
                product_version: "1.0".into(),
                driver_name: "mock".into(),
                current_namespace: None,
                current_user: None,
            })
        }
        fn supports_streaming_batches(&self) -> bool {
            self.streaming
        }
        async fn query_batches(
            &self,
            _sql: &str,
            _params: &[CellValue],
            _max_rows: usize,
            batch_size: usize,
            _timeout_secs: u64,
            cancel: CancellationToken,
            tx: tokio::sync::mpsc::Sender<QueryBatch>,
        ) -> ZqlResult<zql_engine::QueryBatchSummary> {
            assert!(
                self.streaming,
                "non-streaming backup must paginate via execute_query instead of unbounded query_batches"
            );
            let cols = Arc::new(vec![ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INTEGER".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }]);
            let mut sent = 0usize;
            while sent < self.total_rows {
                if cancel.is_cancelled() {
                    break;
                }
                let end = (sent + batch_size.max(1)).min(self.total_rows);
                let rows: Vec<Vec<CellValue>> = (sent..end)
                    .map(|i| vec![CellValue::Int((i + 1) as i64)])
                    .collect();
                if tx
                    .send(QueryBatch {
                        columns: cols.clone(),
                        rows,
                        binary_cells: None,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
                sent = end;
            }
            Ok(zql_engine::QueryBatchSummary {
                columns: (*cols).clone(),
                total_rows: sent as u64,
                has_more: false,
                warnings: vec![],
            })
        }
        async fn execute_query(
            &self,
            sql: &str,
            _params: &[CellValue],
            max_rows: usize,
            _timeout_secs: u64,
            _cancel: CancellationToken,
        ) -> ZqlResult<zql_engine::RawQueryResult> {
            self.executed_sqls.lock().unwrap().push(sql.to_string());
            let offset = sql
                .rsplit("OFFSET ")
                .next()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let limit = max_rows.max(1);
            let cols = vec![ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INTEGER".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }];
            let start = offset.min(self.total_rows);
            let end = (start + limit).min(self.total_rows);
            let mut rows = zql_core::CellRows::with_capacity(end - start, 1);
            for i in start..end {
                rows.push_row([CellValue::Int((i + 1) as i64)]);
            }
            Ok(zql_engine::RawQueryResult {
                columns: cols,
                rows,
                affected_rows: 0,
                has_more: end < self.total_rows,
                warnings: vec![],
                extra_result_sets: vec![],
                binary_cells: None,
            })
        }
        async fn execute_update(
            &self,
            _sql: &str,
            _params: &[CellValue],
            _timeout_secs: u64,
            _cancel: CancellationToken,
        ) -> ZqlResult<i64> {
            Ok(0)
        }
        async fn begin_transaction(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn commit_transaction(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn rollback_transaction(&self) -> ZqlResult<()> {
            Ok(())
        }
        async fn current_namespace(&self) -> ZqlResult<Option<String>> {
            Ok(None)
        }
        async fn activate_namespace(&self, _namespace: &str) -> ZqlResult<()> {
            Ok(())
        }
        async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
            Ok(vec![])
        }
        async fn list_objects(
            &self,
            _namespace: Option<&str>,
        ) -> ZqlResult<Vec<zql_engine::RawObjectSummary>> {
            Ok(vec![])
        }
        async fn inspect_columns(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::ColumnInfo>> {
            Ok(vec![])
        }
        async fn inspect_indexes(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::IndexInfo>> {
            Ok(vec![])
        }
        async fn inspect_foreign_keys(
            &self,
            _namespace: Option<&str>,
            _table: &str,
        ) -> ZqlResult<Vec<zql_core::ForeignKeyInfo>> {
            Ok(vec![])
        }
        async fn inspect_ddl(
            &self,
            _namespace: Option<&str>,
            _object_name: &str,
        ) -> ZqlResult<Option<String>> {
            Ok(None)
        }
    }

    #[tokio::test]
    async fn backup_non_streaming_driver_paginates_and_streaming_consumer_error_does_not_deadlock()
    {
        let reg = DialectRegistry::default();
        let ch = reg.dialect_for(DbType::ClickHouse, "");

        // #30: Non-streaming driver must paginate in bounded pages rather than calling query_batches
        let non_stream = MockBackupSession {
            streaming: false,
            total_rows: 7,
            executed_sqls: std::sync::Mutex::new(Vec::new()),
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(32);
        export_table_rows_to_chunks(
            &non_stream,
            &tx,
            "SELECT * FROM `items` ORDER BY `id`",
            "`items`",
            ";",
            2,
            3,
            DbType::ClickHouse,
            ch.as_ref(),
            &HashMap::new(),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        drop(tx);
        let mut combined = String::new();
        while let Some(chunk) = rx.recv().await {
            combined.push_str(&chunk);
        }
        let queries = non_stream.executed_sqls.lock().unwrap().clone();
        assert_eq!(
            queries.len(),
            3,
            "7 rows at page_size=3 needs 3 pages: {queries:?}"
        );
        assert!(queries[0].contains("LIMIT 3 OFFSET 0"));
        assert!(queries[1].contains("LIMIT 3 OFFSET 3"));
        assert!(queries[2].contains("LIMIT 3 OFFSET 6"));
        for i in 1..=7 {
            assert!(
                combined.contains(&format!("({i})")),
                "missing row {i}: {combined}"
            );
        }

        // #16: When writer channel closes mid-stream (e.g. disk full), consumer drops `batch_rx`
        // and exits promptly instead of deadlocking the producer on bounded channel(4).
        let stream_sess = MockBackupSession {
            streaming: true,
            total_rows: 500,
            executed_sqls: std::sync::Mutex::new(Vec::new()),
        };
        let (closed_tx, closed_rx) = tokio::sync::mpsc::channel::<String>(1);
        drop(closed_rx);
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            export_table_rows_to_chunks(
                &stream_sess,
                &closed_tx,
                "SELECT * FROM `items`",
                "`items`",
                ";",
                1,
                5,
                DbType::ClickHouse,
                ch.as_ref(),
                &HashMap::new(),
                CancellationToken::new(),
            ),
        )
        .await
        .expect("backup consumer failure must not deadlock producer");
        assert!(res.is_err());
    }
}
