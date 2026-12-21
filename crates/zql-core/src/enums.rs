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

    pub fn label(&self) -> &'static str {
        match self {
            Self::H2 => "H2",
            Self::MySql => "MySQL",
            Self::MariaDb => "MariaDB",
            Self::PostgreSql => "PostgreSQL",
            Self::Oracle => "Oracle",
            Self::Dameng => "达梦",
            Self::OceanBaseMySql => "OceanBase（MySQL 模式）",
            Self::OceanBaseOracle => "OceanBase（Oracle 模式）",
            Self::SqlServer => "SQL Server",
            Self::Sqlite => "SQLite",
            Self::ClickHouse => "ClickHouse",
        }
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Native => "Tier 1 · 纯 Rust 内置",
            Self::SidecarNative => "Tier 2 · 原生 Sidecar / JDBC 代理",
            Self::JdbcAgent => "Tier 3 · 通用 JDBC 代理",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            Self::Native => "T1 原生",
            Self::SidecarNative => "T2 代理",
            Self::JdbcAgent => "T3 JDBC",
        }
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Auto => "自动（推荐）",
            Self::Native => "纯 Rust 原生",
            Self::ExternalAgent => "独立原生 Agent",
            Self::JdbcAgent => "通用 JDBC Agent",
        }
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
            other => Err(format!("不支持的驱动模式：{other}")),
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
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ready => "已就绪",
            Self::MissingRuntime => "缺少 Java 运行时",
            Self::MissingAgent => "缺少代理包",
            Self::MissingDriverJar => "缺少厂商驱动 JAR",
        }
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
            other => Err(format!("不支持的数据库类型：{other}")),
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
    pub fn label(&self) -> &'static str {
        match self {
            Self::Dev => "开发",
            Self::Test => "测试",
            Self::Prod => "生产",
        }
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
    pub fn label(&self) -> &'static str {
        match self {
            Self::View => "视图",
            Self::MaterializedView => "物化视图",
            Self::Sequence => "序列",
            Self::Trigger => "触发器",
            Self::Procedure => "存储过程",
            Self::Function => "函数",
        }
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
            other => Err(format!("不支持的导出格式：{other}")),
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
            other => Err(format!("不支持的例程参数模式：{other}")),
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Skip => "跳过同名项",
            Self::Rename => "重命名保留两者",
            Self::Overwrite => "覆盖已有项",
        }
    }
}

impl FromStr for ArchiveConflictMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "skip" => Ok(Self::Skip),
            "rename" => Ok(Self::Rename),
            "overwrite" | "replace" => Ok(Self::Overwrite),
            other => Err(format!("不支持的归档冲突策略：{other}")),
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Safe => "安全模式",
            Self::Append => "追加模式",
            Self::Overwrite => "覆盖模式",
        }
    }
}

