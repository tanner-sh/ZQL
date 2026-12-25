pub mod agent;
#[cfg(feature = "driver-clickhouse")]
pub mod clickhouse;
pub mod components;
#[cfg(feature = "driver-mssql")]
pub mod mssql;
#[cfg(feature = "driver-mysql")]
pub mod mysql;
#[cfg(feature = "driver-postgres")]
pub mod postgres;
pub mod registry;
pub mod sqlite;
pub(crate) mod summary;
pub mod unsupported;

use async_trait::async_trait;
use zql_core::{
    CellRows, CellValue, ColumnInfo, DbType, DriverComponentState, DriverMode, ExtraResultSet, ForeignKeyInfo, IndexInfo,
    ResultColumn, RoutineParameterMeta, RoutineParameterMode, SchemaObjectKind, ZqlError,
    ZqlResult,
};
use zql_dialects::SqlSplitter;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseServerInfo {
    pub db_type: DbType,
    pub product_name: String,
    pub product_version: String,
    pub driver_name: String,
    pub current_namespace: Option<String>,
    pub current_user: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RawObjectSummary {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RawQueryResult {
    pub columns: Vec<ResultColumn>,
    pub rows: CellRows,
    pub affected_rows: i64,
    pub has_more: bool,
    pub warnings: Vec<String>,
    pub extra_result_sets: Vec<ExtraResultSet>,
}

/// Result of a sessionless `session.ping` capability probe against a Tier 2/3 external agent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeInfo {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub supported_db_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<serde_json::Value>,
}

/// Parameter descriptor passed to an out-of-process agent's `session.invoke_routine`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentRoutineParam {
    pub name: String,
    pub mode: RoutineParameterMode,
    pub value: CellValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jdbc_type: Option<i32>,
}

/// Request payload for `DbSession::invoke_routine` (implemented by `AgentSession`).
#[derive(Clone, Debug)]
pub struct AgentRoutineInvokeParams {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub params: Vec<AgentRoutineParam>,
    pub max_rows: usize,
    pub timeout_secs: u64,
}

/// Structured response from `DbSession::invoke_routine` (`session.invoke_routine`).
#[derive(Clone, Debug, Default)]
pub struct AgentRoutineInvokeResult {
    pub elapsed_ms: u64,
    pub return_value: Option<CellValue>,
    pub out_params: Vec<(String, CellValue)>,
    pub result_sets: Vec<ExtraResultSet>,
    pub output_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub affected_rows: i64,
}

