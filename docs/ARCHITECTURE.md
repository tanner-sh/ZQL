# MyDataDev Rust + GPUI Cross-Crate Architecture Contract (`ARCHITECTURE.md`)

> Authoritative interface specification for `/Users/tanner/Documents/projects/NewDataDev`.  
> Every worker implementing one of the 12 workspace crates **must adhere verbatim** to the types, enums, error codes, trait methods, SQLite tables, MCP schemas, and GPUI entrypoints defined here so parallel implementations compose without signature mismatches.

---

## 1. Workspace Dependency Graph & Crate Boundaries

All crates use **Rust Edition `2024`** (`rustc 1.100+`), pinned `gpui-kit = "1.0.0"` (`default-features = false, features = ["gpui-pre", "component", "assets"]`, which pins `gpui = "=0.3.0"` and `gpui_platform = "=0.3.0"` with `runtime_shaders`), `tokio`, `serde`, `serde_json`, `chrono`.

### 1.1 Exact 12-Crate Topology

```text
NewDataDev/
├── Cargo.toml                  # Workspace root (members = ["crates/*"])
└── crates/
    ├── mdd-core/               # Zero-I/O domain types, ~90 ErrorCodes, guards, codecs, pure logic
    ├── mdd-store/              # SQLite 30-table metadata repo, Crypto/Keychain, AuditChain, RBAC, Prefs
    ├── mdd-dialects/           # DatabaseDialect trait, 11 dialects + Default, SQL parser/splitter/pushdown
    ├── mdd-engine/             # DB drivers, pools, SSH tunnel, metadata cache, SQL/data/routine/session/export/import
    ├── mdd-ops/                # Background coordinator, backup/restore/storage, diff, snapshots, transfer, search, .mddpkg migration
    ├── mdd-server/             # Embedded Axum HTTP loopback server: /mcp (20 tools) + /api/* + cli-endpoint.json
    ├── mdd-cli/                # Standalone `mdd` CLI binary + REPL
    ├── mdd-ui-shell/           # GPUI ThemeTokens, shared widgets/modals, AppHeader, Tabs, Explorer, Palettes, AppState
    ├── mdd-ui-sql/             # GPUI SQL Workbench: editor, completion, results grid, GPUI canvas charts, drawers
    ├── mdd-ui-table/           # GPUI Table Data editor, QueryBuilder, ObjectDetail/Designer, SchemaObjects, ER canvas
    ├── mdd-ui-mgmt/            # GPUI Unified Management Drawer (all 18 sections across 4 groups)
    └── mdd-app/                # Final desktop binary: GPUI bootstrap, window, tray, quit guard, server spawn
```

### 1.2 Acyclic Dependency Rules (Strict)

| Crate | Allowed Workspace Dependencies | Primary Exports |
| --- | --- | --- |
| `mdd-core` | *(none)* | Domain models, enums, `ErrorCode`, `MddError`, `ExecutionGuard`, `RowLocatorCodec`, `TableCursorCodec`, `ChartModel`, `ErLayout`, `BlockingAnalysis`, `JoinInference`, `UnknownObjectDetector`, `CommandPaletteEngine`, `XlsxCodec` |
| `mdd-store` | `mdd-core` | `Store`, `CryptoService`, `ConfigArchiveCrypto`, `AuditChain`, `AuditAlertDispatcher`, `PreferencesStore`, `DesktopPaths` |
| `mdd-dialects` | `mdd-core` | `DatabaseDialect`, `SchemaObjectSql`, `DialectRegistry`, 11 dialect structs + `DefaultDialect`, `SqlSplitter`, `SqlClassifier`, `SqlFormatter`, `SqlParameters`, `SqlResultPushdown`, `SqlJoinMiner` |
| `mdd-engine` | `mdd-core`, `mdd-store`, `mdd-dialects` | `EngineHub`, `DbDriver`, `RemotePoolRegistry`, `SshTunnelManager`, `MetadataCache`, `SqlService`, `TransactionRegistry`, `DataEditService`, `RoutineService`, `TableDesignService`, `SchemaObjectService`, `SessionService`, `ExportService`, `ImportService` |
| `mdd-ops` | `mdd-core`, `mdd-store`, `mdd-dialects`, `mdd-engine` | `OpsHub`, `BackgroundCoordinator`, `BackupService`, `RestoreService`, `StorageRegistry`, `NativeToolLocator`, `SqlFileService`, `ScheduledQueryService`, `SchemaDiffService`, `DataDiffService`, `SchemaSnapshotService`, `SchemaExportService`, `DataSearchService`, `DataTransferService`, `MigrationEngine` |
| `mdd-server` | `mdd-core`, `mdd-store`, `mdd-engine`, `mdd-ops` | `LocalHttpServer`, `McpRouter` (`/mcp` Streamable HTTP), `ApiRouter` (`/api/*`), `CliEndpointFile` |
| `mdd-cli` | `mdd-core` | `mdd` binary (`run_cli`, REPL, profile store, HTTP client) |
| `mdd-ui-shell` | `mdd-core`, `mdd-store`, `mdd-engine`, `mdd-ops` | `AppState`, `WorkbenchEvent`, `ThemeTokens`, `DocumentTab`, `HeaderDockState`, `AppHeaderView`, `DocumentTabStripView`, `ResourceExplorerView`, `WorkspaceStatusBarView`, `CommandPaletteModal`, `ObjectSearchModal`, `TypedConfirmationModal`, `PanelEmpty`, `PanelLoading`, `PaneResizer` |
| `mdd-ui-sql` | `mdd-core`, `mdd-dialects`, `mdd-engine`, `mdd-ops`, `mdd-ui-shell` | `SqlWorkspaceView`, `CommandConsoleView`, `ResultGridView`, `ResultChartView`, `ExplainInsightsView`, `SqlHistoryDrawer`, `SqlSnippetDrawer`, `SqlFileDrawer`, `SqlParameterModal` |
| `mdd-ui-table` | `mdd-core`, `mdd-engine`, `mdd-ui-shell` | `TableWorkspaceView`, `EditableTableView`, `TableQueryBuilderDrawer`, `ObjectDetailView`, `TableDefinitionEditorView`, `TableLifecycleView`, `SchemaObjectView`, `ErDiagramView` |
| `mdd-ui-mgmt` | `mdd-core`, `mdd-store`, `mdd-engine`, `mdd-ops`, `mdd-ui-shell` | `ManagementDrawerView` (unified 18-section drawer + all 18 panel views + `AccessTokenModal`) |
| `mdd-app` | All `mdd-*` crates except `mdd-cli` | `main()` binary wiring `AppServices`, `LocalHttpServer`, GPUI `RootWorkbenchView`, tray, quit guard |

---

## 2. `mdd-core` Exact Contracts

### 2.1 Core Enums (All `Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash`)