impl FromStr for RestoreConflictMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "" | "SAFE" => Ok(Self::Safe),
            "APPEND" => Ok(Self::Append),
            "OVERWRITE" | "REPLACE" => Ok(Self::Overwrite),
            other => Err(format!("不支持的恢复冲突策略：{other}")),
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

    pub fn label(&self) -> &'static str {
        match self {
            Self::Fail => "遇冲突失败",
            Self::Skip => "跳过已存在表",
            Self::Truncate => "清空后导入",
            Self::Recreate => "重建目标表",
        }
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
            other => Err(format!("不支持的迁移冲突策略：{other}")),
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
#[serde(rename_all = "lowercase")]
pub enum ChartType {
    Bar,
    Line,
    Pie,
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
    TableRelations,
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
    pub fn label(&self) -> &'static str {
        match self {
            Self::Operations => "连接与运维",
            Self::Data => "数据与结构",
            Self::Integrations => "外部集成",
            Self::Governance => "安全与治理",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagementSectionMeta {
    pub key: ManagementSection,
    pub label: &'static str,
    pub group: ManagementGroup,
    pub requires_connection: bool,
    pub requires_admin: bool,
    pub requires_authentication: bool,
    pub requires_permission: Option<ConnectionPermission>,
}

pub const MANAGEMENT_SECTIONS: &[ManagementSectionMeta] = &[
    ManagementSectionMeta {
        key: ManagementSection::Connections,
        label: "连接管理",
        group: ManagementGroup::Operations,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::Backups,
        label: "备份与恢复",
        group: ManagementGroup::Operations,
        requires_connection: true,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::BackupRestore),
    },
    ManagementSectionMeta {
        key: ManagementSection::Sessions,
        label: "活动会话",
        group: ManagementGroup::Operations,
        requires_connection: true,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::ViewMetadata),
    },
    ManagementSectionMeta {
        key: ManagementSection::ServerInfo,
        label: "服务端信息",
        group: ManagementGroup::Operations,
        requires_connection: true,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Query),
    },
    ManagementSectionMeta {
        key: ManagementSection::Pool,
        label: "连接池",
        group: ManagementGroup::Operations,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::SchemaDiff,
        label: "结构对比",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::SchemaSnapshots,
        label: "结构快照",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::ViewMetadata),
    },
    ManagementSectionMeta {
        key: ManagementSection::DataDiff,
        label: "数据对比",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Query),
    },
    ManagementSectionMeta {
        key: ManagementSection::SchemaExport,
        label: "对象导出",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::ViewMetadata),
    },
    ManagementSectionMeta {
        key: ManagementSection::ScheduledExports,
        label: "定时导出",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Export),
    },
    ManagementSectionMeta {
        key: ManagementSection::DataTransfer,
        label: "数据传输",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Export),
    },
    ManagementSectionMeta {
        key: ManagementSection::DatabaseMigration,
        label: "数据库转换",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Export),
    },
    ManagementSectionMeta {
        key: ManagementSection::TableRelations,
        label: "表关系",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Query),
    },
    ManagementSectionMeta {
        key: ManagementSection::DataSearch,
        label: "数据检索",
        group: ManagementGroup::Data,
        requires_connection: false,
        requires_admin: false,
        requires_authentication: false,
        requires_permission: Some(ConnectionPermission::Query),
    },
    ManagementSectionMeta {
        key: ManagementSection::Mcp,
        label: "MCP Server",
        group: ManagementGroup::Integrations,
        requires_connection: false,
        requires_admin: true,
        requires_authentication: false,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::Audit,
        label: "审计日志",
        group: ManagementGroup::Governance,
        requires_connection: false,
        requires_admin: true,
        requires_authentication: false,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::Users,
        label: "用户管理",
        group: ManagementGroup::Governance,
        requires_connection: false,
        requires_admin: true,
        requires_authentication: true,
        requires_permission: None,
    },
    ManagementSectionMeta {
        key: ManagementSection::Access,
        label: "访问控制",
        group: ManagementGroup::Governance,
        requires_connection: false,
        requires_admin: true,
        requires_authentication: true,
        requires_permission: None,
    },
];

impl ManagementSection {
    pub fn meta(&self) -> &'static ManagementSectionMeta {
        MANAGEMENT_SECTIONS
            .iter()
            .find(|m| m.key == *self)
            .expect("every ManagementSection variant is in MANAGEMENT_SECTIONS")
    }

    pub fn label(&self) -> &'static str {
        self.meta().label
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

