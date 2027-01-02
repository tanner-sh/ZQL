//! 轻量级无后端占位实现（`NoopWorkbenchClient` / `NoopPlatformBridge`），供壳层单测与离线预初始化使用。
//!
//! 跨 native 与 `wasm32-unknown-unknown` 零外部 I/O 依赖。

use futures::stream;
use std::collections::HashMap;
use std::path::PathBuf;
use zql_client::{
    AdminApi, AuthApi, ClientEventStream, ClientFuture, ConnectionsApi, DownloadedFile,
    EventStreamApi, ExportOutcome, ExportTarget, FilePickOptions, FileSource, ImportUploadKind,
    MetadataApi, ObjectPageQuery, ObjectSearchQuery, OpsApi, PickedFile, PlatformBridge,
    PlatformCapabilities, PreferencesApi, RestorePreflightRequest, SaveOutcome,
    ScriptSubmitRequest, SnapshotCaptureOutcome, SnapshotTargetSaveRequest, SqlApi, SystemApi,
    TableDataApi, WorkbenchClient, box_client_future,
};
use zql_core::{
    AccessPolicy, AccessTemplate, AccessTokenView, ActiveOperationsSnapshot, AlertStatus,
    AppUserRecord, AuditChainVerification, AuditCsvExport, AuditDetailResponse, AuditFacets,
    AuditLogEntry, AuditLogQuery, AuthMode, AuthStatus, BackupHistoryRecord, BackupTask,
    BackupTaskRequest, BackupVerificationResponse, CapabilityReport, CellValue,
    CommandWindowRequest, CommandWindowView, CompleteSchemaCatalog, CompletionCatalog,
    ConfigArchiveExportOptions, ConfigArchiveImportOptions, ConfigArchiveImportSummary,
    ConnectionDetail, ConnectionPermission, ConnectionPolicyView, ConnectionPoolOverview,
    ConnectionProfile, ConnectionRequest, ConnectionTestResponse, CreateTokenRequest,
    CreatedAccessToken, CronPreviewResponse, DataChangeBatch, DataCommitResponse, DataDiffRequest,
    DataDiffResponse, DataPreviewResponse, DataSearchRequest, DataSearchResponse,
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult, DatabaseServerInfo, DbType,
    DirectMigrationRequest, DriverComponentState, DriverInstallHandle, DriverRuntimeOverview,
    EncryptedConfigArchive, ErrorCode, ExplainResponse, ExportArtifactRequest, GroupInput,
    ImportArtifactRequest, ImportConflictMode, ImportRequest, ImportResult, LoginResult,
    McpAgentCredentialResult, McpAgentUpsertRequest, McpAgentView, McpConfigUpdateRequest,
    McpConfigView, MigrationArtifactRecord, MigrationAssessRequest, MigrationAssessment,
    MigrationDialectSupport, MigrationItemRecord, MigrationJobRecord, MigrationRunSummary,
    MigrationVerificationReport, MultiSqlResult, MySqlTableProperties, MySqlTablePropertiesChange,
    NativeToolsResponse, ObjectDetail, ObjectPage, ObjectSearchResult, OracleTableStorage,
    PoolReapReport, QueryExportRequest, RemotePoolSettings, RestoreJobRecord, RestoreNativeOptions,
    RestorePreflightResponse, RestoreStartRequest, RestoreUploadRecord, RoutineInvokeRequest,
    RoutineInvokeResponse, ScheduledQueryCreateRequest, ScheduledQueryRecord,
    ScheduledQueryRunRecord, SchemaDiffOptions, SchemaDiffRequest, SchemaDiffResponse,
    SchemaDriftResponse, SchemaExportResponse, SchemaObjectDetail, SchemaObjectKind,
    SchemaObjectLifecycleRequest, SchemaObjectLifecycleResponse, SchemaObjectSummary,
    SchemaSnapshotRecord, SchemaSnapshotTargetRecord, ScriptEofAction, ScriptTransactionMode,
    ServerMode, SessionOverview, SqlExecuteRequest, SqlFileExecutionRecord, SqlFormatOptions,
    SqlHistoryQuery, SqlHistoryRecord, SqlHistoryStats, SqlPageRequest, SqlResult,
    SqlScriptRequest, SqlScriptResponse, SqlSnippetRecord, SqlSnippetRequest, SqlTransactionInfo,
    SqlTransactionScriptResponse, StorageProfileRecord, StorageProfileRequest, SystemInfo,
    TableDataRequest, TableDesignRequest, TableDesignResponse, TableExportRequest,
    TableImportPreview, TableLifecycleAction, TablePage, TestConnectionRequest,
    TokenConnectionItem, TokenScopeUpdateRequest, UserGroupView, UserInput, UserPreferences,
    VerificationLevel, WhoAmI, ZqlError, ZqlResult,
};