```rust
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DbType {
    #[serde(rename = "h2")] H2,
    #[serde(rename = "mysql")] MySql,
    #[serde(rename = "mariadb")] MariaDb,
    #[serde(rename = "postgresql")] PostgreSql,
    #[serde(rename = "oracle")] Oracle,
    #[serde(rename = "dm")] Dameng,
    #[serde(rename = "oceanbase-mysql")] OceanBaseMySql,
    #[serde(rename = "oceanbase-oracle")] OceanBaseOracle,
    #[serde(rename = "sqlserver")] SqlServer,
    #[serde(rename = "sqlite")] Sqlite,
    #[serde(rename = "clickhouse")] ClickHouse,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Environment { Dev, Test, Prod }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NamespaceKind { Schema, Catalog }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SchemaObjectKind { View, MaterializedView, Sequence, Trigger, Procedure, Function }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SchemaObjectOperation {
    List, Detail, Source, Create, Replace, Drop, Invoke, Refresh, Enable, Disable, Dependencies,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FilterOperator {
    Eq, Ne, Contains, NotContains, StartsWith, EndsWith,
    Gt, Gte, Lt, Lte, Between, In, IsNull, IsNotNull,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat { Csv, Json, Sql, Xml, Markdown, Xlsx }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ImportConflictMode { Insert, Skip, Upsert }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConnectionPermission {
    ViewMetadata, Query, DataWrite, Ddl, Export, BackupRestore, ConnectionAdmin,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum McpAccessLevel { ReadOnly, DataWrite, Full }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SshAuthMode { Password, PrivateKey }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StorageType { Local, Smb, Nfs, Ftp, Sftp }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ManagementSection {
    Connections, Backups, Pool, ServerInfo, ScheduledExports,
    SchemaDiff, SchemaSnapshots, SchemaExport, TableRelations,
    DataDiff, DataSearch, DataTransfer, DatabaseMigration,
    Mcp, Sessions, Audit, Users, Access,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ChartType { Bar, Line, Pie }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StatementKind { Query, Mutation, Ddl, Unknown }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScriptTransactionMode { Autocommit, Script }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScriptEofAction { Commit, Rollback }
```

### 2.2 Complete `ErrorCode` Enum (All 90 MyDataDev Codes) & `MddError`

```rust
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    AccessDenied, AdminRequired, ArtifactAccessDenied, ArtifactFileMissing, ArtifactInUse,
    AuthDisabled, AuthRequired,
    BackupAlreadyRunning, BackupInUseByRestore, BackupQueueFull, BackupStagingExpired, BackupUploadNotRetryable,
    ConnectionAccessDenied, ConnectionBackgroundBusy, ConnectionChanged, ConnectionHasBackupTasks,
    ConnectionManagementDenied, ConnectionOperationFailed, ConnectionRestoreRunning, ConnectionScopeRequired,
    ConnectionSqlFileActive, ConnectionTestFailed, ConnectionTransactionOpen,
    DataDiffBusy, DataDiffCellLimit, DataDiffDuplicateKey, DataDiffMemoryLimit, DataDiffNoKey, DataDiffTooManyRows,
    DataEditConflict, DeleteConfirmationRequired,
    ExportAlreadyRunning, ExportConnectionBusy, ExportFileExpired, ExportQueueFull, ExportRunNotFound,
    LargeScriptConfirmationRequired,
    MigrationBlocked, MigrationQueueFull, MigrationRunning,
    ProductionAccessDenied, ProductionConfirmationRequired,
    ReadonlyConnection, ReadonlyQueryRequired, RemotePoolExhausted,
    RestoreAlreadyRunning, RestoreConfirmationRequired, RestoreQueueFull, RestoreUploadNotOwned,
    RowCountTimeout,
    SchemaDiffTooManyTables, SchemaObjectAlreadyExists, SchemaObjectKindUnsupported,
    SchemaObjectNotFound, SchemaObjectOperationUnsupported,
    SchemaSnapshotNotFound, SchemaSnapshotTargetNotFound, SchemaSnapshotTooManyTables,
    ScriptDelimiterDetected, ScriptTooLarge,
    SessionKillFailed, SessionKillUnsupported, SessionRequired,
    SnippetAccessDenied, SnippetNameTaken,
    SqlCancelled, SqlExportTargetRequired, SqlFileAlreadyRunning, SqlFileExpired,
    SqlFileNotReady, SqlFileQueueFull, SqlFileTooLarge, SqlHistoryAllAdminRequired, SqlTimeout,
    StaleSchemaObject, StaleTableDesign, StaleTableObject, StaleTableProperties,
    StorageConnectionFailed, StorageProfileDisabled, StorageProfileInUse, StorageProfileTypeImmutable,
    TableAlreadyExists,
    TransactionAlreadyOpen, TransactionBusy, TransactionNotFound, TransactionNotOwned, TransactionStatementUnsupported,
    UnscopedMutationConfirmationRequired, UploadBusy,
    // Generic fallbacks
    BadRequest, NotFound, InternalError,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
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
pub type MddResult<T> = Result<T, MddError>;
```

### 2.3 Core Domain DTO Structs

```rust
pub const PASSWORD_MASK: &str = "******";

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelSummary {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub has_password: bool,
    pub has_private_key: bool,
    pub has_passphrase: bool,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: i64,
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub environment: Environment,
    pub readonly: bool,
    pub group_name: Option<String>,
    pub tags: Vec<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: SshTunnelSummary,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRequest {
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub password: Option<String>, // None or PASSWORD_MASK preserves existing secret on update
    pub environment: Environment,
    pub readonly: bool,
    pub group_name: Option<String>,
    pub tags: Option<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: Option<SshTunnelConfig>,
}

/// Cell value preserving NULL vs empty string vs typed primitives.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Bytes(String), // hex or base64 display marker
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    pub key: String,
    pub label: String,
    pub type_name: Option<String>,
    pub nullable: bool,
    pub source_table: Option<String>,
    pub source_column: Option<String>,
    pub editable: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlResult {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_locators: Vec<Option<String>>, // HMAC-signed tokens when result is editable
    pub affected_rows: i64,
    pub elapsed_ms: u64,
    pub has_more: bool,
    pub offset: usize,
    pub page_size: usize,
    pub pageable: bool,
    pub editable: bool,
    pub edit_schema: Option<String>,
    pub edit_table: Option<String>,
    pub warnings: Vec<String>,
    pub compilation_errors: Vec<CompilationError>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CompilationError {
    pub line: i32,
    pub position: i32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableFilterRule {
    pub column: String,
    pub operator: FilterOperator,
    pub value: Option<String>,
    pub second_value: Option<String>,
    pub values: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TableSortRule {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum SortDirection { Asc, Desc }

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "UPPERCASE")]
pub enum FilterLogic { And, Or }

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableQuery {
    pub filters: Vec<TableFilterRule>,
    pub sorts: Vec<TableSortRule>,
    pub filter_logic: FilterLogic, // Default::And
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_locators: Vec<Option<String>>,
    pub primary_keys: Vec<String>,
    pub editable: bool,
    pub edit_disabled_reason: Option<String>,
    pub next_cursor: Option<String>,
    pub prev_cursor: Option<String>,
    pub has_more: bool,
    pub elapsed_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub column_size: Option<i32>,
    pub decimal_digits: Option<i32>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub remarks: Option<String>,
    pub extra: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: Option<String>,
    pub primary_key_backing: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: Option<String>,
    pub column: String,
    pub referenced_schema: Option<String>,
    pub referenced_table: String,
    pub referenced_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ObjectDetail {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
    pub columns: Vec<ColumnInfo>,
    pub primary_keys: Vec<String>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub incoming_foreign_keys: Vec<ForeignKeyInfo>,
    pub structure_version: String, // MUST be cleared before saving SchemaSnapshot!
}
```

### 2.4 `ExecutionGuard` & Codec Contracts (in `mdd-core`)

