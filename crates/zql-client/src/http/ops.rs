//! `HttpWorkbenchClient` implementation of [`OpsApi`].

use super::{CachedRestorePlan, HttpWorkbenchClient};
use super::i18n::ClientMsg;
use super::sql_table::FileExecutionWire;
use super::transport::{
    HttpMethod, HttpRequestSpec, percent_encode, resolve_file_source, response_to_downloaded_file,
};
use crate::{
    ClientFuture, DownloadedFile, FileSource, OpsApi, RestorePreflightRequest,
    SnapshotCaptureOutcome, SnapshotTargetSaveRequest, box_client_future,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use zql_core::{
    ActiveOperationsSnapshot, AuditLogEntry, BackupHistoryRecord, BackupTask, BackupTaskRequest,
    BackupVerificationResponse, CellValue, CronPreviewResponse, DataDiffRequest, DataDiffResponse,
    DataDiffRowChange, DataSearchRequest, DataSearchResponse, DataSearchTableHit,
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult, DatabaseSessionPage,
    DirectMigrationRequest, ErrorCode, ExportArtifactRequest, ImportArtifactRequest,
    MigrationArtifactRecord, MigrationAssessRequest, MigrationAssessment, MigrationDialectSupport,
    MigrationItemRecord, MigrationJobRecord, MigrationRunSummary, MigrationVerificationReport,
    NativeToolsResponse, RestoreConflictMode, RestoreJobRecord, RestoreNativeOptions,
    RestorePreflightResponse, RestoreStartRequest, RestoreUploadRecord,
    ScheduledQueryCreateRequest, ScheduledQueryRecord, ScheduledQueryRunRecord,
    SchemaDiffCompareRequest, SchemaDiffOptions, SchemaDiffRequest, SchemaDiffResponse,
    SchemaDriftResponse, SchemaSnapshotCaptureResult, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SessionOverview, StorageProfileRecord, StorageProfileRequest,
    TableDiffItem, VerificationLevel, ZqlError, ZqlResult,
};

// ── Wire Adapters ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelOpWire {
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageWire {
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NfsGroupsWire {
    Text(String),
    Ids(Vec<u32>),
}

fn deserialize_nfs_groups<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let val = Option::<NfsGroupsWire>::deserialize(d)?;
    Ok(val.and_then(|v| match v {
        NfsGroupsWire::Text(s) => (!s.trim().is_empty()).then_some(s),
        NfsGroupsWire::Ids(ids) if !ids.is_empty() => Some(
            ids.iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
        ),
        NfsGroupsWire::Ids(_) => None,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorageProfileWire {
    id: i64,
    name: String,
    storage_type: String,
    host: String,
    port: Option<i32>,
    base_path: Option<String>,
    username: Option<String>,
    #[serde(default)]
    has_password: bool,
    smb_share: Option<String>,
    smb_domain: Option<String>,
    nfs_export_path: Option<String>,
    nfs_uid: Option<i32>,
    nfs_gid: Option<i32>,
    #[serde(default, deserialize_with = "deserialize_nfs_groups")]
    nfs_groups: Option<String>,
    ftp_tls_mode: Option<String>,
    sftp_auth_mode: Option<String>,
    #[serde(default)]
    has_private_key: bool,
    #[serde(default)]
    has_private_key_passphrase: bool,
    server_fingerprint: Option<String>,
    #[serde(default)]
    skip_server_verification: bool,
    #[serde(default)]
    enabled: bool,
    last_test_status: Option<String>,
    last_test_message: Option<String>,
    last_tested_at: Option<String>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
}

impl From<StorageProfileWire> for StorageProfileRecord {
    fn from(w: StorageProfileWire) -> Self {
        Self {
            id: w.id,
            name: w.name,
            storage_type: w.storage_type,
            host: w.host,
            port: w.port,
            base_path: w.base_path,
            username: w.username,
            has_password: w.has_password,
            smb_share: w.smb_share,
            smb_domain: w.smb_domain,
            nfs_export_path: w.nfs_export_path,
            nfs_uid: w.nfs_uid,
            nfs_gid: w.nfs_gid,
            nfs_groups: w.nfs_groups,
            ftp_tls_mode: w.ftp_tls_mode,
            sftp_auth_mode: w.sftp_auth_mode,
            has_private_key: w.has_private_key,
            has_private_key_passphrase: w.has_private_key_passphrase,
            server_fingerprint: w.server_fingerprint,
            skip_server_verification: w.skip_server_verification,
            enabled: w.enabled,
            last_test_status: w.last_test_status,
            last_test_message: w.last_test_message,
            last_tested_at: w.last_tested_at,
            created_at: w.created_at,
            updated_at: w.updated_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageDraftTestBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    profile_id: Option<i64>,
    #[serde(flatten)]
    base: StorageProfileRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupRunWire {
    execution: BackupHistoryRecord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupPruneWire {
    #[serde(default)]
    pruned: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "T: Deserialize<'de>"))]
struct PagedItemsWire<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreUploadWire {
    id: i64,
    original_name: String,
    #[serde(default)]
    file_path: String,
    file_size: i64,
    checksum_sha256: String,
    file_format: String,
    source_db_type: Option<String>,
    owner_user_id: Option<i64>,
    created_at: String,
    expires_at: String,
}

impl From<RestoreUploadWire> for RestoreUploadRecord {
    fn from(w: RestoreUploadWire) -> Self {
        Self {
            id: w.id,
            original_name: w.original_name,
            file_path: w.file_path,
            file_size: w.file_size,
            checksum_sha256: w.checksum_sha256,
            file_format: w.file_format,
            source_db_type: w.source_db_type,
            owner_user_id: w.owner_user_id,
            created_at: w.created_at,
            expires_at: w.expires_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreJobWire {
    id: i64,
    source_kind: String,
    source_id: i64,
    source_name: String,
    #[serde(default)]
    source_file_path: String,
    source_checksum: Option<String>,
    file_format: String,
    source_db_type: Option<String>,
    target_connection_id: i64,
    target_db_type: String,
    conflict_mode: String,
    namespace_mapping: Option<String>,
    status: String,
    phase: Option<String>,
    #[serde(default)]
    progress_current: i64,
    #[serde(default)]
    progress_total: i64,
    message: Option<String>,
    #[serde(default)]
    cancel_requested: bool,
    #[serde(default)]
    actor: String,
    started_at: Option<String>,
    finished_at: Option<String>,
    #[serde(default)]
    created_at: String,
}

impl From<RestoreJobWire> for RestoreJobRecord {
    fn from(w: RestoreJobWire) -> Self {
        Self {
            id: w.id,
            source_kind: w.source_kind,
            source_id: w.source_id,
            source_name: w.source_name,
            source_file_path: w.source_file_path,
            source_checksum: w.source_checksum,
            file_format: w.file_format,
            source_db_type: w.source_db_type,
            target_connection_id: w.target_connection_id,
            target_db_type: w.target_db_type,
            conflict_mode: w.conflict_mode,
            namespace_mapping: w.namespace_mapping,
            status: w.status,
            phase: w.phase,
            progress_current: w.progress_current,
            progress_total: w.progress_total,
            message: w.message,
            cancel_requested: w.cancel_requested,
            actor: w.actor,
            started_at: w.started_at,
            finished_at: w.finished_at,
            created_at: w.created_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduledQueryRunEnvelopeWire {
    run: ScheduledQueryRunRecord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiffSummaryWire {
    #[serde(default)]
    only_in_source: usize,
    #[serde(default)]
    only_in_target: usize,
    #[serde(default)]
    different: usize,
    #[serde(default)]
    identical: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataDiffRowWire {
    #[serde(default)]
    key: Vec<String>,
    #[serde(default)]
    columns: Vec<String>,
    change: String,
    #[serde(default)]
    source_values: Vec<Option<String>>,
    #[serde(default)]
    target_values: Vec<Option<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataDiffWire {
    #[serde(default)]
    key_columns: Vec<String>,
    #[serde(default)]
    columns: Vec<String>,
    summary: DiffSummaryWire,
    #[serde(default)]
    rows: Vec<DataDiffRowWire>,
    #[serde(default)]
    script: Vec<String>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotSummaryWire {
    id: i64,
    connection_id: i64,
    schema_name: String,
    label: Option<String>,
    table_count: i64,
    #[serde(alias = "checksum")]
    checksum_sha256: String,
    #[serde(default)]
    content: String,
    captured_by: String,
    captured_at: String,
    last_seen_at: String,
}

impl From<SnapshotSummaryWire> for SchemaSnapshotRecord {
    fn from(w: SnapshotSummaryWire) -> Self {
        Self {
            id: w.id,
            connection_id: w.connection_id,
            schema_name: w.schema_name,
            label: w.label,
            table_count: w.table_count,
            checksum_sha256: w.checksum_sha256,
            content: w.content,
            captured_by: w.captured_by,
            captured_at: w.captured_at,
            last_seen_at: w.last_seen_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotCaptureWire {
    snapshot: SnapshotSummaryWire,
    #[serde(default)]
    changed: bool,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SchemaDriftWire {
    baseline: SnapshotSummaryWire,
    summary: DiffSummaryWire,
    #[serde(default)]
    tables: Vec<TableDiffItem>,
    #[serde(default)]
    audit_events: Vec<AuditLogEntry>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataSearchColumnWire {
    column: String,
    #[serde(default)]
    sample: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataSearchTableWire {
    table_name: String,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    columns: Vec<DataSearchColumnWire>,
    #[serde(default)]
    sql: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataSearchWire {
    keyword: String,
    #[serde(default)]
    scanned_tables: usize,
    #[serde(default)]
    total_tables: usize,
    #[serde(default)]
    complete: bool,
    stop_reason: Option<String>,
    #[serde(default)]
    tables: Vec<DataSearchTableWire>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataTransferPreparedWire {
    execution: FileExecutionWire,
    rows_staged: usize,
    #[serde(default)]
    matched_columns: Vec<String>,
    #[serde(default)]
    skipped_source_columns: Vec<String>,
    #[serde(default)]
    file_path: String,
    file_size: i64,
    elapsed_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationArtifactWire {
    id: i64,
    name: String,
    #[serde(default)]
    file_path: String,
    storage_profile_id: Option<i64>,
    remote_path: Option<String>,
    file_size: i64,
    checksum: String,
    source_db_type: String,
    source_version: Option<String>,
    source_schema: Option<String>,
    format_version: i32,
    table_count: i64,
    total_rows: i64,
    total_bytes: i64,
    #[serde(default)]
    manifest_json: String,
    owner_user_id: Option<i64>,
    created_at: String,
    expires_at: Option<String>,
}

impl From<MigrationArtifactWire> for MigrationArtifactRecord {
    fn from(w: MigrationArtifactWire) -> Self {
        Self {
            id: w.id,
            name: w.name,
            file_path: w.file_path,
            storage_profile_id: w.storage_profile_id,
            remote_path: w.remote_path,
            file_size: w.file_size,
            checksum: w.checksum,
            source_db_type: w.source_db_type,
            source_version: w.source_version,
            source_schema: w.source_schema,
            format_version: w.format_version,
            table_count: w.table_count,
            total_rows: w.total_rows,
            total_bytes: w.total_bytes,
            manifest_json: w.manifest_json,
            owner_user_id: w.owner_user_id,
            created_at: w.created_at,
            expires_at: w.expires_at,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MigrationCancelWire {
    #[serde(default)]
    cancel_requested: bool,
}

fn parse_namespace_mapping_json(raw: Option<&str>) -> Option<BTreeMap<String, String>> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| serde_json::from_str::<BTreeMap<String, String>>(s).ok())
}

fn restore_conflict_code(mode: RestoreConflictMode) -> &'static str {
    match mode {
        RestoreConflictMode::Safe => "SAFE",
        RestoreConflictMode::Append => "APPEND",
        RestoreConflictMode::Overwrite => "OVERWRITE",
    }
}

impl HttpWorkbenchClient {
    async fn resolve_backup_task_id(&self, history_id: i64) -> ZqlResult<i64> {
        if let Some(tid) = self.lookup_backup_history_task(history_id) {
            return Ok(tid);
        }
        let rows = self.list_backup_history(None, 500).await?;
        for row in rows {
            self.remember_backup_history_task(row.id, row.task_id);
            if row.id == history_id {
                return Ok(row.task_id);
            }
        }
        Err(ZqlError::not_found(
            ErrorCode::NotFound,
            ClientMsg::BackupHistoryNotFound.text(),
        ))
    }

    async fn resolve_scheduled_run_task_id(&self, run_id: i64) -> ZqlResult<i64> {
        if let Some(tid) = self.lookup_scheduled_run_task(run_id) {
            return Ok(tid);
        }
        let runs = self.list_scheduled_query_runs(None, None, 500).await?;
        for run in runs {
            self.remember_scheduled_run_task(run.id, run.task_id);
            if run.id == run_id {
                return Ok(run.task_id);
            }
        }
        Err(ZqlError::not_found(
            ErrorCode::NotFound,
            ClientMsg::ScheduledQueryRunNotFound.text(),
        ))
    }
}

impl OpsApi for HttpWorkbenchClient {
    // ── Active Operations & Tooling ──────────────────────────────────────────

    fn active_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ActiveOperationsSnapshot>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/operations/active")
                .query_opt_display("connectionId", conn_id);
            client.send_json(spec).await
        })
    }

    fn cancel_operation(&self, op_id: String) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded = percent_encode(&op_id);
            let wire: CancelOpWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/operations/{encoded}/cancel"),
                ))
                .await?;
            Ok(wire.cancelled || wire.ok)
        })
    }

    fn native_tools(&self) -> ClientFuture<'_, ZqlResult<NativeToolsResponse>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(HttpMethod::Get, "/api/native-tools"))
                .await
        })
    }

    fn preview_cron(
        &self,
        expr: String,
        zone: Option<String>,
        count: usize,
    ) -> ClientFuture<'_, ZqlResult<CronPreviewResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/backups/preview-cron").json(
                &json!({
                    "cron": expr,
                    "scheduleZone": zone,
                    "count": count.clamp(1, 20),
                }),
            )?;
            client.send_json(spec).await
        })
    }

    // ── Storage Profiles ─────────────────────────────────────────────────────

    fn list_storage_profiles(&self) -> ClientFuture<'_, ZqlResult<Vec<StorageProfileRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let rows: Vec<StorageProfileWire> = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/storage-profiles",
                ))
                .await?;
            Ok(rows.into_iter().map(Into::into).collect())
        })
    }

    fn get_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: StorageProfileWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/storage-profiles/{id}"),
                ))
                .await?;
            Ok(wire.into())
        })
    }

    fn create_storage_profile(
        &self,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/storage-profiles").json(&req)?;
            let wire: StorageProfileWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }

    fn update_storage_profile(
        &self,
        id: i64,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Put,
                format!("/api/storage-profiles/{id}"),
            )
            .json(&req)?;
            let wire: StorageProfileWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }

    fn delete_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/storage-profiles/{id}"),
                ))
                .await
        })
    }

    fn test_storage_profile_draft(
        &self,
        req: StorageProfileRequest,
        profile_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let body = StorageDraftTestBody {
                profile_id,
                base: req,
            };
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/storage-profiles/test")
                .json(&body)?;
            let wire: MessageWire = client.send_json(spec).await?;
            Ok(wire.message)
        })
    }

    fn test_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: MessageWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/storage-profiles/{id}/test"),
                ))
                .await?;
            Ok(wire.message)
        })
    }

    // ── Backups ──────────────────────────────────────────────────────────────

    fn list_backup_tasks(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupTask>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/backups")
                .query_opt_display("connectionId", conn_id);
            client.send_json(spec).await
        })
    }

    fn create_backup_task(&self, req: BackupTaskRequest) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/backups").json(&req)?;
            client.send_json(spec).await
        })
    }

    fn update_backup_task(
        &self,
        id: i64,
        req: BackupTaskRequest,
    ) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Put, format!("/api/backups/{id}")).json(&req)?;
            client.send_json(spec).await
        })
    }

    fn delete_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/backups/{id}"),
                ))
                .await
        })
    }

    fn toggle_backup_task(&self, id: i64, enabled: bool) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Patch, format!("/api/backups/{id}/enabled"))
                    .json(&json!({ "enabled": enabled }))?;
            client.send_json(spec).await
        })
    }

    fn run_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: BackupRunWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/backups/{id}/run"),
                ))
                .await?;
            client.remember_backup_history_task(wire.execution.id, wire.execution.task_id);
            Ok(wire.execution)
        })
    }

    fn list_backup_history(
        &self,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupHistoryRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let page_size = limit.clamp(1, 1000);
            let spec = if let Some(tid) = task_id {
                HttpRequestSpec::new(HttpMethod::Get, format!("/api/backups/{tid}/history"))
                    .query("page", "0")
                    .query("pageSize", page_size.to_string())
            } else {
                HttpRequestSpec::new(HttpMethod::Get, "/api/backups/history")
                    .query("page", "0")
                    .query("pageSize", page_size.to_string())
            };
            let page: PagedItemsWire<BackupHistoryRecord> = client.send_json(spec).await?;
            for row in &page.items {
                client.remember_backup_history_task(row.id, row.task_id);
            }
            Ok(page.items)
        })
    }

    fn delete_backup_history(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/backups/history/{history_id}"),
                ))
                .await
        })
    }

    fn verify_backup(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupVerificationResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let task_id = client.resolve_backup_task_id(history_id).await?;
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/backups/{task_id}/history/{history_id}/verify"),
                ))
                .await
        })
    }

    fn cancel_backup_task(&self, task_id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move { client.cancel_operation(format!("backup:{task_id}")).await })
    }

    fn retry_backup_upload(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let task_id = client.resolve_backup_task_id(history_id).await?;
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/backups/{task_id}/history/{history_id}/retry-upload"),
                ))
                .await
        })
    }

    fn download_backup(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let client = self.clone();
        box_client_future(async move {
            let task_id = client.resolve_backup_task_id(history_id).await?;
            let resp = client
                .send_raw(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/backups/{task_id}/history/{history_id}/download"),
                ))
                .await?;
            Ok(response_to_downloaded_file(
                resp,
                &format!("backup-{history_id}.sql"),
            ))
        })
    }

    fn prune_backup_task(&self, task_id: i64) -> ClientFuture<'_, ZqlResult<usize>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: BackupPruneWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/backups/{task_id}/prune"),
                ))
                .await?;
            Ok(wire.pruned)
        })
    }

    // ── Restore ──────────────────────────────────────────────────────────────

    fn upload_restore_file(
        &self,
        file: FileSource,
        source_db_type: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RestoreUploadRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let (file_name, bytes) = resolve_file_source(file)?;
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/restores/uploads")
                .query("filename", file_name)
                .query_opt("sourceDbType", source_db_type)
                .binary(bytes, "application/octet-stream");
            let wire: RestoreUploadWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }

    fn preflight_restore(
        &self,
        req: RestorePreflightRequest,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        self.preflight_restore_with_options(req, None)
    }

    fn preflight_restore_with_options(
        &self,
        req: RestorePreflightRequest,
        native_options: Option<RestoreNativeOptions>,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let native = native_options.unwrap_or_default();
            let effective_file_format = native.file_format.clone().or(req.file_format.clone());
            let ns_map = parse_namespace_mapping_json(req.namespace_mapping.as_deref());
            let conflict_mode = req.conflict_mode.map(restore_conflict_code);
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/restores/preflight").json(
                &json!({
                    "sourceKind": req.source_kind,
                    "sourceId": req.source_id,
                    "targetConnectionId": req.target_connection_id,
                    "sourceDbType": req.source_db_type,
                    "fileFormat": effective_file_format,
                    "namespaceMapping": ns_map,
                    "conflictMode": conflict_mode,
                    "nativeConnectName": native.native_connect_name,
                    "schemaName": native.schema_name,
                    "useNativeTool": native.use_native_tool,
                }),
            )?;
            let resp: RestorePreflightResponse = client.send_json(spec).await?;
            if resp.valid && !resp.plan_token.is_empty() {
                client.remember_restore_plan(
                    &req.source_kind,
                    req.source_id,
                    req.target_connection_id,
                    CachedRestorePlan {
                        plan_token: resp.plan_token.clone(),
                        source_db_type: req.source_db_type,
                        file_format: effective_file_format,
                    },
                );
            }
            Ok(resp)
        })
    }

    fn start_restore(
        &self,
        req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        self.start_restore_with_mode(req, native_options, unscoped_confirmed, true)
    }

    fn start_restore_with_mode(
        &self,
        req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
        _submit_background: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let native = native_options.unwrap_or_default();
            let ns_map = parse_namespace_mapping_json(req.namespace_mapping.as_deref());

            let run_preflight = |source_db_type: Option<String>, file_format: Option<String>| {
                let client = client.clone();
                let source_kind = req.source_kind.clone();
                let source_id = req.source_id;
                let target_conn_id = req.target_connection_id;
                let conflict_mode = req.conflict_mode.clone();
                let ns_map = ns_map.clone();
                let native_connect_name = native.native_connect_name.clone();
                let schema_name = native.schema_name.clone();
                let use_native_tool = native.use_native_tool;
                async move {
                    let pre_spec =
                        HttpRequestSpec::new(HttpMethod::Post, "/api/restores/preflight").json(
                            &json!({
                                "sourceKind": source_kind,
                                "sourceId": source_id,
                                "targetConnectionId": target_conn_id,
                                "sourceDbType": source_db_type,
                                "fileFormat": file_format,
                                "conflictMode": conflict_mode,
                                "namespaceMapping": ns_map,
                                "nativeConnectName": native_connect_name,
                                "schemaName": schema_name,
                                "useNativeTool": use_native_tool,
                            }),
                        )?;
                    let pre: RestorePreflightResponse = client.send_json(pre_spec).await?;
                    if !pre.valid || pre.plan_token.is_empty() {
                        return Err(ZqlError::conflict(
                            ErrorCode::RestoreConfirmationRequired,
                            ClientMsg::RestorePlanMissing.text(),
                        ));
                    }
                    let plan = CachedRestorePlan {
                        plan_token: pre.plan_token,
                        source_db_type,
                        file_format,
                    };
                    client.remember_restore_plan(
                        &source_kind,
                        source_id,
                        target_conn_id,
                        plan.clone(),
                    );
                    Ok(plan)
                }
            };

            let (mut plan_token, source_db_type, file_format, had_cached_plan) =
                match client.peek_restore_plan(
                    &req.source_kind,
                    req.source_id,
                    req.target_connection_id,
                ) {
                    Some(cached) => (
                        cached.plan_token,
                        cached.source_db_type,
                        native.file_format.clone().or(cached.file_format),
                        true,
                    ),
                    None => {
                        let plan = run_preflight(None, native.file_format.clone()).await?;
                        (plan.plan_token, plan.source_db_type, plan.file_format, false)
                    }
                };

            let build_start_spec = |token: &str| {
                HttpRequestSpec::new(HttpMethod::Post, "/api/restores")
                    .prod_confirmation(req.production_confirmation.as_deref())
                    .json(&json!({
                        "sourceKind": req.source_kind,
                        "sourceId": req.source_id,
                        "targetConnectionId": req.target_connection_id,
                        "sourceDbType": source_db_type,
                        "conflictMode": req.conflict_mode,
                        "namespaceMapping": ns_map,
                        "productionConfirmation": req.production_confirmation,
                        "planToken": token,
                        "fileFormat": file_format,
                        "nativeConnectName": native.native_connect_name,
                        "schemaName": native.schema_name,
                        "useNativeTool": native.use_native_tool,
                        "unscopedMutationConfirmed": unscoped_confirmed,
                    }))
            };

            let first_attempt: ZqlResult<RestoreJobWire> =
                client.send_json(build_start_spec(&plan_token)?).await;
            let wire = match first_attempt {
                Ok(wire) => wire,
                Err(err)
                    if had_cached_plan && err.code == ErrorCode::RestoreConfirmationRequired =>
                {
                    let refreshed =
                        run_preflight(source_db_type.clone(), file_format.clone()).await?;
                    plan_token = refreshed.plan_token;
                    client.send_json(build_start_spec(&plan_token)?).await?
                }
                Err(err) => return Err(err),
            };
            client.forget_restore_plan(&req.source_kind, req.source_id, req.target_connection_id);
            Ok(wire.into())
        })
    }

    fn list_restore_jobs(&self, limit: usize) -> ClientFuture<'_, ZqlResult<Vec<RestoreJobRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let page: PagedItemsWire<RestoreJobWire> = client
                .send_json(
                    HttpRequestSpec::new(HttpMethod::Get, "/api/restores")
                        .query("page", "0")
                        .query("pageSize", limit.clamp(1, 1000).to_string()),
                )
                .await?;
            Ok(page.items.into_iter().map(Into::into).collect())
        })
    }

    fn get_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: RestoreJobWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/restores/{id}"),
                ))
                .await?;
            Ok(wire.into())
        })
    }

    fn cancel_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: RestoreJobWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/restores/{id}/cancel"),
                ))
                .await?;
            Ok(wire.into())
        })
    }

    // ── Scheduled Queries ────────────────────────────────────────────────────

    fn list_scheduled_queries(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/scheduled-queries")
                .query_opt_display("connectionId", conn_id);
            client.send_json(spec).await
        })
    }

    fn create_scheduled_query(
        &self,
        req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/scheduled-queries")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn update_scheduled_query(
        &self,
        id: i64,
        req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Put,
                format!("/api/scheduled-queries/{id}"),
            )
            .prod_confirmation(req.production_confirmation.as_deref())
            .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn delete_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/scheduled-queries/{id}"),
                ))
                .await
        })
    }

    fn toggle_scheduled_query(
        &self,
        id: i64,
        enabled: bool,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let patch_spec = HttpRequestSpec::new(
                HttpMethod::Patch,
                format!("/api/scheduled-queries/{id}/enabled"),
            )
            .query("enabled", enabled.to_string())
            .prod_confirmation(production_confirmation.as_deref());
            match client.send_json(patch_spec).await {
                Ok(rec) => Ok(rec),
                Err(err)
                    if enabled
                        && production_confirmation.is_some()
                        && err.code == ErrorCode::ProductionConfirmationRequired =>
                {
                    let all = client.list_scheduled_queries(None).await?;
                    let existing = all
                        .into_iter()
                        .find(|t| t.id == id)
                        .ok_or(err)?;
                    let update_req = ScheduledQueryCreateRequest {
                        connection_id: existing.connection_id,
                        name: existing.name,
                        sql_text: existing.sql_text,
                        export_format: existing
                            .export_format
                            .parse()
                            .unwrap_or(zql_core::ExportFormat::Csv),
                        cron: existing.cron,
                        schedule_zone: Some(existing.schedule_zone),
                        enabled: true,
                        production_confirmation,
                        actor: None,
                    };
                    client.update_scheduled_query(id, update_req).await
                }
                Err(err) => Err(err),
            }
        })
    }

    fn run_scheduled_query(
        &self,
        id: i64,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRunRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/scheduled-queries/{id}/run"),
            )
            .prod_confirmation(production_confirmation.as_deref());
            let wire: ScheduledQueryRunEnvelopeWire = client.send_json(spec).await?;
            client.remember_scheduled_run_task(wire.run.id, wire.run.task_id);
            Ok(wire.run)
        })
    }

    fn cancel_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/scheduled-queries/{id}/cancel"),
                ))
                .await?;
            Ok(true)
        })
    }

    fn list_scheduled_query_runs(
        &self,
        conn_id: Option<i64>,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRunRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = if let Some(tid) = task_id {
                HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/scheduled-queries/{tid}/runs"),
                )
                .query("limit", limit.clamp(1, 1000).to_string())
            } else {
                HttpRequestSpec::new(HttpMethod::Get, "/api/scheduled-queries/runs")
                    .query_opt_display("connectionId", conn_id)
                    .query("limit", limit.clamp(1, 1000).to_string())
            };
            let runs: Vec<ScheduledQueryRunRecord> = client.send_json(spec).await?;
            for run in &runs {
                client.remember_scheduled_run_task(run.id, run.task_id);
            }
            Ok(runs)
        })
    }

    fn download_scheduled_query_run(
        &self,
        run_id: i64,
    ) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let client = self.clone();
        box_client_future(async move {
            let task_id = client.resolve_scheduled_run_task_id(run_id).await?;
            let resp = client
                .send_raw(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/scheduled-queries/{task_id}/runs/{run_id}/download"),
                ))
                .await?;
            Ok(response_to_downloaded_file(
                resp,
                &format!("scheduled-run-{run_id}.dat"),
            ))
        })
    }

    // ── Schema / Data Diff & Snapshots ───────────────────────────────────────

    fn compare_schema_diff(
        &self,
        req: SchemaDiffRequest,
        options: SchemaDiffOptions,
    ) -> ClientFuture<'_, ZqlResult<SchemaDiffResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/schema-diff").json(
                &SchemaDiffCompareRequest { base: req, options },
            )?;
            client.send_json(spec).await
        })
    }

    fn compare_data_diff(
        &self,
        req: DataDiffRequest,
    ) -> ClientFuture<'_, ZqlResult<DataDiffResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/schema-diff/data").json(
                &json!({
                    "sourceConnectionId": req.source_connection_id,
                    "sourceSchema": req.source_schema,
                    "sourceTable": req.source_table,
                    "targetConnectionId": req.target_connection_id,
                    "targetSchema": req.target_schema,
                    "targetTable": req.target_table,
                    "includeDeletes": req.include_delete,
                    "maxRows": req.max_rows,
                }),
            )?;
            let wire: DataDiffWire = client.send_json(spec).await?;
            let key_columns = wire.key_columns;
            let changes = wire
                .rows
                .into_iter()
                .map(|row| {
                    let kind = match row.change.as_str() {
                        "ONLY_IN_SOURCE" => "SOURCE_ONLY",
                        "ONLY_IN_TARGET" => "TARGET_ONLY",
                        _ => "MODIFIED",
                    }
                    .to_string();
                    let key: Vec<(String, CellValue)> = key_columns
                        .iter()
                        .zip(row.key)
                        .map(|(k, v)| (k.clone(), CellValue::from(v)))
                        .collect();
                    let build_map = |vals: Vec<Option<String>>| -> HashMap<String, CellValue> {
                        row.columns
                            .iter()
                            .zip(vals)
                            .map(|(c, v)| {
                                (
                                    c.clone(),
                                    v.map(CellValue::from).unwrap_or(CellValue::Null),
                                )
                            })
                            .collect()
                    };
                    let source_values = if kind == "TARGET_ONLY" {
                        None
                    } else {
                        Some(build_map(row.source_values))
                    };
                    let target_values = if kind == "SOURCE_ONLY" {
                        None
                    } else {
                        Some(build_map(row.target_values))
                    };
                    let changed_columns = if kind == "MODIFIED" {
                        row.columns
                    } else {
                        Vec::new()
                    };
                    DataDiffRowChange {
                        key,
                        kind,
                        source_values,
                        target_values,
                        changed_columns,
                    }
                })
                .collect();

            Ok(DataDiffResponse {
                key_columns,
                compared_columns: wire.columns,
                skipped_columns: Vec::new(),
                warnings: wire.warnings,
                source_only_count: wire.summary.only_in_source,
                target_only_count: wire.summary.only_in_target,
                modified_count: wire.summary.different,
                identical_count: wire.summary.identical,
                changes,
                sync_script: wire.script.join("\n"),
                truncated: wire.truncated,
            })
        })
    }

    fn capture_schema_snapshot(
        &self,
        conn_id: i64,
        schema: String,
        label: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SnapshotCaptureOutcome>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/schema-snapshots").json(
                &json!({
                    "connectionId": conn_id,
                    "schemaName": schema,
                    "label": label,
                }),
            )?;
            let wire: SnapshotCaptureWire = client.send_json(spec).await?;
            Ok(SnapshotCaptureOutcome {
                result: SchemaSnapshotCaptureResult {
                    snapshot: wire.snapshot.into(),
                    deduplicated: !wire.changed,
                },
                warnings: wire.warnings,
            })
        })
    }

    fn list_schema_snapshots(
        &self,
        conn_id: i64,
        schema: Option<String>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/schema-snapshots")
                .query("connectionId", conn_id.to_string())
                .query_opt("schemaName", schema)
                .query("limit", limit.clamp(1, 200).to_string());
            let rows: Vec<SnapshotSummaryWire> = client.send_json(spec).await?;
            Ok(rows.into_iter().map(Into::into).collect())
        })
    }

    fn delete_schema_snapshot(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/schema-snapshots/{id}"),
                ))
                .await
        })
    }

    fn check_schema_drift(
        &self,
        _conn_id: i64,
        baseline_id: i64,
        target_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<SchemaDriftResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(
                HttpMethod::Get,
                format!("/api/schema-snapshots/{baseline_id}/drift"),
            )
            .query_opt_display("targetSnapshotId", target_id);
            let wire: SchemaDriftWire = client.send_json(spec).await?;
            let migration_script = wire
                .tables
                .iter()
                .flat_map(|t| t.ddl_statements.iter().cloned())
                .collect::<Vec<_>>()
                .join("\n");
            Ok(SchemaDriftResponse {
                baseline_id: wire.baseline.id,
                captured_at: wire.baseline.captured_at,
                diff: SchemaDiffResponse {
                    added_tables: wire.summary.only_in_source,
                    removed_tables: wire.summary.only_in_target,
                    modified_tables: wire.summary.different,
                    identical_tables: wire.summary.identical,
                    items: wire.tables,
                    migration_script,
                    warnings: Vec::new(),
                },
                warnings: wire.warnings,
                audit_events: wire.audit_events,
                audit_notice: String::new(),
            })
        })
    }

    fn list_snapshot_targets(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotTargetRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/schema-snapshots/targets")
                .query("connectionId", conn_id.to_string());
            client.send_json(spec).await
        })
    }

    fn save_snapshot_target(
        &self,
        req: SnapshotTargetSaveRequest,
    ) -> ClientFuture<'_, ZqlResult<SchemaSnapshotTargetRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/schema-snapshots/targets")
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn delete_snapshot_target(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/schema-snapshots/targets/{id}"),
                ))
                .await
        })
    }

    // ── Data Search & Transfer ───────────────────────────────────────────────

    fn search_data(
        &self,
        req: DataSearchRequest,
        exact: bool,
    ) -> ClientFuture<'_, ZqlResult<DataSearchResponse>> {
        let client = self.clone();
        box_client_future(async move {
            let mut body = serde_json::to_value(&req).unwrap_or_else(|_| json!({}));
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "mode".to_string(),
                    Value::String(if exact { "EQUALS" } else { "CONTAINS" }.to_string()),
                );
            }
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/search")
                .prod_confirmation(req.production_confirmation.as_deref())
                .json(&body)?;
            let wire: DataSearchWire = client.send_json(spec).await?;
            let hits = wire
                .tables
                .into_iter()
                .map(|t| {
                    let cols: Vec<String> = t.columns.iter().map(|c| c.column.clone()).collect();
                    let sample_row: Vec<CellValue> =
                        t.columns.into_iter().map(|c| CellValue::from(c.sample)).collect();
                    let sample_rows = if sample_row.is_empty() {
                        Vec::new()
                    } else {
                        vec![sample_row]
                    };
                    DataSearchTableHit {
                        table_name: t.table_name,
                        matched_columns: cols.clone(),
                        sample_rows,
                        columns: cols,
                        truncated_rows: t.truncated,
                        drill_down_sql: t.sql,
                    }
                })
                .collect();
            Ok(DataSearchResponse {
                keyword: wire.keyword,
                scanned_tables: wire.scanned_tables,
                total_tables: wire.total_tables,
                complete: wire.complete,
                stop_reason: wire.stop_reason,
                warnings: wire.warnings,
                hits,
                elapsed_ms: 0,
            })
        })
    }

    fn prepare_data_transfer(
        &self,
        req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferPreparedTask>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/transfer/prepare")
                .prod_confirmation(req.target_production_confirmation.as_deref())
                .source_prod_confirmation(req.source_production_confirmation.as_deref())
                .json(&req)?;
            let wire: DataTransferPreparedWire = client.send_json(spec).await?;
            Ok(DataTransferPreparedTask {
                execution: wire.execution.into(),
                rows_staged: wire.rows_staged,
                matched_columns: wire.matched_columns,
                skipped_source_columns: wire.skipped_source_columns,
                file_path: wire.file_path,
                file_size: wire.file_size,
                elapsed_ms: wire.elapsed_ms,
            })
        })
    }

    fn execute_data_transfer(
        &self,
        req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferResult>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/data/transfer")
                .prod_confirmation(req.target_production_confirmation.as_deref())
                .source_prod_confirmation(req.source_production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    // ── Database Migration ───────────────────────────────────────────────────

    fn migration_dialects(&self) -> ClientFuture<'_, ZqlResult<Vec<MigrationDialectSupport>>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: PagedItemsWire<MigrationDialectSupport> = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    "/api/migrations/dialects",
                ))
                .await?;
            Ok(wire.items)
        })
    }

    fn assess_migration(
        &self,
        req: MigrationAssessRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationAssessment>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/migrations/assess")
                .prod_confirmation(req.options.production_confirmation.as_deref())
                .source_prod_confirmation(req.options.source_production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn start_direct_migration(
        &self,
        req: DirectMigrationRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/migrations")
                .prod_confirmation(req.options.production_confirmation.as_deref())
                .source_prod_confirmation(req.options.source_production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn start_export_artifact(
        &self,
        req: ExportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/migrations/export")
                .source_prod_confirmation(req.options.source_production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn start_import_artifact(
        &self,
        req: ImportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/migrations/import")
                .prod_confirmation(req.options.production_confirmation.as_deref())
                .json(&req)?;
            client.send_json(spec).await
        })
    }

    fn list_migration_jobs(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationJobRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Get, "/api/migrations")
                .query("limit", limit.clamp(1, 500).to_string());
            client.send_json(spec).await
        })
    }

    fn get_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<MigrationJobRecord>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/migrations/{id}"),
                ))
                .await
        })
    }

    fn list_migration_items(
        &self,
        job_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationItemRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/migrations/{job_id}/items"),
                ))
                .await
        })
    }

    fn list_migration_artifacts(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationArtifactRecord>>> {
        let client = self.clone();
        box_client_future(async move {
            let page: PagedItemsWire<MigrationArtifactWire> = client
                .send_json(
                    HttpRequestSpec::new(HttpMethod::Get, "/api/migrations/artifacts")
                        .query("page", "0")
                        .query("pageSize", limit.clamp(1, 500).to_string()),
                )
                .await?;
            Ok(page.items.into_iter().map(Into::into).collect())
        })
    }

    fn delete_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            client
                .send_empty(HttpRequestSpec::new(
                    HttpMethod::Delete,
                    format!("/api/migrations/artifacts/{id}"),
                ))
                .await
        })
    }

    fn download_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        let client = self.clone();
        box_client_future(async move {
            let resp = client
                .send_raw(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/migrations/artifacts/{id}/download"),
                ))
                .await?;
            Ok(response_to_downloaded_file(
                resp,
                &format!("migration-{id}.zqlpkg"),
            ))
        })
    }

    fn upload_migration_artifact(
        &self,
        file: FileSource,
    ) -> ClientFuture<'_, ZqlResult<MigrationArtifactRecord>> {
        let client = self.clone();
        box_client_future(async move {
            let (file_name, bytes) = resolve_file_source(file)?;
            let spec = HttpRequestSpec::new(HttpMethod::Post, "/api/migrations/artifacts/upload")
                .query("filename", file_name)
                .binary(bytes, "application/octet-stream");
            let wire: MigrationArtifactWire = client.send_json(spec).await?;
            Ok(wire.into())
        })
    }

    fn cancel_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        let client = self.clone();
        box_client_future(async move {
            let wire: MigrationCancelWire = client
                .send_json(HttpRequestSpec::new(
                    HttpMethod::Post,
                    format!("/api/migrations/jobs/{id}/cancel"),
                ))
                .await?;
            Ok(wire.cancel_requested)
        })
    }

    fn retry_migration_job(
        &self,
        id: i64,
        source_confirmation: Option<String>,
        target_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        let client = self.clone();
        box_client_future(async move {
            let spec = HttpRequestSpec::new(HttpMethod::Post, format!("/api/migrations/{id}/retry"))
                .prod_confirmation(target_confirmation.as_deref())
                .source_prod_confirmation(source_confirmation.as_deref())
                .json(&json!({
                    "sourceProductionConfirmation": source_confirmation,
                    "targetProductionConfirmation": target_confirmation,
                }))?;
            client.send_json(spec).await
        })
    }

    fn verify_migration_job(
        &self,
        id: i64,
        level: VerificationLevel,
    ) -> ClientFuture<'_, ZqlResult<MigrationVerificationReport>> {
        let client = self.clone();
        box_client_future(async move {
            let spec =
                HttpRequestSpec::new(HttpMethod::Post, format!("/api/migrations/{id}/verify"))
                    .json(&json!({ "level": level.as_str() }))?;
            client.send_json(spec).await
        })
    }

    fn migration_report_markdown(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>> {
        let client = self.clone();
        box_client_future(async move {
            let resp = client
                .send_raw(HttpRequestSpec::new(
                    HttpMethod::Get,
                    format!("/api/migrations/{id}/report"),
                ))
                .await?;
            Ok(String::from_utf8_lossy(&resp.body).into_owned())
        })
    }

    // ── Active Database Sessions ─────────────────────────────────────────────

    fn inspect_sessions(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<SessionOverview>> {
        let client = self.clone();
        box_client_future(async move {
            let page: DatabaseSessionPage = client
                .send_json(
                    HttpRequestSpec::new(HttpMethod::Get, "/api/sessions")
                        .query("connectionId", conn_id.to_string()),
                )
                .await?;
            let blocking = zql_core::blocking_chain::analyze_blocking(&page.sessions, &page.blocks);
            Ok(SessionOverview { page, blocking })
        })
    }

    fn kill_session(
        &self,
        conn_id: i64,
        session_id: String,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>> {
        let client = self.clone();
        box_client_future(async move {
            let encoded = percent_encode(&session_id);
            let spec = HttpRequestSpec::new(
                HttpMethod::Post,
                format!("/api/sessions/{encoded}/kill"),
            )
            .query("connectionId", conn_id.to_string())
            .prod_confirmation(production_confirmation.as_deref());
            client.send_empty(spec).await
        })
    }
}