fn noop_err<T: Send + 'static>() -> ClientFuture<'static, ZqlResult<T>> {
    box_client_future(async {
        Err(ZqlError::new(
            501,
            ErrorCode::InternalError,
            "No workbench backend client is configured",
        ))
    })
}

/// Lightweight no-op [`WorkbenchClient`] for unit tests and headless shell instantiation.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWorkbenchClient;

impl WorkbenchClient for NoopWorkbenchClient {
    fn auth(&self) -> &dyn AuthApi {
        self
    }
    fn system(&self) -> &dyn SystemApi {
        self
    }
    fn connections(&self) -> &dyn ConnectionsApi {
        self
    }
    fn metadata(&self) -> &dyn MetadataApi {
        self
    }
    fn sql(&self) -> &dyn SqlApi {
        self
    }
    fn table_data(&self) -> &dyn TableDataApi {
        self
    }
    fn ops(&self) -> &dyn OpsApi {
        self
    }
    fn admin(&self) -> &dyn AdminApi {
        self
    }
    fn preferences(&self) -> &dyn PreferencesApi {
        self
    }
    fn events(&self) -> &dyn EventStreamApi {
        self
    }
}

impl AuthApi for NoopWorkbenchClient {
    fn status(&self) -> ClientFuture<'_, ZqlResult<AuthStatus>> {
        box_client_future(async {
            Ok(AuthStatus {
                mode: ServerMode::Desktop,
                auth_mode: AuthMode::Disabled,
                enabled: false,
                authenticated: true,
                auth_type: "DISABLED".to_string(),
                username: Some("desktop".to_string()),
                display_name: Some("desktop".to_string()),
                role: Some("ADMIN".to_string()),
                provider: "DISABLED".to_string(),
                password_login: false,
                login_url: None,
                csrf_token: None,
                csrf_header_name: None,
                redirect_loopback_host: false,
            })
        })
    }
    fn whoami(&self) -> ClientFuture<'_, ZqlResult<WhoAmI>> {
        box_client_future(async {
            Ok(WhoAmI {
                authenticated: true,
                auth_type: "DISABLED".to_string(),
                username: Some("desktop".to_string()),
                display_name: Some("desktop".to_string()),
                role: Some("ADMIN".to_string()),
                token_id: None,
                token_name: None,
                connection_scope: None,
                allowed_connection_ids: None,
            })
        })
    }
    fn login(&self, _: String, _: String) -> ClientFuture<'_, ZqlResult<LoginResult>> {
        noop_err()
    }
    fn logout(&self) -> ClientFuture<'_, ZqlResult<()>> {
        box_client_future(async { Ok(()) })
    }
}

impl SystemApi for NoopWorkbenchClient {
    fn info(&self) -> ClientFuture<'_, ZqlResult<SystemInfo>> {
        noop_err()
    }
    fn driver_overview(&self) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        noop_err()
    }
    fn install_driver(
        &self,
        _: Option<DbType>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverInstallHandle>> {
        noop_err()
    }
    fn import_driver_jar(
        &self,
        _: DbType,
        _: String,
        _: Vec<u8>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverComponentState>> {
        noop_err()
    }
    fn import_jre_archive(
        &self,
        _: String,
        _: Vec<u8>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        noop_err()
    }
    fn import_jre_directory(
        &self,
        _: PathBuf,
    ) -> ClientFuture<'_, ZqlResult<DriverRuntimeOverview>> {
        noop_err()
    }
}

