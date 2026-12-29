use crate::i18n::{CoreMsg, Locale, current_locale, messages};
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DbType {
    #[serde(rename = "h2")]
    H2,
    #[serde(rename = "mysql")]
    MySql,
    #[serde(rename = "mariadb")]
    MariaDb,
    #[serde(rename = "postgresql")]
    PostgreSql,
    #[serde(rename = "oracle")]
    Oracle,
    #[serde(rename = "dm")]
    Dameng,
    #[serde(rename = "oceanbase-mysql")]
    OceanBaseMySql,
    #[serde(rename = "oceanbase-oracle")]
    OceanBaseOracle,
    #[serde(rename = "sqlserver")]
    SqlServer,
    #[serde(rename = "sqlite")]
    Sqlite,
    #[serde(rename = "clickhouse")]
    ClickHouse,
}

impl DbType {
    pub const ALL: &'static [DbType] = &[
        DbType::H2,
        DbType::MySql,
        DbType::PostgreSql,
        DbType::Oracle,
        DbType::Dameng,
        DbType::OceanBaseMySql,
        DbType::OceanBaseOracle,
        DbType::SqlServer,
        DbType::Sqlite,
        DbType::MariaDb,
        DbType::ClickHouse,
    ];

    pub fn code(&self) -> &'static str {
        match self {
            Self::H2 => "h2",
            Self::MySql => "mysql",
            Self::MariaDb => "mariadb",
            Self::PostgreSql => "postgresql",
            Self::Oracle => "oracle",
            Self::Dameng => "dm",
            Self::OceanBaseMySql => "oceanbase-mysql",
            Self::OceanBaseOracle => "oceanbase-oracle",
            Self::SqlServer => "sqlserver",
            Self::Sqlite => "sqlite",
            Self::ClickHouse => "clickhouse",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::H2 => "H2",
            Self::MySql => "MySQL",
            Self::MariaDb => "MariaDB",
            Self::PostgreSql => "PostgreSQL",
            Self::Oracle => "Oracle",
            Self::Dameng => CoreMsg::DbDameng.get(locale),
            Self::OceanBaseMySql => CoreMsg::DbOceanBaseMySql.get(locale),
            Self::OceanBaseOracle => CoreMsg::DbOceanBaseOracle.get(locale),
            Self::SqlServer => "SQL Server",
            Self::Sqlite => "SQLite",
            Self::ClickHouse => "ClickHouse",
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }

    pub fn default_url(&self) -> &'static str {
        match self {
            Self::H2 => "jdbc:h2:mem:testdb",
            Self::MySql => "jdbc:mysql://localhost:3306/demo",
            Self::MariaDb => "jdbc:mariadb://localhost:3306/demo",
            Self::PostgreSql => "jdbc:postgresql://localhost:5432/demo",
            Self::Oracle => "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1",
            Self::Dameng => "jdbc:dm://localhost:5236",
            Self::OceanBaseMySql => "jdbc:oceanbase://localhost:2881/demo",
            Self::OceanBaseOracle => "jdbc:oceanbase://localhost:2881/demo",
            Self::SqlServer => "jdbc:sqlserver://localhost:1433;databaseName=demo",
            Self::Sqlite => "jdbc:sqlite:/tmp/demo.db",
            Self::ClickHouse => "jdbc:clickhouse://localhost:8123/default",
        }
    }

    /// Canonical dialect family matching `DatabaseFamily.of(dbType)`.
    pub fn family(&self) -> &'static str {
        match self {
            Self::PostgreSql => "postgresql",
            Self::Oracle | Self::Dameng | Self::OceanBaseOracle => "oracle",
            Self::SqlServer => "sqlserver",
            Self::Sqlite => "sqlite",
            Self::H2 => "h2",
            Self::ClickHouse => "clickhouse",
            Self::MariaDb => "mariadb",
            Self::MySql | Self::OceanBaseMySql => "mysql",
        }
    }

    pub fn is_mysql_compatible(&self) -> bool {
        matches!(self.family(), "mysql" | "mariadb")
    }

    pub fn is_oracle_family(&self) -> bool {
        self.family() == "oracle"
    }

    /// Default maturity tier for this database engine under ZQL's tiered driver strategy.
    pub fn default_driver_tier(&self) -> DriverTier {
        match self {
            Self::Sqlite
            | Self::PostgreSql
            | Self::MySql
            | Self::MariaDb
            | Self::OceanBaseMySql
            | Self::SqlServer
            | Self::ClickHouse => DriverTier::Native,
            Self::Oracle | Self::OceanBaseOracle => DriverTier::SidecarNative,
            Self::Dameng | Self::H2 => DriverTier::JdbcAgent,
        }
    }
}

/// Driver maturity tier in ZQL's hybrid driver architecture.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum DriverTier {
    /// Tier 1: Pure-Rust in-process native driver bundled in `zql-engine`.
    Native,
    /// Tier 2: Independent native sidecar agent (with JDBC Agent fallback when absent).
    SidecarNative,
    /// Tier 3: Generic out-of-process JDBC Agent (or protocol-compatible native fallback).
    JdbcAgent,
}

impl DriverTier {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::SidecarNative => "sidecar-native",
            Self::JdbcAgent => "jdbc-agent",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Native => CoreMsg::DriverTierNative.get(locale),
            Self::SidecarNative => CoreMsg::DriverTierSidecarNative.get(locale),
            Self::JdbcAgent => CoreMsg::DriverTierJdbcAgent.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }

    pub const fn short_badge_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Native => CoreMsg::DriverTierBadgeNative.get(locale),
            Self::SidecarNative => CoreMsg::DriverTierBadgeSidecarNative.get(locale),
            Self::JdbcAgent => CoreMsg::DriverTierBadgeJdbcAgent.get(locale),
        }
    }

    pub fn short_badge(&self) -> &'static str {
        self.short_badge_for(current_locale())
    }
}

/// Per-connection driver execution mode.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "kebab-case")]
pub enum DriverMode {
    /// Automatically choose the best available driver (Native -> ExternalAgent -> JdbcAgent).
    #[default]
    Auto,
    /// Force in-process pure-Rust native driver only (never spawn external agents).
    Native,
    /// Force standalone native binary agent (e.g. `zql-agent-oracle`).
    ExternalAgent,
    /// Force generic out-of-process JDBC Agent for databases without a native driver.
    JdbcAgent,
}

impl DriverMode {
    pub const ALL: &'static [DriverMode] = &[
        DriverMode::Auto,
        DriverMode::Native,
        DriverMode::ExternalAgent,
        DriverMode::JdbcAgent,
    ];

    pub fn code(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Native => "native",
            Self::ExternalAgent => "external-agent",
            Self::JdbcAgent => "jdbc-agent",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Auto => CoreMsg::DriverModeAuto.get(locale),
            Self::Native => CoreMsg::DriverModeNative.get(locale),
            Self::ExternalAgent => CoreMsg::DriverModeExternalAgent.get(locale),
            Self::JdbcAgent => CoreMsg::DriverModeJdbcAgent.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

impl FromStr for DriverMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "native" | "rust" => Ok(Self::Native),
            "external-agent" | "external_agent" | "sidecar" | "agent" => Ok(Self::ExternalAgent),
            "jdbc-agent" | "jdbc_agent" | "jdbc" => Ok(Self::JdbcAgent),
            other => Err(messages::format_unsupported_driver_mode(other)),
        }
    }
}

/// Runtime readiness status for a database driver in the current environment.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum DriverRuntimeStatus {
    Ready,
    MissingRuntime,
    MissingAgent,
    MissingDriverJar,
}