- `ExecutionGuard::check_write(conn: &ConnectionProfile, kind: StatementKind, prod_confirm: Option<&str>, unscoped_stmts: &[String], unscoped_confirmed: bool) -> MddResult<()>`
  1. If `conn.readonly && kind != StatementKind::Query` → `Err(ErrorCode::ReadonlyConnection, 403)`
  2. If `conn.environment == Environment::Prod && prod_confirm != Some(conn.name.as_str())` → `Err(ErrorCode::ProductionConfirmationRequired, 409, confirmation_text = conn.name)`
  3. If `!unscoped_stmts.is_empty() && !unscoped_confirmed` → `Err(ErrorCode::UnscopedMutationConfirmationRequired, 409, statements = unscoped_stmts)`
- `RowLocatorCodec`: `encode(key_values: &[(String, CellValue)], hmac_key: &[u8; 32]) -> String` and `decode(token: &str, hmac_key: &[u8; 32]) -> MddResult<Vec<(String, CellValue)>>`.
- `TableCursorCodec`: `encode` / `decode` HMAC-signed keyset pagination cursors.
- Pure UI/Algorithmic Modules in `mdd-core`:
  - `chart`: `chartable_columns`, `suggest_chart_config`, `build_chart_model` (limits: `MAX_SERIES=8`, `MAX_CATEGORIES=200`, `MAX_PIE_SLICES=6`, `SCALE_MISMATCH_RATIO=20`).
  - `er_layout`: topological layered graph layout (parent/referenced tables left, child tables right, edge routing).
  - `blocking`: `analyze_blocking(sessions, blocks) -> BlockingAnalysis` (root blockers, tree nodes with `downstream_blocked_count`, cycle/deadlock detection).
  - `join_inference`: 4-tier priority ranking (`Confirmed > FrequentMined > NamingInference > OccasionalMined`, `Rejected` excluded).
  - `unknown_objects`: case-folded table identifier checker (skips CTEs, temp tables, table functions, cross-schema refs; only runs when catalog is complete).
  - `command_palette`: `score_command` (prefix 100 > title contains 80 > keyword prefix 70 > keyword contains 60 > title subseq 40 > keyword subseq 30; disabled sorted last; recent 5 bonus).
  - `xlsx`: pure-Rust OOXML writer (>15-digit ints forced to string) & XXE-safe OOXML reader with `styles.xml` date `numFmtId` detection.

---

## 3. `mdd-store` SQLite Schema, Crypto & Audit Chain

### 3.1 SQLite Runtime Settings & 30-Table Schema

SQLite database file: `<desktop_home>/data/mydatadev.db` with `PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 10000;`.