#[derive(Clone, Debug)]
pub struct ConnectParams {
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub password: String,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub connect_timeout_secs: u64,
    pub driver_mode: DriverMode,
    pub drivers_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedEndpoint {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub params: HashMap<String, String>,
}

/// Parse common JDBC / native database URLs and rewrite `host:port` for SSH tunneling.
pub fn parse_endpoint(db_type: DbType, raw_url: &str) -> Option<ParsedEndpoint> {
    let url = raw_url.trim();
    if url.is_empty() {
        return None;
    }
    // Strip leading `jdbc:`
    let stripped = url.strip_prefix("jdbc:").unwrap_or(url);

    // SQL Server format: `sqlserver://host:port;databaseName=db;...`
    if let Some(rest) = stripped.strip_prefix("sqlserver://") {
        let mut parts = rest.split(';');
        let host_port = parts.next().unwrap_or("localhost");
        let (host, port) = split_host_port(host_port, 1433);
        let mut params = HashMap::new();
        let mut database = String::new();
        for kv in parts {
            if let Some((k, v)) = kv.split_once('=') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "databasename" || kl == "database" {
                    database = v.trim().to_string();
                } else {
                    params.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        return Some(ParsedEndpoint {
            scheme: "sqlserver".into(),
            host,
            port,
            database,
            params,
        });
    }

    // Oracle thin format: `oracle:thin:@//host:port/service` or `oracle:thin:@host:port:sid`
    if let Some(rest) = stripped.strip_prefix("oracle:thin:@") {
        let cleaned = rest.strip_prefix("//").unwrap_or(rest);
        let (host_port, db) = if let Some((hp, svc)) = cleaned.split_once('/') {
            (hp, svc.to_string())
        } else {
            let mut segs = cleaned.splitn(3, ':');
            let h = segs.next().unwrap_or("localhost");
            let p = segs.next().unwrap_or("1521");
            let s = segs.next().unwrap_or("");
            return Some(ParsedEndpoint {
                scheme: "oracle".into(),
                host: h.to_string(),
                port: p.parse().unwrap_or(1521),
                database: s.to_string(),
                params: HashMap::new(),
            });
        };
        let (host, port) = split_host_port(host_port, 1521);
        return Some(ParsedEndpoint {
            scheme: "oracle".into(),
            host,
            port,
            database: db,
            params: HashMap::new(),
        });
    }

    // Generic `scheme://[user:pass@]host[:port][/db][?k=v&...]`
    let (scheme, after_scheme) = stripped.split_once("://")?;
    let default_port = match db_type {
        DbType::PostgreSql => 5432,
        DbType::MySql | DbType::MariaDb => 3306,
        DbType::OceanBaseMySql | DbType::OceanBaseOracle => 2881,
        DbType::SqlServer => 1433,
        DbType::Oracle => 1521,
        DbType::Dameng => 5236,
        DbType::ClickHouse => 8123,
        DbType::H2 => 5435,
        DbType::Sqlite => 0,
    };
    let after_auth = after_scheme
        .rsplit_once('@')
        .map(|(_, r)| r)
        .unwrap_or(after_scheme);
    let (path_part, query_part) = after_auth
        .split_once('?')
        .map(|(p, q)| (p, Some(q)))
        .unwrap_or((after_auth, None));
    let (host_port, database) = path_part
        .split_once('/')
        .map(|(hp, db)| (hp, db.to_string()))
        .unwrap_or((path_part, String::new()));
    let (host, port) = split_host_port(host_port, default_port);

    let mut params = HashMap::new();
    if let Some(q) = query_part {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                params.insert(k.to_string(), v.to_string());
            }
        }
    }

    Some(ParsedEndpoint {
        scheme: scheme.to_ascii_lowercase(),
        host,
        port,
        database,
        params,
    })
}

/// Rewrite the `host:port` inside a JDBC/native URL to point at a local SSH tunnel port.
pub fn rewrite_url_for_tunnel(db_type: DbType, raw_url: &str, local_port: u16) -> String {
    let Some(ep) = parse_endpoint(db_type, raw_url) else {
        return raw_url.to_string();
    };
    let needle_with_port = format!("{}:{}", ep.host, ep.port);
    let replacement = format!("127.0.0.1:{local_port}");
    if raw_url.contains(&needle_with_port) {
        raw_url.replacen(&needle_with_port, &replacement, 1)
    } else if !ep.host.is_empty() && raw_url.contains(&ep.host) {
        raw_url.replacen(&ep.host, &replacement, 1)
    } else {
        raw_url.to_string()
    }
}

fn split_host_port(hp: &str, default_port: u16) -> (String, u16) {
    if let Some((h, p)) = hp.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>() {
            return (h.trim_matches(['[', ']']).to_string(), port);
        }
    (hp.trim_matches(['[', ']']).to_string(), default_port)
}

/// Batch payload streamed from [`DbSession::query_batches`].
#[derive(Clone, Debug)]
pub struct QueryBatch {
    pub columns: Arc<Vec<ResultColumn>>,
    pub rows: Vec<Vec<CellValue>>,
}

/// Summary returned when [`DbSession::query_batches`] completes.
#[derive(Clone, Debug, Default)]
pub struct QueryBatchSummary {
    pub columns: Vec<ResultColumn>,
    pub total_rows: u64,
    pub has_more: bool,
    pub warnings: Vec<String>,
}

/// Live database session trait implemented by every driver.
pub type SchemaColumnsAndFks = (
    HashMap<String, Vec<ColumnInfo>>,
    HashMap<String, Vec<ForeignKeyInfo>>,
);

#[async_trait]
pub trait DbSession: Send + Sync {
    async fn ping(&self) -> ZqlResult<()>;
    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo>;

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult>;

    /// Returns `true` when [`Self::query_batches`] streams rows directly from a server/wire
    /// cursor in O(batch_size) RAM instead of falling back to full-result [`Self::execute_query`].
    fn supports_streaming_batches(&self) -> bool {
        false
    }

