//! `LocalWorkbenchClient` 对 `OpsApi` 的实现（备份/恢复/存储/定时导出/对比/快照/检索/传输/迁移/会话）。

use crate::client::LocalWorkbenchClient;
use crate::i18n::LocalClientMsg;
use crate::runtime::{run_blocking_on_handle, run_on_handle, run_on_handle_detached};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt as _;
use zql_client::{
    ClientFuture, DownloadedFile, FileSource, OpsApi, RestorePreflightRequest,
    SnapshotCaptureOutcome, SnapshotTargetSaveRequest,
};
use zql_core::{
    ActiveOperationsSnapshot, BackupHistoryRecord, BackupTask, BackupTaskRequest,
    BackupVerificationResponse, CronPreviewResponse, DataDiffRequest, DataDiffResponse,
    DataSearchRequest, DataSearchResponse, DataTransferPreparedTask, DataTransferRequest,
    DataTransferResult, DirectMigrationRequest, ExportArtifactRequest, ImportArtifactRequest,
    MigrationArtifactRecord, MigrationAssessRequest, MigrationAssessment, MigrationDialectSupport,
    MigrationItemRecord, MigrationJobRecord, MigrationRunSummary, MigrationVerificationReport,
    NativeToolsResponse, OperationKind, RestoreJobRecord, RestoreNativeOptions,
    RestorePreflightResponse, RestoreStartRequest, RestoreUploadRecord,
    ScheduledQueryCreateRequest, ScheduledQueryRecord, ScheduledQueryRunRecord, SchemaDiffOptions,
    SchemaDiffRequest, SchemaDiffResponse, SchemaDriftResponse, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SessionOverview, StorageProfileRecord, StorageProfileRequest,
    VerificationLevel, ZqlError, ZqlResult,
};
use zql_ops::{
    BackupStorageRegistry, build_storage_draft_record, resolve_storage_draft_test_secrets,
};
use zql_store::NewAuditEvent;