```sql
-- 1. Connections & Pool Settings
CREATE TABLE IF NOT EXISTS db_connection (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    db_type TEXT NOT NULL,
    jdbc_url TEXT NOT NULL,
    username TEXT NOT NULL DEFAULT '',
    encrypted_password TEXT,
    environment TEXT NOT NULL DEFAULT 'dev',
    readonly INTEGER NOT NULL DEFAULT 0,
    group_name TEXT,
    tags TEXT,
    default_schema TEXT,
    init_sql TEXT,
    description TEXT,
    ssh_enabled INTEGER NOT NULL DEFAULT 0,
    ssh_host TEXT,
    ssh_port INTEGER DEFAULT 22,
    ssh_username TEXT,
    ssh_auth_mode TEXT DEFAULT 'PASSWORD',
    ssh_encrypted_password TEXT,
    ssh_encrypted_private_key TEXT,
    ssh_encrypted_passphrase TEXT,
    ssh_server_fingerprint TEXT,
    ssh_skip_host_key_check INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS remote_pool_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    maximum_pool_size INTEGER NOT NULL DEFAULT 10,
    updated_at TEXT NOT NULL
);

-- 2. SQL History, Snippets, File Executions, Command Window, Table Relations
CREATE TABLE IF NOT EXISTS sql_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL,
    sql_text TEXT NOT NULL,
    sql_type TEXT NOT NULL,
    status TEXT NOT NULL,
    elapsed_ms INTEGER NOT NULL,
    error_message TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_snippet (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    description TEXT,
    sql_text TEXT NOT NULL,
    db_type TEXT,
    tags TEXT,
    parameters_json TEXT,
    visibility TEXT NOT NULL DEFAULT 'PRIVATE',
    owner_user_id INTEGER,
    use_count INTEGER NOT NULL DEFAULT 0,
    last_used_at TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_file_execution (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL,
    connection_name TEXT NOT NULL,
    target_db_type TEXT NOT NULL,
    file_name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    detected_charset TEXT NOT NULL DEFAULT 'UTF-8',
    statement_delimiter TEXT,
    transaction_mode TEXT NOT NULL DEFAULT 'AUTOCOMMIT',
    end_of_file_action TEXT NOT NULL DEFAULT 'ROLLBACK',
    transaction_control_count INTEGER NOT NULL DEFAULT 0,
    opaque_count INTEGER NOT NULL DEFAULT 0,
    commit_count INTEGER NOT NULL DEFAULT 0,
    rollback_count INTEGER NOT NULL DEFAULT 0,
    last_commit_index INTEGER,
    transaction_outcome TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    processed_bytes INTEGER NOT NULL DEFAULT 0,
    statement_total INTEGER NOT NULL DEFAULT 0,
    statement_done INTEGER NOT NULL DEFAULT 0,
    failed_start_line INTEGER,
    failed_end_line INTEGER,
    failed_sql TEXT,
    compilation_errors TEXT,
    message TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    actor TEXT NOT NULL DEFAULT 'desktop',
    owner_agent_id TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sql_command_job (
    job_id INTEGER PRIMARY KEY REFERENCES sql_file_execution(id) ON DELETE CASCADE,
    on_error TEXT NOT NULL DEFAULT 'STOP',
    failed_count INTEGER NOT NULL DEFAULT 0,
    first_failed_index INTEGER,
    log_count INTEGER NOT NULL DEFAULT 0,
    log_truncated INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS sql_command_log (
    job_id INTEGER NOT NULL REFERENCES sql_command_job(job_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    kind TEXT NOT NULL,
    statement_index INTEGER,
    start_line INTEGER,
    end_line INTEGER,
    elapsed_ms INTEGER,
    text TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (job_id, seq)
);

CREATE TABLE IF NOT EXISTS table_relation (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    relation_key TEXT NOT NULL,
    left_table TEXT NOT NULL,
    left_column TEXT NOT NULL,
    right_table TEXT NOT NULL,
    right_column TEXT NOT NULL,
    status TEXT NOT NULL, -- CONFIRMED | REJECTED
    source TEXT NOT NULL,
    decided_by TEXT,
    decided_at TEXT NOT NULL,
    UNIQUE (connection_id, relation_key)
);

-- 3. Storage Profiles, Backup Tasks & History, Restore Uploads & Jobs
CREATE TABLE IF NOT EXISTS storage_profile (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    type TEXT NOT NULL, -- SMB | NFS | FTP | SFTP
    host TEXT NOT NULL,
    port INTEGER,
    base_path TEXT,
    username TEXT,
    encrypted_password TEXT,
    smb_share TEXT,
    smb_domain TEXT,
    nfs_export_path TEXT,
    nfs_uid INTEGER,
    nfs_gid INTEGER,
    nfs_groups TEXT,
    ftp_tls_mode TEXT,
    sftp_auth_mode TEXT,
    encrypted_private_key TEXT,
    encrypted_private_key_passphrase TEXT,
    server_fingerprint TEXT,
    skip_server_verification INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_test_status TEXT,
    last_test_message TEXT,
    last_tested_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_task (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    scope TEXT NOT NULL, -- FULL | SCHEMA | TABLES
    schema_name TEXT,
    table_name TEXT,
    backup_method TEXT NOT NULL DEFAULT 'SQL',
    tool_path TEXT,
    extra_args TEXT,
    native_connect_name TEXT,
    cron TEXT,
    schedule_zone TEXT DEFAULT 'UTC',
    retention_count INTEGER DEFAULT 10,
    storage_profile_id INTEGER REFERENCES storage_profile(id),
    remote_path TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_status TEXT,
    last_message TEXT,
    last_file_path TEXT,
    last_file_size INTEGER,
    last_run_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS backup_task_table (
    task_id INTEGER NOT NULL REFERENCES backup_task(id) ON DELETE CASCADE,
    target_order INTEGER NOT NULL,
    table_name TEXT NOT NULL,
    PRIMARY KEY (task_id, target_order)
);

CREATE TABLE IF NOT EXISTS backup_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES backup_task(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL,
    status TEXT NOT NULL,
    message TEXT,
    file_path TEXT,
    remote_path TEXT,
    storage_profile_id INTEGER,
    staging_file_path TEXT,
    upload_status TEXT,
    file_size INTEGER,
    checksum_sha256 TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL,
    finished_at TEXT
);

CREATE TABLE IF NOT EXISTS restore_upload (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    original_name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    file_size INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    file_format TEXT NOT NULL,
    source_db_type TEXT,
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS restore_job (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_kind TEXT NOT NULL,
    source_id INTEGER NOT NULL,
    source_name TEXT NOT NULL,
    source_file_path TEXT NOT NULL,
    source_checksum TEXT,
    file_format TEXT NOT NULL,
    source_db_type TEXT,
    target_connection_id INTEGER NOT NULL,
    target_db_type TEXT NOT NULL,
    conflict_mode TEXT NOT NULL,
    namespace_mapping TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    progress_current INTEGER NOT NULL DEFAULT 0,
    progress_total INTEGER NOT NULL DEFAULT 0,
    message TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    actor TEXT NOT NULL DEFAULT 'desktop',
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

-- 4. Scheduled Exports & Schema Snapshots
CREATE TABLE IF NOT EXISTS scheduled_query (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    sql_text TEXT NOT NULL,
    export_format TEXT NOT NULL,
    cron TEXT NOT NULL,
    schedule_zone TEXT NOT NULL DEFAULT 'UTC',
    enabled INTEGER NOT NULL DEFAULT 1,
    production_confirmed INTEGER NOT NULL DEFAULT 0,
    last_run_at TEXT,
    last_status TEXT,
    last_message TEXT,
    last_file TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS scheduled_query_run (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER NOT NULL REFERENCES scheduled_query(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL,
    task_name TEXT NOT NULL,
    status TEXT NOT NULL,
    message TEXT,
    started_at TEXT NOT NULL,
    finished_at TEXT,
    file_name TEXT,
    file_path TEXT,
    file_size INTEGER
);

CREATE TABLE IF NOT EXISTS schema_snapshot (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    schema_name TEXT NOT NULL,
    label TEXT,
    table_count INTEGER NOT NULL,
    checksum_sha256 TEXT NOT NULL,
    content TEXT NOT NULL, -- sorted ObjectDetail JSON with structureVersion stripped
    captured_by TEXT NOT NULL,
    captured_at TEXT NOT NULL,
    last_seen_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS schema_snapshot_target (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    schema_name TEXT NOT NULL,
    cron TEXT NOT NULL,
    schedule_zone TEXT NOT NULL DEFAULT 'UTC',
    enabled INTEGER NOT NULL DEFAULT 1,
    keep_snapshots INTEGER NOT NULL DEFAULT 30,
    last_run_at TEXT,
    last_status TEXT,
    last_message TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (connection_id, schema_name)
);

-- 5. Heterogeneous Migration Engine (.mddpkg)
CREATE TABLE IF NOT EXISTS migration_artifact (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    file_path TEXT NOT NULL,
    storage_profile_id INTEGER,
    remote_path TEXT,
    file_size INTEGER NOT NULL,
    checksum TEXT NOT NULL,
    source_db_type TEXT NOT NULL,
    source_version TEXT,
    source_schema TEXT,
    format_version INTEGER NOT NULL DEFAULT 1,
    table_count INTEGER NOT NULL DEFAULT 0,
    total_rows INTEGER NOT NULL DEFAULT 0,
    total_bytes INTEGER NOT NULL DEFAULT 0,
    manifest_json TEXT NOT NULL,
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    expires_at TEXT
);

CREATE TABLE IF NOT EXISTS migration_job (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    mode TEXT NOT NULL, -- DIRECT | EXPORT_ARTIFACT | IMPORT_ARTIFACT
    source_kind TEXT NOT NULL,
    source_connection_id INTEGER,
    source_artifact_id INTEGER,
    source_db_type TEXT NOT NULL,
    source_schema TEXT,
    target_connection_id INTEGER,
    target_db_type TEXT NOT NULL,
    target_schema TEXT,
    output_artifact_id INTEGER,
    conflict_mode TEXT NOT NULL,
    options_json TEXT NOT NULL,
    assessment_json TEXT,
    snapshot_token TEXT,
    status TEXT NOT NULL,
    phase TEXT,
    total_items INTEGER NOT NULL DEFAULT 0,
    completed_items INTEGER NOT NULL DEFAULT 0,
    failed_items INTEGER NOT NULL DEFAULT 0,
    total_rows INTEGER NOT NULL DEFAULT 0,
    migrated_rows INTEGER NOT NULL DEFAULT 0,
    migrated_bytes INTEGER NOT NULL DEFAULT 0,
    verify_status TEXT,
    verify_report_json TEXT,
    actor TEXT NOT NULL DEFAULT 'desktop',
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS migration_item (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id INTEGER NOT NULL REFERENCES migration_job(id) ON DELETE CASCADE,
    item_kind TEXT NOT NULL,
    source_name TEXT NOT NULL,
    target_name TEXT NOT NULL,
    table_id TEXT,
    execution_order INTEGER NOT NULL,
    status TEXT NOT NULL,
    source_rows INTEGER DEFAULT 0,
    migrated_rows INTEGER DEFAULT 0,
    migrated_bytes INTEGER DEFAULT 0,
    total_parts INTEGER DEFAULT 0,
    completed_parts INTEGER DEFAULT 0,
    checkpoint_json TEXT,
    ddl_json TEXT,
    warnings_json TEXT,
    verify_status TEXT,
    verify_detail_json TEXT,
    error_message TEXT,
    started_at TEXT,
    finished_at TEXT
);

-- 6. MCP Server Settings & Agents
CREATE TABLE IF NOT EXISTS mcp_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 1,
    default_query_rows INTEGER NOT NULL DEFAULT 100,
    max_query_rows INTEGER NOT NULL DEFAULT 500,
    max_result_cells INTEGER NOT NULL DEFAULT 20000,
    max_result_text_chars INTEGER NOT NULL DEFAULT 1000000,
    max_cell_text_chars INTEGER NOT NULL DEFAULT 20000,
    max_sql_chars INTEGER NOT NULL DEFAULT 200000,
    query_timeout_seconds INTEGER NOT NULL DEFAULT 30,
    execute_timeout_seconds INTEGER NOT NULL DEFAULT 60,
    export_max_kilobytes INTEGER NOT NULL DEFAULT 1024,
    script_max_concurrent_per_connection INTEGER NOT NULL DEFAULT 1,
    metadata_page_size INTEGER NOT NULL DEFAULT 50,
    max_metadata_page_size INTEGER NOT NULL DEFAULT 200,
    table_page_size INTEGER NOT NULL DEFAULT 50,
    max_table_page_size INTEGER NOT NULL DEFAULT 100,
    session_ttl_minutes INTEGER NOT NULL DEFAULT 120,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_agent (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    agent_id TEXT NOT NULL UNIQUE,
    key_hash TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    allow_production INTEGER NOT NULL DEFAULT 0,
    allow_connection_management INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS mcp_agent_connection (
    agent_id TEXT NOT NULL REFERENCES mcp_agent(agent_id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    access_level TEXT NOT NULL DEFAULT 'READ_ONLY',
    PRIMARY KEY (agent_id, connection_id)
);

CREATE TABLE IF NOT EXISTS mcp_allowed_origin (
    origin TEXT PRIMARY KEY
);

-- 7. Users, Groups, Connection Access, PATs, Audit Log + Chain
CREATE TABLE IF NOT EXISTS app_user (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL DEFAULT 'LOCAL',
    subject TEXT,
    username TEXT NOT NULL UNIQUE,
    display_name TEXT NOT NULL,
    password_hash TEXT,
    role TEXT NOT NULL DEFAULT 'OPERATOR',
    enabled INTEGER NOT NULL DEFAULT 1,
    auth_version INTEGER NOT NULL DEFAULT 1,
    last_login_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_user_group (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    description TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_user_group_member (
    group_id INTEGER NOT NULL REFERENCES app_user_group(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES app_user(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (group_id, user_id)
);

CREATE TABLE IF NOT EXISTS connection_access_policy (
    connection_id INTEGER PRIMARY KEY REFERENCES db_connection(id) ON DELETE CASCADE,
    access_mode TEXT NOT NULL DEFAULT 'OPEN',
    owner_user_id INTEGER,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS connection_access_grant (
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    grantee_type TEXT NOT NULL, -- USER | GROUP
    grantee_id INTEGER NOT NULL,
    permission TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (connection_id, grantee_type, grantee_id, permission)
);

CREATE TABLE IF NOT EXISTS app_access_token (
    id TEXT PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES app_user(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    secret_hash TEXT NOT NULL,
    issued_auth_version INTEGER NOT NULL,
    issued_provider TEXT NOT NULL,
    connection_scope TEXT NOT NULL DEFAULT 'ALL',
    expires_at TEXT,
    last_used_at TEXT,
    last_used_ip TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS app_access_token_connection (
    token_id TEXT NOT NULL REFERENCES app_access_token(id) ON DELETE CASCADE,
    connection_id INTEGER NOT NULL REFERENCES db_connection(id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, connection_id)
);

CREATE TABLE IF NOT EXISTS audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    connection_id INTEGER,
    target TEXT,
    detail TEXT,
    remote_address TEXT,
    forwarded_for TEXT,
    user_agent TEXT,
    request_id TEXT,
    prev_hash TEXT,
    event_hash TEXT,
    created_at_ms INTEGER NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_chain_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    anchor_hash TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
```

