//! `WorkbenchClient` 门面与 10 大业务子域 Trait 契约。
//!
//! 桌面端 `LocalWorkbenchClient`（进程内直调 `AppServices`，零 HTTP 回环）与 Web 端
//! `HttpWorkbenchClient`（`fetch` + `EventSource` 对接 `zql-server` REST/SSE）均实现本套契约。

use crate::dto::*;
use crate::platform::ExportTarget;
use crate::{ClientEventStream, ClientFuture, MaybeSend, MaybeSync};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Optional callback invoked when any backend call fails with HTTP 401 (session expired /
/// authentication required) so the workbench shell can transition back to the login gate.
#[cfg(not(target_family = "wasm"))]
pub type AuthExpiredListener = Arc<dyn Fn() + Send + Sync + 'static>;
#[cfg(target_family = "wasm")]
pub type AuthExpiredListener = Arc<dyn Fn() + 'static>;

/// Unified facade exposing all 10 backend domains to GPUI UI crates.
pub trait WorkbenchClient: MaybeSend + MaybeSync + 'static {
    fn auth(&self) -> &dyn AuthApi;
    fn system(&self) -> &dyn SystemApi;
    fn connections(&self) -> &dyn ConnectionsApi;
    fn metadata(&self) -> &dyn MetadataApi;
    fn sql(&self) -> &dyn SqlApi;
    fn table_data(&self) -> &dyn TableDataApi;
    fn ops(&self) -> &dyn OpsApi;
    fn admin(&self) -> &dyn AdminApi;
    fn preferences(&self) -> &dyn PreferencesApi;
    fn events(&self) -> &dyn EventStreamApi;

    /// Register or clear a global listener notified when an authenticated request receives HTTP
    /// 401 (`AuthRequired`). Desktop/local clients default to a no-op.
    fn set_on_auth_expired(&self, _listener: Option<AuthExpiredListener>) {}
}

// ── 1. Auth ──────────────────────────────────────────────────────────────────

pub trait AuthApi: MaybeSend + MaybeSync {
    fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>>;
    fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>>;
    fn login(&self, username: String, password: String) -> ClientFuture<'_, ZqlResult<LoginResult>>;
    fn logout(&self) -> ClientFuture<'_, ZqlResult<()>>;
}

// ── 2. System & Drivers ──────────────────────────────────────────────────────