impl OpsApi for LocalWorkbenchClient {
    fn active_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ActiveOperationsSnapshot>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.ops.coordinator.snapshot(conn_id).await)
        })
    }

    fn cancel_operation(&self, op_id: String) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let trimmed = op_id.trim();
            let Some(op) = services.ops.coordinator.get_active_operation(trimmed) else {
                return Ok(false);
            };
            let cancelled = match op.kind {
                OperationKind::Restore => {
                    if let Some(job_id) = trimmed
                        .strip_prefix("restore:")
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        let _ = services.ops.restore.cancel_restore_job(job_id).await?;
                        true
                    } else {
                        services.ops.coordinator.cancel(trimmed).await
                    }
                }
                OperationKind::Migration => {
                    if let Some(job_id) = trimmed
                        .strip_prefix("migration-job-")
                        .or_else(|| trimmed.strip_prefix("migration-export-"))
                        .or_else(|| trimmed.strip_prefix("migration-import-"))
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        services.ops.migration.cancel_job(job_id).await
                            || services.ops.coordinator.cancel(trimmed).await
                    } else {
                        services.ops.coordinator.cancel(trimmed).await
                    }
                }
                OperationKind::Backup => {
                    if let Some(task_id) = trimmed
                        .strip_prefix("backup:")
                        .and_then(|rest| rest.split(':').next())
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        let _ = services.store.request_backup_task_cancel(task_id);
                    }
                    services.ops.coordinator.cancel(trimmed).await
                }
                OperationKind::SqlFile | OperationKind::CommandWindow => {
                    if let Some(exec_id) = trimmed
                        .strip_prefix("sqlfile:")
                        .or_else(|| trimmed.strip_prefix("script:"))
                        .or_else(|| trimmed.strip_prefix("cmd:"))
                        .and_then(|s| s.parse::<i64>().ok())
                    {
                        let _ = services.store.request_sql_file_cancel(exec_id);
                    }
                    if let Some(routine_exec_id) = trimmed.strip_prefix("routine:") {
                        let _ = services.engine.executions.cancel(routine_exec_id).await;
                    }
                    services.ops.coordinator.cancel(trimmed).await
                }
                _ => services.ops.coordinator.cancel(trimmed).await,
            };
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "OPERATION_CANCEL".into(),
                connection_id: op.connection_id,
                target: Some(format!("operation:{trimmed}")),
                detail: Some(format!("kind={:?}, cancelled={cancelled}", op.kind)),
                ..Default::default()
            });
            Ok(cancelled)
        })
    }

    fn native_tools(&self) -> ClientFuture<'_, ZqlResult<NativeToolsResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.ops.native_tools.detect_all().await)
        })
    }

    fn preview_cron(
        &self,
        expr: String,
        zone: Option<String>,
        count: usize,
    ) -> ClientFuture<'_, ZqlResult<CronPreviewResponse>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services
                .ops
                .backup
                .preview_cron(&expr, zone.as_deref(), count.clamp(1, 20))
        })
    }

    // ── Storage Profiles ─────────────────────────────────────────────────────

    fn list_storage_profiles(&self) -> ClientFuture<'_, ZqlResult<Vec<StorageProfileRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.list_storage_profiles()
        })
    }

    fn get_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.get_storage_profile(id)
        })
    }

    fn create_storage_profile(
        &self,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let rec = services.store.create_storage_profile(&req)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "STORAGE_PROFILE_CREATE".into(),
                target: Some(format!("storage:{}", rec.id)),
                detail: Some(format!("name={}, type={}", rec.name, rec.storage_type)),
                ..Default::default()
            });
            Ok(rec)
        })
    }

    fn update_storage_profile(
        &self,
        id: i64,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let rec = services.store.update_storage_profile(id, &req)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "STORAGE_PROFILE_UPDATE".into(),
                target: Some(format!("storage:{id}")),
                detail: Some(format!("name={}, type={}", rec.name, rec.storage_type)),
                ..Default::default()
            });
            Ok(rec)
        })
    }

    fn delete_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.delete_storage_profile(id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "STORAGE_PROFILE_DELETE".into(),
                target: Some(format!("storage:{id}")),
                ..Default::default()
            });
            Ok(())
        })
    }

    fn test_storage_profile_draft(
        &self,
        req: StorageProfileRequest,
        profile_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let secrets = if let Some(pid) = profile_id {
                let saved = services.store.get_storage_profile(pid)?;
                let stored = services.store.get_storage_profile_secrets(pid)?;
                resolve_storage_draft_test_secrets(Some((&saved, &stored)), &req)?
            } else {
                resolve_storage_draft_test_secrets(None, &req)?
            };
            let record = build_storage_draft_record(profile_id, &req, &secrets);
            let adapter = BackupStorageRegistry::for_profile(record, secrets)?;
            adapter.test_connection().await
        })
    }

    fn test_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let profile = services.store.get_storage_profile(id)?;
            let secrets = services.store.get_storage_profile_secrets(id)?;
            let adapter = BackupStorageRegistry::for_profile(profile, secrets)?;
            match adapter.test_connection().await {
                Ok(msg) => {
                    let _ = services
                        .store
                        .record_storage_profile_test(id, "SUCCESS", Some(&msg));
                    let _ = services.store.append_audit_log(&NewAuditEvent {
                        actor,
                        action: "STORAGE_PROFILE_TEST".into(),
                        target: Some(format!("storage:{id}")),
                        detail: Some("status=SUCCESS".into()),
                        ..Default::default()
                    });
                    Ok(msg)
                }
                Err(err) => {
                    let _ = services
                        .store
                        .record_storage_profile_test(id, "FAILED", Some(&err.message));
                    Err(err)
                }
            }
        })
    }

    // ── Backup Tasks & History ───────────────────────────────────────────────

    fn list_backup_tasks(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupTask>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.backup.list_tasks(conn_id)
        })
    }

    fn create_backup_task(&self, req: BackupTaskRequest) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let mut saved = services.ops.backup.create_task(&req, &actor)?;
            if let Some(days) = req.retention_days {
                saved = services
                    .ops
                    .backup
                    .set_task_retention_days(saved.id, Some(days))?;
            }
            Ok(saved)
        })
    }

    fn update_backup_task(
        &self,
        id: i64,
        req: BackupTaskRequest,
    ) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let saved = services.ops.backup.save_task(Some(id), &req, &actor)?;
            services
                .ops
                .backup
                .set_task_retention_days(saved.id, req.retention_days)
        })
    }

    fn delete_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.backup.delete_task(id, &actor)
        })
    }

    fn toggle_backup_task(&self, id: i64, enabled: bool) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.store.set_backup_enabled(id, enabled)
        })
    }

    fn run_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services.ops.backup.run_task(id, &actor).await
        })
    }

    fn list_backup_history(
        &self,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupHistoryRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.backup.list_history(task_id, limit)
        })
    }

    fn delete_backup_history(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.delete_backup_history(history_id)?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "BACKUP_HISTORY_DELETE".into(),
                target: Some(format!("backup_history:{history_id}")),
                ..Default::default()
            });
            Ok(())
        })
    }

    fn verify_backup(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupVerificationResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let hist = services.store.get_backup_history(history_id)?;
            services.ops.backup.verify_history(&hist, &actor).await
        })
    }

    fn cancel_backup_task(&self, task_id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let _ = services.store.request_backup_task_cancel(task_id);
            let exact = format!("backup:{task_id}");
            let prefix = format!("backup:{task_id}:");
            let mut cancelled = services.ops.coordinator.cancel(&exact).await;
            let snap = services.ops.coordinator.snapshot(None).await;
            for item in snap.items {
                if item.kind == OperationKind::Backup
                    && (item.id == exact || item.id.starts_with(&prefix))
                    && services.ops.coordinator.cancel(&item.id).await
                {
                    cancelled = true;
                }
            }
            if let Ok(history) = services.ops.backup.list_history(Some(task_id), 20) {
                for rec in history {
                    if matches!(
                        rec.status.to_ascii_uppercase().as_str(),
                        "RUNNING" | "QUEUED"
                    ) && services.ops.backup.cancel_run(&rec).await
                    {
                        cancelled = true;
                    }
                }
            }
            Ok(cancelled)
        })
    }

    fn retry_backup_upload(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let hist = services.store.get_backup_history(history_id)?;
            services.ops.backup.retry_upload(&hist, &actor).await
        })
    }

    fn download_backup(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let hist = services.store.get_backup_history(history_id)?;
            let file = services.ops.backup.materialize(&hist).await?;
            let file_name = file
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("backup.sql")
                .to_string();
            let bytes = tokio::fs::read(&file.path).await.map_err(|_| {
                ZqlError::not_found(
                    zql_core::ErrorCode::NotFound,
                    LocalClientMsg::BackupHistoryMissingFile.text(),
                )
            })?;
            Ok(DownloadedFile {
                file_name,
                content_type: "application/octet-stream".to_string(),
                bytes,
            })
        })
    }

    fn prune_backup_task(&self, task_id: i64) -> ClientFuture<'_, ZqlResult<usize>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let task = services.store.get_backup_task(task_id)?;
            let pruned = services.ops.backup.prune_task_retention(task_id).await?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "BACKUP_PRUNE".into(),
                connection_id: Some(task.connection_id),
                target: Some(format!("backup:{task_id}")),
                detail: Some(format!("pruned={pruned}")),
                ..Default::default()
            });
            Ok(pruned)
        })
    }

    // ── Restore ──────────────────────────────────────────────────────────────

    fn upload_restore_file(
        &self,
        file: FileSource,
        source_db_type: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RestoreUploadRecord>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let (name, bytes) = match file {
                FileSource::LocalPath(p) => {
                    let fname = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("restore.sql")
                        .to_string();
                    let data = tokio::fs::read(&p).await.map_err(|e| {
                        ZqlError::internal(format!("Failed to read restore file: {e}"))
                    })?;
                    (fname, data)
                }
                FileSource::Bytes { file_name, bytes } => (file_name, bytes),
            };
            services
                .ops
                .restore
                .register_upload(&name, &bytes, source_db_type.as_deref(), None)
        })
    }

    fn preflight_restore(
        &self,
        req: RestorePreflightRequest,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let source_path: PathBuf = match req.source_kind.trim().to_ascii_uppercase().as_str() {
                "UPLOAD" => {
                    let up = services.store.get_restore_upload(req.source_id)?;
                    PathBuf::from(up.file_path)
                }
                "BACKUP_HISTORY" => {
                    let hist = services.store.get_backup_history(req.source_id)?;
                    services.ops.restore.materialize_history_cached(&hist).await?
                }
                _ => {
                    return Err(ZqlError::bad_request(
                        LocalClientMsg::RestoreUnsupportedSourceKind.text(),
                    ));
                }
            };
            if !source_path.is_file() {
                return Err(ZqlError::not_found(
                    zql_core::ErrorCode::NotFound,
                    LocalClientMsg::RestoreSourceNotFound.text(),
                ));
            }
            services
                .ops
                .restore
                .preflight_inspect(
                    &source_path,
                    req.target_connection_id,
                    req.source_db_type.as_deref(),
                    req.file_format.as_deref(),
                    req.namespace_mapping.as_deref(),
                    req.conflict_mode,
                )
                .await
        })
    }

    fn preflight_restore_with_options(
        &self,
        mut req: RestorePreflightRequest,
        native_options: Option<RestoreNativeOptions>,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        if req.file_format.is_none()
            && let Some(fmt) = native_options
                .as_ref()
                .and_then(|n| n.file_format.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            req.file_format = Some(fmt.to_string());
        }
        self.preflight_restore(req)
    }

    fn start_restore(
        &self,
        req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        self.start_restore_with_mode(req, native_options, unscoped_confirmed, false)
    }

    fn start_restore_with_mode(
        &self,
        mut req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
        submit_background: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        let native = native_options.unwrap_or_default();
        if submit_background {
            run_on_handle_detached(self.handle.clone(), async move {
                services
                    .ops
                    .restore
                    .submit_with_options(&req, unscoped_confirmed, native)
                    .await
            })
        } else {
            run_on_handle(self.handle.clone(), async move {
                services
                    .ops
                    .restore
                    .execute_restore_with_options(&req, unscoped_confirmed, &native)
                    .await
            })
        }
    }

    fn list_restore_jobs(&self, limit: usize) -> ClientFuture<'_, ZqlResult<Vec<RestoreJobRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || services.list_restore_jobs(limit))
    }

    fn get_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || services.store.get_restore_job(id))
    }

    fn cancel_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.ops.restore.cancel_restore_job(id).await
        })
    }

    // ── Scheduled Queries ────────────────────────────────────────────────────

    fn list_scheduled_queries(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.list_scheduled_queries(conn_id)
        })
    }

    fn create_scheduled_query(
        &self,
        mut req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.scheduled_query.create(&req)
        })
    }

    fn update_scheduled_query(
        &self,
        id: i64,
        mut req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.scheduled_query.save(Some(id), &req)
        })
    }

    fn delete_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.delete_scheduled_query(id, &actor)
        })
    }

    fn toggle_scheduled_query(
        &self,
        id: i64,
        enabled: bool,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            let existing = services.store.get_scheduled_query(id)?;
            if enabled {
                let req = ScheduledQueryCreateRequest {
                    connection_id: existing.connection_id,
                    name: existing.name.clone(),
                    sql_text: existing.sql_text.clone(),
                    export_format: existing
                        .export_format
                        .parse()
                        .unwrap_or(zql_core::ExportFormat::Csv),
                    cron: existing.cron.clone(),
                    schedule_zone: Some(existing.schedule_zone.clone()),
                    enabled: true,
                    production_confirmation,
                    actor: Some(actor),
                };
                services.ops.scheduled_query.save(Some(id), &req)
            } else {
                services.store.set_scheduled_query_enabled(id, false)
            }
        })
    }

    fn run_scheduled_query(
        &self,
        id: i64,
        _production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRunRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let task = services.store.get_scheduled_query(id)?;
            services.ops.scheduled_query.run_now(&task, &actor).await
        })
    }

    fn cancel_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services
                .ops
                .coordinator
                .cancel(&format!("sched_query:{id}"))
                .await)
        })
    }

    fn list_scheduled_query_runs(
        &self,
        conn_id: Option<i64>,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRunRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            if let Some(tid) = task_id {
                services.store.list_scheduled_query_runs(tid, limit)
            } else {
                services.list_scheduled_query_runs_for_connection(conn_id, limit)
            }
        })
    }

    fn download_scheduled_query_run(
        &self,
        run_id: i64,
    ) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let run = services
                .store
                .get_scheduled_query_run_by_id(run_id)?
                .ok_or_else(|| {
                    ZqlError::not_found(
                        zql_core::ErrorCode::NotFound,
                        LocalClientMsg::ScheduledQueryRunMissingFile.text(),
                    )
                })?;
            let path_str = run.file_path.ok_or_else(|| {
                ZqlError::not_found(
                    zql_core::ErrorCode::NotFound,
                    LocalClientMsg::ScheduledQueryRunMissingFile.text(),
                )
            })?;
            let path = Path::new(&path_str);
            let file_name = run.file_name.unwrap_or_else(|| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("export.dat")
                    .to_string()
            });
            let bytes = tokio::fs::read(path).await.map_err(|_| {
                ZqlError::not_found(
                    zql_core::ErrorCode::NotFound,
                    LocalClientMsg::ScheduledQueryRunMissingFile.text(),
                )
            })?;
            Ok(DownloadedFile {
                file_name,
                content_type: "application/octet-stream".to_string(),
                bytes,
            })
        })
    }

    // ── Diff & Snapshots ─────────────────────────────────────────────────────

    fn compare_schema_diff(
        &self,
        mut req: SchemaDiffRequest,
        options: SchemaDiffOptions,
    ) -> ClientFuture<'_, ZqlResult<SchemaDiffResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services
                .ops
                .schema_diff
                .compare_with_options(&req, &options)
                .await
        })
    }

    fn compare_data_diff(
        &self,
        mut req: DataDiffRequest,
    ) -> ClientFuture<'_, ZqlResult<DataDiffResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.data_diff.compare_data(&req).await
        })
    }

    fn capture_schema_snapshot(
        &self,
        conn_id: i64,
        schema: String,
        label: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SnapshotCaptureOutcome>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let (result, warnings) = services
                .ops
                .snapshots
                .capture(conn_id, &schema, label.as_deref(), &actor)
                .await?;
            Ok(SnapshotCaptureOutcome { result, warnings })
        })
    }

    fn list_schema_snapshots(
        &self,
        conn_id: i64,
        schema: Option<String>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services
                .ops
                .snapshots
                .timeline(conn_id, schema.as_deref(), limit)
        })
    }

    fn delete_schema_snapshot(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.delete_schema_snapshot(id, &actor)
        })
    }

    fn check_schema_drift(
        &self,
        conn_id: i64,
        baseline_id: i64,
        target_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<SchemaDriftResponse>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .ops
                .snapshots
                .drift_to(conn_id, baseline_id, target_id, &actor)
                .await
        })
    }

    fn list_snapshot_targets(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotTargetRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.list_snapshot_targets(conn_id)
        })
    }

    fn save_snapshot_target(
        &self,
        req: SnapshotTargetSaveRequest,
    ) -> ClientFuture<'_, ZqlResult<SchemaSnapshotTargetRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.snapshots.save_target(
                req.connection_id,
                &req.schema_name,
                &req.cron,
                &req.schedule_zone,
                req.enabled,
                req.keep_snapshots,
                &actor,
            )
        })
    }

    fn delete_snapshot_target(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.delete_snapshot_target(id)
        })
    }

    // ── Data Search & Transfer ───────────────────────────────────────────────

    fn search_data(
        &self,
        mut req: DataSearchRequest,
        exact: bool,
    ) -> ClientFuture<'_, ZqlResult<DataSearchResponse>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.data_search.search_mode(&req, exact).await
        })
    }

    fn prepare_data_transfer(
        &self,
        mut req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferPreparedTask>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.data_transfer.prepare_transfer(&req).await
        })
    }

    fn execute_data_transfer(
        &self,
        mut req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferResult>> {
        let services = self.services.clone();
        if req.actor.is_none() {
            req.actor = Some(self.actor.clone());
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.data_transfer.transfer(&req).await
        })
    }

    // ── Migration ────────────────────────────────────────────────────────────

    fn migration_dialects(&self) -> ClientFuture<'_, ZqlResult<Vec<MigrationDialectSupport>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            Ok(services.ops.migration.supported_dialects())
        })
    }

    fn assess_migration(
        &self,
        req: MigrationAssessRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationAssessment>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.ops.migration.assess(&req).await
        })
    }

    fn start_direct_migration(
        &self,
        mut req: DirectMigrationRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let services = self.services.clone();
        if req.actor.trim().is_empty() {
            req.actor = self.actor.clone();
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.migration.start_direct_migration(req).await
        })
    }

    fn start_export_artifact(
        &self,
        mut req: ExportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let services = self.services.clone();
        if req.actor.trim().is_empty() {
            req.actor = self.actor.clone();
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.migration.export_to_artifact(req).await
        })
    }

    fn start_import_artifact(
        &self,
        mut req: ImportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let services = self.services.clone();
        if req.actor.trim().is_empty() {
            req.actor = self.actor.clone();
        }
        run_on_handle(self.handle.clone(), async move {
            services.ops.migration.import_from_artifact(req).await
        })
    }

    fn list_migration_jobs(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationJobRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.list_jobs(limit)
        })
    }

    fn get_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<MigrationJobRecord>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.get_job(id)
        })
    }

    fn list_migration_items(
        &self,
        job_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationItemRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.list_job_items(job_id)
        })
    }

    fn list_migration_artifacts(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationArtifactRecord>>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.list_artifacts(limit)
        })
    }

    fn delete_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.remove_package(id)
        })
    }

    fn download_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            let artifact = services.ops.migration.get_artifact(id)?;
            let mut file = services.ops.migration.download_package(id).await?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).await.map_err(|e| {
                ZqlError::internal(format!("Failed to read migration artifact: {e}"))
            })?;
            Ok(DownloadedFile {
                file_name: artifact.name,
                content_type: "application/octet-stream".to_string(),
                bytes,
            })
        })
    }

    fn upload_migration_artifact(
        &self,
        file: FileSource,
    ) -> ClientFuture<'_, ZqlResult<MigrationArtifactRecord>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            let (name, bytes) = match file {
                FileSource::LocalPath(p) => {
                    let fname = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("migration.zqlpkg")
                        .to_string();
                    let data = tokio::fs::read(&p).await.map_err(|e| {
                        ZqlError::internal(format!("Failed to read migration artifact: {e}"))
                    })?;
                    (fname, data)
                }
                FileSource::Bytes { file_name, bytes } => (file_name, bytes),
            };
            let item = services
                .ops
                .migration
                .register_package(name, Some(bytes), None, None)
                .await?;
            let _ = services.store.append_audit_log(&NewAuditEvent {
                actor,
                action: "MIGRATION_ARTIFACT_UPLOAD".into(),
                target: Some(format!("artifact:{}", item.id)),
                ..Default::default()
            });
            Ok(item)
        })
    }

    fn cancel_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            Ok(services.ops.migration.cancel_job(id).await)
        })
    }

    fn retry_migration_job(
        &self,
        id: i64,
        source_confirmation: Option<String>,
        target_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .ops
                .migration
                .retry_with_confirmations(id, &actor, source_confirmation, target_confirmation)
                .await
        })
    }

    fn verify_migration_job(
        &self,
        id: i64,
        level: VerificationLevel,
    ) -> ClientFuture<'_, ZqlResult<MigrationVerificationReport>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.ops.migration.verify_job(id, level).await
        })
    }

    fn migration_report_markdown(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>> {
        let services = self.services.clone();
        run_blocking_on_handle(self.handle.clone(), move || {
            services.ops.migration.generate_markdown_report(id)
        })
    }

    // ── Sessions ─────────────────────────────────────────────────────────────

    fn inspect_sessions(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<SessionOverview>> {
        let services = self.services.clone();
        run_on_handle(self.handle.clone(), async move {
            services.engine.sessions.inspect_sessions(conn_id).await
        })
    }

    fn kill_session(
        &self,
        conn_id: i64,
        session_id: String,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>> {
        let services = self.services.clone();
        let actor = self.actor.clone();
        run_on_handle(self.handle.clone(), async move {
            services
                .engine
                .sessions
                .kill_session(
                    conn_id,
                    &session_id,
                    production_confirmation.as_deref(),
                    &actor,
                )
                .await
        })
    }
}