impl ConnectionsApi for NoopWorkbenchClient {
    fn list(&self) -> ClientFuture<'_, ZqlResult<Vec<ConnectionProfile>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get(&self, _: i64) -> ClientFuture<'_, ZqlResult<ConnectionDetail>> {
        noop_err()
    }
    fn create(&self, _: ConnectionRequest) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        noop_err()
    }
    fn update(
        &self,
        _: i64,
        _: ConnectionRequest,
    ) -> ClientFuture<'_, ZqlResult<ConnectionProfile>> {
        noop_err()
    }
    fn delete(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn test_draft(
        &self,
        _: TestConnectionRequest,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        noop_err()
    }
    fn test_saved(&self, _: i64) -> ClientFuture<'_, ZqlResult<ConnectionTestResponse>> {
        noop_err()
    }
    fn server_info(&self, _: i64) -> ClientFuture<'_, ZqlResult<DatabaseServerInfo>> {
        noop_err()
    }
    fn capabilities(&self, _: i64) -> ClientFuture<'_, ZqlResult<CapabilityReport>> {
        noop_err()
    }
    fn pool_overview(&self) -> ClientFuture<'_, ZqlResult<ConnectionPoolOverview>> {
        noop_err()
    }
    fn pool_settings(&self) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        noop_err()
    }
    fn update_pool_settings(&self, _: i32) -> ClientFuture<'_, ZqlResult<RemotePoolSettings>> {
        noop_err()
    }
    fn evict_pool(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn reap_idle_pools(&self) -> ClientFuture<'_, ZqlResult<PoolReapReport>> {
        noop_err()
    }
    fn has_active_tasks(&self, _: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
}

