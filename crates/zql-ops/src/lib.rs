#![allow(clippy::result_large_err)]

//! Operational & automation services for ZQL:
//! - `BackgroundTaskCoordinator` (bounded concurrency, cancellation, real-time broadcasts)
//! - `NativeToolLocator` (`mysqldump`/`pg_dump`/`exp` detection)
//! - `BackupStorage` (`Local`, `SFTP`, `FTP/FTPS`, `SMB 2/3`, `NFSv3` 直连和本机挂载目录模式)
//! - `BackupService` & `RestoreService` (logical + native backups, SHA-256 verification, preflight)
//! - `SqlFileExecutionService` (streaming multi-GB SQL executor + Command Window)
//! - `ScheduledQueryService` (single-SELECT scheduled exports + auto-pruning)
//! - `SchemaDiffService` & `DataDiffService` (PK-hash comparison, target sync DDL/DML)
//! - `SchemaSnapshotService` (deduplicated snapshots + drift comparison without rollback DDL)
//! - `SchemaExportService` (FK topological DDL export)
//! - `DataSearchService` (bounded full-schema search with drill-down SQL)
//! - `DataTransferService` (direct cross-connection transfer preserving NULL vs `""`)
//! - `MigrationEngine` (11-dialect heterogeneous migration, `.zqlpkg` v1 binary container, L1/L2/L3 verification)

pub mod backup;
pub mod coordinator;
pub mod data_search;
pub mod data_transfer;
pub mod diff;
pub mod i18n;
pub mod migration;
pub mod native_tools;
pub mod restore;
pub mod scheduled_query;
pub mod schema_export;
pub mod snapshots;
pub mod sql_file;
pub mod storage;

pub use backup::{BackupService, BackupVerificationResponse, CronPreviewResponse};
pub use coordinator::{
    ActiveOperationItem, ActiveOperationsSnapshot, BackendEvent, BackgroundTaskCoordinator,
    OperationGuard, OperationKind,
};
pub use data_search::{
    CancellationToken, DataSearchRequest, DataSearchResponse, DataSearchService,
    DataSearchTableHit,
};
pub use data_transfer::{
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult, DataTransferService,
};
pub use diff::{
    DATA_DIFF_MAX_DIFFERENCES, DataDiffRequest, DataDiffResponse, DataDiffRowChange,
    DataDiffService, SchemaDiffCompareRequest, SchemaDiffOptions, SchemaDiffRequest,
    SchemaDiffResponse, SchemaDiffService, TableDiffItem, compare_object_details,
    compare_object_details_with_options, compare_snapshot_drift,
};
pub use migration::package::{
    ZqlbCell, ZqlbPartReader, ZqlbPartWriter, ZqlPackageReader, ZqlPackageWriter, ZqlTableStream,
    PackageChecksums, PackageManifest, PackagePartMeta, PackageSchema, PackageTableMeta,
    has_precompressed_magic, should_compress_payload,
};
pub use migration::{
    ColumnTypeMappingPreview, DirectMigrationRequest, ExportArtifactRequest,
    IdentifierCasePolicy, ImportArtifactRequest, MigrationAssessRequest, MigrationAssessment,
    MigrationConflictMode, MigrationDialectSupport, MigrationEngine, MigrationOptions,
    MigrationRunSummary, MigrationVerificationReport, RowDigestAccumulator, TableAssessment,
    TableVerificationResult, VerificationLevel, accumulate_rows_digest, is_valid_sql_decimal,
};
pub use native_tools::{
    NativeToolKind, NativeToolLocator, NativeToolStatus, NativeToolsResponse,
    parse_and_validate_extra_args, redact_secrets,
};
pub use restore::{
    RESTORE_CACHE_TTL_SECS, RestoreNativeOptions, RestorePreflightResponse, RestoreService,
    RestoreStartRequest, detect_restore_file_format,
};
pub use scheduled_query::{ScheduledQueryCreateRequest, ScheduledQueryService};
pub use schema_export::{SchemaExportItem, SchemaExportResponse, SchemaExportService};
pub use snapshots::{SchemaDriftResponse, SchemaSnapshotService};
pub use sql_file::{
    CommandWindowRequest, CommandWindowView, SqlFileExecutionService, SqlFileSubmitRequest,
    StreamedStatement, StreamingSqlFileReader,
};
pub use storage::{
    BackupStorage, BackupStorageRegistry, FtpBackupStorage, LocalBackupStorage,
    MountBackedStorage, RemoteFileMeta, SftpBackupStorage,
};
pub use zql_store::{
    ConfigArchiveConflictStrategy, ConfigArchiveExportOptions, ConfigArchiveImportOptions,
    InterruptedRecoveryReport,
};