### 3.2 `AuditChain` Exact Hash Format (100% Parity with Java `AuditChain.java`)

Every event hash is `hex(SHA-256(field_0 || field_1 || ... || field_10))` over 11 ordered optional UTF-8 string fields:
`[previous_hash, actor, action, connection_id.map(|id| id.to_string()), target, detail, remote_address, forwarded_for, user_agent, request_id, Some(created_at_ms.to_string())]`.
Encoding per field:
- `None` → single byte `0xFF`
- `Some(s)` → big-endian `u32` byte length (`(len as u32).to_be_bytes()`) followed by `s.as_bytes()`.

### 3.3 `CryptoService` & `ConfigArchiveCrypto`
- `CryptoService::new(master_key_material: &str)` derives `key = SHA-256(master_key_material.as_bytes())` (32 bytes).
  - `encrypt(&self, plaintext: &str) -> MddResult<String>`: random 12-byte IV + `AES-256-GCM` → `Base64(IV || ciphertext || tag)`.
  - `decrypt(&self, b64: &str) -> MddResult<String>`.
  - `sign(&self, value: &str) -> [u8; 32]`: `HMAC-SHA256(key, value)`.
  - Startup check: loads master key from macOS Keychain (`keyring` service `"MyDataDev"`) or `<home>/secrets/mydatadev-master.key`, validates decryption of all stored ciphertexts before returning `Store`.
- `ConfigArchiveCrypto`: `format = "mydatadev-config-archive"`, `version = 1`, `PBKDF2-HMAC-SHA256` (210,000 iterations; valid 100k–5M), 16-byte salt, min passphrase length 12, `AES-256-GCM` with serialized header as AAD.

---

## 4. `mdd-dialects` Exact Trait Contract

```rust
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SchemaObjectCapability {
    pub kind: SchemaObjectKind,
    pub operations: Vec<SchemaObjectOperation>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseCapabilities {
    pub table_browse: bool,
    pub table_edit: bool,
    pub table_design: bool,
    pub explain: bool,
    pub native_backup_methods: Vec<String>,
    pub native_restore_methods: Vec<String>,
    pub schema_objects: Vec<SchemaObjectCapability>,
}

#[derive(Clone, Debug)]
pub struct ImportConflictStyle {
    pub insert_keyword: String,   // e.g. "INSERT INTO", "INSERT IGNORE INTO"
    pub values_keyword: String,   // default "VALUES"
    pub conflict_clause: String,  // e.g. "ON CONFLICT (...) DO NOTHING"
}

pub trait DatabaseDialect: Send + Sync {
    fn db_type(&self) -> DbType;
    fn supports(&self, db_type: DbType, url: &str) -> bool;
    fn capabilities(&self) -> DatabaseCapabilities;
    fn namespace_kind(&self) -> NamespaceKind { NamespaceKind::Schema }

    // Identifiers & Literals
    fn quote_identifier(&self, ident: &str) -> String;
    fn qualified_name(&self, ns: Option<&str>, name: &str) -> String;
    fn fold_unquoted_identifier(&self, ident: &str) -> String { ident.to_string() }
    fn cast_to_text(&self, expr: &str) -> String;
    fn script_literal(&self, val: &CellValue) -> String;
    fn script_statement_separator(&self) -> &'static str { ";" }

    // Querying & Pagination
    fn supports_cte_result_pushdown(&self) -> bool { true }
    fn page_query(&self, base_sql: &str, limit: usize, offset: usize) -> String;
    fn explain_sql(&self, sql: &str) -> Option<String>;

    // DDL & Design
    fn supports_column_comments(&self) -> bool { true }
    fn supports_multi_row_values(&self) -> bool { true }
    fn ddl_commits_implicitly(&self) -> bool { false }
    fn create_table_sql(&self, ns: Option<&str>, table: &str, design: &TableDesignRequest) -> MddResult<Vec<String>>;
    fn alter_table_sql(&self, ns: Option<&str>, table: &str, original: &ObjectDetail, design: &TableDesignRequest) -> MddResult<Vec<String>>;
    fn rename_table_sql(&self, ns: Option<&str>, old: &str, new: &str) -> String;
    fn drop_table_sql(&self, ns: Option<&str>, table: &str) -> String;
    fn import_conflict_style(&self, mode: ImportConflictMode, cols: &[String], keys: &[String]) -> Option<ImportConflictStyle>;

    // Diagnostics, Sessions & Programmable Objects
    fn active_sessions_sql(&self) -> Option<&'static str> { None }
    fn blocking_sessions_sql(&self) -> Option<&'static str> { None }
    fn supports_kill_session(&self) -> bool { false }
    fn kill_session_sql(&self, session_id: &str) -> Option<String> { None }
    fn compilation_errors_sql(&self) -> Option<&'static str> { None }
    fn routine_output_enable_sql(&self) -> Option<&'static str> { None }
    fn routine_output_fetch_call(&self) -> Option<&'static str> { None }
    fn schema_objects(&self) -> &dyn SchemaObjectSql;
}

pub trait SchemaObjectSql: Send + Sync {
    fn list_sql(&self, kind: SchemaObjectKind) -> Option<&'static str>;
    fn detail_sql(&self, kind: SchemaObjectKind) -> Option<&'static str>;
    fn dependencies_sql(&self, kind: SchemaObjectKind) -> Option<&'static str>;
    fn template_ddl(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String>;
    fn drop_sql(&self, kind: SchemaObjectKind, ns: Option<&str>, name: &str) -> Option<String>;
    fn refresh_sql(&self, ns: Option<&str>, name: &str) -> Option<String> { None }
    fn toggle_trigger_sql(&self, ns: Option<&str>, name: &str, enable: bool) -> Option<String> { None }
}
```