impl MetadataApi for NoopWorkbenchClient {
    fn namespaces(&self, _: i64) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        noop_err()
    }
    fn objects_page(&self, _: i64, _: ObjectPageQuery) -> ClientFuture<'_, ZqlResult<ObjectPage>> {
        noop_err()
    }
    fn complete_schema_catalog(
        &self,
        _: i64,
        _: Option<String>,
        _: bool,
    ) -> ClientFuture<'_, ZqlResult<CompleteSchemaCatalog>> {
        noop_err()
    }
    fn object_remarks(
        &self,
        _: i64,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<String, String>>> {
        noop_err()
    }
    fn object_detail(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<ObjectDetail>> {
        noop_err()
    }
    fn object_ddl(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        noop_err()
    }
    fn object_row_count(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
        _: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        noop_err()
    }
    fn search_objects(
        &self,
        _: i64,
        _: ObjectSearchQuery,
    ) -> ClientFuture<'_, ZqlResult<ObjectSearchResult>> {
        noop_err()
    }
    fn completion_catalog(
        &self,
        _: i64,
        _: Option<String>,
        _: bool,
    ) -> ClientFuture<'_, ZqlResult<CompletionCatalog>> {
        noop_err()
    }
    fn mysql_table_properties(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<MySqlTableProperties>> {
        noop_err()
    }
    fn oracle_table_storage(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<OracleTableStorage>> {
        noop_err()
    }
    fn invalidate_connection(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        box_client_future(async { Ok(()) })
    }
    fn invalidate_schema(&self, _: i64, _: Option<String>) -> ClientFuture<'_, ZqlResult<()>> {
        box_client_future(async { Ok(()) })
    }
    fn preview_design(
        &self,
        _: i64,
        _: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn execute_design(
        &self,
        _: i64,
        _: TableDesignRequest,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn preview_table_lifecycle(
        &self,
        _: i64,
        _: TableLifecycleAction,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn execute_table_lifecycle(
        &self,
        _: i64,
        _: TableLifecycleAction,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn preview_mysql_properties(
        &self,
        _: i64,
        _: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn execute_mysql_properties(
        &self,
        _: i64,
        _: MySqlTablePropertiesChange,
    ) -> ClientFuture<'_, ZqlResult<TableDesignResponse>> {
        noop_err()
    }
    fn list_schema_objects(
        &self,
        _: i64,
        _: Option<String>,
        _: Option<SchemaObjectKind>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaObjectSummary>>> {
        noop_err()
    }
    fn schema_object_detail(
        &self,
        _: i64,
        _: SchemaObjectKind,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectDetail>> {
        noop_err()
    }
    fn schema_object_template(
        &self,
        _: i64,
        _: SchemaObjectKind,
        _: Option<String>,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        noop_err()
    }
    fn preview_schema_object_lifecycle(
        &self,
        _: i64,
        _: SchemaObjectLifecycleRequest,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        noop_err()
    }
    fn execute_schema_object_lifecycle(
        &self,
        _: i64,
        _: SchemaObjectLifecycleRequest,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SchemaObjectLifecycleResponse>> {
        noop_err()
    }
    fn invoke_routine(
        &self,
        _: RoutineInvokeRequest,
    ) -> ClientFuture<'_, ZqlResult<RoutineInvokeResponse>> {
        noop_err()
    }
    fn export_schema_ddl(
        &self,
        _: i64,
        _: Option<String>,
        _: Option<Vec<String>>,
    ) -> ClientFuture<'_, ZqlResult<SchemaExportResponse>> {
        noop_err()
    }
}

impl SqlApi for NoopWorkbenchClient {
    fn parse_parameters(&self, _: String) -> ClientFuture<'_, ZqlResult<Vec<String>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn format_sql(
        &self,
        _: Option<DbType>,
        sql: String,
        _: SqlFormatOptions,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        box_client_future(async move { Ok(sql) })
    }
    fn query_page(&self, _: SqlPageRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        noop_err()
    }
    fn execute(&self, _: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        noop_err()
    }
    fn execute_multi(&self, _: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<MultiSqlResult>> {
        noop_err()
    }
    fn execute_script(
        &self,
        _: SqlScriptRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlScriptResponse>> {
        noop_err()
    }
    fn explain(&self, _: SqlExecuteRequest) -> ClientFuture<'_, ZqlResult<ExplainResponse>> {
        noop_err()
    }
    fn cancel(&self, _: String) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn begin_transaction(
        &self,
        _: i64,
        _: Option<String>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        noop_err()
    }
    fn active_transaction(
        &self,
        _: i64,
    ) -> ClientFuture<'_, ZqlResult<Option<SqlTransactionInfo>>> {
        box_client_future(async { Ok(None) })
    }
    fn execute_in_transaction(
        &self,
        _: String,
        _: SqlExecuteRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlTransactionScriptResponse>> {
        noop_err()
    }
    fn query_page_in_transaction(
        &self,
        _: String,
        _: SqlPageRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlResult>> {
        noop_err()
    }
    fn commit_transaction(&self, _: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        noop_err()
    }
    fn rollback_transaction(&self, _: String) -> ClientFuture<'_, ZqlResult<SqlTransactionInfo>> {
        noop_err()
    }
    fn list_history(
        &self,
        _: SqlHistoryQuery,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlHistoryRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn history_stats(&self, _: Option<i64>) -> ClientFuture<'_, ZqlResult<SqlHistoryStats>> {
        noop_err()
    }
    fn list_snippets(
        &self,
        _: Option<String>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlSnippetRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_snippet(&self, _: SqlSnippetRequest) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        noop_err()
    }
    fn update_snippet(
        &self,
        _: i64,
        _: SqlSnippetRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlSnippetRecord>> {
        noop_err()
    }
    fn delete_snippet(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn mark_snippet_used(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn list_file_executions(
        &self,
        _: Option<i64>,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SqlFileExecutionRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_file_execution(&self, _: i64) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        noop_err()
    }
    fn upload_sql_file(
        &self,
        _: i64,
        _: Option<String>,
        _: FileSource,
        _: Option<String>,
        _: ScriptTransactionMode,
        _: ScriptEofAction,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        noop_err()
    }
    fn start_file_execution(
        &self,
        _: i64,
        _: Option<String>,
        _: bool,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        noop_err()
    }
    fn submit_command_window(
        &self,
        _: CommandWindowRequest,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        noop_err()
    }
    fn submit_script(
        &self,
        _: ScriptSubmitRequest,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        noop_err()
    }
    fn command_log(
        &self,
        _: i64,
        _: i64,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<CommandWindowView>> {
        noop_err()
    }
    fn cancel_file_execution(&self, _: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn export_query(
        &self,
        _: QueryExportRequest,
        _: Option<HashMap<String, CellValue>>,
        _: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        noop_err()
    }
}

impl TableDataApi for NoopWorkbenchClient {
    fn browse_table(&self, _: TableDataRequest) -> ClientFuture<'_, ZqlResult<TablePage>> {
        noop_err()
    }
    fn count_rows(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
        _: Option<u64>,
    ) -> ClientFuture<'_, ZqlResult<i64>> {
        noop_err()
    }
    fn preview_changes(
        &self,
        _: DataChangeBatch,
    ) -> ClientFuture<'_, ZqlResult<DataPreviewResponse>> {
        noop_err()
    }
    fn commit_changes(&self, _: DataChangeBatch) -> ClientFuture<'_, ZqlResult<DataCommitResponse>> {
        noop_err()
    }
    fn fetch_conflict_row(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
        _: String,
    ) -> ClientFuture<'_, ZqlResult<Option<HashMap<String, CellValue>>>> {
        noop_err()
    }
    fn export_table(
        &self,
        _: TableExportRequest,
        _: ExportTarget,
    ) -> ClientFuture<'_, ZqlResult<ExportOutcome>> {
        noop_err()
    }
    fn preview_import_table(
        &self,
        _: ImportRequest,
    ) -> ClientFuture<'_, ZqlResult<TableImportPreview>> {
        noop_err()
    }
    fn import_table(&self, _: ImportRequest) -> ClientFuture<'_, ZqlResult<ImportResult>> {
        noop_err()
    }
    fn upload_import_file(
        &self,
        _: i64,
        _: Option<String>,
        _: String,
        _: ImportUploadKind,
        _: ImportConflictMode,
        _: FileSource,
    ) -> ClientFuture<'_, ZqlResult<SqlFileExecutionRecord>> {
        noop_err()
    }
}

impl OpsApi for NoopWorkbenchClient {
    fn active_operations(
        &self,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ActiveOperationsSnapshot>> {
        box_client_future(async { Ok(ActiveOperationsSnapshot::default()) })
    }
    fn cancel_operation(&self, _: String) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn native_tools(&self) -> ClientFuture<'_, ZqlResult<NativeToolsResponse>> {
        noop_err()
    }
    fn preview_cron(
        &self,
        _: String,
        _: Option<String>,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<CronPreviewResponse>> {
        noop_err()
    }
    fn list_storage_profiles(&self) -> ClientFuture<'_, ZqlResult<Vec<StorageProfileRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_storage_profile(&self, _: i64) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        noop_err()
    }
    fn create_storage_profile(
        &self,
        _: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        noop_err()
    }
    fn update_storage_profile(
        &self,
        _: i64,
        _: StorageProfileRequest,
    ) -> ClientFuture<'_, ZqlResult<StorageProfileRecord>> {
        noop_err()
    }
    fn delete_storage_profile(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn test_storage_profile_draft(
        &self,
        _: StorageProfileRequest,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<String>> {
        noop_err()
    }
    fn test_storage_profile(&self, _: i64) -> ClientFuture<'_, ZqlResult<String>> {
        noop_err()
    }
    fn list_backup_tasks(&self, _: Option<i64>) -> ClientFuture<'_, ZqlResult<Vec<BackupTask>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_backup_task(&self, _: BackupTaskRequest) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        noop_err()
    }
    fn update_backup_task(
        &self,
        _: i64,
        _: BackupTaskRequest,
    ) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        noop_err()
    }
    fn delete_backup_task(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn toggle_backup_task(&self, _: i64, _: bool) -> ClientFuture<'_, ZqlResult<BackupTask>> {
        noop_err()
    }
    fn run_backup_task(&self, _: i64) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        noop_err()
    }
    fn list_backup_history(
        &self,
        _: Option<i64>,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<BackupHistoryRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn delete_backup_history(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn verify_backup(&self, _: i64) -> ClientFuture<'_, ZqlResult<BackupVerificationResponse>> {
        noop_err()
    }
    fn cancel_backup_task(&self, _: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn retry_backup_upload(&self, _: i64) -> ClientFuture<'_, ZqlResult<BackupHistoryRecord>> {
        noop_err()
    }
    fn download_backup(&self, _: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        noop_err()
    }
    fn upload_restore_file(
        &self,
        _: FileSource,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<RestoreUploadRecord>> {
        noop_err()
    }
    fn preflight_restore(
        &self,
        _: RestorePreflightRequest,
    ) -> ClientFuture<'_, ZqlResult<RestorePreflightResponse>> {
        noop_err()
    }
    fn start_restore(
        &self,
        _: RestoreStartRequest,
        _: Option<RestoreNativeOptions>,
        _: bool,
    ) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        noop_err()
    }
    fn list_restore_jobs(&self, _: usize) -> ClientFuture<'_, ZqlResult<Vec<RestoreJobRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_restore_job(&self, _: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        noop_err()
    }
    fn cancel_restore_job(&self, _: i64) -> ClientFuture<'_, ZqlResult<RestoreJobRecord>> {
        noop_err()
    }
    fn list_scheduled_queries(
        &self,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_scheduled_query(
        &self,
        _: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        noop_err()
    }
    fn update_scheduled_query(
        &self,
        _: i64,
        _: ScheduledQueryCreateRequest,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        noop_err()
    }
    fn delete_scheduled_query(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn toggle_scheduled_query(
        &self,
        _: i64,
        _: bool,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRecord>> {
        noop_err()
    }
    fn run_scheduled_query(
        &self,
        _: i64,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<ScheduledQueryRunRecord>> {
        noop_err()
    }
    fn cancel_scheduled_query(&self, _: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn list_scheduled_query_runs(
        &self,
        _: Option<i64>,
        _: Option<i64>,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<ScheduledQueryRunRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn download_scheduled_query_run(&self, _: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        noop_err()
    }
    fn compare_schema_diff(
        &self,
        _: SchemaDiffRequest,
        _: SchemaDiffOptions,
    ) -> ClientFuture<'_, ZqlResult<SchemaDiffResponse>> {
        noop_err()
    }
    fn compare_data_diff(&self, _: DataDiffRequest) -> ClientFuture<'_, ZqlResult<DataDiffResponse>> {
        noop_err()
    }
    fn capture_schema_snapshot(
        &self,
        _: i64,
        _: String,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<SnapshotCaptureOutcome>> {
        noop_err()
    }
    fn list_schema_snapshots(
        &self,
        _: i64,
        _: Option<String>,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn delete_schema_snapshot(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn check_schema_drift(
        &self,
        _: i64,
        _: i64,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<SchemaDriftResponse>> {
        noop_err()
    }
    fn list_snapshot_targets(
        &self,
        _: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<SchemaSnapshotTargetRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn save_snapshot_target(
        &self,
        _: SnapshotTargetSaveRequest,
    ) -> ClientFuture<'_, ZqlResult<SchemaSnapshotTargetRecord>> {
        noop_err()
    }
    fn delete_snapshot_target(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn search_data(
        &self,
        _: DataSearchRequest,
        _: bool,
    ) -> ClientFuture<'_, ZqlResult<DataSearchResponse>> {
        noop_err()
    }
    fn prepare_data_transfer(
        &self,
        _: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferPreparedTask>> {
        noop_err()
    }
    fn execute_data_transfer(
        &self,
        _: DataTransferRequest,
    ) -> ClientFuture<'_, ZqlResult<DataTransferResult>> {
        noop_err()
    }
    fn migration_dialects(&self) -> ClientFuture<'_, ZqlResult<Vec<MigrationDialectSupport>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn assess_migration(
        &self,
        _: MigrationAssessRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationAssessment>> {
        noop_err()
    }
    fn start_direct_migration(
        &self,
        _: DirectMigrationRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        noop_err()
    }
    fn start_export_artifact(
        &self,
        _: ExportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        noop_err()
    }
    fn start_import_artifact(
        &self,
        _: ImportArtifactRequest,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        noop_err()
    }
    fn list_migration_jobs(
        &self,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationJobRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_migration_job(&self, _: i64) -> ClientFuture<'_, ZqlResult<MigrationJobRecord>> {
        noop_err()
    }
    fn list_migration_items(
        &self,
        _: i64,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationItemRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn list_migration_artifacts(
        &self,
        _: usize,
    ) -> ClientFuture<'_, ZqlResult<Vec<MigrationArtifactRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn delete_migration_artifact(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn download_migration_artifact(&self, _: i64) -> ClientFuture<'_, ZqlResult<DownloadedFile>> {
        noop_err()
    }
    fn cancel_migration_job(&self, _: i64) -> ClientFuture<'_, ZqlResult<bool>> {
        box_client_future(async { Ok(false) })
    }
    fn retry_migration_job(
        &self,
        _: i64,
        _: Option<String>,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<MigrationRunSummary>> {
        noop_err()
    }
    fn verify_migration_job(
        &self,
        _: i64,
        _: VerificationLevel,
    ) -> ClientFuture<'_, ZqlResult<MigrationVerificationReport>> {
        noop_err()
    }
    fn migration_report_markdown(&self, _: i64) -> ClientFuture<'_, ZqlResult<String>> {
        noop_err()
    }
    fn inspect_sessions(&self, _: i64) -> ClientFuture<'_, ZqlResult<SessionOverview>> {
        noop_err()
    }
    fn kill_session(
        &self,
        _: i64,
        _: String,
        _: Option<String>,
    ) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
}

impl AdminApi for NoopWorkbenchClient {
    fn mcp_config(&self) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        noop_err()
    }
    fn update_mcp_config(&self, _: McpConfigUpdateRequest) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        noop_err()
    }
    fn set_mcp_status(&self, _: bool) -> ClientFuture<'_, ZqlResult<McpConfigView>> {
        noop_err()
    }
    fn create_mcp_agent(
        &self,
        _: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        noop_err()
    }
    fn update_mcp_agent(
        &self,
        _: i64,
        _: McpAgentUpsertRequest,
    ) -> ClientFuture<'_, ZqlResult<McpAgentView>> {
        noop_err()
    }
    fn delete_mcp_agent(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn rotate_mcp_agent_key(&self, _: i64) -> ClientFuture<'_, ZqlResult<McpAgentCredentialResult>> {
        noop_err()
    }
    fn query_audit_logs(&self, _: AuditLogQuery) -> ClientFuture<'_, ZqlResult<Vec<AuditLogEntry>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_audit_entry(&self, _: i64) -> ClientFuture<'_, ZqlResult<AuditLogEntry>> {
        noop_err()
    }
    fn get_audit_detail(&self, _: i64) -> ClientFuture<'_, ZqlResult<AuditDetailResponse>> {
        noop_err()
    }
    fn audit_facets(&self) -> ClientFuture<'_, ZqlResult<AuditFacets>> {
        noop_err()
    }
    fn verify_audit_chain(
        &self,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<AuditChainVerification>> {
        noop_err()
    }
    fn export_audit_csv(&self, _: AuditLogQuery) -> ClientFuture<'_, ZqlResult<AuditCsvExport>> {
        noop_err()
    }
    fn audit_alert_status(&self) -> ClientFuture<'_, ZqlResult<AlertStatus>> {
        noop_err()
    }
    fn test_audit_alert(&self) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn export_config_archive(
        &self,
        _: String,
        _: ConfigArchiveExportOptions,
    ) -> ClientFuture<'_, ZqlResult<EncryptedConfigArchive>> {
        noop_err()
    }
    fn import_config_archive(
        &self,
        _: EncryptedConfigArchive,
        _: String,
        _: ConfigArchiveImportOptions,
    ) -> ClientFuture<'_, ZqlResult<ConfigArchiveImportSummary>> {
        noop_err()
    }
    fn list_users(&self) -> ClientFuture<'_, ZqlResult<Vec<AppUserRecord>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_user(&self, _: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        noop_err()
    }
    fn update_user(&self, _: i64, _: UserInput) -> ClientFuture<'_, ZqlResult<AppUserRecord>> {
        noop_err()
    }
    fn delete_user(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn list_groups(&self) -> ClientFuture<'_, ZqlResult<Vec<UserGroupView>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_group(&self, _: GroupInput) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        noop_err()
    }
    fn update_group(&self, _: i64, _: GroupInput) -> ClientFuture<'_, ZqlResult<UserGroupView>> {
        noop_err()
    }
    fn delete_group(&self, _: i64) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn access_templates(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTemplate>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn get_connection_policy(&self, _: i64) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        noop_err()
    }
    fn save_connection_policy(
        &self,
        _: i64,
        _: AccessPolicy,
    ) -> ClientFuture<'_, ZqlResult<ConnectionPolicyView>> {
        noop_err()
    }
    fn my_permissions(
        &self,
        _: Vec<i64>,
    ) -> ClientFuture<'_, ZqlResult<HashMap<i64, Vec<ConnectionPermission>>>> {
        box_client_future(async { Ok(HashMap::new()) })
    }
    fn list_my_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn create_my_token(
        &self,
        _: CreateTokenRequest,
    ) -> ClientFuture<'_, ZqlResult<CreatedAccessToken>> {
        noop_err()
    }
    fn revoke_my_token(&self, _: String) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
    fn list_token_connections(&self) -> ClientFuture<'_, ZqlResult<Vec<TokenConnectionItem>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn update_token_scope(
        &self,
        _: String,
        _: TokenScopeUpdateRequest,
    ) -> ClientFuture<'_, ZqlResult<AccessTokenView>> {
        noop_err()
    }
    fn list_admin_tokens(&self) -> ClientFuture<'_, ZqlResult<Vec<AccessTokenView>>> {
        box_client_future(async { Ok(Vec::new()) })
    }
    fn admin_revoke_token(&self, _: String) -> ClientFuture<'_, ZqlResult<()>> {
        noop_err()
    }
}