use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use zql_core::{ZqlError, ZqlResult};
use zql_dialects::DialectRegistry;
use zql_engine::EngineHub;
use zql_store::{AppHome, ConfigArchiveImportSummary, EncryptedConfigArchive, NewAuditEvent, Store};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

const PERIODIC_TEMP_FILE_GRACE_SECS: u64 = 3600;
const FAILED_BACKUP_STAGING_TTL_DAYS: i64 = 7;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StagingCleanupReport {
    pub removed_part_files: usize,
    pub removed_restore_uploads: usize,
    pub removed_restore_cache: usize,
    pub removed_failed_staging: usize,
    pub total_removed: usize,
    #[serde(default)]
    pub pruned_sql_history_rows: usize,
    #[serde(default)]
    pub pruned_command_log_rows: usize,
}

/// Unified facade over all operational & background automation services.
pub struct OpsHub {
    store: Arc<Store>,
    pub coordinator: Arc<BackgroundTaskCoordinator>,
    pub native_tools: Arc<NativeToolLocator>,
    pub backup: Arc<BackupService>,
    pub restore: Arc<RestoreService>,
    pub sql_file: Arc<SqlFileExecutionService>,
    pub scheduled_query: Arc<ScheduledQueryService>,
    pub schema_diff: Arc<SchemaDiffService>,
    pub data_diff: Arc<DataDiffService>,
    pub snapshots: Arc<SchemaSnapshotService>,
    pub schema_export: Arc<SchemaExportService>,
    pub data_search: Arc<DataSearchService>,
    pub data_transfer: Arc<DataTransferService>,
    pub migration: Arc<MigrationEngine>,
}