    /// Stream query rows in bounded batches through `tx` so logical backups, file exports,
    /// data transfers, and migrations run in O(batch_size) memory instead of materializing
    /// entire tables. `max_rows == 0` streams all rows; dropping `rx` stops iteration cleanly.
    #[allow(clippy::too_many_arguments)]
    async fn query_batches(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        batch_size: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
        tx: tokio::sync::mpsc::Sender<QueryBatch>,
    ) -> ZqlResult<QueryBatchSummary> {
        let raw = self
            .execute_query(sql, params, max_rows, timeout_secs, cancel)
            .await?;
        let cols_arc = Arc::new(raw.columns.clone());
        let total_rows = raw.rows.len() as u64;
        let step = batch_size.max(1);
        let mut iter = raw.rows.into_iter();
        loop {
            let chunk: Vec<Vec<CellValue>> = iter.by_ref().take(step).collect();
            if chunk.is_empty() {
                break;
            }
            if tx
                .send(QueryBatch {
                    columns: cols_arc.clone(),
                    rows: chunk,
                })
                .await
                .is_err()
            {
                break;
            }
        }
        Ok(QueryBatchSummary {
            columns: raw.columns,
            total_rows,
            has_more: raw.has_more,
            warnings: raw.warnings,
        })
    }

    /// Execute a query/procedure call that may return multiple result sets.
    /// Defaults to `execute_query` (which may also populate `extra_result_sets`).
    async fn execute_multi_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        self.execute_query(sql, params, max_rows, timeout_secs, cancel)
            .await
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64>;

    async fn begin_transaction(&self) -> ZqlResult<()>;
    async fn commit_transaction(&self) -> ZqlResult<()>;
    async fn rollback_transaction(&self) -> ZqlResult<()>;

    /// Execute a session-level batch command directly on the connection (e.g. SQL Server
    /// `SET SHOWPLAN_XML ON/OFF`, which must not be wrapped in `sp_executesql`).
    async fn execute_session_batch(&self, sql: &str) -> ZqlResult<()> {
        self.execute_update(sql, &[], 15, CancellationToken::new())
            .await?;
        Ok(())
    }

    /// Clear any pending buffered session warnings / notices before a new operation.
    async fn clear_session_warnings(&self) {}