impl PreferencesApi for NoopWorkbenchClient {
    fn load(&self) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        box_client_future(async { Ok(UserPreferences::default()) })
    }
    fn save(&self, mut prefs: UserPreferences) -> ClientFuture<'_, ZqlResult<UserPreferences>> {
        box_client_future(async move {
            prefs.normalize();
            Ok(prefs)
        })
    }
}

impl EventStreamApi for NoopWorkbenchClient {
    fn subscribe_operations(
        &self,
        _: Option<i64>,
    ) -> ClientFuture<'_, ZqlResult<ClientEventStream>> {
        box_client_future(async {
            let s: ClientEventStream = Box::pin(stream::pending());
            Ok(s)
        })
    }
}

/// Configurable no-op [`PlatformBridge`] for unit tests and offline shell instantiation.
#[derive(Clone, Debug)]
pub struct NoopPlatformBridge {
    capabilities: PlatformCapabilities,
    locales: Vec<String>,
}

impl Default for NoopPlatformBridge {
    fn default() -> Self {
        Self::desktop()
    }
}

impl NoopPlatformBridge {
    pub fn desktop() -> Self {
        Self {
            capabilities: PlatformCapabilities::desktop(),
            locales: Vec::new(),
        }
    }

    pub fn web(auth_mode: AuthMode) -> Self {
        Self {
            capabilities: PlatformCapabilities::web(auth_mode),
            locales: Vec::new(),
        }
    }