pub trait SystemApi: MaybeSend + MaybeSync {
    fn info(&self) -> ClientFuture<'_, ZqlResult<SystemInfo>>;
    fn driver_overview(&self) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>>;
    fn install_driver(
        &self,
        db_type: Option<DbType>,
        component: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverInstallHandle>>;
    fn import_driver_jar(
        &self,
        db_type: DbType,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverComponentState>>;
    fn import_jre_archive(
        &self,
        file_name: String,
        bytes: Vec<u8>,
        expected_sha256: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>>;
    /// Desktop-only capability (`capabilities.local_filesystem == true`).
    fn import_jre_directory(
        &self,
        path: PathBuf,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>>;
}

// ── 3. Connections & Pools ───────────────────────────────────────────────────

pub trait ConnectionsApi: MaybeSend + MaybeSync {
    fn list(&self) -> ClientFuture<'_, ZqlResult<Vec<ConnectionProfile>>>;
    fn get(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionDetail>>;
    fn create(&self, req: ConnectionRequest) -> ClientFuture<'_, ZqlResult<ConnectionProfile>>;
    fn update(
        &self,
        id: i64,
        req: ConnectionRequest,
    ) -> ClientFuture<'_, ZqlResult<ConnectionProfile>>;
    fn delete(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn test_draft(
        &self,
        req: TestConnectionRequest,
        editing_connection_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>>;
    fn test_saved(&self, id: i64) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>>;
    fn server_info(&self, id: i64) -> ClientFuture<'_, ZqlResult<DatabaseServerInfo>>;
    fn capabilities(&self, id: i64) -> ClientFuture<'_, ZqlResult<CapabilityReport>>;
    fn pool_overview(&self) -> ClientFuture<'_, ZqlResult<ConnectionPoolOverview>>;
    fn pool_settings(&self) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>>;
    fn update_pool_settings(
        &self,
        maximum_pool_size: i32,
    ) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>>;
    fn evict_pool(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn reap_idle_pools(&self) -> ClientFuture<'_, ZqlResult<PoolReapReport>>;
    fn has_active_tasks(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>>;
}

// ── 4. Metadata, Table Design, Schema Objects & Routines ─────────────────────

pub trait MetadataApi: MaybeSend + MaybeSync {
    fn namespaces(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<Vec<String>>>;
    fn objects_page(
        &self,
        conn_id: i64,
        query: ObjectPageQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectPage>>;
    fn complete_schema_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompleteSchemaCatalog>>;
    fn object_remarks(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<String, String>>>;
    fn object_detail(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<ObjectDetail>>;
    fn incoming_foreign_keys(
        &self,
        _conn_id: i64,
        _schema: Option<String>,
        _table: String,
    ) -> ClientFuture<'_, ZqlResult<Vec<ForeignKeyInfo>>> {
        crate::box_client_future(async { Ok(Vec::new()) })
    }
    fn object_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>>;
    fn object_row_count(
        &self,
        conn_id: i64,
        schema: Option<String>,
        name: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>>;
    fn search_objects(
        &self,
        conn_id: i64,
        query: ObjectSearchQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectSearchResult>>;
    fn completion_catalog(
        &self,
        conn_id: i64,
        schema: Option<String>,
        refresh: bool,
    ) -> ClientFuture<'_, ZqlResult<CompletionCatalog>>;
    fn mysql_table_properties(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<MySqlTableProperties>>;
    fn oracle_table_storage(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
    ) -> ClientFuture<'_, ZqlResult<OracleTableStorage>>;
    fn invalidate_connection(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn invalidate_schema(
        &self,
        conn_id: i64,
        schema: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>>;
    fn preview_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn execute_design(
        &self,
        conn_id: i64,
        req: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn preview_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn preview_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        _expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.preview_table_lifecycle(conn_id, action)
    }
    fn execute_table_lifecycle(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn execute_table_lifecycle_checked(
        &self,
        conn_id: i64,
        action: TableLifecycleAction,
        production_confirmation: Option<String>,
        _expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        self.execute_table_lifecycle(conn_id, action, production_confirmation)
    }
    fn preview_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn execute_mysql_properties(
        &self,
        conn_id: i64,
        change: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>>;
    fn list_schema_objects(
        &self,
        conn_id: i64,
        schema: Option<String>,
        kind: Option<SchemaObjectKind>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaObjectSummary>>>;
    fn schema_object_detail(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectDetail>>;
    fn schema_object_template(
        &self,
        conn_id: i64,
        kind: SchemaObjectKind,
        schema: Option<String>,
        name: String,
    ) -> ClientFuture<'_, ZqlResult<String>>;
    fn preview_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>>;
    fn preview_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        _expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.preview_schema_object_lifecycle(conn_id, req, target_table)
    }
    fn execute_schema_object_lifecycle(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>>;
    fn execute_schema_object_lifecycle_checked(
        &self,
        conn_id: i64,
        req: SchemaObjectLifecycleRequest,
        target_table: Option<String>,
        _expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        self.execute_schema_object_lifecycle(conn_id, req, target_table)
    }
    fn invoke_routine(
        &self,
        req: RoutineInvokeRequest,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>>;
    fn invoke_routine_checked(
        &self,
        req: RoutineInvokeRequest,
        _expected_structure_version: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        self.invoke_routine(req)
    }
    fn export_schema_ddl(
        &self,
        conn_id: i64,
        schema: Option<String>,
        objects: Option<Vec<String>>,
    ) -> ClientFuture<'_, ZqlResult<SchemaExportResponse>>;
}

// ── 5. SQL Workbench, Manual Transactions, History, Snippets & Scripts ───────

pub trait SqlApi: MaybeSend + MaybeSync {
    fn parse_parameters(&self, sql: String) -> ClientFuture<'_, ZqlResult<Vec<String>>>;
    fn format_sql(
        &self,
        db_type: Option<DbType>,
        sql: String,
        options: SqlFormatOptions,
    ) -> ClientFuture<'_, ZqlResult<String>>;
    fn query_page(&self, req: SqlPageRequest) -> ClientFuture<'_, ZqlResult<SqlResult>>;
    fn execute(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<SqlResult>>;
    fn execute_multi(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<MultiSqlResult>>;
    fn execute_script(
        &self,
        req: SqlScriptRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlScriptResponse>>;
    fn explain(&self, req: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<ExplainResponse>>;
    fn cancel(&self, execution_id: String) -> ClientFuture<'_, ZqlResult<bool>>;
    fn begin_transaction(
        &self,
        conn_id: i64,
        schema: Option<String>,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>>;
    fn active_transaction(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Option<SqlTransactionInfo>>>;
    fn execute_in_transaction(
        &self,
        tx_id: String,
        req: SqlExecuteRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionScriptResponse>>;
    fn query_page_in_transaction(
        &self,
        tx_id: String,
        req: SqlPageRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlResult>>;
    fn commit_transaction(&self, tx_id: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>>;
    fn rollback_transaction(
        &self,
        tx_id: String,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>>;
    fn list_history(
        &self,
        query: SqlHistoryQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlHistoryRecord>>>;
    fn history_stats(&self, conn_id: Option<i64>) -> ClientFuture<'_, ZqlResult<SqlHistoryStats>>;
    fn list_snippets(
        &self,
        db_type: Option<String>,
        keyword: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlSnippetRecord>>>;
    fn create_snippet(
        &self,
        req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>>;
    fn update_snippet(
        &self,
        id: i64,
        req: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>>;
    fn delete_snippet(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn mark_snippet_used(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn list_file_executions(
        &self,
        conn_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlFileExecutionRecord>>>;
    fn get_file_execution(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>>;
    fn upload_sql_file(
        &self,
        conn_id: i64,
        schema: Option<String>,
        source: FileSource,
        delimiter: Option<String>,
        transaction_mode: ScriptTransactionMode,
        end_of_file_action: ScriptEofAction,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>>;
    fn start_file_execution(
        &self,
        id: i64,
        production_confirmation: Option<String>,
        unscoped_mutation_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>>;
    fn submit_command_window(
        &self,
        req: CommandWindowRequest,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>>;
    fn submit_script(
        &self,
        req: ScriptSubmitRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>>;
    fn command_log(
        &self,
        job_id: i64,
        after_seq: i64,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>>;
    fn cancel_file_execution(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>>;
    fn export_query(
        &self,
        req: QueryExportRequest,
        params: Option<HashMap<String, CellValue>>,
        target: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>>;
    /// Export a query result while registering an optional `execution_id` in the backend's active
    /// cancellation registry so [`Self::cancel`] can abort an in-flight export.
    fn export_query_cancellable(
        &self,
        req: QueryExportRequest,
        params: Option<HashMap<String, CellValue>>,
        target: ExportTarget,
        _execution_id: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        self.export_query(req, params, target)
    }
}

// ── 6. Table Browse, Inline Edit, Export & Import ────────────────────────────

pub trait TableDataApi: MaybeSend + MaybeSync {
    fn browse_table(&self, req: TableDataRequest) -> ClientFuture<'_, ZqlResult<TablePage>>;
    fn count_rows(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        timeout_secs: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>>;
    fn preview_changes(
        &self,
        batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataPreviewResponse>>;
    fn commit_changes(
        &self,
        batch: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataCommitResponse>>;
    fn fetch_conflict_row(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        row_locator: String,
    ) -> ClientFuture<'_, ZqlResult<Option<HashMap<String, CellValue>>>>;
    fn export_table(
        &self,
        req: TableExportRequest,
        target: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>>;
    fn preview_import_table(
        &self,
        req: ImportRequest,
    ) -> ClientFuture<'_, ZqlResult<TableImportPreview>>;
    fn import_table(&self, req: ImportRequest) -> ClientFuture<'_, ZqlResult<ImportResult>>;
    fn upload_import_file(
        &self,
        conn_id: i64,
        schema: Option<String>,
        table: String,
        kind: ImportUploadKind,
        conflict_mode: ImportConflictMode,
        file: FileSource,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>>;
}

// ── 7. Operations, Backup/Restore, Diff, Snapshots, Search, Transfer, Migration, Sessions ──

pub trait OpsApi: MaybeSend + MaybeSync {
    // Active operations & tooling
    fn active_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ActiveOperationsSnapshot>>;
    fn cancel_operation(&self, op_id: String) -> ClientFuture<'_, ZqlResult<bool>>;
    fn native_tools(&self) -> ClientFuture<'_, ZqlResult<NativeToolsResponse>>;
    fn preview_cron(
        &self,
        expr: String,
        zone: Option<String>,
        count: usize,
    ) -> ClientFuture<'_, ZqlResult<CronPreviewResponse>>;

    // Storage profiles
    fn list_storage_profiles(&self) -> ClientFuture<'_, ZqlResult<Vec<StorageProfileRecord>>>;
    fn get_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>>;
    fn create_storage_profile(
        &self,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>>;
    fn update_storage_profile(
        &self,
        id: i64,
        req: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>>;
    fn delete_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn test_storage_profile_draft(
        &self,
        req: StorageProfileRequest,
        profile_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<String>>;
    fn test_storage_profile(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>>;

    // Backups
    fn list_backup_tasks(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupTask>>>;
    fn create_backup_task(&self, req: BackupTaskRequest) -> ClientFuture<'_, ZqlResult<BackupTask>>;
    fn update_backup_task(
        &self,
        id: i64,
        req: BackupTaskRequest,
    ) -> ClientFuture<'_, ZqlResult<BackupTask>>;
    fn delete_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn toggle_backup_task(&self, id: i64, enabled: bool) -> ClientFuture<'_, ZqlResult<BackupTask>>;
    fn run_backup_task(&self, id: i64) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>>;
    fn list_backup_history(
        &self,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupHistoryRecord>>>;
    fn delete_backup_history(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn verify_backup(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupVerificationResponse>>;
    fn cancel_backup_task(&self, task_id: i64) -> ClientFuture<'_, ZqlResult<bool>>;
    fn retry_backup_upload(
        &self,
        history_id: i64,
    ) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>>;
    fn download_backup(&self, history_id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>>;
    fn prune_backup_task(&self, _task_id: i64) -> ClientFuture<'_, ZqlResult<usize>> {
        crate::box_client_future(async {
            Err(ZqlError::new(
                501,
                ErrorCode::BadRequest,
                crate::http::i18n::ClientMsg::OperationNotSupported.text(),
            ))
        })
    }

    // Restore
    fn upload_restore_file(
        &self,
        file: FileSource,
        source_db_type: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RestoreUploadRecord>>;
    fn preflight_restore(
        &self,
        req: RestorePreflightRequest,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>>;
    /// Run restore preflight inspection with optional native-tool options (`native_connect_name`,
    /// `schema_name`, `use_native_tool`) so remote servers bind `plan_token` to the exact native
    /// restore parameters later submitted to [`Self::start_restore`].
    fn preflight_restore_with_options(
        &self,
        req: RestorePreflightRequest,
        _native_options: Option<RestoreNativeOptions>,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        self.preflight_restore(req)
    }
    fn start_restore(
        &self,
        req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>>;
    /// Start a restore job with explicit foreground vs background submission (`submit_background`).
    fn start_restore_with_mode(
        &self,
        req: RestoreStartRequest,
        native_options: Option<RestoreNativeOptions>,
        unscoped_confirmed: bool,
        _submit_background: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        self.start_restore(req, native_options, unscoped_confirmed)
    }
    fn list_restore_jobs(&self, limit: usize) -> ClientFuture<'_, ZqlResult<Vec<RestoreJobRecord>>>;
    fn get_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>>;
    fn cancel_restore_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>>;

    // Scheduled queries
    fn list_scheduled_queries(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRecord>>>;
    fn create_scheduled_query(
        &self,
        req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>>;
    fn update_scheduled_query(
        &self,
        id: i64,
        req: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>>;
    fn delete_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn toggle_scheduled_query(
        &self,
        id: i64,
        enabled: bool,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>>;
    fn run_scheduled_query(
        &self,
        id: i64,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRunRecord>>;
    fn cancel_scheduled_query(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>>;
    fn list_scheduled_query_runs(
        &self,
        conn_id: Option<i64>,
        task_id: Option<i64>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRunRecord>>>;
    fn download_scheduled_query_run(
        &self,
        run_id: i64,
    ) -> ClientFuture<'_, ZqlResult<DownloadedFile>>;

    // Schema / Data Diff & Snapshots
    fn compare_schema_diff(
        &self,
        req: SchemaDiffRequest,
        options: SchemaDiffOptions,
    ) -> ClientFuture<'_, ZqlResult<SchemaDiffResponse>>;
    fn compare_data_diff(
        &self,
        req: DataDiffRequest,
    ) -> ClientFuture<'_, ZqlResult<DataDiffResponse>>;
    fn capture_schema_snapshot(
        &self,
        conn_id: i64,
        schema: String,
        label: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SnapshotCaptureOutcome>>;
    fn list_schema_snapshots(
        &self,
        conn_id: i64,
        schema: Option<String>,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotRecord>>>;
    fn delete_schema_snapshot(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn check_schema_drift(
        &self,
        conn_id: i64,
        baseline_id: i64,
        target_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<SchemaDriftResponse>>;
    fn list_snapshot_targets(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotTargetRecord>>>;
    fn save_snapshot_target(
        &self,
        req: SnapshotTargetSaveRequest,
    ) -> ClientFuture<'_, ZqlResult<SchemaSnapshotTargetRecord>>;
    fn delete_snapshot_target(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;

    // Data Search & Transfer
    fn search_data(
        &self,
        req: DataSearchRequest,
        exact: bool,
    ) -> ClientFuture<'_, ZqlResult<DataSearchResponse>>;
    fn prepare_data_transfer(
        &self,
        req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferPreparedTask>>;
    fn execute_data_transfer(
        &self,
        req: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferResult>>;

    // Database Migration
    fn migration_dialects(&self) -> ClientFuture<'_, ZqlResult<Vec<MigrationDialectSupport>>>;
    fn assess_migration(
        &self,
        req: MigrationAssessRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationAssessment>>;
    fn start_direct_migration(
        &self,
        req: DirectMigrationRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>>;
    fn start_export_artifact(
        &self,
        req: ExportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>>;
    fn start_import_artifact(
        &self,
        req: ImportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>>;
    fn list_migration_jobs(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationJobRecord>>>;
    fn get_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<MigrationJobRecord>>;
    fn list_migration_items(
        &self,
        job_id: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationItemRecord>>>;
    fn list_migration_artifacts(
        &self,
        limit: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationArtifactRecord>>>;
    fn delete_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn download_migration_artifact(&self, id: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>>;
    fn upload_migration_artifact(
        &self,
        _file: FileSource,
    ) -> ClientFuture<'_, ZqlResult<MigrationArtifactRecord>> {
        crate::box_client_future(async {
            Err(ZqlError::new(
                501,
                ErrorCode::BadRequest,
                crate::http::i18n::ClientMsg::OperationNotSupported.text(),
            ))
        })
    }
    fn cancel_migration_job(&self, id: i64) -> ClientFuture<'_, ZqlResult<bool>>;
    fn retry_migration_job(
        &self,
        id: i64,
        source_confirmation: Option<String>,
        target_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>>;
    fn verify_migration_job(
        &self,
        id: i64,
        level: VerificationLevel,
    ) -> ClientFuture<'_, ZqlResult<MigrationVerificationReport>>;
    fn migration_report_markdown(&self, id: i64) -> ClientFuture<'_, ZqlResult<String>>;

    // Active database sessions
    fn inspect_sessions(&self, conn_id: i64) -> ClientFuture<'_, ZqlResult<SessionOverview>>;
    fn kill_session(
        &self,
        conn_id: i64,
        session_id: String,
        production_confirmation: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>>;
}

// ── 8. Admin, MCP, Audit, Config Archive, RBAC & PAT ─────────────────────────

pub trait AdminApi: MaybeSend + MaybeSync {
    // MCP
    fn mcp_config(&self) -> ClientFuture<'_, ZqlResult<McpConfigView>>;
    fn update_mcp_config(
        &self,
        req: McpConfigUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<McpConfigView>>;
    fn set_mcp_status(&self, enabled: bool) -> ClientFuture<'_, ZqlResult<McpConfigView>>;
    fn create_mcp_agent(
        &self,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>>;
    fn update_mcp_agent(
        &self,
        id: i64,
        req: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentView>>;
    fn delete_mcp_agent(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn rotate_mcp_agent_key(
        &self,
        id: i64,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>>;

    // Audit
    fn query_audit_logs(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<AuditLogEntry>>>;
    fn get_audit_entry(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditLogEntry>>;
    fn get_audit_detail(&self, id: i64) -> ClientFuture<'_, ZqlResult<AuditDetailResponse>>;
    fn audit_facets(&self) -> ClientFuture<'_, ZqlResult<AuditFacets>>;
    fn verify_audit_chain(
        &self,
        from_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<AuditChainVerification>>;
    fn export_audit_csv(
        &self,
        query: AuditLogQuery,
    ) -> ClientFuture<'_, ZqlResult<AuditCsvExport>>;
    fn audit_alert_status(&self) -> ClientFuture<'_, ZqlResult<AlertStatus>>;
    fn test_audit_alert(&self) -> ClientFuture<'_, ZqlResult<()>>;

    // Config Archive
    fn export_config_archive(
        &self,
        passphrase: String,
        options: ConfigArchiveExportOptions,
    ) -> ClientFuture<'_, ZqlResult<EncryptedConfigArchive>>;
    fn import_config_archive(
        &self,
        archive: EncryptedConfigArchive,
        passphrase: String,
        options: ConfigArchiveImportOptions,
    ) -> ClientFuture<'_, ZqlResult<ConfigArchiveImportSummary>>;

    // RBAC Users / Groups / Policies / PAT
    fn list_users(&self) -> ClientFuture<'_, ZqlResult<Vec<AppUserRecord>>>;
    fn create_user(&self, input: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>>;
    fn update_user(&self, id: i64, input: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>>;
    fn delete_user(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn list_groups(&self) -> ClientFuture<'_, ZqlResult<Vec<UserGroupView>>>;
    fn create_group(&self, input: GroupInput) -> ClientFuture<'_, ZqlResult<UserGroupView>>;
    fn update_group(
        &self,
        id: i64,
        input: GroupInput,
    ) -> ClientFuture<'_, ZqlResult<UserGroupView>>;
    fn delete_group(&self, id: i64) -> ClientFuture<'_, ZqlResult<()>>;
    fn access_templates(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTemplate>>>;
    fn get_connection_policy(
        &self,
        conn_id: i64,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>>;
    fn save_connection_policy(
        &self,
        conn_id: i64,
        policy: AccessPolicy,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>>;
    fn my_permissions(
        &self,
        conn_ids: Vec<i64>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<i64, Vec<ConnectionPermission>>>>;
    fn list_my_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>>;
    fn create_my_token(
        &self,
        req: CreateTokenRequest,
    ) -> ClientFuture<'_, ZqlResult<CreatedAccessToken>>;
    fn revoke_my_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>>;
    fn list_token_connections(&self) -> ClientFuture<'_, ZqlResult<Vec<TokenConnectionItem>>>;
    fn update_token_scope(
        &self,
        id: String,
        req: TokenScopeUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<AccessTokenView>>;
    fn list_admin_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>>;
    fn admin_revoke_token(&self, id: String) -> ClientFuture<'_, ZqlResult<()>>;
}

// ── 9. User Preferences ──────────────────────────────────────────────────────

pub trait PreferencesApi: MaybeSend + MaybeSync {
    fn load(&self) -> ClientFuture<'_, ZqlResult<UserPreferences>>;
    fn save(&self, prefs: UserPreferences) -> ClientFuture<'_, ZqlResult<UserPreferences>>;
}

// ── 10. Real-Time Operation Events ───────────────────────────────────────────

pub trait EventStreamApi: MaybeSend + MaybeSync {
    fn subscribe_operations(
        &self,
        conn_id: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ClientEventStream>>;
}