**`DialectRegistry` Resolution Priority (Exact Order)**:
`OceanBaseMySql` → `OceanBaseOracle` → `Oracle` → `MariaDb` → `MySql` → `Dameng` → `PostgreSql` → `SqlServer` → `Sqlite` → `ClickHouse` → `H2` → `DefaultDialect`.

**Other `mdd-dialects` Exports**:
- `SqlSplitter::split(sql: &str, db_type: DbType, custom_delimiter: Option<&str>) -> Vec<SqlStatementSpan>` (tracks `start_line`, `end_line`, raw text, handles string literals, comments, `$$`, `DELIMITER`, `GO`, PL/SQL `/`).
- `SqlClassifier::classify(sql: &str) -> ClassifiedStatement` (`kind: StatementKind`, `is_unscoped_mutation: bool`, `creates_routine: Option<RoutineHeader>`).
- `SqlFormatter::format(sql: &str, db_type: DbType) -> String`.
- `SqlParameters::parse(sql: &str) -> Vec<String>` and `bind(sql: &str, params: &HashMap<String, SqlParamValue>) -> (String, Vec<SqlParamValue>)`.
- `SqlResultPushdown::wrap(dialect: &dyn DatabaseDialect, base_sql: &str, filters: &[TableFilterRule], sorts: &[TableSortRule]) -> (String, Vec<String>)`.
- `SqlJoinMiner::mine(statements: &[String]) -> Vec<MinedTableRelation>`.

---

## 5. `mdd-engine` & `mdd-ops` Async Service Facades

UI crates and `mdd-server` depend ONLY on a single shared `Arc<AppServices>` handle:

```rust
pub struct AppServices {
    pub store: Arc<Store>,
    pub dialects: Arc<DialectRegistry>,
    pub engine: Arc<EngineHub>,
    pub ops: Arc<OpsHub>,
    pub events: tokio::sync::broadcast::Sender<BackendEvent>,
}
```

### 5.1 `EngineHub` (`mdd-engine`) Methods

- **Connections & Pools**:
  - `list_connections(&self, actor: &ActorContext) -> MddResult<Vec<ConnectionProfile>>`
  - `create_connection(&self, actor: &ActorContext, req: ConnectionRequest) -> MddResult<ConnectionProfile>`
  - `update_connection(&self, actor: &ActorContext, id: i64, req: ConnectionRequest) -> MddResult<ConnectionProfile>`
  - `delete_connection(&self, actor: &ActorContext, id: i64) -> MddResult<()>`
  - `test_connection(&self, req: TestConnectionRequest) -> MddResult<ConnectionTestResponse>`
  - `pool_overview(&self) -> ConnectionPoolOverview`, `close_pool(&self, id: i64) -> MddResult<()>`, `update_pool_settings(&self, max_size: u32) -> MddResult<()>`
  - `server_info(&self, conn_id: i64) -> MddResult<DatabaseServerInfo>`, `capability_report(&self, conn_id: i64) -> MddResult<CapabilityReport>`
- **Metadata & Schema Objects**:
  - `list_namespaces(&self, conn_id: i64) -> MddResult<Vec<String>>`
  - `list_objects(&self, conn_id: i64, schema: Option<&str>, keyword: Option<&str>, page: usize, page_size: usize) -> MddResult<ObjectPage>`
  - `completion_catalog(&self, conn_id: i64, schema: Option<&str>) -> MddResult<CompletionCatalog>`
  - `search_objects(&self, conn_id: i64, schema: Option<&str>, keyword: &str, limit: usize) -> MddResult<Vec<ObjectSearchHit>>`
  - `object_detail(&self, conn_id: i64, schema: Option<&str>, name: &str) -> MddResult<ObjectDetail>`
  - `object_ddl(&self, conn_id: i64, schema: Option<&str>, name: &str) -> MddResult<String>`
  - `object_row_count(&self, conn_id: i64, schema: Option<&str>, name: &str) -> MddResult<i64>`
  - `schema_diagram(&self, conn_id: i64, schema: Option<&str>) -> MddResult<SchemaDiagram>`
  - `preview_table_design` / `execute_table_design` / `preview_table_lifecycle` / `execute_table_lifecycle`
  - `list_schema_objects` / `schema_object_detail` / `schema_object_template` / `preview_schema_object_lifecycle` / `execute_schema_object_lifecycle`
  - `invoke_routine(&self, req: RoutineInvokeRequest) -> MddResult<RoutineInvokeResponse>`
  - `mysql_table_properties` / `oracle_table_storage` / `table_relations_view` / `decide_table_relation` / `remove_table_relation`
- **SQL & Transactions**:
  - `execute_sql(&self, actor: &ActorContext, req: SqlExecuteRequest) -> MddResult<SqlResult>`
  - `execute_query_readonly(&self, actor: &ActorContext, req: SqlExecuteRequest) -> MddResult<SqlResult>`
  - `execute_script(&self, actor: &ActorContext, req: SqlScriptRequest) -> MddResult<SqlScriptResponse>`
  - `query_page(&self, actor: &ActorContext, req: SqlPageRequest) -> MddResult<SqlResult>`
  - `explain(&self, actor: &ActorContext, req: SqlExecuteRequest) -> MddResult<SqlResult>`
  - `cancel_execution(&self, execution_id: &str) -> MddResult<()>`
  - `begin_transaction` / `active_transaction` / `execute_in_transaction` / `commit_transaction` / `rollback_transaction`
- **Table Data, Export, Import & Sessions**:
  - `query_table(&self, actor: &ActorContext, req: TableDataRequest) -> MddResult<TablePage>`
  - `preview_data_edits` / `conflict_row` / `commit_data_edits`
  - `export_query(&self, actor: &ActorContext, req: ExportRequest) -> MddResult<ExportArtifact>`
  - `export_table(&self, actor: &ActorContext, req: TableExportRequest) -> MddResult<ExportArtifact>`
  - `list_sessions(&self, conn_id: i64) -> MddResult<DatabaseSessionPage>`
  - `kill_session(&self, actor: &ActorContext, conn_id: i64, session_id: &str, prod_confirm: Option<&str>) -> MddResult<()>`