    /// Drain buffered session warnings / notices collected from recent statements.
    async fn drain_session_warnings(&self) -> Vec<String> {
        Vec::new()
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>>;
    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()>;

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>>;
    async fn list_objects(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<Vec<RawObjectSummary>>;
    /// Optional on-demand batch table/view remarks lookup keyed by object name.
    /// Keeps default `list_objects` fast on large schemas while allowing lazy comment hydration.
    async fn list_object_remarks(
        &self,
        _namespace: Option<&str>,
    ) -> ZqlResult<HashMap<String, String>> {
        Ok(HashMap::new())
    }
    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>>;
    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>>;
    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>>;

    /// Optional schema-wide batch lookup returning `(columns_by_table, foreign_keys_by_table)`
    /// in 1-3 catalog queries so ER diagrams avoid N+1 per-table round-trips.
    async fn inspect_schema_columns_and_fks(
        &self,
        _namespace: Option<&str>,
    ) -> ZqlResult<Option<SchemaColumnsAndFks>> {
        Ok(None)
    }
    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>>;

    /// Inspect DDL with an optional object type hint (`TABLE`, `VIEW`, `PROCEDURE`, `FUNCTION`, `TRIGGER`, `PACKAGE`).
    async fn inspect_ddl_with_type(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        _object_type: Option<&str>,
    ) -> ZqlResult<Option<String>> {
        self.inspect_ddl(namespace, object_name).await
    }

    /// Introspect routine parameter metadata directly via driver/agent capabilities.
    /// Returns `Ok(None)` when the driver does not implement native parameter introspection
    /// and the caller should fall back to dialect dictionary SQL.
    async fn inspect_routine_parameters(
        &self,
        _kind: SchemaObjectKind,
        _namespace: Option<&str>,
        _name: &str,
        _specific_name: Option<&str>,
    ) -> ZqlResult<Option<Vec<RoutineParameterMeta>>> {
        Ok(None)
    }

    /// Invoke a stored procedure or function directly through a driver/agent RPC (e.g. JDBC `CallableStatement`
    /// with full `OUT`/`INOUT`/`RETURN`/`SYS_REFCURSOR`/`DBMS_OUTPUT` support).
    /// Returns `Ok(None)` when the caller should fall back to SQL-based invocation.
    async fn invoke_routine(
        &self,
        _req: &AgentRoutineInvokeParams,
        _cancel: CancellationToken,
    ) -> ZqlResult<Option<AgentRoutineInvokeResult>> {
        Ok(None)
    }

    /// Returns `true` if this session's wire protocol may be desynced (e.g., after cancel/timeout)
    /// and must be dropped rather than returned to the idle pool.
    fn is_broken(&self) -> bool {
        false
    }
}

/// Returns `true` when the connection speaks PostgreSQL wire protocol (`$1, $2, ...` placeholders),
/// covering both `DbType::PostgreSql` and `DbType::H2` configured with a PostgreSQL URL.
pub fn uses_postgres_wire_protocol(db_type: DbType, jdbc_url: &str) -> bool {
    if db_type == DbType::PostgreSql {
        return true;
    }
    if db_type == DbType::H2 {
        let lower = jdbc_url.trim().to_ascii_lowercase();
        return lower.starts_with("jdbc:postgresql:")
            || lower.starts_with("postgres://")
            || lower.starts_with("postgresql://");
    }
    false
}

pub(crate) fn uses_jdbc(
    db_type: DbType,
    url: &str,
    mode: DriverMode,
    root: &std::path::Path,
) -> bool {
    match mode {
        DriverMode::JdbcAgent => true,
        DriverMode::Native | DriverMode::ExternalAgent => false,
        DriverMode::Auto => {
            !registry::has_native_builtin(db_type, url)
                && ((db_type == DbType::H2 && !registry::is_h2_pg_agent_url(url))
                    || registry::find_external_agent_bin(db_type, root).is_none())
        }
    }
}

/// 管理页与首次连接共用同一安装流程。在锁内重新检查，避免并发覆盖共享 JRE。
pub(crate) async fn prepare_components(
    db_type: DbType,
    root: &std::path::Path,
    progress: Option<&tokio::sync::watch::Sender<String>>,
) -> ZqlResult<Vec<DriverComponentState>> {
    prepare_components_inner(db_type, root, progress, false).await
}

async fn prepare_components_inner(
    db_type: DbType,
    root: &std::path::Path,
    progress: Option<&tokio::sync::watch::Sender<String>>,
    allow_companion_failure: bool,
) -> ZqlResult<Vec<DriverComponentState>> {
    use crate::i18n::drivers::{
        DriverMsg, format_create_download_client_failed,
    };
    use zql_core::{DriverComponentKind, DriverComponentStatus, ErrorCode};
    static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = INSTALL.lock().await;
    if registry::find_jdbc_agent_jar(root).is_none() {
        return Err(ZqlError::new(
            424,
            ErrorCode::ArtifactFileMissing,
            DriverMsg::MissingBundledJdbcAgent.text(),
        ));
    }
    install_component_rustls_provider();
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_create_download_client_failed(err),
            )
        })?;
    let mut states = Vec::new();
    if registry::find_java_bin(root).is_none() {
        let java = components::ensure_jre_with_progress(&client, root, progress).await?;
        states.push(DriverComponentState {
            component_id: "managed-jre-17".into(),
            version: registry::probe_java_version(&java),
            kind: DriverComponentKind::ManagedJre,
            status: DriverComponentStatus::Ready,
            path: Some(java.display().to_string()),
            sha256: None,
            detail: Some(DriverMsg::InstalledPrivateJavaRuntime.text().into()),
        });
    }
    let jdbc_states = components::prepare_jdbc_components_with_progress(
        &client,
        db_type,
        root,
        progress,
        allow_companion_failure,
    )
    .await?;
    states.extend(jdbc_states);
    Ok(states)
}