/// Maps ZQL audit action codes to Chinese labels, categories, and risk flags.
pub fn audit_action_meta(action: &str) -> Option<AuditActionMeta> {
    use AuditCategory::*;
    let m = |label, category, dangerous| {
        Some(AuditActionMeta {
            label,
            category,
            dangerous,
        })
    };
    match action {
        "SQL_EXECUTE" => m("执行 SQL", Sql, false),
        "SQL_QUERY" => m("只读 SQL 查询", Sql, false),
        "SQL_EXECUTE_SCRIPT" => m("执行 SQL 脚本", Sql, false),
        "SQL_QUERY_PAGE" => m("查询结果翻页", Sql, false),
        "SQL_EXPLAIN" => m("查看执行计划", Sql, false),
        "SQL_EXPORT" => m("导出查询结果", Sql, false),
        "SQL_EXPORT_DOWNLOAD" => m("下载定时导出文件", Sql, false),
        "SQL_UNSCOPED_MUTATION_CONFIRMED" => m("确认执行无 WHERE 的写操作", Sql, true),
        "SQL_TRANSACTION_BEGIN" => m("开启手动事务", Sql, false),
        "SQL_TRANSACTION_COMMIT" => m("提交手动事务", Sql, true),
        "SQL_TRANSACTION_ROLLBACK" => m("回滚手动事务", Sql, false),
        "SQL_TRANSACTION_TIMEOUT" => m("手动事务空闲超时自动回滚", Sql, false),
        "SQL_SNIPPET_CREATE" => m("新建 SQL 片段", Sql, false),
        "SQL_SNIPPET_UPDATE" => m("修改 SQL 片段", Sql, false),
        "SQL_SNIPPET_DELETE" => m("删除 SQL 片段", Sql, false),
        "SCHEDULED_QUERY_CREATE" => m("新建定时导出", Sql, false),
        "SCHEDULED_QUERY_UPDATE" => m("修改定时导出", Sql, false),
        "SCHEDULED_QUERY_DELETE" => m("删除定时导出", Sql, false),
        "SCHEDULED_QUERY_RUN" => m("执行定时导出", Sql, false),
        "SQL_FILE_UPLOAD" => m("上传 SQL 文件", File, false),
        "SQL_FILE_START" => m("开始执行 SQL 文件", File, true),
        "SQL_FILE_CANCEL" => m("取消 SQL 文件执行", File, false),
        "SQL_FILE_CANCELLED" => m("SQL 文件执行取消", File, false),
        "SQL_FILE_SUCCESS" => m("SQL 文件执行成功", File, false),
        "SQL_FILE_FAILED" => m("SQL 文件执行失败", File, true),
        "TABLE_VIEW" => m("查看表数据", Data, false),
        "DATA_COMMIT" => m("提交表数据变更", Data, true),
        "DATA_CONFLICT_READ" => m("查看数据编辑冲突", Data, false),
        "DATA_IMPORT_UPLOAD" => m("上传 CSV 导入任务", Data, false),
        "DATA_SEARCH" => m("全库数据检索", Data, false),
        "DATA_TRANSFER_READ" => m("跨连接传输读取源数据", Data, false),
        "DATA_TRANSFER_PREPARE" => m("准备跨连接传输任务", Data, false),
        "TABLE_RELATION_DECIDE" => m("确认 / 否决表关系", Data, false),
        "TABLE_RELATION_REMOVE" => m("删除表关系判断", Data, false),
        "SCHEMA_SNAPSHOT_CAPTURE" => m("采集结构快照", Data, false),
        "SCHEMA_SNAPSHOT_UNCHANGED" => m("结构快照无变化", Data, false),
        "SCHEMA_SNAPSHOT_TARGET_SAVE" => m("保存结构快照采集任务", Data, false),
        "SCHEMA_SNAPSHOT_TARGET_DELETE" => m("删除结构快照采集任务", Data, false),
        "SCHEMA_DRIFT" => m("结构漂移对比", Data, false),
        "OBJECT_DDL_EXPORT" => m("批量导出对象定义", Data, false),
        "TABLE_PROPERTIES_UPDATE" => m("修改表属性", Schema, true),
        "TABLE_DESIGN_EXECUTE" => m("执行表结构变更", Schema, true),
        "TABLE_CREATE" => m("新建表", Schema, false),
        "TABLE_RENAME" => m("重命名表", Schema, true),
        "TABLE_DROP" => m("删除表", Schema, true),
        "SCHEMA_DIFF" => m("对比 Schema 结构", Schema, false),
        "DATA_DIFF" => m("对比表数据", Schema, false),
        "OBJECT_INVOKE" => m("调用数据库对象", Schema, false),
        "OBJECT_INVOKE_FAILED" => m("调用数据库对象失败", Schema, false),
        "CONNECTION_CREATE" => m("新建连接", Connection, false),
        "CONNECTION_UPDATE" => m("修改连接", Connection, false),
        "CONNECTION_DELETE" => m("删除连接", Connection, true),
        "CONNECTION_POOL_CLOSE" => m("关闭连接池", Connection, false),
        "CONNECTION_POOL_SETTINGS_UPDATE" => m("调整连接池上限", Connection, false),
        "SESSION_KILL" => m("终止数据库会话", Connection, true),
        "CONNECTION_ARCHIVE_EXPORT" => m("导出连接配置", Security, true),
        "CONNECTION_ARCHIVE_IMPORT" => m("导入连接配置", Security, true),
        "BACKUP_TASK_CREATE" => m("新建备份任务", Backup, false),
        "BACKUP_TASK_UPDATE" => m("修改备份任务", Backup, false),
        "BACKUP_TASK_DELETE" => m("删除备份任务", Backup, true),
        "BACKUP_TASK_RUN" => m("执行备份", Backup, false),
        "BACKUP_TASK_CANCEL" => m("取消备份", Backup, false),
        "BACKUP_TASK_CANCELLED" => m("备份已取消", Backup, false),
        "BACKUP_HISTORY_DELETE" => m("删除备份历史", Backup, true),
        "BACKUP_VERIFY" => m("校验备份文件", Backup, false),
        "BACKUP_DOWNLOAD" => m("下载备份", Backup, false),
        "BACKUP_HISTORY_DOWNLOAD" => m("下载备份历史", Backup, false),
        "BACKUP_UPLOAD_FAILED" => m("备份上传失败", Backup, false),
        "BACKUP_UPLOAD_RETRY" => m("重试备份上传", Backup, false),
        "BACKUP_UPLOAD_RETRY_SUCCESS" => m("备份上传重试成功", Backup, false),
        "BACKUP_UPLOAD_RETRY_FAILED" => m("备份上传重试失败", Backup, false),
        "RESTORE_START" => m("开始恢复", Restore, true),
        "RESTORE_CANCEL" => m("取消恢复", Restore, false),
        "RESTORE_SUCCESS" => m("恢复任务完成", Restore, false),
        "RESTORE_COMMIT_UNKNOWN" => m("恢复提交结果未知", Restore, true),
        "STORAGE_PROFILE_CREATE" => m("新建存储配置", Storage, false),
        "STORAGE_PROFILE_UPDATE" => m("修改存储配置", Storage, false),
        "STORAGE_PROFILE_DELETE" => m("删除存储配置", Storage, true),
        "STORAGE_PROFILE_TEST" => m("测试存储配置", Storage, false),
        "MCP_TOOL_CALL" => m("MCP 工具调用", Mcp, false),
        "MCP_SQL_QUERY" => m("MCP 查询", Mcp, false),
        "MCP_SQL_EXPLAIN" => m("MCP 执行计划", Mcp, false),
        "MCP_DB_EXECUTE_SCRIPT" => m("MCP 执行脚本", Mcp, false),
        "MCP_DB_EXECUTE_SCRIPT_FAILED" => m("MCP 脚本提交失败", Mcp, false),
        "MCP_DB_LIST_SCRIPT_TASKS" => m("MCP 查看脚本任务列表", Mcp, false),
        "MCP_DB_SCRIPT_STATUS" => m("MCP 查询脚本任务", Mcp, false),
        "MCP_SCRIPT_UPLOAD" => m("MCP 上传脚本", Mcp, false),
        "MCP_AGENT_CREATE" => m("新建 MCP Agent", Mcp, false),
        "MCP_AGENT_UPDATE" => m("修改 MCP Agent", Mcp, false),
        "MCP_AGENT_DELETE" => m("删除 MCP Agent", Mcp, true),
        "MCP_AGENT_ROTATE_KEY" => m("轮换 MCP 密钥", Mcp, false),
        "MCP_CONFIG_UPDATE" => m("修改 MCP 配置", Mcp, false),
        "MIGRATION_ARTIFACT_UPLOAD" => m("上传标准迁移制品", Data, false),
        "MIGRATION_ARTIFACT_DELETE" => m("删除标准迁移制品", Data, true),
        "MIGRATION_ASSESS" => m("评估数据库类型转换", Schema, false),
        "MIGRATION_START" => m("启动数据库迁移转换", Data, true),
        "MIGRATION_RETRY" => m("断点重试数据库迁移", Data, true),
        "MIGRATION_CANCEL_REQUEST" => m("请求取消数据库迁移", Data, false),
        "MIGRATION_VERIFY" => m("校验数据库迁移一致性", Data, false),
        "MIGRATION_EXPORT_SUCCESS" => m("导出标准迁移制品完成", Data, false),
        "MIGRATION_CREATE_SCHEMA" => m("自动创建目标 Schema/库", Schema, true),
        "MIGRATION_COMPLETE" => m("数据库迁移转换完成", Data, false),
        "MIGRATION_CANCELLED" => m("数据库迁移转换已取消", Data, false),
        "MIGRATION_FAILED" => m("数据库迁移转换失败", Data, true),
        "USER_CREATE" => m("新建用户", Security, false),
        "USER_UPDATE" => m("修改用户", Security, false),
        "USER_DELETE" => m("删除用户", Security, true),
        "USER_ENABLE" => m("启用用户", Security, false),
        "USER_DISABLE" => m("停用用户", Security, true),
        "USER_PASSWORD_RESET" => m("重置用户密码", Security, true),
        "USER_ROLE_CHANGE" => m("修改用户角色", Security, true),
        "USER_GROUP_CREATE" => m("新建用户组", Security, false),
        "USER_GROUP_UPDATE" => m("修改用户组", Security, false),
        "USER_GROUP_DELETE" => m("删除用户组", Security, true),
        "CONNECTION_ACCESS_UPDATE" => m("修改连接权限", Security, true),
        "CONNECTION_ACCESS_DENIED" => m("连接访问被拒绝", Security, true),
        "AUTH_LOGIN" => m("用户登录", Security, false),
        "AUTH_LOGIN_FAILED" => m("登录失败", Security, true),
        "AUTH_LOGOUT" => m("用户退出", Security, false),
        "ACCESS_TOKEN_CREATE" => m("创建访问令牌", Security, false),
        "ACCESS_TOKEN_UPDATE_SCOPE" => m("修改访问令牌连接范围", Security, false),
        "ACCESS_TOKEN_REVOKE" => m("吊销访问令牌", Security, true),
        "AUTHORIZATION_DENIED" => m("系统权限被拒绝", Security, true),
        "AUDIT_EXPORT" => m("导出审计日志", Security, false),
        _ => None,
    }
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
        assert_eq!(MANAGEMENT_SECTIONS.len(), 18);
        assert_eq!(ManagementSection::Connections.label(), "连接管理");
        assert_eq!(ManagementSection::DatabaseMigration.label(), "数据库转换");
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