    pub fn with_capabilities(mut self, capabilities: PlatformCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    pub fn with_locales<I, S>(mut self, locales: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.locales = locales.into_iter().map(Into::into).collect();
        self
    }
}

impl PlatformBridge for NoopPlatformBridge {
    fn capabilities(&self) -> PlatformCapabilities {
        self.capabilities
    }

    fn system_locales(&self) -> Vec<String> {
        self.locales.clone()
    }

    fn pick_file(&self, _: FilePickOptions) -> ClientFuture<'static, ZqlResult<Option<PickedFile>>> {
        box_client_future(async { Ok(None) })
    }

    fn pick_directory(&self, _: &str) -> ClientFuture<'static, ZqlResult<Option<PathBuf>>> {
        box_client_future(async { Ok(None) })
    }

    fn save_bytes(
        &self,
        _: &str,
        _: &str,
        _: Vec<u8>,
    ) -> ClientFuture<'static, ZqlResult<SaveOutcome>> {
        box_client_future(async { Ok(SaveOutcome::Cancelled) })
    }

    fn choose_export_target(
        &self,
        _: &str,
    ) -> ClientFuture<'static, ZqlResult<Option<ExportTarget>>> {
        box_client_future(async { Ok(None) })
    }

    fn open_url(&self, _: &str) {}
    fn reveal_path(&self, _: &str) {}
    fn open_with_system(&self, _: &str) {}

    fn read_clipboard_text(&self) -> ClientFuture<'static, ZqlResult<Option<String>>> {
        box_client_future(async { Ok(None) })
    }

    fn write_clipboard_text(&self, _: String) {}
}