### 5.2 `OpsHub` (`mdd-ops`) Methods

- `active_operations(&self, conn_id: Option<i64>) -> ActiveOperations` + real-time broadcast over `AppServices.events` (`BackendEvent::BackgroundTaskUpdated`).
- **Backup, Storage & Restore**: `list_backup_tasks`, `save_backup_task`, `delete_backup_task`, `run_backup`, `cancel_backup`, `verify_backup`, `retry_backup_upload`, `backup_history`, `list_storage_profiles`, `save_storage_profile`, `test_storage_profile`, `detect_native_tools`, `preflight_restore`, `start_restore`, `cancel_restore`, `list_restores`.
- **SQL Files & Command Window**: `submit_sql_file`, `submit_command_window`, `submit_csv_import`, `submit_xlsx_import`, `start_sql_file`, `cancel_sql_file`, `command_log`, `list_sql_files`.
- **Scheduled Queries**: `list_scheduled_queries`, `save_scheduled_query`, `run_scheduled_query`, `cancel_scheduled_query`, `scheduled_query_runs`, `delete_scheduled_query`.
- **Diff, Snapshots, Export, Search, Transfer**:
  - `compare_schema(&self, req: SchemaDiffRequest) -> MddResult<SchemaDiffResponse>`
  - `compare_data(&self, req: DataDiffRequest) -> MddResult<DataDiffResponse>`
  - `capture_snapshot` / `snapshot_timeline` / `snapshot_drift` / `save_snapshot_target` / `delete_snapshot_target`
  - `schema_export_candidates` / `schema_export_script`
  - `search_data(&self, req: DataSearchRequest) -> MddResult<DataSearchResponse>`
  - `start_data_transfer(&self, req: DataTransferRequest) -> MddResult<SqlFileExecution>`
- **Heterogeneous Migration Engine**:
  - `migration_dialects`, `assess_migration`, `start_migration`, `cancel_migration`, `retry_failed_migration`, `verify_migration`, `migration_report_markdown`, `list_migration_jobs`, `get_migration_job`, `list_migration_artifacts`, `delete_migration_artifact`.
- **Config Archive**: `export_connection_archive(ids, include_mcp, passphrase)` / `import_connection_archive(envelope, passphrase)`.

---

## 6. `mdd-server` & `mdd-cli` Contracts

### 6.1 Local Runtime Endpoint Discovery (`<desktop_home>/runtime/cli-endpoint.json`)

Written atomically (mode `0600` on Unix) when `mdd-server` binds `127.0.0.1:<port>` (default `5173`), removed on shutdown:

```json
{
  "pid": 12345,
  "port": 5173,
  "version": "1.0.3",
  "startedAt": "2026-12-19T15:35:00.000Z"
}
```

### 6.2 Embedded MCP Server (`/mcp` — Streamable HTTP)

- Auth: `Authorization: Bearer <agent_api_key>` verified against `mcp_agent.key_hash` + `Origin` whitelist check.
- **Strict JSON Rule**: Structured tool results MUST serialize all schema fields including explicit `null` values (never omit `None` keys in MCP tool responses).
- **Error Format**: Tool failures return `[ERROR_CODE] 中文说明` (e.g., `[SQL_TIMEOUT] ...`, `[PRODUCTION_CONFIRMATION_REQUIRED] ...`).
- **Exact 20 Tools**:

| Tool Name | Access Level / Gate | Required Params | Optional Params |
| --- | --- | --- | --- |
| `db_list_connections` | Any agent | *(none)* | *(none)* |
| `db_list_namespaces` | `READ_ONLY` | `connectionId` | `keyword`, `page`, `pageSize` |
| `db_search_objects` | `READ_ONLY` | `connectionId` | `schemaName`, `keyword`, `page`, `pageSize` |
| `db_describe_object` | `READ_ONLY` | `connectionId`, `objectName` | `schemaName` |
| `db_get_object_ddl` | `READ_ONLY` | `connectionId`, `objectName` | `schemaName` |
| `db_browse_table` | `READ_ONLY` | `connectionId`, `tableName` | `schemaName`, `cursor`, `pageSize`, `filters`, `sorts` |
| `db_query` | `READ_ONLY` | `connectionId`, `query` | `schemaName`, `maxRows`, `offset` |
| `db_explain` | `READ_ONLY` | `connectionId`, `query` | `schemaName` |
| `db_export_query` | `READ_ONLY` | `connectionId`, `query`, `format` | `schemaName`, `maxRows`, `targetTableName` |
| `db_list_schema_objects` | `READ_ONLY` | `connectionId`, `kind` | `schemaName`, `keyword`, `statusFilter`, `page`, `pageSize` |
| `db_get_schema_object` | `READ_ONLY` | `connectionId`, `objectKey` | `sourceOffset`, `sourceMaxChars`, `expectedSourceVersion` |
| `db_execute` | `DATA_WRITE` / `FULL` | `connectionId`, `statement` | `schemaName`, `productionConfirmation`, `unscopedMutationConfirmed` |
| `db_execute_script` | `DATA_WRITE` / `FULL` | `connectionId`, `script`, `transactionMode`, `endOfFileAction` | `productionConfirmation`, `unscopedMutationConfirmed` |
| `db_list_script_tasks` | `READ_ONLY` | `connectionId` | `activeOnly`, `page`, `pageSize` |
| `db_script_status` | `READ_ONLY` | `taskId` | `waitSeconds` (0–60) |
| `db_cancel_script` | `DATA_WRITE` / `FULL` | `taskId` | *(none)* |
| `db_test_connection` | `allowConnectionManagement` | *(either `connectionId` or `jdbcUrl`)* | `connectionId`, `jdbcUrl`, `username`, `password`, `environment` |
| `db_create_connection` | `allowConnectionManagement` | `name`, `dbType`, `jdbcUrl` | `username`, `password`, `environment`, `readonly` (def `true`), `groupName`, `tags`, `defaultSchema`, `description`, `autoGrant` (def `true`), `productionConfirmation` |
| `db_update_connection` | `allowConnectionManagement` | `connectionId` | `name`, `dbType`, `jdbcUrl`, `username`, `password`, `environment`, `readonly`, `groupName`, `tags`, `defaultSchema`, `description`, `productionConfirmation` |
| `db_delete_connection` | `allowConnectionManagement` | `connectionId`, `confirmName` | *(none)* |

### 6.3 Core `/api/*` Endpoints for `mdd-cli` Parity

`mdd-server` exposes the REST contract consumed by `mdd-cli`:
- `GET /api/system/info` (`{ mode: "desktop", version, apiVersion: 1 }`), `GET /api/auth/status`, `GET /api/auth/whoami`
- `GET /api/connections`, `GET /api/connections/{id}/server-info`, `POST /api/connections/{id}/test`
- `POST /api/sql/query`, `POST /api/sql/execute`, `POST /api/sql/execute-script`, `POST /api/sql/explain`, `POST /api/sql/export`
- `POST /api/sql/transactions`, `GET /api/sql/transactions/active`, `POST /api/sql/transactions/{id}/execute`, `POST /api/sql/transactions/{id}/commit`, `POST /api/sql/transactions/{id}/rollback`
- `POST /api/sql-file-executions/scripts`, `GET /api/sql-file-executions/{id}`, `POST /api/sql-file-executions/{id}/cancel`
- `GET /api/metadata/{connId}`, `GET /api/metadata/{connId}/objects/detail`, `GET /api/metadata/{connId}/objects/ddl`, `GET /api/metadata/{connId}/search`
- `POST /api/data/table/export`