impl OpsHub {
    pub fn new(
        store: Arc<Store>,
        dialects: Arc<DialectRegistry>,
        engine: Arc<EngineHub>,
        events: broadcast::Sender<BackendEvent>,
        extra_tool_paths: Vec<PathBuf>,
    ) -> Self {
        let coordinator = Arc::new(BackgroundTaskCoordinator::new(store.clone(), events));
        let native_tools = Arc::new(NativeToolLocator::new(extra_tool_paths));
        let backup = Arc::new(BackupService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
            coordinator.clone(),
            native_tools.clone(),
        ));
        let restore = Arc::new(
            RestoreService::new(
                store.clone(),
                engine.clone(),
                dialects.clone(),
                coordinator.clone(),
            )
            .with_native_tools(native_tools.clone()),
        );
        let sql_file = Arc::new(
            SqlFileExecutionService::new(store.clone(), engine.clone(), coordinator.clone())
                .with_dialects(dialects.clone()),
        );
        let scheduled_query = Arc::new(ScheduledQueryService::new(
            store.clone(),
            engine.clone(),
            coordinator.clone(),
        ));
        let schema_diff = Arc::new(SchemaDiffService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
        ));
        let data_diff = Arc::new(DataDiffService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
        ));
        let snapshots = Arc::new(SchemaSnapshotService::new(store.clone(), engine.clone()));
        let schema_export = Arc::new(SchemaExportService::new(store.clone(), engine.clone()));
        let data_search = Arc::new(DataSearchService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
        ));
        let data_transfer = Arc::new(DataTransferService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
            coordinator.clone(),
        ));
        let migration = Arc::new(MigrationEngine::new(
            store.clone(),
            dialects,
            engine,
            coordinator.clone(),
        ));

        Self {
            store,
            coordinator,
            native_tools,
            backup,
            restore,
            sql_file,
            scheduled_query,
            schema_diff,
            data_diff,
            snapshots,
            schema_export,
            data_search,
            data_transfer,
            migration,
        }
    }

    pub async fn has_active_tasks(&self) -> bool {
        self.coordinator.has_active_tasks().await
    }

    /// Startup recovery after an unexpected crash/restart:
    /// 1. Recovers lingering `RUNNING`/`QUEUED` records across all 8 background task tables;
    /// 2. Removes residual half-written files inside `ZQL_HOME` referenced by interrupted jobs;
    /// 3. Sweeps leftover `.part`/`.tmp`/`.download-*`/`.oracle-*.par` files, expired restore
    ///    uploads, restore cache, and expired failed upload staging files.
    pub fn recover_interrupted_jobs(&self) -> ZqlResult<InterruptedRecoveryReport> {
        let report = self.store.recover_interrupted_jobs()?;
        let home_root = self.store.home().root();
        let home_canon = std::fs::canonicalize(home_root).unwrap_or_else(|_| home_root.to_path_buf());

        for raw_path in &report.residual_file_paths {
            let p = Path::new(raw_path);
            if let Ok(canon) = std::fs::canonicalize(p)
                && canon.is_file()
                && canon.starts_with(&home_canon)
            {
                let _ = std::fs::remove_file(&canon);
            }
        }

        let cleanup = self.cleanup_staging_and_uploads_inner(Duration::ZERO, Duration::ZERO)?;
        if report.has_recovered() || cleanup.total_removed > 0 {
            tracing::warn!(
                total_recovered = report.total_recovered,
                files_cleaned = cleanup.total_removed,
                "Startup recovery complete: recovered interrupted background jobs and cleaned residual staging files"
            );
            let _ = self.store.append_audit_log(&NewAuditEvent {
                actor: "system".into(),
                action: "INTERRUPTED_JOBS_RECOVERED".into(),
                connection_id: None,
                target: Some("system:startup-recovery".into()),
                detail: Some(format!(
                    "recovered={}, cleaned_files={}",
                    report.total_recovered, cleanup.total_removed
                )),
                ..Default::default()
            });
        }
        Ok(report)
    }

    /// Periodic maintenance sweep invoked by background schedulers to clean up stale `.part`/`.tmp`
    /// artifacts, expired `restore_upload` records & files, expired `.restore-cache/` downloads,
    /// and expired failed backup upload staging files.
    pub fn cleanup_expired_staging_and_uploads(&self) -> ZqlResult<StagingCleanupReport> {
        self.cleanup_staging_and_uploads_inner(
            Duration::from_secs(PERIODIC_TEMP_FILE_GRACE_SECS),
            Duration::from_secs(RESTORE_CACHE_TTL_SECS),
        )
    }

    fn cleanup_staging_and_uploads_inner(
        &self,
        temp_file_max_age: Duration,
        restore_cache_max_age: Duration,
    ) -> ZqlResult<StagingCleanupReport> {
        let home = self.store.home();
        let mut report = StagingCleanupReport::default();

        // 1. Clean stale .part / .tmp / .download-* / .oracle-*.par across ZQL_HOME operational dirs
        for dir in [
            home.backups_dir(),
            home.exports_dir(),
            home.sql_files_dir(),
            home.migrations_dir(),
        ] {
            report.removed_part_files += sweep_temp_files_recursive(&dir, temp_file_max_age, 2);
        }

        // 2. Clean expired restore-cache downloads
        report.removed_restore_cache = self.restore.cleanup_restore_cache(restore_cache_max_age);

        // 3. Clean expired restore_upload rows & files + orphaned files in restore-uploads/
        let now_rfc3339 = Utc::now().to_rfc3339();
        let uploads_dir = home.backups_dir().join("restore-uploads");
        let uploads_canon = std::fs::canonicalize(&uploads_dir).ok();
        let (expired_paths, active_paths): (Vec<(i64, String)>, HashSet<PathBuf>) =
            self.store.with_conn(|conn| {
                let mut expired = Vec::new();
                {
                    let mut stmt = conn
                        .prepare("SELECT id, file_path FROM restore_upload WHERE expires_at <= ?1")
                        .map_err(|e| {
                            ZqlError::internal(
                                i18n::coordinator::format_cleanup_query_expired_uploads(e),
                            )
                        })?;
                    let rows = stmt
                        .query_map([&now_rfc3339], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                        })
                        .map_err(|e| {
                            ZqlError::internal(
                                i18n::coordinator::format_cleanup_read_expired_uploads(e),
                            )
                        })?;
                    for row in rows {
                        expired.push(row.map_err(|e| {
                            ZqlError::internal(
                                i18n::coordinator::format_cleanup_parse_expired_uploads(e),
                            )
                        })?);
                    }
                }
                for (id, _) in &expired {
                    let _ = conn.execute("DELETE FROM restore_upload WHERE id = ?1", [id]);
                }
                let mut active = HashSet::new();
                {
                    let mut stmt = conn
                        .prepare("SELECT file_path FROM restore_upload")
                        .map_err(|e| {
                            ZqlError::internal(
                                i18n::coordinator::format_cleanup_query_active_uploads(e),
                            )
                        })?;
                    let rows = stmt
                        .query_map([], |r| r.get::<_, String>(0))
                        .map_err(|e| {
                            ZqlError::internal(
                                i18n::coordinator::format_cleanup_read_active_uploads(e),
                            )
                        })?;
                    for row in rows.flatten() {
                        if let Ok(canon) = std::fs::canonicalize(&row) {
                            active.insert(canon);
                        }
                    }
                }
                Ok((expired, active))
            })?;

        for (_, raw_path) in expired_paths {
            let p = Path::new(&raw_path);
            if let (Some(root), Ok(canon)) = (&uploads_canon, std::fs::canonicalize(p))
                && canon.is_file()
                && canon.starts_with(root)
                && std::fs::remove_file(&canon).is_ok()
            {
                report.removed_restore_uploads += 1;
            }
        }
        if let Some(root) = &uploads_canon
            && let Ok(rd) = std::fs::read_dir(root)
        {
            let orphan_age = Duration::from_secs(24 * 3600);
            for entry in rd.flatten() {
                let p = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let Ok(canon) = std::fs::canonicalize(&p) else {
                    continue;
                };
                if !active_paths.contains(&canon)
                    && meta
                        .modified()
                        .ok()
                        .and_then(|m| m.elapsed().ok())
                        .is_some_and(|age| age >= orphan_age)
                    && std::fs::remove_file(&canon).is_ok()
                {
                    report.removed_restore_uploads += 1;
                }
            }
        }

        // 4. Clean expired failed backup upload staging files (older than 7 days)
        let staging_cutoff = (Utc::now() - ChronoDuration::days(FAILED_BACKUP_STAGING_TTL_DAYS)).to_rfc3339();
        let backups_canon = std::fs::canonicalize(home.backups_dir()).ok();
        let expired_staging: Vec<(i64, String)> = self.store.with_conn(|conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT id, staging_file_path FROM backup_history
                     WHERE UPPER(COALESCE(upload_status, '')) = 'FAILED'
                       AND staging_file_path IS NOT NULL
                       AND COALESCE(finished_at, started_at) <= ?1",
                )
                .map_err(|e| {
                    ZqlError::internal(i18n::coordinator::format_cleanup_query_expired_staging(e))
                })?;
            let rows = stmt
                .query_map([&staging_cutoff], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(|e| {
                    ZqlError::internal(i18n::coordinator::format_cleanup_read_expired_staging(e))
                })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r.map_err(|e| {
                    ZqlError::internal(i18n::coordinator::format_cleanup_parse_expired_staging(e))
                })?);
            }
            Ok(out)
        })?;
        for (hist_id, raw_path) in expired_staging {
            let mut removed = false;
            if let (Some(root), Ok(canon)) = (&backups_canon, std::fs::canonicalize(&raw_path))
                && canon.is_file()
                && canon.starts_with(root)
                && std::fs::remove_file(&canon).is_ok()
            {
                removed = true;
            }
            let _ = self.store.with_conn(|conn| {
                let _ = conn.execute(
                    "UPDATE backup_history SET staging_file_path = NULL, upload_status = 'EXPIRED' WHERE id = ?1",
                    [hist_id],
                );
                Ok(())
            });
            if removed {
                report.removed_failed_staging += 1;
            }
        }

        report.total_removed = report.removed_part_files
            + report.removed_restore_uploads
            + report.removed_restore_cache
            + report.removed_failed_staging;

        // 5. Prune excessive SQL history / completed command logs and checkpoint WAL passively
        if let Ok((pruned_hist, pruned_cmd)) = self.store.prune_local_history(
            zql_store::DEFAULT_MAX_SQL_HISTORY_ROWS,
            zql_store::DEFAULT_MAX_COMPLETED_COMMAND_LOG_JOBS,
        ) {
            report.pruned_sql_history_rows = pruned_hist;
            report.pruned_command_log_rows = pruned_cmd;
        }
        let _ = self.store.checkpoint_wal_passive();

        Ok(report)
    }
}