/// Source of the active Java runtime detected by ZQL.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum JavaRuntimeSource {
    /// Explicitly configured via `ZQL_JAVA_BIN` environment variable.
    EnvVar,
    /// Private managed JRE stored under `<ZQL_HOME>/drivers/jre`.
    Managed,
    /// Discovered via `JAVA_HOME`.
    JavaHome,
    /// Discovered on system `PATH`.
    Path,
}

impl JavaRuntimeSource {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::EnvVar => "env-var",
            Self::Managed => "managed",
            Self::JavaHome => "java-home",
            Self::Path => "path",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::EnvVar => CoreMsg::JavaSourceEnvVar.get(locale),
            Self::Managed => CoreMsg::JavaSourceManaged.get(locale),
            Self::JavaHome => CoreMsg::JavaSourceJavaHome.get(locale),
            Self::Path => CoreMsg::JavaSourcePath.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

/// Kind of an installable external driver component.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum DriverComponentKind {
    JdbcAgent,
    ManagedJre,
    JdbcDriver,
    NativeAgent,
}

impl DriverComponentKind {
    pub fn code(&self) -> &'static str {
        match self {
            Self::JdbcAgent => "jdbc-agent",
            Self::ManagedJre => "managed-jre",
            Self::JdbcDriver => "jdbc-driver",
            Self::NativeAgent => "native-agent",
        }
    }
}

/// Installation state of a managed component in the current ZQL home.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum DriverComponentStatus {
    Ready,
    Missing,
    Invalid,
}

impl DriverRuntimeStatus {
    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Ready => CoreMsg::DriverStatusReady.get(locale),
            Self::MissingRuntime => CoreMsg::DriverStatusMissingRuntime.get(locale),
            Self::MissingAgent => CoreMsg::DriverStatusMissingAgent.get(locale),
            Self::MissingDriverJar => CoreMsg::DriverStatusMissingDriverJar.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

impl FromStr for DbType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "h2" => Ok(Self::H2),
            "mysql" => Ok(Self::MySql),
            "mariadb" => Ok(Self::MariaDb),
            "postgres" | "postgresql" | "pg" => Ok(Self::PostgreSql),
            "oracle" => Ok(Self::Oracle),
            "dm" | "dameng" => Ok(Self::Dameng),
            "oceanbase-mysql" => Ok(Self::OceanBaseMySql),
            "oceanbase-oracle" => Ok(Self::OceanBaseOracle),
            "sqlserver" | "sql-server" | "mssql" => Ok(Self::SqlServer),
            "sqlite" => Ok(Self::Sqlite),
            "clickhouse" => Ok(Self::ClickHouse),
            other => Err(messages::format_unsupported_db_type(other)),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    #[default]
    Dev,
    Test,
    Prod,
}

impl Environment {
    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Dev => CoreMsg::EnvDev.get(locale),
            Self::Test => CoreMsg::EnvTest.get(locale),
            Self::Prod => CoreMsg::EnvProd.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NamespaceKind {
    #[default]
    Schema,
    Catalog,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SchemaObjectKind {
    View,
    MaterializedView,
    Sequence,
    Trigger,
    Procedure,
    Function,
}

impl SchemaObjectKind {
    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::View => CoreMsg::ObjView.get(locale),
            Self::MaterializedView => CoreMsg::ObjMaterializedView.get(locale),
            Self::Sequence => CoreMsg::ObjSequence.get(locale),
            Self::Trigger => CoreMsg::ObjTrigger.get(locale),
            Self::Procedure => CoreMsg::ObjProcedure.get(locale),
            Self::Function => CoreMsg::ObjFunction.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SchemaObjectOperation {
    List,
    Detail,
    Source,
    Create,
    Replace,
    Drop,
    Invoke,
    Refresh,
    Enable,
    Disable,
    Dependencies,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FilterOperator {
    Eq,
    Ne,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Gt,
    Gte,
    Lt,
    Lte,
    Between,
    In,
    IsNull,
    IsNotNull,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "UPPERCASE")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum FilterLogic {
    #[default]
    And,
    Or,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
    Xml,
    Markdown,
    Xlsx,
}

impl ExportFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Sql => "sql",
            Self::Xml => "xml",
            Self::Markdown => "md",
            Self::Xlsx => "xlsx",
        }
    }

    pub fn content_type(&self) -> &'static str {
        match self {
            Self::Csv => "text/csv",
            Self::Json => "application/json",
            Self::Sql => "text/plain",
            Self::Xml => "application/xml",
            Self::Markdown => "text/markdown",
            Self::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        }
    }
}

impl FromStr for ExportFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "csv" => Ok(Self::Csv),
            "json" => Ok(Self::Json),
            "sql" => Ok(Self::Sql),
            "xml" => Ok(Self::Xml),
            "markdown" | "md" => Ok(Self::Markdown),
            "xlsx" => Ok(Self::Xlsx),
            other => Err(messages::format_unsupported_export_format(other)),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ImportConflictMode {
    #[default]
    Insert,
    Skip,
    Upsert,
}

/// 例程（存储过程 / 函数）参数方向。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum RoutineParameterMode {
    #[default]
    #[serde(alias = "in", alias = "In")]
    In,
    #[serde(alias = "out", alias = "Out")]
    Out,
    #[serde(
        alias = "inout",
        alias = "in_out",
        alias = "IN_OUT",
        alias = "IN/OUT",
        alias = "InOut"
    )]
    InOut,
    #[serde(alias = "return", alias = "Return")]
    Return,
}

impl RoutineParameterMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::In => "IN",
            Self::Out => "OUT",
            Self::InOut => "INOUT",
            Self::Return => "RETURN",
        }
    }
}

impl FromStr for RoutineParameterMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "" | "IN" => Ok(Self::In),
            "OUT" => Ok(Self::Out),
            "INOUT" | "IN_OUT" | "IN/OUT" => Ok(Self::InOut),
            "RETURN" | "RESULT" => Ok(Self::Return),
            other => Err(messages::format_unsupported_routine_param_mode(other)),
        }
    }
}

/// 加密配置归档导入冲突策略。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "lowercase")]
pub enum ArchiveConflictMode {
    #[default]
    #[serde(alias = "SKIP", alias = "Skip")]
    Skip,
    #[serde(alias = "RENAME", alias = "Rename")]
    Rename,
    #[serde(alias = "OVERWRITE", alias = "Overwrite")]
    Overwrite,
}

impl ArchiveConflictMode {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::Rename => "rename",
            Self::Overwrite => "overwrite",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Skip => CoreMsg::ArchiveConflictSkip.get(locale),
            Self::Rename => CoreMsg::ArchiveConflictRename.get(locale),
            Self::Overwrite => CoreMsg::ArchiveConflictOverwrite.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

impl FromStr for ArchiveConflictMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "skip" => Ok(Self::Skip),
            "rename" => Ok(Self::Rename),
            "overwrite" | "replace" => Ok(Self::Overwrite),
            other => Err(messages::format_unsupported_archive_conflict_mode(other)),
        }
    }
}

/// 原生/SQL 恢复冲突策略。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum RestoreConflictMode {
    /// 安全模式：拒绝覆盖已存在非空目标，需要目标为空或显式切换策略。
    #[default]
    #[serde(alias = "safe", alias = "Safe")]
    Safe,
    /// 追加模式：不清空已有对象，直接执行恢复或跳过冲突对象。
    #[serde(alias = "append", alias = "Append")]
    Append,
    /// 覆盖模式：恢复前清理或覆盖已有目标对象与数据。
    #[serde(alias = "overwrite", alias = "Overwrite")]
    Overwrite,
}