---

## 7. GPUI State & UI Integration Contract

### 7.1 Theme Tokens (`mdd-ui-shell::theme::ThemeTokens`)

Exact light & dark tokens synchronized with `gpui-kit` `Theme`:

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeMode { Light, Dark }

#[derive(Clone, Debug)]
pub struct ThemeTokens {
    pub mode: ThemeMode,
    pub app_bg: u32,           // Light 0xeef2f7 | Dark 0x0b0f15
    pub surface: u32,          // Light 0xffffff | Dark 0x111720
    pub surface_raised: u32,   // Light 0xffffff | Dark 0x171e29
    pub surface_subtle: u32,   // Light 0xf6f8fb | Dark 0x0e141d
    pub surface_hover: u32,    // Light 0xedf3ff | Dark 0x1b2a42
    pub border: u32,           // Light 0xd8dee8 | Dark 0x2c3645
    pub border_subtle: u32,    // Light 0xe8edf3 | Dark 0x222b38
    pub text: u32,             // Light 0x172033 | Dark 0xe6eaf0
    pub text_secondary: u32,   // Light 0x596579 | Dark 0xadb8c8
    pub primary: u32,          // Light 0x2769d3 | Dark 0x69a1ff
    pub primary_soft: u32,     // Light 0xeaf2ff | Dark 0x162946
    pub success: u32,          // Light 0x17834b | Dark 0x4fbd83
    pub warning: u32,          // Light 0xb76508 | Dark 0xe9a34b
    pub danger: u32,           // Light 0xd73a49 | Dark 0xff6b77
    pub code_keyword: u32,     // Light 0x0550ae | Dark 0x79b8ff
    pub code_string: u32,      // Light 0x0a7c42 | Dark 0x7ee2a8
    pub code_number: u32,      // Light 0x9a3412 | Dark 0xffab70
    pub code_comment: u32,     // Light 0x6b7280 | Dark 0xb5c1d2
    pub code_operator: u32,    // Light 0x57606a | Dark 0xb8c2cf
    pub code_function: u32,    // Light 0x6639ba | Dark 0xc8a5ff
    pub code_type: u32,        // Light 0xa35a07 | Dark 0xffc879
    pub chart_series: [u32; 8],// Fixed colorblind-safe 8-slot order (see ORIGINAL_SPEC.md §4.4)
}
```

Typography scale: `xs = 11.0`, `sm = 12.0`, `md = 13.0` (base), `lg = 14.0`, `xl = 17.0` (never `< 11px` for CJK legibility). Drawer widths: `form = 480.0`, `browse = 720.0`, `workspace = 1100.0`. Modal widths: `form = 640.0`, `wide = 880.0`.

### 7.2 Shared GPUI `AppState` Entity & `DocumentTab` Model (`mdd-ui-shell`)

All UI crates communicate through a single GPUI `Entity<AppState>` and `cx.emit(WorkbenchEvent)` — no cross-sibling UI crate dependencies!

```rust
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentTabId {
    Sql(String),
    CommandWindow(String),
    TableData { connection_id: i64, schema: Option<String>, table: String },
    ObjectDetail { connection_id: i64, schema: Option<String>, name: String, object_type: String },
    SchemaObject { connection_id: i64, schema: Option<String>, kind: SchemaObjectKind, name: String },
    ErDiagram { connection_id: i64, schema: Option<String> },
}

#[derive(Clone, Debug)]
pub struct DocumentTab {
    pub id: DocumentTabId,
    pub title: String,
    pub connection_id: i64,
    pub execution_schema: Option<String>, // per-tab independent schema for SQL tabs
    pub dirty: bool,
}

#[derive(Clone, Debug)]
pub enum WorkbenchEvent {
    SelectConnection(i64),
    OpenTab(DocumentTab),
    CloseTab(DocumentTabId),
    ActivateTab(DocumentTabId),
    OpenSqlWithScript { connection_id: i64, schema: Option<String>, title: String, sql: String },
    OpenManagement(ManagementSection),
    CloseManagement,
    OpenCommandPalette,
    OpenObjectSearch,
    ToggleExplorer,
    ToggleTheme,
    RequestConfirmation { prompt: ConfirmationPrompt, reply: oneshot::Sender<Option<ConfirmationResult>> },
    NotifyStatus(WorkspaceStatus),
    MetadataInvalidated { connection_id: i64, schema: Option<String> },
    ConnectionsChanged,
    BackgroundTasksUpdated(ActiveOperations),
}
```

### 7.3 View Entrypoints Exported to `mdd-app`

Each UI crate exposes clean GPUI `Entity<V>` constructors taking `(services: Arc<AppServices>, app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<V>)`:

- **`mdd-ui-shell`**:
  - `AppHeaderView::new(...)` (renders brand, docked active-tab actions on wide ≥1200px, connection picker + docked schema picker, background tasks badge, Management button, theme toggle)
  - `DocumentTabStripView::new(...)` (flat multi-connection tab strip with overflow scroll, dirty markers, prod badges, `+` button)
  - `ResourceExplorerView::new(...)` (schema selector, search, favorites/recent, `ObjectTree`, context menus)
  - `WorkspaceStatusBarView::new(...)` (status icon/text + trailing slot)
  - `CommandPaletteModal::new(...)` (`Ctrl/Cmd+K`), `ObjectSearchModal::new(...)` (`Ctrl/Cmd+P`), `TypedConfirmationModal::new(...)`
- **`mdd-ui-sql`**:
  - `SqlWorkspaceView::new(tab_id, ...)` (SQL editor + completion + diagnostics + toolbar + split `ResultGridView` / `ResultChartView` / `ExplainInsightsView` / `CommandConsoleView` + drawers: `SqlHistoryDrawer`, `SqlSnippetDrawer`, `SqlFileDrawer`)
- **`mdd-ui-table`**:
  - `TableWorkspaceView::new(conn_id, schema, table, ...)` (`EditableTableView`, `TableQueryBuilderDrawer`, batch edit bar, undo/redo, import/export, conflict modal)
  - `ObjectDetailView::new(conn_id, schema, name, ...)` (columns, indexes, MySQL props, Oracle storage, relations, DDL, `TableDefinitionEditorView`)
  - `SchemaObjectView::new(conn_id, schema, kind, name, ...)` (source editor, compilation errors, routine invoke modal)
  - `ErDiagramView::new(conn_id, schema, ...)` (GPUI canvas FK graph with pan/zoom)
- **`mdd-ui-mgmt`**:
  - `ManagementDrawerView::new(...)` (left 4-group nav + top merged entry tabs + all 18 management panels + `AccessTokenModal`)
- **`mdd-app`**:
  - `RootWorkbenchView` composes `AppHeaderView` + horizontal split (`ResourceExplorerView` | `DocumentTabStripView` + active tab view) + `WorkspaceStatusBarView` + overlay stack (`ManagementDrawerView`, palettes, confirmation modals), registers global keybindings (`Ctrl/Cmd+Enter`, `Ctrl/Cmd+Shift+F`, `Ctrl/Cmd+B`, `Ctrl/Cmd+P`, `Ctrl/Cmd+K`, `Ctrl/Cmd+S`, `Alt+N`, `Alt+1..9`), and guards window close/quit against active jobs, dirty edits, or open transactions.