fn is_residual_temp_name(name: &str) -> bool {
    name.ends_with(".part")
        || name.ends_with(".tmp")
        || name.starts_with(".download-")
        || (name.starts_with(".oracle-") && name.ends_with(".par"))
}

fn sweep_temp_files_recursive(dir: &Path, max_age: Duration, depth: usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if depth > 0 {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != restore::RESTORE_CACHE_DIR_NAME && name != "restore-uploads" {
                    removed += sweep_temp_files_recursive(&path, max_age, depth - 1);
                }
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_residual_temp_name(&name) {
            continue;
        }
        let stale = max_age.is_zero()
            || meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age >= max_age);
        if stale && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Top-level `Arc`-shared application service container consumed by GPUI views,
/// `zql-server`, and `zql-cli` (zero HTTP self-loop for desktop UI).
pub struct AppServices {
    pub store: Arc<Store>,
    pub dialects: Arc<DialectRegistry>,
    pub engine: Arc<EngineHub>,
    pub ops: Arc<OpsHub>,
    pub events: broadcast::Sender<BackendEvent>,
}

impl AppServices {
    pub fn open(home: AppHome) -> ZqlResult<Arc<Self>> {
        let store = Arc::new(Store::open(home)?);
        Ok(Self::from_store(store))
    }

    pub fn from_store(store: Arc<Store>) -> Arc<Self> {
        let dialects = Arc::new(DialectRegistry::default());
        let engine = Arc::new(EngineHub::new(store.clone(), dialects.clone()));
        let (events, _) = broadcast::channel(256);
        let ops = Arc::new(OpsHub::new(
            store.clone(),
            dialects.clone(),
            engine.clone(),
            events.clone(),
            Vec::new(),
        ));
        Arc::new(Self {
            store,
            dialects,
            engine,
            ops,
            events,
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<BackendEvent> {
        self.events.subscribe()
    }

    pub async fn has_active_tasks(&self) -> bool {
        self.ops.has_active_tasks().await
    }

    pub fn recover_interrupted_jobs(&self) -> ZqlResult<InterruptedRecoveryReport> {
        self.ops.recover_interrupted_jobs()
    }

    pub fn cleanup_expired_staging_and_uploads(&self) -> ZqlResult<StagingCleanupReport> {
        self.ops.cleanup_expired_staging_and_uploads()
    }

    pub fn export_config_archive(
        &self,
        passphrase: &str,
        connection_ids: Option<&[i64]>,
    ) -> ZqlResult<EncryptedConfigArchive> {
        self.store.export_config_archive(passphrase, connection_ids)
    }

    pub fn export_config_archive_with_options(
        &self,
        passphrase: &str,
        options: &ConfigArchiveExportOptions,
    ) -> ZqlResult<EncryptedConfigArchive> {
        self.store
            .export_config_archive_with_options(passphrase, options)
    }

    pub async fn import_config_archive(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        overwrite_existing: bool,
    ) -> ZqlResult<ConfigArchiveImportSummary> {
        let options = ConfigArchiveImportOptions {
            conflict_strategy: if overwrite_existing {
                ConfigArchiveConflictStrategy::Overwrite
            } else {
                ConfigArchiveConflictStrategy::Skip
            },
            ..Default::default()
        };
        self.import_config_archive_with_options(archive, passphrase, &options).await
    }

    pub async fn import_config_archive_with_options(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        options: &ConfigArchiveImportOptions,
    ) -> ZqlResult<ConfigArchiveImportSummary> {
        let store = self.store.clone();
        let archive = archive.clone();
        let passphrase = passphrase.to_string();
        let options = options.clone();
        let locale = zql_core::i18n::current_locale();
        let (summary, overwritten) = tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                store.import_config_archive_tracking_overwrites(&archive, &passphrase, &options)
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("Config archive import task failed: {e}")))??;
        for id in overwritten {
            self.engine.pools.evict(id).await;
            self.engine.metadata.invalidate_connection(id).await;
        }
        Ok(summary)
    }
}

/// Validates a 5-field or 6-field cron expression and computes the next `count` fire times
/// in the given IANA timezone (defaulting to the host zone).
pub fn preview_cron_schedule(
    expr: &str,
    zone: Option<&str>,
    count: usize,
) -> ZqlResult<Vec<String>> {
    let schedule = zql_core::cron_eval::CronSchedule::parse(expr)?;
    let tz = zql_core::cron_eval::parse_timezone(zone)?;
    Ok(schedule.preview_runs(Utc::now(), tz, count.clamp(1, 20)))
}