impl RestoreConflictMode {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Safe => "SAFE",
            Self::Append => "APPEND",
            Self::Overwrite => "OVERWRITE",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Safe => CoreMsg::RestoreConflictSafe.get(locale),
            Self::Append => CoreMsg::RestoreConflictAppend.get(locale),
            Self::Overwrite => CoreMsg::RestoreConflictOverwrite.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

impl FromStr for RestoreConflictMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "" | "SAFE" => Ok(Self::Safe),
            "APPEND" => Ok(Self::Append),
            "OVERWRITE" | "REPLACE" => Ok(Self::Overwrite),
            other => Err(messages::format_unsupported_restore_conflict_mode(other)),
        }
    }
}

/// 数据库迁移目标冲突策略。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MigrationConflictMode {
    #[default]
    #[serde(alias = "fail", alias = "Fail")]
    Fail,
    #[serde(alias = "skip", alias = "Skip")]
    Skip,
    #[serde(alias = "truncate", alias = "Truncate")]
    Truncate,
    #[serde(alias = "recreate", alias = "Recreate")]
    Recreate,
}

impl MigrationConflictMode {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Fail => "FAIL",
            Self::Skip => "SKIP",
            Self::Truncate => "TRUNCATE",
            Self::Recreate => "RECREATE",
        }
    }

    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Fail => CoreMsg::MigrationConflictFail.get(locale),
            Self::Skip => CoreMsg::MigrationConflictSkip.get(locale),
            Self::Truncate => CoreMsg::MigrationConflictTruncate.get(locale),
            Self::Recreate => CoreMsg::MigrationConflictRecreate.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

impl FromStr for MigrationConflictMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "" | "FAIL" => Ok(Self::Fail),
            "SKIP" => Ok(Self::Skip),
            "TRUNCATE" => Ok(Self::Truncate),
            "RECREATE" => Ok(Self::Recreate),
            other => Err(messages::format_unsupported_migration_conflict_mode(other)),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ConnectionPermission {
    ViewMetadata,
    Query,
    DataWrite,
    Ddl,
    Export,
    BackupRestore,
    ConnectionAdmin,
}

#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default,
)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum McpAccessLevel {
    #[default]
    ReadOnly,
    DataWrite,
    Full,
}

impl McpAccessLevel {
    pub fn covers(&self, required: McpAccessLevel) -> bool {
        *self >= required
    }

