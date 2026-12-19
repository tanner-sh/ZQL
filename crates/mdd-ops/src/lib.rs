#![allow(clippy::result_large_err)]

//! Operational & automation services for MyDataDev:
//! - `BackgroundTaskCoordinator` (bounded concurrency, cancellation, real-time broadcasts)
//! - `NativeToolLocator` (`mysqldump`/`pg_dump`/`exp` detection)
//! - `BackupStorage` (`Local`, `SFTP`, `FTP/FTPS`, `SMB/NFS` mount fallback)
//! - `BackupService` & `RestoreService` (logical + native backups, SHA-256 verification, preflight)
//! - `SqlFileExecutionService` (streaming multi-GB SQL executor + Command Window)
//! - `ScheduledQueryService` (single-SELECT scheduled exports + auto-pruning)
//! - `SchemaDiffService` & `DataDiffService` (PK-hash comparison, target sync DDL/DML)
//! - `SchemaSnapshotService` (deduplicated snapshots + drift comparison without rollback DDL)
//! - `SchemaExportService` (FK topological DDL export)
//! - `DataSearchService` (bounded full-schema search with drill-down SQL)
//! - `DataTransferService` (direct cross-connection transfer preserving NULL vs `""`)
//! - `MigrationEngine` (11-dialect heterogeneous migration, `.mddpkg` v1 binary container, L1/L2/L3 verification)

pub mod backup;
pub mod coordinator;
pub mod data_search;
pub mod data_transfer;
pub mod diff;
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
pub use data_search::{DataSearchRequest, DataSearchResponse, DataSearchService, DataSearchTableHit};
pub use data_transfer::{DataTransferRequest, DataTransferResult, DataTransferService};
pub use diff::{
    DataDiffRequest, DataDiffResponse, DataDiffRowChange, DataDiffService, SchemaDiffRequest,
    SchemaDiffResponse, SchemaDiffService, TableDiffItem, compare_object_details,
};
pub use migration::package::{
    MddbCell, MddbPartReader, MddbPartWriter, MddPackageReader, MddPackageWriter, MddTableStream,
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
pub use native_tools::{NativeToolKind, NativeToolLocator, NativeToolStatus, NativeToolsResponse};
pub use restore::{RestorePreflightResponse, RestoreService, RestoreStartRequest};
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

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use mdd_core::{MddError, MddResult};
use mdd_dialects::DialectRegistry;
use mdd_engine::EngineHub;
use mdd_store::{AppHome, ConfigArchiveImportSummary, EncryptedConfigArchive, Store};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::broadcast;

/// Unified facade over all operational & background automation services.
pub struct OpsHub {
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
        let restore = Arc::new(RestoreService::new(
            store.clone(),
            engine.clone(),
            dialects.clone(),
            coordinator.clone(),
        ));
        let sql_file = Arc::new(SqlFileExecutionService::new(
            store.clone(),
            engine.clone(),
            coordinator.clone(),
        ));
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
            store,
            dialects,
            engine,
            coordinator.clone(),
        ));

        Self {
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
}

/// Top-level `Arc`-shared application service container consumed by GPUI views,
/// `mdd-server`, and `mdd-cli` (zero HTTP self-loop for desktop UI).
pub struct AppServices {
    pub store: Arc<Store>,
    pub dialects: Arc<DialectRegistry>,
    pub engine: Arc<EngineHub>,
    pub ops: Arc<OpsHub>,
    pub events: broadcast::Sender<BackendEvent>,
}

impl AppServices {
    pub fn open(home: AppHome) -> MddResult<Arc<Self>> {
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

    pub fn export_config_archive(
        &self,
        passphrase: &str,
        connection_ids: Option<&[i64]>,
    ) -> MddResult<EncryptedConfigArchive> {
        self.store.export_config_archive(passphrase, connection_ids)
    }

    pub fn import_config_archive(
        &self,
        archive: &EncryptedConfigArchive,
        passphrase: &str,
        overwrite_existing: bool,
    ) -> MddResult<ConfigArchiveImportSummary> {
        self.store
            .import_config_archive(archive, passphrase, overwrite_existing)
    }
}

/// Validates a 5-field or 6-field cron expression and computes the next `count` fire times
/// in the given IANA timezone (defaulting to UTC).
pub fn preview_cron_schedule(
    expr: &str,
    zone: Option<&str>,
    count: usize,
) -> MddResult<Vec<String>> {
    let normalized = normalize_cron_expr(expr);
    let schedule = cron::Schedule::from_str(&normalized)
        .map_err(|e| MddError::bad_request(format!("无效的 Cron 表达式 `{expr}`: {e}")))?;
    let tz: Tz = zone
        .filter(|z| !z.trim().is_empty())
        .map(|z| {
            z.parse::<Tz>()
                .map_err(|_| MddError::bad_request(format!("无效的时区 `{z}`")))
        })
        .transpose()?
        .unwrap_or(chrono_tz::UTC);
    let now: DateTime<Tz> = Utc::now().with_timezone(&tz);
    Ok(schedule
        .after(&now)
        .take(count.clamp(1, 20))
        .map(|dt| dt.to_rfc3339())
        .collect())
}

fn normalize_cron_expr(expr: &str) -> String {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() == 5 {
        format!("0 {}", parts.join(" "))
    } else {
        expr.trim().to_string()
    }
}
