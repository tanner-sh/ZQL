use serde::{Deserialize, Serialize};
use std::fmt;

/// All ~90 domain error codes matching MyDataDev's `ApiProblemException` taxonomy.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    AccessDenied,
    AdminRequired,
    ArtifactAccessDenied,
    ArtifactFileMissing,
    ArtifactInUse,
    AuthDisabled,
    AuthRequired,
    BackupAlreadyRunning,
    BackupInUseByRestore,
    BackupQueueFull,
    BackupStagingExpired,
    BackupUploadNotRetryable,
    ConnectionAccessDenied,
    ConnectionBackgroundBusy,
    ConnectionChanged,
    ConnectionHasBackupTasks,
    ConnectionManagementDenied,
    ConnectionOperationFailed,
    ConnectionRestoreRunning,
    ConnectionScopeRequired,
    ConnectionSqlFileActive,
    ConnectionTestFailed,
    ConnectionTransactionOpen,
    DataDiffBusy,
    DataDiffCellLimit,
    DataDiffDuplicateKey,
    DataDiffMemoryLimit,
    DataDiffNoKey,
    DataDiffTooManyRows,
    DataEditConflict,
    DeleteConfirmationRequired,
    ExportAlreadyRunning,
    ExportConnectionBusy,
    ExportFileExpired,
    ExportQueueFull,
    ExportRunNotFound,
    LargeScriptConfirmationRequired,
    MigrationBlocked,
    MigrationQueueFull,
    MigrationRunning,
    ProductionAccessDenied,
    ProductionConfirmationRequired,
    ReadonlyConnection,
    ReadonlyQueryRequired,
    RemotePoolExhausted,
    RestoreAlreadyRunning,
    RestoreConfirmationRequired,
    RestoreQueueFull,
    RestoreUploadNotOwned,
    RowCountTimeout,
    SchemaDiffTooManyTables,
    SchemaObjectAlreadyExists,
    SchemaObjectKindUnsupported,
    SchemaObjectNotFound,
    SchemaObjectOperationUnsupported,
    SchemaSnapshotNotFound,
    SchemaSnapshotTargetNotFound,
    SchemaSnapshotTooManyTables,
    ScriptDelimiterDetected,
    ScriptTooLarge,
    SessionKillFailed,
    SessionKillUnsupported,
    SessionRequired,
    SnippetAccessDenied,
    SnippetNameTaken,
    SqlCancelled,
    SqlExportTargetRequired,
    SqlFileAlreadyRunning,
    SqlFileExpired,
    SqlFileNotReady,
    SqlFileQueueFull,
    SqlFileTooLarge,
    SqlHistoryAllAdminRequired,
    SqlTimeout,
    StaleSchemaObject,
    StaleTableDesign,
    StaleTableObject,
    StaleTableProperties,
    StorageConnectionFailed,
    StorageProfileDisabled,
    StorageProfileInUse,
    StorageProfileTypeImmutable,
    TableAlreadyExists,
    TransactionAlreadyOpen,
    TransactionBusy,
    TransactionNotFound,
    TransactionNotOwned,
    TransactionStatementUnsupported,
    UnscopedMutationConfirmationRequired,
    UploadBusy,
    // Generic fallbacks
    BadRequest,
    NotFound,
    InternalError,
}

impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AccessDenied => "ACCESS_DENIED",
            Self::AdminRequired => "ADMIN_REQUIRED",
            Self::ArtifactAccessDenied => "ARTIFACT_ACCESS_DENIED",
            Self::ArtifactFileMissing => "ARTIFACT_FILE_MISSING",
            Self::ArtifactInUse => "ARTIFACT_IN_USE",
            Self::AuthDisabled => "AUTH_DISABLED",
            Self::AuthRequired => "AUTH_REQUIRED",
            Self::BackupAlreadyRunning => "BACKUP_ALREADY_RUNNING",
            Self::BackupInUseByRestore => "BACKUP_IN_USE_BY_RESTORE",
            Self::BackupQueueFull => "BACKUP_QUEUE_FULL",
            Self::BackupStagingExpired => "BACKUP_STAGING_EXPIRED",
            Self::BackupUploadNotRetryable => "BACKUP_UPLOAD_NOT_RETRYABLE",
            Self::ConnectionAccessDenied => "CONNECTION_ACCESS_DENIED",
            Self::ConnectionBackgroundBusy => "CONNECTION_BACKGROUND_BUSY",
            Self::ConnectionChanged => "CONNECTION_CHANGED",
            Self::ConnectionHasBackupTasks => "CONNECTION_HAS_BACKUP_TASKS",
            Self::ConnectionManagementDenied => "CONNECTION_MANAGEMENT_DENIED",
            Self::ConnectionOperationFailed => "CONNECTION_OPERATION_FAILED",
            Self::ConnectionRestoreRunning => "CONNECTION_RESTORE_RUNNING",
            Self::ConnectionScopeRequired => "CONNECTION_SCOPE_REQUIRED",
            Self::ConnectionSqlFileActive => "CONNECTION_SQL_FILE_ACTIVE",
            Self::ConnectionTestFailed => "CONNECTION_TEST_FAILED",
            Self::ConnectionTransactionOpen => "CONNECTION_TRANSACTION_OPEN",
            Self::DataDiffBusy => "DATA_DIFF_BUSY",
            Self::DataDiffCellLimit => "DATA_DIFF_CELL_LIMIT",
            Self::DataDiffDuplicateKey => "DATA_DIFF_DUPLICATE_KEY",
            Self::DataDiffMemoryLimit => "DATA_DIFF_MEMORY_LIMIT",
            Self::DataDiffNoKey => "DATA_DIFF_NO_KEY",
            Self::DataDiffTooManyRows => "DATA_DIFF_TOO_MANY_ROWS",
            Self::DataEditConflict => "DATA_EDIT_CONFLICT",
            Self::DeleteConfirmationRequired => "DELETE_CONFIRMATION_REQUIRED",
            Self::ExportAlreadyRunning => "EXPORT_ALREADY_RUNNING",
            Self::ExportConnectionBusy => "EXPORT_CONNECTION_BUSY",
            Self::ExportFileExpired => "EXPORT_FILE_EXPIRED",
            Self::ExportQueueFull => "EXPORT_QUEUE_FULL",
            Self::ExportRunNotFound => "EXPORT_RUN_NOT_FOUND",
            Self::LargeScriptConfirmationRequired => "LARGE_SCRIPT_CONFIRMATION_REQUIRED",
            Self::MigrationBlocked => "MIGRATION_BLOCKED",
            Self::MigrationQueueFull => "MIGRATION_QUEUE_FULL",
            Self::MigrationRunning => "MIGRATION_RUNNING",
            Self::ProductionAccessDenied => "PRODUCTION_ACCESS_DENIED",
            Self::ProductionConfirmationRequired => "PRODUCTION_CONFIRMATION_REQUIRED",
            Self::ReadonlyConnection => "READONLY_CONNECTION",
            Self::ReadonlyQueryRequired => "READONLY_QUERY_REQUIRED",
            Self::RemotePoolExhausted => "REMOTE_POOL_EXHAUSTED",
            Self::RestoreAlreadyRunning => "RESTORE_ALREADY_RUNNING",
            Self::RestoreConfirmationRequired => "RESTORE_CONFIRMATION_REQUIRED",
            Self::RestoreQueueFull => "RESTORE_QUEUE_FULL",
            Self::RestoreUploadNotOwned => "RESTORE_UPLOAD_NOT_OWNED",
            Self::RowCountTimeout => "ROW_COUNT_TIMEOUT",
            Self::SchemaDiffTooManyTables => "SCHEMA_DIFF_TOO_MANY_TABLES",
            Self::SchemaObjectAlreadyExists => "SCHEMA_OBJECT_ALREADY_EXISTS",
            Self::SchemaObjectKindUnsupported => "SCHEMA_OBJECT_KIND_UNSUPPORTED",
            Self::SchemaObjectNotFound => "SCHEMA_OBJECT_NOT_FOUND",
            Self::SchemaObjectOperationUnsupported => "SCHEMA_OBJECT_OPERATION_UNSUPPORTED",
            Self::SchemaSnapshotNotFound => "SCHEMA_SNAPSHOT_NOT_FOUND",
            Self::SchemaSnapshotTargetNotFound => "SCHEMA_SNAPSHOT_TARGET_NOT_FOUND",
            Self::SchemaSnapshotTooManyTables => "SCHEMA_SNAPSHOT_TOO_MANY_TABLES",
            Self::ScriptDelimiterDetected => "SCRIPT_DELIMITER_DETECTED",
            Self::ScriptTooLarge => "SCRIPT_TOO_LARGE",
            Self::SessionKillFailed => "SESSION_KILL_FAILED",
            Self::SessionKillUnsupported => "SESSION_KILL_UNSUPPORTED",
            Self::SessionRequired => "SESSION_REQUIRED",
            Self::SnippetAccessDenied => "SNIPPET_ACCESS_DENIED",
            Self::SnippetNameTaken => "SNIPPET_NAME_TAKEN",
            Self::SqlCancelled => "SQL_CANCELLED",
            Self::SqlExportTargetRequired => "SQL_EXPORT_TARGET_REQUIRED",
            Self::SqlFileAlreadyRunning => "SQL_FILE_ALREADY_RUNNING",
            Self::SqlFileExpired => "SQL_FILE_EXPIRED",
            Self::SqlFileNotReady => "SQL_FILE_NOT_READY",
            Self::SqlFileQueueFull => "SQL_FILE_QUEUE_FULL",
            Self::SqlFileTooLarge => "SQL_FILE_TOO_LARGE",
            Self::SqlHistoryAllAdminRequired => "SQL_HISTORY_ALL_ADMIN_REQUIRED",
            Self::SqlTimeout => "SQL_TIMEOUT",
            Self::StaleSchemaObject => "STALE_SCHEMA_OBJECT",
            Self::StaleTableDesign => "STALE_TABLE_DESIGN",
            Self::StaleTableObject => "STALE_TABLE_OBJECT",
            Self::StaleTableProperties => "STALE_TABLE_PROPERTIES",
            Self::StorageConnectionFailed => "STORAGE_CONNECTION_FAILED",
            Self::StorageProfileDisabled => "STORAGE_PROFILE_DISABLED",
            Self::StorageProfileInUse => "STORAGE_PROFILE_IN_USE",
            Self::StorageProfileTypeImmutable => "STORAGE_PROFILE_TYPE_IMMUTABLE",
            Self::TableAlreadyExists => "TABLE_ALREADY_EXISTS",
            Self::TransactionAlreadyOpen => "TRANSACTION_ALREADY_OPEN",
            Self::TransactionBusy => "TRANSACTION_BUSY",
            Self::TransactionNotFound => "TRANSACTION_NOT_FOUND",
            Self::TransactionNotOwned => "TRANSACTION_NOT_OWNED",
            Self::TransactionStatementUnsupported => "TRANSACTION_STATEMENT_UNSUPPORTED",
            Self::UnscopedMutationConfirmationRequired => "UNSCOPED_MUTATION_CONFIRMATION_REQUIRED",
            Self::UploadBusy => "UPLOAD_BUSY",
            Self::BadRequest => "BAD_REQUEST",
            Self::NotFound => "NOT_FOUND",
            Self::InternalError => "INTERNAL_ERROR",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured problem error used across UI, REST API, CLI, and MCP (`[CODE] message`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MddError {
    pub status: u16,
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub statements: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl MddError {
    pub fn new(status: u16, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            confirmation_text: None,
            statements: Vec::new(),
            details: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, ErrorCode::BadRequest, message)
    }

    pub fn not_found(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(404, code, message)
    }

    pub fn forbidden(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(403, code, message)
    }

    pub fn conflict(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, ErrorCode::InternalError, message)
    }

    pub fn with_confirmation_text(mut self, text: impl Into<String>) -> Self {
        self.confirmation_text = Some(text.into());
        self
    }

    pub fn with_statements(mut self, statements: Vec<String>) -> Self {
        self.statements = statements;
        self
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    /// MCP tool error format: `[CODE] 中文说明`.
    pub fn to_mcp_message(&self) -> String {
        format!("[{}] {}", self.code.as_str(), self.message)
    }
}

impl fmt::Display for MddError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for MddError {}

pub type MddResult<T> = Result<T, MddError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display_and_mcp_format() {
        let err = MddError::conflict(
            ErrorCode::ProductionConfirmationRequired,
            "生产连接需要输入连接名确认。",
        )
        .with_confirmation_text("prod-orders");
        assert_eq!(
            err.to_mcp_message(),
            "[PRODUCTION_CONFIRMATION_REQUIRED] 生产连接需要输入连接名确认。"
        );
        assert_eq!(err.to_string(), err.to_mcp_message());
        assert_eq!(err.confirmation_text.as_deref(), Some("prod-orders"));
    }

    #[test]
    fn error_code_serde_roundtrip() {
        let json = serde_json::to_string(&ErrorCode::UnscopedMutationConfirmationRequired).unwrap();
        assert_eq!(json, "\"UNSCOPED_MUTATION_CONFIRMATION_REQUIRED\"");
        let parsed: ErrorCode = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, ErrorCode::UnscopedMutationConfirmationRequired);
    }
}