    pub fn required_for(kind: StatementKind) -> Self {
        match kind {
            StatementKind::Query => Self::ReadOnly,
            StatementKind::Mutation => Self::DataWrite,
            StatementKind::Ddl | StatementKind::Unknown => Self::Full,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SshAuthMode {
    #[default]
    Password,
    PrivateKey,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StorageType {
    Local,
    Smb,
    Nfs,
    Ftp,
    Sftp,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum StatementKind {
    Query,
    Mutation,
    Ddl,
    Unknown,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScriptTransactionMode {
    #[default]
    Autocommit,
    Script,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ScriptEofAction {
    Commit,
    #[default]
    Rollback,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum ManagementSection {
    Connections,
    Backups,
    Pool,
    ServerInfo,
    ScheduledExports,
    SchemaDiff,
    SchemaSnapshots,
    SchemaExport,
    DataDiff,
    DataSearch,
    DataTransfer,
    DatabaseMigration,
    Mcp,
    Sessions,
    Audit,
    Users,
    Access,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ManagementGroup {
    Operations,
    Data,
    Integrations,
    Governance,
}

impl ManagementGroup {
    pub const fn label_for(&self, locale: Locale) -> &'static str {
        match self {
            Self::Operations => CoreMsg::MgmtGroupOperations.get(locale),
            Self::Data => CoreMsg::MgmtGroupData.get(locale),
            Self::Integrations => CoreMsg::MgmtGroupIntegrations.get(locale),
            Self::Governance => CoreMsg::MgmtGroupGovernance.get(locale),
        }
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagementSectionMeta {
    pub key: ManagementSection,
    pub label: &'static str,
    pub label_zh_tw: &'static str,
    pub label_en: &'static str,
    pub group: ManagementGroup,
    pub requires_connection: bool,
    pub requires_admin: bool,
    pub requires_authentication: bool,
    pub requires_permission: Option<ConnectionPermission>,
}

impl ManagementSectionMeta {
    pub const fn label_for(&self, locale: Locale) -> &'static str {
        locale.text(self.label, self.label_zh_tw, self.label_en)
    }

    pub fn localized_label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

const fn mgmt_meta(
    key: ManagementSection,
    msg: CoreMsg,
    group: ManagementGroup,
    requires_connection: bool,
    requires_admin: bool,
    requires_authentication: bool,
    requires_permission: Option<ConnectionPermission>,
) -> ManagementSectionMeta {
    ManagementSectionMeta {
        key,
        label: msg.get(Locale::ZhCn),
        label_zh_tw: msg.get(Locale::ZhTw),
        label_en: msg.get(Locale::En),
        group,
        requires_connection,
        requires_admin,
        requires_authentication,
        requires_permission,
    }
}

pub const MANAGEMENT_SECTIONS: &[ManagementSectionMeta] = &[
    mgmt_meta(
        ManagementSection::Connections,
        CoreMsg::MgmtSectionConnections,
        ManagementGroup::Operations,
        false,
        false,
        false,
        None,
    ),
    mgmt_meta(
        ManagementSection::Backups,
        CoreMsg::MgmtSectionBackups,
        ManagementGroup::Operations,
        true,
        false,
        false,
        Some(ConnectionPermission::BackupRestore),
    ),
    mgmt_meta(
        ManagementSection::Sessions,
        CoreMsg::MgmtSectionSessions,
        ManagementGroup::Operations,
        true,
        false,
        false,
        Some(ConnectionPermission::ViewMetadata),
    ),
    mgmt_meta(
        ManagementSection::ServerInfo,
        CoreMsg::MgmtSectionServerInfo,
        ManagementGroup::Operations,
        true,
        false,
        false,
        Some(ConnectionPermission::Query),
    ),
    mgmt_meta(
        ManagementSection::Pool,
        CoreMsg::MgmtSectionPool,
        ManagementGroup::Operations,
        false,
        false,
        false,
        None,
    ),
    mgmt_meta(
        ManagementSection::SchemaDiff,
        CoreMsg::MgmtSectionSchemaDiff,
        ManagementGroup::Data,
        false,
        false,
        false,
        None,
    ),
    mgmt_meta(
        ManagementSection::SchemaSnapshots,
        CoreMsg::MgmtSectionSchemaSnapshots,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::ViewMetadata),
    ),
    mgmt_meta(
        ManagementSection::DataDiff,
        CoreMsg::MgmtSectionDataDiff,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::Query),
    ),
    mgmt_meta(
        ManagementSection::SchemaExport,
        CoreMsg::MgmtSectionSchemaExport,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::ViewMetadata),
    ),
    mgmt_meta(
        ManagementSection::ScheduledExports,
        CoreMsg::MgmtSectionScheduledExports,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::Export),
    ),
    mgmt_meta(
        ManagementSection::DataTransfer,
        CoreMsg::MgmtSectionDataTransfer,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::Export),
    ),
    mgmt_meta(
        ManagementSection::DatabaseMigration,
        CoreMsg::MgmtSectionDatabaseMigration,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::Export),
    ),
    mgmt_meta(
        ManagementSection::DataSearch,
        CoreMsg::MgmtSectionDataSearch,
        ManagementGroup::Data,
        false,
        false,
        false,
        Some(ConnectionPermission::Query),
    ),
    mgmt_meta(
        ManagementSection::Mcp,
        CoreMsg::MgmtSectionMcp,
        ManagementGroup::Integrations,
        false,
        true,
        false,
        None,
    ),
    mgmt_meta(
        ManagementSection::Audit,
        CoreMsg::MgmtSectionAudit,
        ManagementGroup::Governance,
        false,
        true,
        false,
        None,
    ),
    mgmt_meta(
        ManagementSection::Users,
        CoreMsg::MgmtSectionUsers,
        ManagementGroup::Governance,
        false,
        true,
        true,
        None,
    ),
    mgmt_meta(
        ManagementSection::Access,
        CoreMsg::MgmtSectionAccess,
        ManagementGroup::Governance,
        false,
        true,
        true,
        None,
    ),
];

impl ManagementSection {
    pub fn meta(&self) -> &'static ManagementSectionMeta {
        MANAGEMENT_SECTIONS
            .iter()
            .find(|m| m.key == *self)
            .expect("every ManagementSection variant is in MANAGEMENT_SECTIONS")
    }

    pub fn label_for(&self, locale: Locale) -> &'static str {
        self.meta().label_for(locale)
    }

    pub fn label(&self) -> &'static str {
        self.label_for(current_locale())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum AuditCategory {
    Sql,
    Data,
    Schema,
    Connection,
    Backup,
    Restore,
    Mcp,
    Ai,
    Storage,
    File,
    Security,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditActionMeta {
    pub label: &'static str,
    pub category: AuditCategory,
    pub dangerous: bool,
}

/// Complete list of known audit action codes mapped by [`audit_action_meta_for`].
pub const KNOWN_AUDIT_ACTIONS: &[&str] = &[
    "SQL_EXECUTE",
    "SQL_QUERY",
    "SQL_EXECUTE_SCRIPT",
    "SQL_QUERY_PAGE",
    "SQL_EXPLAIN",
    "SQL_EXPORT",
    "SQL_EXPORT_DOWNLOAD",
    "SQL_UNSCOPED_MUTATION_CONFIRMED",
    "SQL_TRANSACTION_BEGIN",
    "SQL_TRANSACTION_COMMIT",
    "SQL_TRANSACTION_ROLLBACK",
    "SQL_TRANSACTION_TIMEOUT",
    "SQL_SNIPPET_CREATE",
    "SQL_SNIPPET_UPDATE",
    "SQL_SNIPPET_DELETE",
    "SCHEDULED_QUERY_CREATE",
    "SCHEDULED_QUERY_UPDATE",
    "SCHEDULED_QUERY_DELETE",
    "SCHEDULED_QUERY_RUN",
    "SQL_FILE_UPLOAD",
    "SQL_FILE_START",
    "SQL_FILE_CANCEL",
    "SQL_FILE_CANCELLED",
    "SQL_FILE_SUCCESS",
    "SQL_FILE_FAILED",
    "TABLE_VIEW",
    "DATA_COMMIT",
    "DATA_CONFLICT_READ",
    "DATA_IMPORT_UPLOAD",
    "DATA_SEARCH",
    "DATA_TRANSFER_READ",
    "DATA_TRANSFER_PREPARE",
    "TABLE_RELATION_DECIDE",
    "TABLE_RELATION_REMOVE",
    "SCHEMA_SNAPSHOT_CAPTURE",
    "SCHEMA_SNAPSHOT_UNCHANGED",
    "SCHEMA_SNAPSHOT_DELETE",
    "SCHEMA_SNAPSHOT_TARGET_SAVE",
    "SCHEMA_SNAPSHOT_TARGET_DELETE",
    "SCHEMA_DRIFT",
    "OBJECT_DDL_EXPORT",
    "TABLE_PROPERTIES_UPDATE",
    "TABLE_DESIGN_EXECUTE",
    "TABLE_CREATE",
    "TABLE_RENAME",
    "TABLE_DROP",
    "SCHEMA_DIFF",
    "DATA_DIFF",
    "OBJECT_INVOKE",
    "OBJECT_INVOKE_FAILED",
    "CONNECTION_CREATE",
    "CONNECTION_UPDATE",
    "CONNECTION_DELETE",
    "CONNECTION_POOL_CLOSE",
    "CONNECTION_POOL_SETTINGS_UPDATE",
    "SESSION_KILL",
    "CONNECTION_ARCHIVE_EXPORT",
    "CONNECTION_ARCHIVE_IMPORT",
    "CONFIG_ARCHIVE_IMPORT",
    "BACKUP_TASK_CREATE",
    "BACKUP_TASK_UPDATE",
    "BACKUP_TASK_DELETE",
    "BACKUP_TASK_RUN",
    "BACKUP_TASK_CANCEL",
    "BACKUP_TASK_CANCELLED",
    "BACKUP_HISTORY_DELETE",
    "BACKUP_VERIFY",
    "BACKUP_DOWNLOAD",
    "BACKUP_HISTORY_DOWNLOAD",
    "BACKUP_UPLOAD_FAILED",
    "BACKUP_UPLOAD_RETRY",
    "BACKUP_UPLOAD_RETRY_SUCCESS",
    "BACKUP_UPLOAD_RETRY_FAILED",
    "RESTORE_START",
    "RESTORE_CANCEL",
    "RESTORE_CANCELLED",
    "RESTORE_SUCCESS",
    "RESTORE_FAILED",
    "RESTORE_COMMIT_UNKNOWN",
    "STORAGE_PROFILE_CREATE",
    "STORAGE_PROFILE_UPDATE",
    "STORAGE_PROFILE_DELETE",
    "STORAGE_PROFILE_TEST",
    "MCP_TOOL_CALL",
    "MCP_SQL_QUERY",
    "MCP_SQL_EXPLAIN",
    "MCP_DB_EXECUTE_SCRIPT",
    "MCP_DB_EXECUTE_SCRIPT_FAILED",
    "MCP_DB_LIST_SCRIPT_TASKS",
    "MCP_DB_SCRIPT_STATUS",
    "MCP_SCRIPT_UPLOAD",
    "MCP_AGENT_CREATE",
    "MCP_AGENT_UPDATE",
    "MCP_AGENT_DELETE",
    "MCP_AGENT_ROTATE_KEY",
    "MCP_AGENT_ROTATE",
    "MCP_AGENT_FLAGS_UPDATE",
    "MCP_AGENT_GRANT_UPDATE",
    "MCP_AGENT_PROD_GRANT",
    "MCP_CONFIG_UPDATE",
    "MCP_STATUS_UPDATE",
    "MIGRATION_ARTIFACT_UPLOAD",
    "MIGRATION_ARTIFACT_FROM_STORAGE",
    "MIGRATION_ARTIFACT_DOWNLOAD",
    "MIGRATION_ARTIFACT_DELETE",
    "MIGRATION_ASSESS",
    "MIGRATION_START",
    "MIGRATION_DIRECT",
    "MIGRATION_EXPORT_ARTIFACT",
    "MIGRATION_IMPORT_ARTIFACT",
    "MIGRATION_RETRY",
    "MIGRATION_RETRY_FAILED",
    "MIGRATION_CANCEL_REQUEST",
    "MIGRATION_VERIFY",
    "MIGRATION_EXPORT_SUCCESS",
    "MIGRATION_CREATE_SCHEMA",
    "MIGRATION_COMPLETE",
    "MIGRATION_CANCELLED",
    "MIGRATION_FAILED",
    "USER_CREATE",
    "USER_UPDATE",
    "USER_DELETE",
    "USER_ENABLE",
    "USER_DISABLE",
    "USER_PASSWORD_RESET",
    "USER_ROLE_CHANGE",
    "USER_GROUP_CREATE",
    "USER_GROUP_UPDATE",
    "USER_GROUP_DELETE",
    "GROUP_CREATE",
    "GROUP_UPDATE",
    "GROUP_DELETE",
    "CONNECTION_ACCESS_UPDATE",
    "CONNECTION_ACCESS_DENIED",
    "AUTH_LOGIN",
    "AUTH_LOGIN_FAILED",
    "AUTH_LOGOUT",
    "ACCESS_TOKEN_CREATE",
    "ACCESS_TOKEN_UPDATE_SCOPE",
    "TOKEN_UPDATE_SCOPE",
    "ACCESS_TOKEN_REVOKE",
    "AUTHORIZATION_DENIED",
    "AUDIT_EXPORT",
    "AUDIT_ALERT_TEST",
    "ADMIN_BOOTSTRAP",
    "DRIVER_JAR_IMPORT",
    "DRIVER_JRE_IMPORT",
    "INTERRUPTED_JOBS_RECOVERED",
];

/// Maps ZQL audit action codes to localized labels, categories, and risk flags for `locale`.
pub fn audit_action_meta_for(action: &str, locale: Locale) -> Option<AuditActionMeta> {
    use AuditCategory::*;
    let m = |msg: CoreMsg, category, dangerous| {
        Some(AuditActionMeta {
            label: msg.get(locale),
            category,
            dangerous,
        })
    };
    match action {
        "SQL_EXECUTE" => m(CoreMsg::AuditSqlExecute, Sql, false),
        "SQL_QUERY" => m(CoreMsg::AuditSqlQuery, Sql, false),
        "SQL_EXECUTE_SCRIPT" => m(CoreMsg::AuditSqlExecuteScript, Sql, false),
        "SQL_QUERY_PAGE" => m(CoreMsg::AuditSqlQueryPage, Sql, false),
        "SQL_EXPLAIN" => m(CoreMsg::AuditSqlExplain, Sql, false),
        "SQL_EXPORT" => m(CoreMsg::AuditSqlExport, Sql, false),
        "SQL_EXPORT_DOWNLOAD" => m(CoreMsg::AuditSqlExportDownload, Sql, false),
        "SQL_UNSCOPED_MUTATION_CONFIRMED" => {
            m(CoreMsg::AuditSqlUnscopedMutationConfirmed, Sql, true)
        }
        "SQL_TRANSACTION_BEGIN" => m(CoreMsg::AuditSqlTransactionBegin, Sql, false),
        "SQL_TRANSACTION_COMMIT" => m(CoreMsg::AuditSqlTransactionCommit, Sql, true),
        "SQL_TRANSACTION_ROLLBACK" => m(CoreMsg::AuditSqlTransactionRollback, Sql, false),
        "SQL_TRANSACTION_TIMEOUT" => m(CoreMsg::AuditSqlTransactionTimeout, Sql, false),
        "SQL_SNIPPET_CREATE" => m(CoreMsg::AuditSqlSnippetCreate, Sql, false),
        "SQL_SNIPPET_UPDATE" => m(CoreMsg::AuditSqlSnippetUpdate, Sql, false),
        "SQL_SNIPPET_DELETE" => m(CoreMsg::AuditSqlSnippetDelete, Sql, false),
        "SCHEDULED_QUERY_CREATE" => m(CoreMsg::AuditScheduledQueryCreate, Sql, false),
        "SCHEDULED_QUERY_UPDATE" => m(CoreMsg::AuditScheduledQueryUpdate, Sql, false),
        "SCHEDULED_QUERY_DELETE" => m(CoreMsg::AuditScheduledQueryDelete, Sql, false),
        "SCHEDULED_QUERY_RUN" => m(CoreMsg::AuditScheduledQueryRun, Sql, false),
        "SQL_FILE_UPLOAD" => m(CoreMsg::AuditSqlFileUpload, File, false),
        "SQL_FILE_START" => m(CoreMsg::AuditSqlFileStart, File, true),
        "SQL_FILE_CANCEL" => m(CoreMsg::AuditSqlFileCancel, File, false),
        "SQL_FILE_CANCELLED" => m(CoreMsg::AuditSqlFileCancelled, File, false),
        "SQL_FILE_SUCCESS" => m(CoreMsg::AuditSqlFileSuccess, File, false),
        "SQL_FILE_FAILED" => m(CoreMsg::AuditSqlFileFailed, File, true),
        "TABLE_VIEW" => m(CoreMsg::AuditTableView, Data, false),
        "DATA_COMMIT" => m(CoreMsg::AuditDataCommit, Data, true),
        "DATA_CONFLICT_READ" => m(CoreMsg::AuditDataConflictRead, Data, false),
        "DATA_IMPORT_UPLOAD" => m(CoreMsg::AuditDataImportUpload, Data, false),
        "DATA_SEARCH" => m(CoreMsg::AuditDataSearch, Data, false),
        "DATA_TRANSFER_READ" => m(CoreMsg::AuditDataTransferRead, Data, false),
        "DATA_TRANSFER_PREPARE" => m(CoreMsg::AuditDataTransferPrepare, Data, false),
        "TABLE_RELATION_DECIDE" => m(CoreMsg::AuditTableRelationDecide, Data, false),
        "TABLE_RELATION_REMOVE" => m(CoreMsg::AuditTableRelationRemove, Data, false),
        "SCHEMA_SNAPSHOT_CAPTURE" => m(CoreMsg::AuditSchemaSnapshotCapture, Data, false),
        "SCHEMA_SNAPSHOT_UNCHANGED" => m(CoreMsg::AuditSchemaSnapshotUnchanged, Data, false),
        "SCHEMA_SNAPSHOT_DELETE" => m(CoreMsg::AuditSchemaSnapshotDelete, Data, true),
        "SCHEMA_SNAPSHOT_TARGET_SAVE" => m(CoreMsg::AuditSchemaSnapshotTargetSave, Data, false),
        "SCHEMA_SNAPSHOT_TARGET_DELETE" => m(CoreMsg::AuditSchemaSnapshotTargetDelete, Data, false),
        "SCHEMA_DRIFT" => m(CoreMsg::AuditSchemaDrift, Data, false),
        "OBJECT_DDL_EXPORT" => m(CoreMsg::AuditObjectDdlExport, Data, false),
        "TABLE_PROPERTIES_UPDATE" => m(CoreMsg::AuditTablePropertiesUpdate, Schema, true),
        "TABLE_DESIGN_EXECUTE" => m(CoreMsg::AuditTableDesignExecute, Schema, true),
        "TABLE_CREATE" => m(CoreMsg::AuditTableCreate, Schema, false),
        "TABLE_RENAME" => m(CoreMsg::AuditTableRename, Schema, true),
        "TABLE_DROP" => m(CoreMsg::AuditTableDrop, Schema, true),
        "SCHEMA_DIFF" => m(CoreMsg::AuditSchemaDiff, Schema, false),
        "DATA_DIFF" => m(CoreMsg::AuditDataDiff, Schema, false),
        "OBJECT_INVOKE" => m(CoreMsg::AuditObjectInvoke, Schema, false),
        "OBJECT_INVOKE_FAILED" => m(CoreMsg::AuditObjectInvokeFailed, Schema, false),
        "CONNECTION_CREATE" => m(CoreMsg::AuditConnectionCreate, Connection, false),
        "CONNECTION_UPDATE" => m(CoreMsg::AuditConnectionUpdate, Connection, false),
        "CONNECTION_DELETE" => m(CoreMsg::AuditConnectionDelete, Connection, true),
        "CONNECTION_POOL_CLOSE" => m(CoreMsg::AuditConnectionPoolClose, Connection, false),
        "CONNECTION_POOL_SETTINGS_UPDATE" => m(
            CoreMsg::AuditConnectionPoolSettingsUpdate,
            Connection,
            false,
        ),
        "SESSION_KILL" => m(CoreMsg::AuditSessionKill, Connection, true),
        "CONNECTION_ARCHIVE_EXPORT" => m(CoreMsg::AuditConnectionArchiveExport, Security, true),
        "CONNECTION_ARCHIVE_IMPORT" => m(CoreMsg::AuditConnectionArchiveImport, Security, true),
        "CONFIG_ARCHIVE_IMPORT" => m(CoreMsg::AuditConfigArchiveImport, Security, true),
        "BACKUP_TASK_CREATE" => m(CoreMsg::AuditBackupTaskCreate, Backup, false),
        "BACKUP_TASK_UPDATE" => m(CoreMsg::AuditBackupTaskUpdate, Backup, false),
        "BACKUP_TASK_DELETE" => m(CoreMsg::AuditBackupTaskDelete, Backup, true),
        "BACKUP_TASK_RUN" => m(CoreMsg::AuditBackupTaskRun, Backup, false),
        "BACKUP_TASK_CANCEL" => m(CoreMsg::AuditBackupTaskCancel, Backup, false),
        "BACKUP_TASK_CANCELLED" => m(CoreMsg::AuditBackupTaskCancelled, Backup, false),
        "BACKUP_HISTORY_DELETE" => m(CoreMsg::AuditBackupHistoryDelete, Backup, true),
        "BACKUP_VERIFY" => m(CoreMsg::AuditBackupVerify, Backup, false),
        "BACKUP_DOWNLOAD" => m(CoreMsg::AuditBackupDownload, Backup, false),
        "BACKUP_HISTORY_DOWNLOAD" => m(CoreMsg::AuditBackupHistoryDownload, Backup, false),
        "BACKUP_UPLOAD_FAILED" => m(CoreMsg::AuditBackupUploadFailed, Backup, false),
        "BACKUP_UPLOAD_RETRY" => m(CoreMsg::AuditBackupUploadRetry, Backup, false),
        "BACKUP_UPLOAD_RETRY_SUCCESS" => m(CoreMsg::AuditBackupUploadRetrySuccess, Backup, false),
        "BACKUP_UPLOAD_RETRY_FAILED" => m(CoreMsg::AuditBackupUploadRetryFailed, Backup, false),
        "RESTORE_START" => m(CoreMsg::AuditRestoreStart, Restore, true),
        "RESTORE_CANCEL" => m(CoreMsg::AuditRestoreCancel, Restore, false),
        "RESTORE_CANCELLED" => m(CoreMsg::AuditRestoreCancelled, Restore, false),
        "RESTORE_SUCCESS" => m(CoreMsg::AuditRestoreSuccess, Restore, false),
        "RESTORE_FAILED" => m(CoreMsg::AuditRestoreFailed, Restore, true),
        "RESTORE_COMMIT_UNKNOWN" => m(CoreMsg::AuditRestoreCommitUnknown, Restore, true),
        "STORAGE_PROFILE_CREATE" => m(CoreMsg::AuditStorageProfileCreate, Storage, false),
        "STORAGE_PROFILE_UPDATE" => m(CoreMsg::AuditStorageProfileUpdate, Storage, false),
        "STORAGE_PROFILE_DELETE" => m(CoreMsg::AuditStorageProfileDelete, Storage, true),
        "STORAGE_PROFILE_TEST" => m(CoreMsg::AuditStorageProfileTest, Storage, false),
        "MCP_TOOL_CALL" => m(CoreMsg::AuditMcpToolCall, Mcp, false),
        "MCP_SQL_QUERY" => m(CoreMsg::AuditMcpSqlQuery, Mcp, false),
        "MCP_SQL_EXPLAIN" => m(CoreMsg::AuditMcpSqlExplain, Mcp, false),
        "MCP_DB_EXECUTE_SCRIPT" => m(CoreMsg::AuditMcpDbExecuteScript, Mcp, false),
        "MCP_DB_EXECUTE_SCRIPT_FAILED" => m(CoreMsg::AuditMcpDbExecuteScriptFailed, Mcp, false),
        "MCP_DB_LIST_SCRIPT_TASKS" => m(CoreMsg::AuditMcpDbListScriptTasks, Mcp, false),
        "MCP_DB_SCRIPT_STATUS" => m(CoreMsg::AuditMcpDbScriptStatus, Mcp, false),
        "MCP_SCRIPT_UPLOAD" => m(CoreMsg::AuditMcpScriptUpload, Mcp, false),
        "MCP_AGENT_CREATE" => m(CoreMsg::AuditMcpAgentCreate, Mcp, false),
        "MCP_AGENT_UPDATE" => m(CoreMsg::AuditMcpAgentUpdate, Mcp, false),
        "MCP_AGENT_DELETE" => m(CoreMsg::AuditMcpAgentDelete, Mcp, true),
        "MCP_AGENT_ROTATE_KEY" | "MCP_AGENT_ROTATE" => {
            m(CoreMsg::AuditMcpAgentRotateKey, Mcp, false)
        }
        "MCP_AGENT_FLAGS_UPDATE" => m(CoreMsg::AuditMcpAgentFlagsUpdate, Mcp, true),
        "MCP_AGENT_GRANT_UPDATE" => m(CoreMsg::AuditMcpAgentGrantUpdate, Mcp, true),
        "MCP_AGENT_PROD_GRANT" => m(CoreMsg::AuditMcpAgentProdGrant, Mcp, true),
        "MCP_CONFIG_UPDATE" => m(CoreMsg::AuditMcpConfigUpdate, Mcp, false),
        "MCP_STATUS_UPDATE" => m(CoreMsg::AuditMcpStatusUpdate, Mcp, false),
        "MIGRATION_ARTIFACT_UPLOAD" => m(CoreMsg::AuditMigrationArtifactUpload, Data, false),
        "MIGRATION_ARTIFACT_FROM_STORAGE" => {
            m(CoreMsg::AuditMigrationArtifactFromStorage, Data, false)
        }
        "MIGRATION_ARTIFACT_DOWNLOAD" => m(CoreMsg::AuditMigrationArtifactDownload, Data, false),
        "MIGRATION_ARTIFACT_DELETE" => m(CoreMsg::AuditMigrationArtifactDelete, Data, true),
        "MIGRATION_ASSESS" => m(CoreMsg::AuditMigrationAssess, Schema, false),
        "MIGRATION_START" => m(CoreMsg::AuditMigrationStart, Data, true),
        "MIGRATION_DIRECT" => m(CoreMsg::AuditMigrationDirect, Data, true),
        "MIGRATION_EXPORT_ARTIFACT" => m(CoreMsg::AuditMigrationExportArtifact, Data, false),
        "MIGRATION_IMPORT_ARTIFACT" => m(CoreMsg::AuditMigrationImportArtifact, Data, true),
        "MIGRATION_RETRY" => m(CoreMsg::AuditMigrationRetry, Data, true),
        "MIGRATION_RETRY_FAILED" => m(CoreMsg::AuditMigrationRetryFailed, Data, true),
        "MIGRATION_CANCEL_REQUEST" => m(CoreMsg::AuditMigrationCancelRequest, Data, false),
        "MIGRATION_VERIFY" => m(CoreMsg::AuditMigrationVerify, Data, false),
        "MIGRATION_EXPORT_SUCCESS" => m(CoreMsg::AuditMigrationExportSuccess, Data, false),
        "MIGRATION_CREATE_SCHEMA" => m(CoreMsg::AuditMigrationCreateSchema, Schema, true),
        "MIGRATION_COMPLETE" => m(CoreMsg::AuditMigrationComplete, Data, false),
        "MIGRATION_CANCELLED" => m(CoreMsg::AuditMigrationCancelled, Data, false),
        "MIGRATION_FAILED" => m(CoreMsg::AuditMigrationFailed, Data, true),
        "USER_CREATE" => m(CoreMsg::AuditUserCreate, Security, false),
        "USER_UPDATE" => m(CoreMsg::AuditUserUpdate, Security, false),
        "USER_DELETE" => m(CoreMsg::AuditUserDelete, Security, true),
        "USER_ENABLE" => m(CoreMsg::AuditUserEnable, Security, false),
        "USER_DISABLE" => m(CoreMsg::AuditUserDisable, Security, true),
        "USER_PASSWORD_RESET" => m(CoreMsg::AuditUserPasswordReset, Security, true),
        "USER_ROLE_CHANGE" => m(CoreMsg::AuditUserRoleChange, Security, true),
        "USER_GROUP_CREATE" | "GROUP_CREATE" => m(CoreMsg::AuditUserGroupCreate, Security, false),
        "USER_GROUP_UPDATE" | "GROUP_UPDATE" => m(CoreMsg::AuditUserGroupUpdate, Security, false),
        "USER_GROUP_DELETE" | "GROUP_DELETE" => m(CoreMsg::AuditUserGroupDelete, Security, true),
        "CONNECTION_ACCESS_UPDATE" => m(CoreMsg::AuditConnectionAccessUpdate, Security, true),
        "CONNECTION_ACCESS_DENIED" => m(CoreMsg::AuditConnectionAccessDenied, Security, true),
        "AUTH_LOGIN" => m(CoreMsg::AuditAuthLogin, Security, false),
        "AUTH_LOGIN_FAILED" => m(CoreMsg::AuditAuthLoginFailed, Security, true),
        "AUTH_LOGOUT" => m(CoreMsg::AuditAuthLogout, Security, false),
        "ACCESS_TOKEN_CREATE" => m(CoreMsg::AuditAccessTokenCreate, Security, false),
        "ACCESS_TOKEN_UPDATE_SCOPE" | "TOKEN_UPDATE_SCOPE" => {
            m(CoreMsg::AuditAccessTokenUpdateScope, Security, false)
        }
        "ACCESS_TOKEN_REVOKE" => m(CoreMsg::AuditAccessTokenRevoke, Security, true),
        "AUTHORIZATION_DENIED" => m(CoreMsg::AuditAuthorizationDenied, Security, true),
        "AUDIT_EXPORT" => m(CoreMsg::AuditAuditExport, Security, false),
        "AUDIT_ALERT_TEST" => m(CoreMsg::AuditAlertTest, Security, false),
        "ADMIN_BOOTSTRAP" => m(CoreMsg::AuditAdminBootstrap, Security, true),
        "DRIVER_JAR_IMPORT" => m(CoreMsg::AuditDriverJarImport, Security, true),
        "DRIVER_JRE_IMPORT" => m(CoreMsg::AuditDriverJreImport, Security, true),
        "INTERRUPTED_JOBS_RECOVERED" => m(CoreMsg::AuditInterruptedJobsRecovered, Security, false),
        _ => None,
    }
}

/// Maps ZQL audit action codes to localized labels, categories, and risk flags using the active locale.
pub fn audit_action_meta(action: &str) -> Option<AuditActionMeta> {
    audit_action_meta_for(action, current_locale())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_type_parsing_and_families() {
        assert_eq!(DbType::ALL.len(), 11);
        assert_eq!("pg".parse::<DbType>().unwrap(), DbType::PostgreSql);
        assert_eq!("dameng".parse::<DbType>().unwrap(), DbType::Dameng);
        assert_eq!(DbType::OceanBaseOracle.family(), "oracle");
        assert!(DbType::MariaDb.is_mysql_compatible());
        assert!(DbType::OceanBaseMySql.is_mysql_compatible());
        assert!(!DbType::PostgreSql.is_mysql_compatible());
        assert_eq!(DbType::PostgreSql.default_driver_tier(), DriverTier::Native);
        assert_eq!(
            DbType::Oracle.default_driver_tier(),
            DriverTier::SidecarNative
        );
        assert_eq!(DbType::Dameng.default_driver_tier(), DriverTier::JdbcAgent);
        assert_eq!(
            "jdbc-agent".parse::<DriverMode>().unwrap(),
            DriverMode::JdbcAgent
        );
        assert_eq!(
            "sidecar".parse::<DriverMode>().unwrap(),
            DriverMode::ExternalAgent
        );
        assert_eq!(DriverMode::default(), DriverMode::Auto);
    }

    #[test]
    fn mcp_access_level_ordering() {
        assert!(McpAccessLevel::Full.covers(McpAccessLevel::DataWrite));
        assert!(McpAccessLevel::DataWrite.covers(McpAccessLevel::ReadOnly));
        assert!(!McpAccessLevel::ReadOnly.covers(McpAccessLevel::DataWrite));
        assert_eq!(
            McpAccessLevel::required_for(StatementKind::Unknown),
            McpAccessLevel::Full
        );
    }

    #[test]
    fn management_sections_complete() {
        use crate::i18n::{Locale, assert_trilingual_entry, with_locale};

        assert_eq!(MANAGEMENT_SECTIONS.len(), 17);
        with_locale(Locale::ZhCn, || {
            assert_eq!(ManagementSection::Connections.label(), "连接管理");
            assert_eq!(ManagementSection::DatabaseMigration.label(), "数据库转换");
        });
        with_locale(Locale::ZhTw, || {
            assert_eq!(ManagementSection::Connections.label(), "連線管理");
            assert_eq!(ManagementSection::DatabaseMigration.label(), "資料庫轉換");
        });
        with_locale(Locale::En, || {
            assert_eq!(ManagementSection::Connections.label(), "Connections");
            assert_eq!(
                ManagementSection::DatabaseMigration.label(),
                "Database Migration"
            );
        });

        for meta in MANAGEMENT_SECTIONS {
            assert_trilingual_entry(
                &format!("ManagementSection::{:?}", meta.key),
                meta.label_for(Locale::ZhCn),
                meta.label_for(Locale::ZhTw),
                meta.label_for(Locale::En),
            );
            assert_eq!(meta.key.label_for(Locale::En), meta.label_en);
        }
    }

    #[test]
    fn trilingual_enum_labels_and_audit_actions_are_complete() {
        use crate::i18n::{Locale, assert_trilingual_entry, with_locale};

        for db in DbType::ALL {
            assert_trilingual_entry(
                &format!("DbType::{db:?}"),
                db.label_for(Locale::ZhCn),
                db.label_for(Locale::ZhTw),
                db.label_for(Locale::En),
            );
        }
        for mode in DriverMode::ALL {
            assert_trilingual_entry(
                &format!("DriverMode::{mode:?}"),
                mode.label_for(Locale::ZhCn),
                mode.label_for(Locale::ZhTw),
                mode.label_for(Locale::En),
            );
        }
        for tier in [
            DriverTier::Native,
            DriverTier::SidecarNative,
            DriverTier::JdbcAgent,
        ] {
            assert_trilingual_entry(
                &format!("DriverTier::{tier:?}"),
                tier.label_for(Locale::ZhCn),
                tier.label_for(Locale::ZhTw),
                tier.label_for(Locale::En),
            );
            assert_trilingual_entry(
                &format!("DriverTier::short_badge::{tier:?}"),
                tier.short_badge_for(Locale::ZhCn),
                tier.short_badge_for(Locale::ZhTw),
                tier.short_badge_for(Locale::En),
            );
        }
        for env in [Environment::Dev, Environment::Test, Environment::Prod] {
            assert_trilingual_entry(
                &format!("Environment::{env:?}"),
                env.label_for(Locale::ZhCn),
                env.label_for(Locale::ZhTw),
                env.label_for(Locale::En),
            );
        }
        for kind in [
            SchemaObjectKind::View,
            SchemaObjectKind::MaterializedView,
            SchemaObjectKind::Sequence,
            SchemaObjectKind::Trigger,
            SchemaObjectKind::Procedure,
            SchemaObjectKind::Function,
        ] {
            assert_trilingual_entry(
                &format!("SchemaObjectKind::{kind:?}"),
                kind.label_for(Locale::ZhCn),
                kind.label_for(Locale::ZhTw),
                kind.label_for(Locale::En),
            );
        }

        assert_eq!(KNOWN_AUDIT_ACTIONS.len(), 148);
        let unique: std::collections::HashSet<&str> = KNOWN_AUDIT_ACTIONS.iter().copied().collect();
        assert_eq!(
            unique.len(),
            KNOWN_AUDIT_ACTIONS.len(),
            "KNOWN_AUDIT_ACTIONS must not contain duplicate entries"
        );
        for &action in KNOWN_AUDIT_ACTIONS {
            let zh_cn = audit_action_meta_for(action, Locale::ZhCn).expect("zh-CN meta");
            let zh_tw = audit_action_meta_for(action, Locale::ZhTw).expect("zh-TW meta");
            let en = audit_action_meta_for(action, Locale::En).expect("en meta");
            assert_eq!(zh_cn.category, zh_tw.category);
            assert_eq!(zh_cn.category, en.category);
            assert_eq!(zh_cn.dangerous, zh_tw.dangerous);
            assert_eq!(zh_cn.dangerous, en.dangerous);
            assert_trilingual_entry(action, zh_cn.label, zh_tw.label, en.label);
        }

        // Cross-crate newly registered audit actions & alias compatibility
        let expected_registered = [
            ("DRIVER_JAR_IMPORT", AuditCategory::Security, true),
            ("DRIVER_JRE_IMPORT", AuditCategory::Security, true),
            ("MCP_STATUS_UPDATE", AuditCategory::Mcp, false),
            ("MCP_AGENT_ROTATE", AuditCategory::Mcp, false),
            ("MCP_AGENT_FLAGS_UPDATE", AuditCategory::Mcp, true),
            ("MCP_AGENT_GRANT_UPDATE", AuditCategory::Mcp, true),
            ("MCP_AGENT_PROD_GRANT", AuditCategory::Mcp, true),
            ("ADMIN_BOOTSTRAP", AuditCategory::Security, true),
            ("AUDIT_ALERT_TEST", AuditCategory::Security, false),
            ("INTERRUPTED_JOBS_RECOVERED", AuditCategory::Security, false),
            ("SCHEMA_SNAPSHOT_DELETE", AuditCategory::Data, true),
            ("RESTORE_CANCELLED", AuditCategory::Restore, false),
            ("RESTORE_FAILED", AuditCategory::Restore, true),
            ("GROUP_CREATE", AuditCategory::Security, false),
            ("GROUP_UPDATE", AuditCategory::Security, false),
            ("GROUP_DELETE", AuditCategory::Security, true),
            ("TOKEN_UPDATE_SCOPE", AuditCategory::Security, false),
            (
                "MIGRATION_ARTIFACT_FROM_STORAGE",
                AuditCategory::Data,
                false,
            ),
            ("MIGRATION_ARTIFACT_DOWNLOAD", AuditCategory::Data, false),
            ("MIGRATION_DIRECT", AuditCategory::Data, true),
            ("MIGRATION_EXPORT_ARTIFACT", AuditCategory::Data, false),
            ("MIGRATION_IMPORT_ARTIFACT", AuditCategory::Data, true),
            ("MIGRATION_RETRY_FAILED", AuditCategory::Data, true),
        ];
        for (action, category, dangerous) in expected_registered {
            assert!(
                unique.contains(action),
                "{action} must be present in KNOWN_AUDIT_ACTIONS"
            );
            for &loc in Locale::ALL {
                let meta = audit_action_meta_for(action, loc)
                    .unwrap_or_else(|| panic!("missing audit meta for {action} in {loc:?}"));
                assert_eq!(meta.category, category, "{action} category");
                assert_eq!(meta.dangerous, dangerous, "{action} dangerous flag");
            }
        }
        assert_eq!(
            audit_action_meta_for("DRIVER_JAR_IMPORT", Locale::ZhCn)
                .unwrap()
                .label,
            "导入 JDBC 驱动 JAR"
        );
        assert_eq!(
            audit_action_meta_for("DRIVER_JAR_IMPORT", Locale::ZhTw)
                .unwrap()
                .label,
            "匯入 JDBC 驅動 JAR"
        );
        assert_eq!(
            audit_action_meta_for("DRIVER_JAR_IMPORT", Locale::En)
                .unwrap()
                .label,
            "Import JDBC Driver JAR"
        );
        assert_eq!(
            audit_action_meta_for("DRIVER_JRE_IMPORT", Locale::ZhCn)
                .unwrap()
                .label,
            "导入 Java 运行时 (JRE)"
        );
        assert_eq!(
            audit_action_meta_for("DRIVER_JRE_IMPORT", Locale::ZhTw)
                .unwrap()
                .label,
            "匯入 Java 執行階段 (JRE)"
        );
        assert_eq!(
            audit_action_meta_for("DRIVER_JRE_IMPORT", Locale::En)
                .unwrap()
                .label,
            "Import Java Runtime (JRE)"
        );
        assert_eq!(
            audit_action_meta_for("MCP_STATUS_UPDATE", Locale::ZhCn)
                .unwrap()
                .label,
            "切换 MCP 服务状态"
        );
        assert_eq!(
            audit_action_meta_for("MCP_STATUS_UPDATE", Locale::ZhTw)
                .unwrap()
                .label,
            "切換 MCP 服務狀態"
        );
        assert_eq!(
            audit_action_meta_for("MCP_STATUS_UPDATE", Locale::En)
                .unwrap()
                .label,
            "Update MCP Server Status"
        );
        assert_eq!(
            audit_action_meta_for("UNKNOWN_FUTURE_AUDIT_ACTION", Locale::En),
            None
        );

        with_locale(Locale::En, || {
            assert_eq!(
                audit_action_meta("SQL_EXECUTE").unwrap().label,
                "Execute SQL"
            );
            assert_eq!(DbType::Dameng.label(), "Dameng");
            assert!(
                "unknown-db"
                    .parse::<DbType>()
                    .unwrap_err()
                    .contains("Unsupported database type")
            );
        });
        with_locale(Locale::ZhTw, || {
            assert_eq!(audit_action_meta("SQL_EXECUTE").unwrap().label, "執行 SQL");
            assert_eq!(DbType::Dameng.label(), "達夢");
        });
    }

    #[test]
    fn conflict_modes_and_routine_param_mode_roundtrip() {
        assert_eq!(ArchiveConflictMode::default(), ArchiveConflictMode::Skip);
        assert_eq!(
            "rename".parse::<ArchiveConflictMode>().unwrap(),
            ArchiveConflictMode::Rename
        );
        assert_eq!(
            serde_json::from_str::<ArchiveConflictMode>("\"OVERWRITE\"").unwrap(),
            ArchiveConflictMode::Overwrite
        );
        assert_eq!(
            serde_json::to_string(&ArchiveConflictMode::Rename).unwrap(),
            "\"rename\""
        );

        assert_eq!(RestoreConflictMode::default(), RestoreConflictMode::Safe);
        assert_eq!(
            "append".parse::<RestoreConflictMode>().unwrap(),
            RestoreConflictMode::Append
        );
        assert_eq!(
            serde_json::from_str::<RestoreConflictMode>("\"overwrite\"").unwrap(),
            RestoreConflictMode::Overwrite
        );
        assert_eq!(
            serde_json::to_string(&RestoreConflictMode::Safe).unwrap(),
            "\"SAFE\""
        );

        assert_eq!(
            MigrationConflictMode::default(),
            MigrationConflictMode::Fail
        );
        assert_eq!(
            "truncate".parse::<MigrationConflictMode>().unwrap(),
            MigrationConflictMode::Truncate
        );

        assert_eq!(
            "IN/OUT".parse::<RoutineParameterMode>().unwrap(),
            RoutineParameterMode::InOut
        );
        assert_eq!(
            "RETURN".parse::<RoutineParameterMode>().unwrap(),
            RoutineParameterMode::Return
        );
        assert_eq!(RoutineParameterMode::Out.as_str(), "OUT");
    }
}