/// Factory creating a live `DbSession` for the given `ConnectParams` using ZQL's tiered driver routing.
pub async fn open_session(params: &ConnectParams) -> ZqlResult<Arc<dyn DbSession>> {
    if let Some(sql) = &params.init_sql {
        crate::execution_policy::validate_init_sql(sql, params.db_type, None)?;
    }
    let root = registry::resolve_drivers_root(params.drivers_dir.as_deref());
    if uses_jdbc(params.db_type, &params.jdbc_url, params.driver_mode, &root)
        && registry::find_jdbc_agent_jar(&root).is_some()
        && {
            let jars = registry::collect_jdbc_jars(&root);
            let has_primary = jars
                .iter()
                .any(|path| registry::matches_jdbc_jar(params.db_type, path));
            let has_missing_companions =
                !registry::missing_companion_artifacts(params.db_type, &jars).is_empty();
            if has_primary && !has_missing_companions {
                registry::find_java_bin(&root).is_none()
            } else {
                components::default_maven_artifact(params.db_type).is_some()
            }
        }
    {
        prepare_components_inner(params.db_type, &root, None, true)
            .await
            .map_err(|err| {
                let endpoint = parse_endpoint(params.db_type, &params.jdbc_url)
                    .map(|ep| crate::i18n::drivers::format_endpoint_note(&ep.host, ep.port))
                    .unwrap_or_default();
                ZqlError::new(
                    err.status,
                    err.code,
                    crate::i18n::drivers::format_component_prepare_failed(
                        params.db_type,
                        &endpoint,
                        &err.message,
                    ),
                )
            })?;
    }
    let route = registry::resolve_driver_route(params)?;
    let session: Arc<dyn DbSession> = match route {
        registry::DriverRoute::NativeBuiltin => match params.db_type {
            DbType::Sqlite => Arc::new(sqlite::SqliteSession::connect(params).await?),
            DbType::PostgreSql => {
                #[cfg(feature = "driver-postgres")]
                {
                    Arc::new(postgres::PostgresSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-postgres"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-postgres",
                    ));
                }
            }
            DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
                #[cfg(feature = "driver-mysql")]
                {
                    Arc::new(mysql::MySqlSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-mysql"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-mysql",
                    ));
                }
            }
            DbType::SqlServer => {
                #[cfg(feature = "driver-mssql")]
                {
                    Arc::new(mssql::MsSqlSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-mssql"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-mssql",
                    ));
                }
            }
            DbType::ClickHouse => {
                #[cfg(feature = "driver-clickhouse")]
                {
                    Arc::new(clickhouse::ClickHouseSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-clickhouse"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-clickhouse",
                    ));
                }
            }
            DbType::H2 => {
                if uses_postgres_wire_protocol(params.db_type, &params.jdbc_url) {
                    #[cfg(feature = "driver-postgres")]
                    {
                        Arc::new(postgres::PostgresSession::connect(params).await?)
                    }
                    #[cfg(not(feature = "driver-postgres"))]
                    {
                        return Err(unsupported::feature_disabled_driver_diagnostic(
                            params.db_type,
                            &params.jdbc_url,
                            "driver-postgres",
                        ));
                    }
                } else {
                    return Err(unsupported::h2_embedded_diagnostic(&params.jdbc_url));
                }
            }
            DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => {
                return Err(unsupported::proprietary_driver_diagnostic(
                    params.db_type,
                    &params.jdbc_url,
                ));
            }
        },
        registry::DriverRoute::ExternalBinaryAgent { binary_path } => {
            Arc::new(agent::AgentSession::connect_binary(&binary_path, params).await?)
        }
        registry::DriverRoute::JdbcAgent {
            java_bin,
            agent_jar,
            jdbc_dir,
            extra_jars,
        } => Arc::new(
            agent::AgentSession::connect_jdbc(&java_bin, &agent_jar, &jdbc_dir, &extra_jars, params)
                .await?,
        ),
    };

    if let Some(init_sql) = params.init_sql.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        for span in SqlSplitter::split_for_classification(init_sql, params.db_type) {
            let stmt = span.sql.as_str();
            session
                .execute_update(stmt, &[], params.connect_timeout_secs, CancellationToken::new())
                .await
                .map_err(|e| {
                    ZqlError::new(
                        e.status,
                        zql_core::ErrorCode::ConnectionOperationFailed,
                        crate::i18n::drivers::format_init_sql_failed(&e.message),
                    )
                })?;
        }
    }

    if let Some(ns) = params.default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        session.activate_namespace(ns).await?;
    }

    Ok(session)
}

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// Append lowercase hexadecimal digits for `bytes` directly into `out` without per-byte allocations.
pub(crate) fn encode_hex_into(out: &mut String, bytes: &[u8]) {
    out.reserve(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0x0f) as usize] as char);
    }
}

/// Encode `bytes` as lowercase hex with a leading prefix (e.g. `"0x"` or `"\\x"`) in a single allocation.
pub(crate) fn encode_hex_prefixed(prefix: &str, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(prefix.len() + bytes.len() * 2);
    out.push_str(prefix);
    encode_hex_into(&mut out, bytes);
    out
}

#[allow(deprecated)]
fn install_component_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_jdbc_routes_request_components() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        for (db, url, mode, expected) in [
            (DbType::H2, "jdbc:h2:mem:test", DriverMode::Auto, true),
            (
                DbType::H2,
                "jdbc:postgresql://localhost/test",
                DriverMode::Auto,
                !cfg!(feature = "driver-postgres"),
            ),
            (DbType::SqlServer, "", DriverMode::Auto, !cfg!(feature = "driver-mssql")),
            (DbType::SqlServer, "", DriverMode::JdbcAgent, true),
            (DbType::Oracle, "", DriverMode::ExternalAgent, false),
            (DbType::Dameng, "", DriverMode::Native, false),
        ] {
            assert_eq!(uses_jdbc(db, url, mode, &root), expected, "{db:?} {mode:?}");
        }
    }

    #[test]
    fn parses_and_rewrites_urls_for_ssh_tunnel() {
        let ep = parse_endpoint(DbType::PostgreSql, "jdbc:postgresql://db.internal:5432/prod?sslmode=require").unwrap();
        assert_eq!(ep.host, "db.internal");
        assert_eq!(ep.port, 5432);
        assert_eq!(ep.database, "prod");
        assert_eq!(
            rewrite_url_for_tunnel(DbType::PostgreSql, "jdbc:postgresql://db.internal:5432/prod", 40123),
            "jdbc:postgresql://127.0.0.1:40123/prod"
        );

        let ms = parse_endpoint(DbType::SqlServer, "jdbc:sqlserver://mssql.local:1433;databaseName=erp").unwrap();
        assert_eq!(ms.host, "mssql.local");
        assert_eq!(ms.port, 1433);
        assert_eq!(ms.database, "erp");

        let ora = parse_endpoint(DbType::Oracle, "jdbc:oracle:thin:@//ora.local:1521/ORCLPDB1").unwrap();
        assert_eq!(ora.host, "ora.local");
        assert_eq!(ora.port, 1521);
        assert_eq!(ora.database, "ORCLPDB1");
    }

    #[test]
    fn encodes_hex_lut_matches_format_bytes() {
        assert_eq!(encode_hex_prefixed("0x", &[]), "0x");
        assert_eq!(
            encode_hex_prefixed("0x", &[0x00, 0x0a, 0x7f, 0xde, 0xad, 0xbe, 0xef, 0xff]),
            "0x000a7fdeadbeefff"
        );
        assert_eq!(encode_hex_prefixed("\\x", &[0x12, 0xab]), "\\x12ab");
        let mut buf = String::from("p:");
        encode_hex_into(&mut buf, &[0x01, 0xfe]);
        assert_eq!(buf, "p:01fe");
    }

    #[cfg(not(all(
        feature = "driver-postgres",
        feature = "driver-mysql",
        feature = "driver-mssql",
        feature = "driver-clickhouse"
    )))]
    #[tokio::test]
    async fn minimal_feature_build_keeps_sqlite_and_returns_501_for_disabled_drivers() {
        let sqlite_params = ConnectParams {
            db_type: DbType::Sqlite,
            jdbc_url: "jdbc:sqlite::memory:".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::Native,
            drivers_dir: None,
        };
        let sess = open_session(&sqlite_params).await.unwrap();
        let res = sess
            .execute_query("SELECT 1", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(res.rows.len(), 1);

        let checks: &[(bool, DbType, &str, &str)] = &[
            (
                cfg!(feature = "driver-postgres"),
                DbType::PostgreSql,
                "jdbc:postgresql://127.0.0.1:5432/demo",
                "driver-postgres",
            ),
            (
                cfg!(feature = "driver-mysql"),
                DbType::MySql,
                "jdbc:mysql://127.0.0.1:3306/demo",
                "driver-mysql",
            ),
            (
                cfg!(feature = "driver-mssql"),
                DbType::SqlServer,
                "jdbc:sqlserver://127.0.0.1:1433;databaseName=demo",
                "driver-mssql",
            ),
            (
                cfg!(feature = "driver-clickhouse"),
                DbType::ClickHouse,
                "jdbc:clickhouse://127.0.0.1:8123/default",
                "driver-clickhouse",
            ),
        ];
        for &(enabled, db_type, url, expected_feature) in checks {
            if enabled {
                continue;
            }
            let params = ConnectParams {
                db_type,
                jdbc_url: url.into(),
                username: "sa".into(),
                password: String::new(),
                default_schema: None,
                init_sql: None,
                connect_timeout_secs: 5,
                driver_mode: DriverMode::Native,
                drivers_dir: None,
            };
            let err = match open_session(&params).await {
                Ok(_) => panic!("expected 501 for disabled {db_type:?}"),
                Err(err) => err,
            };
            assert_eq!(err.status, 501, "{db_type:?}");
            assert!(
                err.message.contains(expected_feature),
                "{db_type:?}: {}",
                err.message
            );
            assert_eq!(
                err.details
                    .as_ref()
                    .and_then(|d| d.get("missingFeature"))
                    .and_then(|v| v.as_str()),
                Some(expected_feature)
            );
        }
    }
}
