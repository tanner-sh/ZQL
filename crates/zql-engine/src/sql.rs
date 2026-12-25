pub use crate::execution_policy::validate_managed_parsed;

use crate::drivers::{uses_postgres_wire_protocol, DbSession};
use crate::i18n::sql::{
    SqlMsg, format_explain_unsupported, format_manual_tx_statement_rejected,
    format_script_too_many_statements,
};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::ssh::SshTunnelGuard;
use chrono::{DateTime, Utc};
use zql_core::codec::{RowLocatorCodec, RowLocatorPayload};
use zql_core::{
    CellValue, CompilationError, DbType, ErrorCode, ExecutionGuard, MultiSqlResult, ScriptEofAction,
    ScriptTransactionMode, SqlResult, StatementKind, TableQuery, ZqlError, ZqlResult,
};
use zql_dialects::{
    ClassifiedStatement, DetailedStatementKind, DialectRegistry, ParsedSqlBatch, SqlAstStatement,
    SqlClassifier, SqlParameters, SqlResultPushdown, SqlSplitter, parse_dialect_ast,
};
use zql_store::{NewAuditEvent, Store};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const DEFAULT_SQL_MAX_ROWS: usize = 500;
pub const HARD_SQL_MAX_ROWS: usize = 10_000;
pub const DEFAULT_SQL_TIMEOUT_SECS: u64 = 60;
pub const MAX_SCRIPT_STATEMENTS: usize = 500;
pub const MANUAL_TX_IDLE_TIMEOUT_SECS: i64 = 300; // 5 minutes
pub const MANUAL_TX_REAP_INTERVAL_SECS: u64 = 60; // background periodic reaper interval

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SqlExecuteRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub execution_id: Option<String>,
    pub max_rows: Option<usize>,
    pub timeout_secs: Option<u64>,
    pub params: Option<HashMap<String, CellValue>>,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub script: String,
    pub delimiter: Option<String>,
    pub execution_id: Option<String>,
    pub max_rows: Option<usize>,
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub transaction_mode: ScriptTransactionMode,
    #[serde(default)]
    pub end_of_file_action: ScriptEofAction,
    pub production_confirmation: Option<String>,
    #[serde(default)]
    pub unscoped_mutation_confirmed: bool,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlStatementResult {
    pub index: usize,
    pub sql: String,
    pub start_line: usize,
    pub end_line: usize,
    pub status: String,
    pub result: Option<SqlResult>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptResponse {
    pub status: String,
    pub elapsed_ms: u64,
    pub executed_count: usize,
    pub results: Vec<SqlStatementResult>,
    pub metadata_changed: bool,
    pub transaction_outcome: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlPageRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub offset: usize,
    pub page_size: usize,
    #[serde(default)]
    pub query: TableQuery,
    pub params: Option<HashMap<String, CellValue>>,
    pub execution_id: Option<String>,
    pub production_confirmation: Option<String>,
    pub actor: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExplainInsight {
    pub severity: String, // info | warning | danger
    pub title: String,
    pub detail: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExplainResponse {
    pub result: SqlResult,
    pub insights: Vec<ExplainInsight>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlTransactionInfo {
    pub id: String,
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub actor: String,
    pub started_at: String,
    pub last_used_at: String,
    pub statement_count: usize,
    pub idle_timeout_seconds: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SqlTransactionScriptResponse {
    pub transaction: SqlTransactionInfo,
    pub status: String,
    pub elapsed_ms: u64,
    pub executed_count: usize,
    pub results: Vec<SqlStatementResult>,
    pub metadata_changed: bool,
}

/// Registry tracking active foreground SQL executions for cancellation by `execution_id`.
#[derive(Default)]
pub struct SqlExecutionRegistry {
    tokens: StdMutex<HashMap<String, CancellationToken>>,
}

/// 在执行 future 提前返回或被丢弃时也释放注册项。
pub(crate) struct ExecutionLease<'a> {
    registry: &'a SqlExecutionRegistry,
    id: &'a str,
    pub(crate) token: CancellationToken,
}

impl Drop for ExecutionLease<'_> {
    fn drop(&mut self) {
        self.registry.lock_tokens().remove(self.id);
    }
}

/// RAII guard that guarantees `execution_id` is removed from `SqlExecutionRegistry` on drop
/// (including early `?` returns, cancellations, or panics).
pub struct ExecutionRegistrationGuard {
    registry: Arc<SqlExecutionRegistry>,
    execution_id: String,
    token: CancellationToken,
}

impl ExecutionRegistrationGuard {
    pub fn cancel_token(&self) -> CancellationToken {
        self.token.clone()
    }
}

impl Drop for ExecutionRegistrationGuard {
    fn drop(&mut self) {
        self.registry.unregister_sync(&self.execution_id);
    }
}

impl SqlExecutionRegistry {
    fn lock_tokens(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn acquire<'a>(&'a self, id: &'a str) -> ZqlResult<ExecutionLease<'a>> {
        let mut active = self.lock_tokens();
        if active.contains_key(id) {
            return Err(ZqlError::conflict(
                ErrorCode::SqlFileAlreadyRunning,
                SqlMsg::ExecutionIdInUse.text(),
            ));
        }
        let token = CancellationToken::new();
        active.insert(id.to_owned(), token.clone());
        Ok(ExecutionLease {
            registry: self,
            id,
            token,
        })
    }

    pub async fn register(&self, execution_id: &str) -> CancellationToken {
        self.register_sync(execution_id)
    }

    pub fn register_sync(&self, execution_id: &str) -> CancellationToken {
        self.lock_tokens()
            .entry(execution_id.to_string())
            .or_default()
            .clone()
    }

    pub fn register_guard(
        self: &Arc<Self>,
        execution_id: impl Into<String>,
    ) -> ExecutionRegistrationGuard {
        let execution_id = execution_id.into();
        let token = self.register_sync(&execution_id);
        ExecutionRegistrationGuard {
            registry: Arc::clone(self),
            execution_id,
            token,
        }
    }

    pub async fn unregister(&self, execution_id: &str) {
        self.unregister_sync(execution_id);
    }

    pub fn unregister_sync(&self, execution_id: &str) {
        self.lock_tokens().remove(execution_id);
    }

    pub async fn cancel(&self, execution_id: &str) -> bool {
        let token = self.lock_tokens().get(execution_id).cloned();
        if let Some(tok) = token {
            tok.cancel();
            true
        } else {
            false
        }
    }

    pub fn active_count(&self) -> usize {
        self.lock_tokens().len()
    }
}

/// Split SQL into individual statements (including `;` splitting inside SQL Server batches)
/// and classify every statement in a single parse pass, returning the merged strictest
/// classification, all unscoped mutation statements, and the total statement count.
pub(crate) fn classify_sql_batch(
    sql: &str,
    db_type: DbType,
) -> (ClassifiedStatement, Vec<String>, usize) {
    let batch = SqlClassifier::parse_batch(sql, db_type, None);
    let count = batch.statement_count();
    (batch.merged, batch.unscoped_mutations, count)
}

enum TxOwnerEntry {
    Starting,
    Active(SqlTransactionInfo),
}

struct PendingTxSlotGuard {
    owners: Arc<StdMutex<HashMap<(String, i64), TxOwnerEntry>>>,
    key: (String, i64),
    armed: bool,
}

impl PendingTxSlotGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingTxSlotGuard {
    fn drop(&mut self) {
        if self.armed
            && let Ok(mut guard) = self.owners.lock()
            && matches!(guard.get(&self.key), Some(TxOwnerEntry::Starting))
        {
            guard.remove(&self.key);
        }
    }
}

struct ActiveTransaction {
    profile: zql_core::ConnectionProfile,
    id: String,
    connection_id: i64,
    schema_name: Option<String>,
    actor: String,
    started_at: DateTime<Utc>,
    last_used_at: DateTime<Utc>,
    statement_count: usize,
    finishing: bool,
    session: Arc<dyn DbSession>,
    _tunnel: Option<Arc<SshTunnelGuard>>,
}

impl ActiveTransaction {
    fn check_configuration(&self, store: &Store) -> ZqlResult<()> {
        let current = store.get_connection(self.connection_id)?;
        ExecutionGuard::check_readonly(&current, StatementKind::Mutation)?;
        if current != self.profile {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionOperationFailed,
                SqlMsg::TxConfigChanged.text(),
            ));
        }
        Ok(())
    }

    fn info(&self) -> SqlTransactionInfo {
        SqlTransactionInfo {
            id: self.id.clone(),
            connection_id: self.connection_id,
            schema_name: self.schema_name.clone(),
            actor: self.actor.clone(),
            started_at: self.started_at.to_rfc3339(),
            last_used_at: self.last_used_at.to_rfc3339(),
            statement_count: self.statement_count,
            idle_timeout_seconds: MANUAL_TX_IDLE_TIMEOUT_SECS,
        }
    }
}

pub struct SqlService {
    store: Arc<Store>,
    pools: Arc<PoolRegistry>,
    dialects: Arc<DialectRegistry>,
    metadata: Arc<MetadataCacheService>,
    executions: Arc<SqlExecutionRegistry>,
    transactions: Arc<RwLock<HashMap<String, Arc<Mutex<ActiveTransaction>>>>>,
    tx_owners: Arc<StdMutex<HashMap<(String, i64), TxOwnerEntry>>>,
    reaper_shutdown: CancellationToken,
    reaper_started: AtomicBool,
}

impl Drop for SqlService {
    fn drop(&mut self) {
        self.reaper_shutdown.cancel();
    }
}

async fn reap_idle_transactions_inner(
    transactions: &RwLock<HashMap<String, Arc<Mutex<ActiveTransaction>>>>,
    tx_owners: &StdMutex<HashMap<(String, i64), TxOwnerEntry>>,
    store: &Store,
) {
    let now = Utc::now();
    let expired_ids: Vec<String> = {
        let guard = transactions.read().await;
        let mut ids = Vec::new();
        for (id, tx_arc) in guard.iter() {
            if let Ok(tx) = tx_arc.try_lock()
                && (now - tx.last_used_at).num_seconds() >= MANUAL_TX_IDLE_TIMEOUT_SECS
            {
                ids.push(id.clone());
            }
        }
        ids
    };
    for id in expired_ids {
        if let Some(tx_arc) = transactions.write().await.remove(&id) {
            let tx = tx_arc.lock().await;
            if let Ok(mut owners) = tx_owners.lock() {
                owners.remove(&(tx.actor.clone(), tx.connection_id));
            }
            let _ = tx.session.rollback_transaction().await;
            let _ = store.append_audit_log(&NewAuditEvent {
                actor: tx.actor.clone(),
                action: "SQL_TRANSACTION_TIMEOUT".into(),
                connection_id: Some(tx.connection_id),
                target: Some(format!("connection:{}", tx.connection_id)),
                detail: Some(format!("tx={id}")),
                ..Default::default()
            });
        }
    }
}

impl SqlService {
    pub fn new(
        store: Arc<Store>,
        pools: Arc<PoolRegistry>,
        dialects: Arc<DialectRegistry>,
        metadata: Arc<MetadataCacheService>,
        executions: Arc<SqlExecutionRegistry>,
    ) -> Self {
        let svc = Self {
            store,
            pools,
            dialects,
            metadata,
            executions,
            transactions: Arc::new(RwLock::new(HashMap::new())),
            tx_owners: Arc::new(StdMutex::new(HashMap::new())),
            reaper_shutdown: CancellationToken::new(),
            reaper_started: AtomicBool::new(false),
        };
        svc.ensure_reaper_started();
        svc
    }

    /// Spawn the background periodic idle-transaction reaper once inside any active Tokio runtime.
    /// Uses `Weak` references and `reaper_shutdown` so dropping `SqlService` terminates the task without leaks.
    pub fn ensure_reaper_started(&self) {
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self
            .reaper_started
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let weak_txs: Weak<RwLock<HashMap<String, Arc<Mutex<ActiveTransaction>>>>> =
            Arc::downgrade(&self.transactions);
        let weak_owners: Weak<StdMutex<HashMap<(String, i64), TxOwnerEntry>>> =
            Arc::downgrade(&self.tx_owners);
        let weak_store: Weak<Store> = Arc::downgrade(&self.store);
        let shutdown = self.reaper_shutdown.clone();

        handle.spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_secs(MANUAL_TX_REAP_INTERVAL_SECS));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            // Skip immediate first tick
            interval.tick().await;
            loop {
                tokio::select! {
                    _ = shutdown.cancelled() => break,
                    _ = interval.tick() => {
                        let (Some(txs), Some(owners), Some(store)) = (
                            weak_txs.upgrade(),
                            weak_owners.upgrade(),
                            weak_store.upgrade(),
                        ) else {
                            break;
                        };
                        reap_idle_transactions_inner(&txs, &owners, &store).await;
                    }
                }
            }
        });
    }

    pub fn execution_registry(&self) -> &Arc<SqlExecutionRegistry> {
        &self.executions
    }

    pub async fn cancel(&self, execution_id: &str) -> bool {
        self.executions.cancel(execution_id).await
    }

    /// Execute a single statement (read or write), enforcing `ExecutionGuard`, logging history & audit.
    pub async fn execute(&self, req: &SqlExecuteRequest, readonly_only: bool) -> ZqlResult<SqlResult> {
        Ok(self.execute_multi(req, readonly_only).await?.primary)
    }

    /// Execute a single statement reusing an already-parsed `ParsedSqlBatch` (e.g. from HTTP RBAC
    /// `authorize_sql`) while still strictly enforcing `ExecutionGuard` and execution policy.
    pub async fn execute_with_parsed(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
        parsed: Option<ParsedSqlBatch>,
    ) -> ZqlResult<SqlResult> {
        Ok(self
            .execute_multi_inner(req, readonly_only, false, parsed)
            .await?
            .primary)
    }

    /// Execute a single statement and preserve any additional result sets (`extra_result_sets`).
    pub async fn execute_multi(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
    ) -> ZqlResult<MultiSqlResult> {
        self.execute_multi_inner(req, readonly_only, false, None).await
    }

    /// 桌面端单条执行入口：按需延后 `row_locators` 预编码，避免为未编辑的大结果集分配和签名数千个定位令牌。
    pub async fn execute_multi_lazy(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
    ) -> ZqlResult<MultiSqlResult> {
        self.execute_multi_inner(req, readonly_only, true, None).await
    }

    async fn execute_multi_inner(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
        lazy_locators: bool,
        pre_parsed: Option<ParsedSqlBatch>,
    ) -> ZqlResult<MultiSqlResult> {
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let sql_trimmed = req.sql.trim().trim_end_matches(';');
        if sql_trimmed.is_empty() {
            return Err(ZqlError::bad_request(SqlMsg::SqlStatementEmpty.text()));
        }

        let batch = pre_parsed
            .unwrap_or_else(|| SqlClassifier::parse_batch(sql_trimmed, profile.db_type, None));
        let classified = &batch.merged;
        let unscoped = &batch.unscoped_mutations;
        let stmt_count = batch.statement_count();
        if readonly_only && (stmt_count != 1 || !classified.readonly_safe) {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                SqlMsg::ReadonlyChannelSingleQueryOnly.text(),
            ));
        }

        ExecutionGuard::check_execution(
            &profile,
            classified.kind,
            req.production_confirmation.as_deref(),
            unscoped,
            req.unscoped_mutation_confirmed,
        )?;

        crate::execution_policy::validate_pooled_batch(&batch, profile.db_type)?;
        let actor = req.actor.as_deref().unwrap_or("desktop");
        if !unscoped.is_empty() && req.unscoped_mutation_confirmed {
            let _ = self.store.append_audit_log(&NewAuditEvent {
                actor: actor.into(),
                action: "SQL_UNSCOPED_MUTATION_CONFIRMED".into(),
                connection_id: Some(profile.id),
                target: Some(format!("connection:{}", profile.id)),
                detail: Some(sql_trimmed.chars().take(500).collect()),
                ..Default::default()
            });
        }

        // Bind `:param` if supplied
        let (exec_sql, bind_vals, bound_ast_owned) = if let Some(ref param_map) = req.params {
            let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
            let bound = SqlParameters::bind(sql_trimmed, param_map, numbered)?;
            let bound_ast = if classified.detailed_kind == DetailedStatementKind::Query {
                parse_dialect_ast(&bound.sql, profile.db_type)
                    .and_then(|mut v| (v.len() == 1).then(|| v.pop()).flatten())
            } else {
                None
            };
            (bound.sql, bound.values, bound_ast)
        } else {
            (sql_trimmed.to_string(), vec![], None)
        };
        let query_ast: Option<&SqlAstStatement> = if req.params.is_some() {
            bound_ast_owned.as_ref()
        } else {
            batch.single_ast()
        };

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();
        let max_rows = req
            .max_rows
            .unwrap_or(DEFAULT_SQL_MAX_ROWS)
            .clamp(1, HARD_SQL_MAX_ROWS);
        let timeout_secs = req.timeout_secs.unwrap_or(DEFAULT_SQL_TIMEOUT_SECS);
        let started = Instant::now();

        // The execution registry must not retain an entry when acquiring the
        // database session fails. Otherwise a later cancel request can keep a
        // dead token alive indefinitely and the caller receives no useful
        // cancellation target.
        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        pooled.session().clear_session_warnings().await;

        let res = if classified.detailed_kind == DetailedStatementKind::Query {
            let query_sql =
                apply_auto_row_limit_with_ast(&exec_sql, query_ast, dialect.as_ref(), max_rows)
                    .unwrap_or_else(|| exec_sql.clone());
            pooled
                .session()
                .execute_multi_query(&query_sql, &bind_vals, max_rows, timeout_secs, cancel)
                .await
        } else {
            let upd = pooled
                .session()
                .execute_update(&exec_sql, &bind_vals, timeout_secs, cancel)
                .await;
            match upd {
                Ok(affected) => {
                    let warnings = pooled.session().drain_session_warnings().await;
                    Ok(crate::drivers::RawQueryResult {
                        columns: vec![],
                        rows: vec![],
                        affected_rows: affected,
                        has_more: false,
                        warnings,
                        extra_result_sets: vec![],
                    })
                }
                Err(e) => Err(e),
            }
        };

        let is_session_desynced = matches!(
            &res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        );
        if is_session_desynced {
            pooled.mark_broken();
        } else {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        drop(lease);

        let elapsed_ms = started.elapsed().as_millis() as u64;
        let sql_type_label = format!("{:?}", classified.detailed_kind);

        match res {
            Ok(mut raw) => {
                let action = if readonly_only { "SQL_QUERY" } else { "SQL_EXECUTE" };
                let _ = self.store.record_sql_history_and_audit(
                    profile.id,
                    sql_trimmed,
                    &sql_type_label,
                    "SUCCESS",
                    elapsed_ms as i64,
                    None,
                    actor,
                    &NewAuditEvent {
                        actor: actor.into(),
                        action: action.into(),
                        connection_id: Some(profile.id),
                        target: Some(format!("connection:{}", profile.id)),
                        detail: Some(sql_trimmed.chars().take(500).collect()),
                        ..Default::default()
                    },
                );

                if classified.detailed_kind == DetailedStatementKind::Ddl {
                    self.metadata.invalidate_connection(profile.id).await;
                }

                let mut compilation_errors = Vec::new();
                if let Some(header) = &classified.routine_header
                    && let Some(err_sql) = dialect.compilation_errors_sql() {
                        compilation_errors = fetch_compilation_errors(
                            pooled.session(),
                            err_sql,
                            header.schema_name.as_deref().or(req.schema_name.as_deref()),
                            &header.object_name,
                            &header.object_type,
                        )
                        .await;
                    }

                drop(pooled);
                // Attempt single-table editability resolution for SELECT queries
                let (editable, edit_schema, edit_table, row_locators, edit_pk_columns) =
                    if classified.detailed_kind == DetailedStatementKind::Query
                        && !profile.readonly
                        && profile.db_type != DbType::ClickHouse
                    {
                        self.resolve_result_editability(
                            &profile,
                            req.schema_name.as_deref(),
                            &exec_sql,
                            query_ast,
                            &mut raw.columns,
                            &raw.rows,
                            lazy_locators,
                        )
                        .await
                    } else {
                        let empty_locs = if lazy_locators {
                            Vec::new()
                        } else {
                            vec![None; raw.rows.len()]
                        };
                        (false, None, None, empty_locs, Vec::new())
                    };
                if classified.detailed_kind == DetailedStatementKind::Query && !raw.columns.is_empty() {
                    self.enrich_result_columns_metadata(
                        &profile,
                        req.schema_name.as_deref(),
                        &exec_sql,
                        query_ast,
                        &mut raw.columns,
                    )
                    .await;
                }

                let primary = SqlResult {
                    columns: raw.columns,
                    rows: raw.rows,
                    row_locators,
                    edit_pk_columns,
                    affected_rows: raw.affected_rows,
                    elapsed_ms,
                    has_more: raw.has_more,
                    offset: 0,
                    page_size: max_rows,
                    pageable: classified.detailed_kind == DetailedStatementKind::Query,
                    editable,
                    edit_schema,
                    edit_table,
                    warnings: raw.warnings,
                    compilation_errors,
                };
                Ok(MultiSqlResult::new(primary).with_extra_result_sets(raw.extra_result_sets))
            }
            Err(err) => {
                let sanitized_err = sanitize_error_for_history(&err.message, req.params.as_ref());
                let _ = self.store.insert_sql_history(
                    profile.id,
                    sql_trimmed,
                    &sql_type_label,
                    "FAILED",
                    elapsed_ms as i64,
                    Some(&sanitized_err),
                    actor,
                );
                Err(err)
            }
        }
    }

    /// Execute a multi-statement script with `AUTO` or `SCRIPT` transaction semantics.
    pub async fn execute_script(&self, req: &SqlScriptRequest) -> ZqlResult<SqlScriptResponse> {
        self.execute_script_inner(req, false).await
    }

    /// 桌面端脚本执行入口：按需延后每个子结果集的 `row_locators` 预编码。
    pub async fn execute_script_lazy(&self, req: &SqlScriptRequest) -> ZqlResult<SqlScriptResponse> {
        self.execute_script_inner(req, true).await
    }

    async fn execute_script_inner(
        &self,
        req: &SqlScriptRequest,
        lazy_locators: bool,
    ) -> ZqlResult<SqlScriptResponse> {
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let spans = SqlSplitter::split(&req.script, profile.db_type, req.delimiter.as_deref());
        if spans.is_empty() {
            return Err(ZqlError::bad_request(
                SqlMsg::ScriptNoExecutableStatements.text(),
            ));
        }
        if spans.len() > MAX_SCRIPT_STATEMENTS {
            return Err(ZqlError::bad_request(format_script_too_many_statements(
                MAX_SCRIPT_STATEMENTS,
            )));
        }

        // Pre-flight all statements once, reusing parsed AST & classification across policy,
        // ExecutionGuard, execution, auto-limit, editability, and column metadata enrichment.
        let mut parsed_spans = Vec::with_capacity(spans.len());
        let mut unscoped = Vec::new();
        let mut worst_kind = StatementKind::Query;
        for span in &spans {
            let batch = SqlClassifier::parse_batch(&span.sql, profile.db_type, None);
            if req.transaction_mode == ScriptTransactionMode::Script {
                for st in &batch.statements {
                    crate::execution_policy::validate_managed_parsed(st, profile.db_type)?;
                }
            }
            worst_kind = merge_worst_statement_kind(worst_kind, batch.merged.kind);
            unscoped.extend(batch.unscoped_mutations.iter().cloned());
            parsed_spans.push(batch);
        }
        ExecutionGuard::check_execution(
            &profile,
            worst_kind,
            req.production_confirmation.as_deref(),
            &unscoped,
            req.unscoped_mutation_confirmed,
        )?;

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();
        let max_rows = req
            .max_rows
            .unwrap_or(DEFAULT_SQL_MAX_ROWS)
            .clamp(1, HARD_SQL_MAX_ROWS);
        let timeout_secs = req.timeout_secs.unwrap_or(DEFAULT_SQL_TIMEOUT_SECS);
        let started = Instant::now();

        let (session, _tunnel) = self.pools.open_dedicated(profile.id).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        if let Some(ns) = req.schema_name.as_deref().filter(|s| !s.is_empty()) {
            session.activate_namespace(ns).await?;
        }

        let use_tx = req.transaction_mode == ScriptTransactionMode::Script;
        if use_tx {
            session.begin_transaction().await?;
        }

        let mut results = Vec::with_capacity(spans.len());
        let mut metadata_changed = false;
        let mut failed = false;

        for (span, parsed_batch) in spans.iter().zip(parsed_spans.iter()) {
            let c = &parsed_batch.merged;
            let s_start = Instant::now();
            let exec_res = if c.detailed_kind == DetailedStatementKind::Query {
                let query_sql = apply_auto_row_limit_with_ast(
                    &span.sql,
                    parsed_batch.single_ast(),
                    dialect.as_ref(),
                    max_rows,
                )
                .unwrap_or_else(|| span.sql.clone());
                session
                    .execute_query(&query_sql, &[], max_rows, timeout_secs, cancel.clone())
                    .await
            } else {
                session
                    .execute_update(&span.sql, &[], timeout_secs, cancel.clone())
                    .await
                    .map(|affected| crate::drivers::RawQueryResult {
                        columns: vec![],
                        rows: vec![],
                        affected_rows: affected,
                        has_more: false,
                        warnings: vec![],
                        extra_result_sets: vec![],
                    })
            };

            let s_elapsed = s_start.elapsed().as_millis() as u64;
            match exec_res {
                Ok(raw) => {
                    if c.detailed_kind == DetailedStatementKind::Ddl {
                        metadata_changed = true;
                    }
                    let row_count = raw.rows.len();
                    results.push(SqlStatementResult {
                        index: span.index,
                        sql: span.sql.clone(),
                        start_line: span.start_line,
                        end_line: span.end_line,
                        status: "SUCCESS".into(),
                        result: Some(SqlResult {
                            columns: raw.columns,
                            rows: raw.rows,
                            row_locators: if lazy_locators {
                                Vec::new()
                            } else {
                                vec![None; row_count]
                            },
                            edit_pk_columns: Vec::new(),
                            affected_rows: raw.affected_rows,
                            elapsed_ms: s_elapsed,
                            has_more: raw.has_more,
                            offset: 0,
                            page_size: max_rows,
                            pageable: c.detailed_kind == DetailedStatementKind::Query,
                            editable: false,
                            edit_schema: None,
                            edit_table: None,
                            warnings: raw.warnings,
                            compilation_errors: vec![],
                        }),
                        error: None,
                    });
                }
                Err(err) => {
                    failed = true;
                    results.push(SqlStatementResult {
                        index: span.index,
                        sql: span.sql.clone(),
                        start_line: span.start_line,
                        end_line: span.end_line,
                        status: "FAILED".into(),
                        result: None,
                        error: Some(err.message),
                    });
                    break;
                }
            }
        }

        let transaction_outcome = if use_tx {
            if failed || req.end_of_file_action == ScriptEofAction::Rollback {
                session.rollback_transaction().await?;
                Some("ROLLED_BACK".into())
            } else {
                session.commit_transaction().await?;
                Some("COMMITTED".into())
            }
        } else {
            None
        };

        drop(session);
        drop(lease);
        if metadata_changed {
            self.metadata.invalidate_connection(profile.id).await;
        }

        for (stmt, parsed_batch) in results.iter_mut().zip(parsed_spans.iter()) {
            if stmt.status == "SUCCESS"
                && let Some(ref mut res) = stmt.result
                && res.pageable
                && !res.columns.is_empty()
            {
                let stmt_ast = parsed_batch.single_ast();
                if !profile.readonly && profile.db_type != DbType::ClickHouse {
                    let (editable, edit_schema, edit_table, row_locators, edit_pk_columns) = self
                        .resolve_result_editability(
                            &profile,
                            req.schema_name.as_deref(),
                            &stmt.sql,
                            stmt_ast,
                            &mut res.columns,
                            &res.rows,
                            lazy_locators,
                        )
                        .await;
                    res.editable = editable;
                    res.edit_schema = edit_schema;
                    res.edit_table = edit_table;
                    res.row_locators = row_locators;
                    res.edit_pk_columns = edit_pk_columns;
                }
                self.enrich_result_columns_metadata(
                    &profile,
                    req.schema_name.as_deref(),
                    &stmt.sql,
                    stmt_ast,
                    &mut res.columns,
                )
                .await;
            }
        }

        let elapsed_ms = started.elapsed().as_millis() as u64;
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXECUTE_SCRIPT".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!("statements={}, failed={}", results.len(), failed)),
            ..Default::default()
        });

        Ok(SqlScriptResponse {
            status: if failed { "FAILED".into() } else { "SUCCESS".into() },
            elapsed_ms,
            executed_count: results.len(),
            results,
            metadata_changed,
            transaction_outcome,
        })
    }

    /// Server-side paged + filtered + sorted query execution via `SqlResultPushdown`.
    pub async fn query_page(&self, req: &SqlPageRequest) -> ZqlResult<SqlResult> {
        self.query_page_inner(req, false).await
    }

    /// 桌面端分页查询入口：按需延后 `row_locators` 预编码。
    pub async fn query_page_lazy(&self, req: &SqlPageRequest) -> ZqlResult<SqlResult> {
        self.query_page_inner(req, true).await
    }

    async fn query_page_inner(
        &self,
        req: &SqlPageRequest,
        lazy_locators: bool,
    ) -> ZqlResult<SqlResult> {
        if req.offset > 1_000_000 {
            return Err(ZqlError::bad_request(SqlMsg::PageOffsetExceeded.text()));
        }
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let base_sql = req.sql.trim().trim_end_matches(';');
        let page_batch = SqlClassifier::parse_batch(base_sql, profile.db_type, None);
        if page_batch.statement_count() != 1 || !page_batch.merged.readonly_safe {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                SqlMsg::PageQueryReadonlySelectOnly.text(),
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let (effective_base, mut bind_vals) = if let Some(ref pmap) = req.params {
            let b = SqlParameters::bind(base_sql, pmap, numbered)?;
            (b.sql, b.values)
        } else {
            (base_sql.to_string(), vec![])
        };

        let base_param_count = bind_vals.len();
        let pushed = SqlResultPushdown::wrap_with_offset(
            dialect.as_ref(),
            &effective_base,
            &req.query,
            numbered,
            base_param_count,
        )?;
        for s in pushed.bind_values {
            bind_vals.push(CellValue::String(s));
        }

        let page_size = req.page_size.clamp(1, HARD_SQL_MAX_ROWS);
        let paged_sql = dialect.page_query(&pushed.sql, page_size + 1, req.offset);

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();
        let started = Instant::now();

        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;
        let raw_res = pooled
            .session()
            .execute_query(&paged_sql, &bind_vals, page_size + 1, DEFAULT_SQL_TIMEOUT_SECS, cancel)
            .await;
        let is_session_desynced = matches!(
            &raw_res,
            Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
        );
        if is_session_desynced {
            pooled.mark_broken();
        } else {
            pooled.restore_namespace(orig_ns.as_deref()).await;
        }
        drop(pooled);
        drop(lease);

        let mut raw = raw_res?;
        // Strip Oracle ROWNUM pagination helper column if present
        if let Some(helper) = dialect.pagination_helper_column()
            && let Some(pos) = raw
                .columns
                .iter()
                .position(|c| c.label.eq_ignore_ascii_case(helper))
            {
                raw.columns.remove(pos);
                for row in &mut raw.rows {
                    if pos < row.len() {
                        row.remove(pos);
                    }
                }
            }

        let has_more = raw.rows.len() > page_size;
        raw.rows.truncate(page_size);

        let page_ast = page_batch.single_ast();
        let (editable, edit_schema, edit_table, row_locators, edit_pk_columns) =
            if !profile.readonly && profile.db_type != DbType::ClickHouse {
                self.resolve_result_editability(
                    &profile,
                    req.schema_name.as_deref(),
                    base_sql,
                    page_ast,
                    &mut raw.columns,
                    &raw.rows,
                    lazy_locators,
                )
                .await
            } else {
                let empty_locs = if lazy_locators {
                    Vec::new()
                } else {
                    vec![None; raw.rows.len()]
                };
                (false, None, None, empty_locs, Vec::new())
            };
        if !raw.columns.is_empty() {
            self.enrich_result_columns_metadata(
                &profile,
                req.schema_name.as_deref(),
                base_sql,
                page_ast,
                &mut raw.columns,
            )
            .await;
        }

        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_QUERY_PAGE".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!("offset={}, pageSize={page_size}", req.offset)),
            ..Default::default()
        });

        Ok(SqlResult {
            columns: raw.columns,
            rows: raw.rows,
            row_locators,
            edit_pk_columns,
            affected_rows: 0,
            elapsed_ms: started.elapsed().as_millis() as u64,
            has_more,
            offset: req.offset,
            page_size,
            pageable: true,
            editable,
            edit_schema,
            edit_table,
            warnings: raw.warnings,
            compilation_errors: vec![],
        })
    }

    /// Run dialect-specific `EXPLAIN` and synthesize static `ExplainInsight` warnings.
    pub async fn explain(&self, req: &SqlExecuteRequest) -> ZqlResult<ExplainResponse> {
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let sql_trimmed = req.sql.trim().trim_end_matches(';');
        let (classified, _, stmt_count) = classify_sql_batch(sql_trimmed, profile.db_type);
        if stmt_count != 1 || !classified.readonly_safe {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                SqlMsg::ExplainReadonlyQueryOnly.text(),
            ));
        }
        ExecutionGuard::check_production(&profile, req.production_confirmation.as_deref())?;

        let setup_sql = dialect.explain_setup_sql();
        let teardown_sql = dialect.explain_teardown_sql();
        let statement_id = format!("ZQL_{}", &Uuid::new_v4().simple().to_string()[..16]);

        let (bound_source_sql, bind_vals) = if let Some(ref param_map) = req.params {
            let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
            let bound = SqlParameters::bind(sql_trimmed, param_map, numbered)?;
            (bound.sql, bound.values)
        } else {
            (sql_trimmed.to_string(), vec![])
        };

        let two_step_plan = dialect
            .explain_plan_prepare_sql(&statement_id, &bound_source_sql)
            .zip(dialect.explain_plan_fetch_sql(&statement_id));
        let cleanup_plan_sql = dialect.explain_plan_cleanup_sql(&statement_id);

        let exec_sql = if two_step_plan.is_some() || setup_sql.is_some() {
            bound_source_sql
        } else {
            dialect.explain_sql(&bound_source_sql).ok_or_else(|| {
                ZqlError::bad_request(format_explain_unsupported(profile.db_type))
            })?
        };

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();

        let started = Instant::now();
        let mut pooled = self.pools.borrow(profile.id).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled.select_namespace(req.schema_name.as_deref()).await?;

        let raw_res = if let Some((prepare_sql, fetch_sql)) = two_step_plan {
            // Two-step EXPLAIN (Oracle / OceanBase-Oracle):
            // 1. EXPLAIN PLAN SET STATEMENT_ID = '...' FOR <sql>
            // 2. SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY(...))
            // 3. Always clean up PLAN_TABLE rows for statement_id
            let prep_res = pooled
                .session()
                .execute_update(&prepare_sql, &bind_vals, DEFAULT_SQL_TIMEOUT_SECS, cancel.clone())
                .await;
            match prep_res {
                Ok(_) => {
                    let fetch_res = pooled
                        .session()
                        .execute_query(
                            &fetch_sql,
                            &[],
                            500,
                            DEFAULT_SQL_TIMEOUT_SECS,
                            cancel,
                        )
                        .await;
                    if let Some(ref cleanup_sql) = cleanup_plan_sql {
                        let _ = pooled
                            .session()
                            .execute_update(cleanup_sql, &[], 10, CancellationToken::new())
                            .await;
                    }
                    if matches!(
                        &fetch_res,
                        Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                    ) {
                        pooled.mark_broken();
                    }
                    fetch_res
                }
                Err(err) => {
                    if matches!(err.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout) {
                        pooled.mark_broken();
                    } else if let Some(ref cleanup_sql) = cleanup_plan_sql {
                        let _ = pooled
                            .session()
                            .execute_update(cleanup_sql, &[], 10, CancellationToken::new())
                            .await;
                    }
                    Err(err)
                }
            }
        } else if let Some(setup) = setup_sql {
            if let Err(err) = pooled.session().execute_session_batch(setup).await {
                pooled.mark_broken();
                Err(err)
            } else {
                let query_res = pooled
                    .session()
                    .execute_query(
                        &exec_sql,
                        &bind_vals,
                        500,
                        DEFAULT_SQL_TIMEOUT_SECS,
                        cancel,
                    )
                    .await;
                // Always reset session explain mode (e.g. SET SHOWPLAN_XML OFF).
                // If teardown fails or is missing, mark session broken so a dirty SHOWPLAN session never returns to the pool.
                match teardown_sql {
                    Some(teardown) => {
                        if pooled.session().execute_session_batch(teardown).await.is_err() {
                            pooled.mark_broken();
                        }
                    }
                    None => {
                        pooled.mark_broken();
                    }
                }
                if matches!(
                    &query_res,
                    Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                ) {
                    pooled.mark_broken();
                }
                query_res
            }
        } else {
            let query_res = pooled
                .session()
                .execute_query(
                    &exec_sql,
                    &bind_vals,
                    500,
                    DEFAULT_SQL_TIMEOUT_SECS,
                    cancel,
                )
                .await;
            if matches!(
                &query_res,
                Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
            ) {
                pooled.mark_broken();
            }
            query_res
        };
        drop(lease);

        pooled.restore_namespace(orig_ns.as_deref()).await;
        let raw = raw_res?;

        let insights = analyze_explain_rows(&raw.rows);
        let actor = req.actor.as_deref().unwrap_or("desktop");
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_EXPLAIN".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(sql_trimmed.chars().take(500).collect()),
            ..Default::default()
        });

        Ok(ExplainResponse {
            result: SqlResult {
                columns: raw.columns,
                rows: raw.rows,
                row_locators: Vec::new(),
                edit_pk_columns: Vec::new(),
                affected_rows: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                has_more: raw.has_more,
                offset: 0,
                page_size: 500,
                pageable: false,
                editable: false,
                edit_schema: None,
                edit_table: None,
                warnings: raw.warnings,
                compilation_errors: vec![],
            },
            insights,
        })
    }

    // ------------------------------------------------------------------------
    // Manual Transactions (bound to connection + locked schema + 5-min idle rollback)
    // ------------------------------------------------------------------------

    pub async fn reap_idle_transactions(&self) {
        reap_idle_transactions_inner(&self.transactions, &self.tx_owners, &self.store).await;
    }

    pub async fn begin_transaction(
        &self,
        connection_id: i64,
        schema_name: Option<String>,
        actor: &str,
        production_confirmation: Option<&str>,
    ) -> ZqlResult<SqlTransactionInfo> {
        self.ensure_reaper_started();
        self.reap_idle_transactions().await;
        let profile = self.store.get_connection(connection_id)?;
        ExecutionGuard::check_readonly(&profile, StatementKind::Mutation)?;
        ExecutionGuard::check_production(&profile, production_confirmation)?;

        // Atomically reserve (actor, connection_id) slot BEFORE opening a dedicated session
        // to eliminate TOCTOU race conditions under concurrent begin_transaction calls.
        let owner_key = (actor.to_string(), connection_id);
        let mut pending_guard = {
            let mut owners = self
                .tx_owners
                .lock()
                .map_err(|_| ZqlError::internal(SqlMsg::TxStateLockError.text()))?;
            if owners.contains_key(&owner_key) {
                return Err(ZqlError::conflict(
                    ErrorCode::TransactionAlreadyOpen,
                    SqlMsg::ActiveManualTxExists.text(),
                ));
            }
            owners.insert(owner_key.clone(), TxOwnerEntry::Starting);
            PendingTxSlotGuard {
                owners: Arc::clone(&self.tx_owners),
                key: owner_key.clone(),
                armed: true,
            }
        };

        let (session, tunnel) = self.pools.open_dedicated(connection_id).await?;
        self.pools.ensure_current(&profile)?;
        if let Some(ns) = schema_name.as_deref().filter(|s| !s.is_empty()) {
            session.activate_namespace(ns).await?;
        }
        session.begin_transaction().await?;

        let now = Utc::now();
        let id = Uuid::new_v4().to_string();
        let active = ActiveTransaction {
            profile,
            id: id.clone(),
            connection_id,
            schema_name,
            actor: actor.to_string(),
            started_at: now,
            last_used_at: now,
            statement_count: 0,
            finishing: false,
            session,
            _tunnel: tunnel,
        };
        let info = active.info();
        self.transactions
            .write()
            .await
            .insert(id.clone(), Arc::new(Mutex::new(active)));
        if let Ok(mut owners) = self.tx_owners.lock() {
            owners.insert(owner_key, TxOwnerEntry::Active(info.clone()));
        }
        pending_guard.disarm();

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_TRANSACTION_BEGIN".into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id}")),
            detail: Some(format!("tx={id}")),
            ..Default::default()
        });
        Ok(info)
    }

    pub async fn active_transaction(
        &self,
        connection_id: i64,
        actor: &str,
    ) -> Option<SqlTransactionInfo> {
        self.reap_idle_transactions().await;
        let key = (actor.to_string(), connection_id);
        let guard = self.tx_owners.lock().ok()?;
        match guard.get(&key) {
            Some(TxOwnerEntry::Active(info)) => Some(info.clone()),
            _ => None,
        }
    }

    pub async fn execute_in_transaction(
        &self,
        tx_id: &str,
        sql: &str,
        actor: &str,
        unscoped_mutation_confirmed: bool,
    ) -> ZqlResult<SqlTransactionScriptResponse> {
        self.execute_in_transaction_cancellable(
            tx_id,
            sql,
            actor,
            unscoped_mutation_confirmed,
            None,
        )
        .await
    }

    pub async fn execute_in_transaction_cancellable(
        &self,
        tx_id: &str,
        sql: &str,
        actor: &str,
        unscoped_mutation_confirmed: bool,
        execution_id: Option<&str>,
    ) -> ZqlResult<SqlTransactionScriptResponse> {
        self.execute_in_transaction_with_limit(
            tx_id,
            sql,
            actor,
            unscoped_mutation_confirmed,
            execution_id,
            None,
        )
        .await
    }

    pub async fn execute_in_transaction_with_limit(
        &self,
        tx_id: &str,
        sql: &str,
        actor: &str,
        unscoped_mutation_confirmed: bool,
        execution_id: Option<&str>,
        max_rows: Option<usize>,
    ) -> ZqlResult<SqlTransactionScriptResponse> {
        self.reap_idle_transactions().await;
        let tx_arc = self
            .transactions
            .read()
            .await
            .get(tx_id)
            .cloned()
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::TransactionNotFound,
                    SqlMsg::ManualTxNotFoundOrTimedOut.text(),
                )
            })?;

        let mut tx = tx_arc.try_lock().map_err(|_| {
            ZqlError::conflict(
                ErrorCode::TransactionBusy,
                SqlMsg::ManualTxBusyExecuting.text(),
            )
        })?;
        if tx.actor != actor {
            return Err(ZqlError::forbidden(
                ErrorCode::TransactionNotOwned,
                SqlMsg::ManualTxNotOwnedOperate.text(),
            ));
        }

        if tx.finishing {
            return Err(ZqlError::conflict(
                ErrorCode::TransactionBusy,
                SqlMsg::ManualTxFinishing.text(),
            ));
        }
        tx.check_configuration(&self.store)?;
        let profile = tx.profile.clone();
        let spans = SqlSplitter::split(sql, profile.db_type, None);
        if spans.is_empty() {
            return Err(ZqlError::bad_request(SqlMsg::SqlStatementEmpty.text()));
        }

        // Reject DDL, transaction control, and routine calls inside manual transaction!
        let mut parsed_tx_spans = Vec::with_capacity(spans.len());
        let mut unscoped = Vec::new();
        for span in &spans {
            let batch = SqlClassifier::parse_batch(&span.sql, profile.db_type, None);
            if !matches!(
                batch.merged.detailed_kind,
                DetailedStatementKind::Query | DetailedStatementKind::Dml
            ) {
                return Err(ZqlError::new(
                    400,
                    ErrorCode::TransactionStatementUnsupported,
                    format_manual_tx_statement_rejected(batch.merged.detailed_kind),
                ));
            }
            unscoped.extend(batch.unscoped_mutations.iter().cloned());
            parsed_tx_spans.push(batch);
        }
        ExecutionGuard::check_unscoped_mutations(&unscoped, unscoped_mutation_confirmed)?;

        let exec_key = execution_id.unwrap_or(tx_id).to_string();
        let lease = self.executions.acquire(&exec_key)?;
        let cancel = lease.token.clone();

        let max_rows = max_rows
            .unwrap_or(DEFAULT_SQL_MAX_ROWS)
            .clamp(1, HARD_SQL_MAX_ROWS);
        let started = Instant::now();
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let mut results = Vec::new();
        let mut failed = false;
        for (span, parsed_batch) in spans.iter().zip(parsed_tx_spans.iter()) {
            tx.check_configuration(&self.store)?;
            let c = &parsed_batch.merged;
            let sql_type_label = format!("{:?}", c.detailed_kind);
            let s_start = Instant::now();
            let r = if c.detailed_kind == DetailedStatementKind::Query {
                let query_sql = apply_auto_row_limit_with_ast(
                    &span.sql,
                    parsed_batch.single_ast(),
                    dialect.as_ref(),
                    max_rows,
                )
                .unwrap_or_else(|| span.sql.clone());
                tx.session
                    .execute_query(
                        &query_sql,
                        &[],
                        max_rows,
                        DEFAULT_SQL_TIMEOUT_SECS,
                        cancel.clone(),
                    )
                    .await
            } else {
                tx.session
                    .execute_update(&span.sql, &[], DEFAULT_SQL_TIMEOUT_SECS, cancel.clone())
                    .await
                    .map(|aff| crate::drivers::RawQueryResult {
                        columns: vec![],
                        rows: vec![],
                        affected_rows: aff,
                        has_more: false,
                        warnings: vec![],
                        extra_result_sets: vec![],
                    })
            };
            let s_ms = s_start.elapsed().as_millis() as u64;
            match r {
                Ok(raw) => {
                    tx.statement_count += 1;
                    tx.last_used_at = Utc::now();
                    let _ = self.store.insert_sql_history(
                        profile.id,
                        &span.sql,
                        &sql_type_label,
                        "SUCCESS",
                        s_ms as i64,
                        None,
                        actor,
                    );
                    results.push(SqlStatementResult {
                        index: span.index,
                        sql: span.sql.clone(),
                        start_line: span.start_line,
                        end_line: span.end_line,
                        status: "SUCCESS".into(),
                        result: Some(SqlResult {
                            columns: raw.columns,
                            rows: raw.rows,
                            row_locators: Vec::new(),
                            edit_pk_columns: Vec::new(),
                            affected_rows: raw.affected_rows,
                            elapsed_ms: s_ms,
                            has_more: raw.has_more,
                            offset: 0,
                            page_size: max_rows,
                            pageable: false,
                            editable: false,
                            edit_schema: None,
                            edit_table: None,
                            warnings: raw.warnings,
                            compilation_errors: vec![],
                        }),
                        error: None,
                    });
                }
                Err(e) => {
                    failed = true;
                    let _ = self.store.insert_sql_history(
                        profile.id,
                        &span.sql,
                        &sql_type_label,
                        "FAILED",
                        s_ms as i64,
                        Some(&e.message),
                        actor,
                    );
                    results.push(SqlStatementResult {
                        index: span.index,
                        sql: span.sql.clone(),
                        start_line: span.start_line,
                        end_line: span.end_line,
                        status: "FAILED".into(),
                        result: None,
                        error: Some(e.message),
                    });
                    break;
                }
            }
        }
        drop(lease);

        let info = tx.info();
        if let Ok(mut owners) = self.tx_owners.lock() {
            owners.insert(
                (tx.actor.clone(), tx.connection_id),
                TxOwnerEntry::Active(info.clone()),
            );
        }

        Ok(SqlTransactionScriptResponse {
            transaction: info,
            status: if failed { "FAILED".into() } else { "SUCCESS".into() },
            elapsed_ms: started.elapsed().as_millis() as u64,
            executed_count: results.len(),
            results,
            metadata_changed: false,
        })
    }

    pub async fn finish_transaction(
        &self,
        tx_id: &str,
        commit: bool,
        actor: &str,
    ) -> ZqlResult<SqlTransactionInfo> {
        // Keep the transaction in the registry until COMMIT/ROLLBACK succeeds.
        // Removing it first makes a transient database error irrecoverable and
        // leaks the user's uncommitted work until the dedicated session drops.
        let tx_arc = self
            .transactions
            .read()
            .await
            .get(tx_id)
            .cloned()
            .ok_or_else(|| {
                ZqlError::not_found(
                    ErrorCode::TransactionNotFound,
                    SqlMsg::ManualTxNotFoundOrEnded.text(),
                )
            })?;
        let mut tx = tx_arc.try_lock().map_err(|_| {
            ZqlError::conflict(
                ErrorCode::TransactionBusy,
                SqlMsg::ManualTxBusyRetry.text(),
            )
        })?;
        if tx.actor != actor {
            return Err(ZqlError::forbidden(
                ErrorCode::TransactionNotOwned,
                SqlMsg::ManualTxNotOwnedFinish.text(),
            ));
        }
        if tx.finishing {
            return Err(ZqlError::conflict(
                ErrorCode::TransactionBusy,
                SqlMsg::ManualTxAlreadyFinishing.text(),
            ));
        }
        if commit {
            tx.check_configuration(&self.store)?;
        }
        tx.finishing = true;
        let finish_result = if commit {
            tx.session.commit_transaction().await
        } else {
            tx.session.rollback_transaction().await
        };
        if let Err(err) = finish_result {
            tx.finishing = false;
            return Err(err);
        }
        let info = tx.info();
        let connection_id = tx.connection_id;
        let statement_count = tx.statement_count;
        let owner_key = (tx.actor.clone(), connection_id);
        drop(tx);
        // Remove only after the database operation has completed successfully.
        self.transactions.write().await.remove(tx_id);
        if let Ok(mut owners) = self.tx_owners.lock() {
            owners.remove(&owner_key);
        }
        if statement_count > 0 {
            self.metadata.invalidate_connection(connection_id).await;
        }
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: if commit { "SQL_TRANSACTION_COMMIT" } else { "SQL_TRANSACTION_ROLLBACK" }.into(),
            connection_id: Some(connection_id),
            target: Some(format!("connection:{connection_id}")),
            detail: Some(format!("tx={tx_id}, statements={statement_count}")),
            ..Default::default()
        });
        Ok(info)
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_result_editability(
        &self,
        profile: &zql_core::ConnectionProfile,
        schema: Option<&str>,
        sql: &str,
        ast: Option<&SqlAstStatement>,
        columns: &mut [zql_core::ResultColumn],
        rows: &[Vec<CellValue>],
        lazy_locators: bool,
    ) -> (
        bool,
        Option<String>,
        Option<String>,
        Vec<Option<String>>,
        Vec<(String, usize)>,
    ) {
        let connection_id = profile.id;
        let disabled = || {
            let empty_locs = if lazy_locators {
                Vec::new()
            } else {
                vec![None; rows.len()]
            };
            (false, None, None, empty_locs, Vec::new())
        };
        for column in columns.iter_mut() {
            column.editable = false;
        }
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let Some(source) = (match ast {
            Some(stmt) => editable_projection_from_ast(stmt, dialect.as_ref()),
            None => editable_projection(sql, dialect.as_ref()),
        }) else {
            return disabled();
        };
        let src_table = source.table;
        let eff_schema = source.schema.as_deref().or(schema);
        let Ok(detail) = self
            .metadata
            .object_detail_shared(connection_id, eff_schema, &src_table)
            .await
        else {
            return disabled();
        };
        if detail.primary_keys.is_empty() || !detail.name.eq_ignore_ascii_case(&src_table) {
            return disabled();
        }
        let canonical_table = detail.name.clone();
        let projected = source.names.unwrap_or_else(|| {
            detail.columns.iter().map(|c| Some(c.name.clone())).collect()
        });
        if projected.len() != columns.len() {
            return disabled();
        }
        // 对单表投影逐列核对。计算列及 AS 别名不能用结果标签冒充真实主键。
        let mut seen = std::collections::HashSet::new();
        let mut pk_indices = Vec::with_capacity(detail.primary_keys.len());
        for (pos, (column, name)) in columns.iter_mut().zip(projected).enumerate() {
            if !seen.insert(column.label.to_ascii_lowercase()) {
                return disabled();
            }
            let Some(name) = name else {
                column.source_column = None;
                column.source_table = None;
                continue;
            };
            let Some(meta) = detail
                .columns
                .iter()
                .find(|c| c.name == name)
                .or_else(|| detail.columns.iter().find(|c| c.name.eq_ignore_ascii_case(&name)))
            else {
                return disabled();
            };
            if !column.label.eq_ignore_ascii_case(&meta.name)
                || column
                    .source_table
                    .as_ref()
                    .is_some_and(|t| !t.eq_ignore_ascii_case(&canonical_table))
                || column
                    .source_column
                    .as_ref()
                    .is_some_and(|c| !c.eq_ignore_ascii_case(&meta.name))
            {
                return disabled();
            }
            column.source_column = Some(meta.name.clone());
            column.source_table = Some(canonical_table.clone());
            if meta.primary_key {
                pk_indices.push((meta.name.clone(), pos));
            }
        }
        if pk_indices.len() != detail.primary_keys.len() {
            return disabled();
        }
        for column in columns.iter_mut() {
            column.editable = column.source_column.as_ref()
                .and_then(|name| detail.columns.iter().find(|c| &c.name == name))
                .is_some_and(|meta| !meta.primary_key && !meta.auto_increment
                    && !crate::data_edit::is_non_editable_binary_type(&meta.type_name));
        }
        if !columns.iter().any(|c| c.editable) {
            return disabled();
        }
        if lazy_locators {
            return (
                true,
                eff_schema.map(Into::into),
                Some(canonical_table),
                Vec::new(),
                pk_indices,
            );
        }
        let hmac_key = self.store.crypto().key_bytes();
        let locators = rows
            .iter()
            .map(|r| {
                let keys: Vec<(String, CellValue)> = pk_indices
                    .iter()
                    .map(|(k, i)| (k.clone(), r.get(*i).cloned().unwrap_or(CellValue::Null)))
                    .collect();
                if keys.iter().any(|(_, value)| value.is_null()) {
                    return None;
                }
                RowLocatorCodec::encode(
                    &RowLocatorPayload {
                        connection_id,
                        schema_name: eff_schema.map(Into::into),
                        table_name: canonical_table.clone(),
                        keys,
                    },
                    hmac_key,
                )
                .ok()
            })
            .collect();
        (
            true,
            eff_schema.map(Into::into),
            Some(canonical_table),
            locators,
            pk_indices,
        )
    }

    /// 结合驱动物理列来源与 SQL `SELECT` 投影 AST，从 `MetadataCacheService` 补齐查询结果列的完整定义数据类型与字段备注（`remarks`）。
    /// 在 `resolve_result_editability` 之后运行，不影响行内编辑与 `AS` 别名的安全门禁。
    async fn enrich_result_columns_metadata(
        &self,
        profile: &zql_core::ConnectionProfile,
        default_schema: Option<&str>,
        sql: &str,
        ast: Option<&SqlAstStatement>,
        columns: &mut [zql_core::ResultColumn],
    ) {
        if columns.is_empty() {
            return;
        }
        let dialect = self.dialects.dialect_for(profile.db_type, &profile.jdbc_url);
        let parsed = match ast {
            Some(stmt) => parse_query_column_sources_from_ast(stmt, dialect.as_ref()),
            None => parse_query_column_sources(sql, dialect.as_ref()),
        };

        // 汇总需要读取元数据的物理表（最多 8 张去重表，避免超大 JOIN 冷缓存阻塞查询）
        let mut tables_to_fetch: Vec<(Option<String>, String)> = Vec::new();
        let mut push_table = |sc: Option<String>, tbl: String| {
            let eff_sc = sc.or_else(|| default_schema.map(str::to_string));
            let exists = tables_to_fetch.iter().any(|(s, t)| {
                t.eq_ignore_ascii_case(&tbl)
                    && match (s.as_deref(), eff_sc.as_deref()) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        (None, None) => true,
                        _ => false,
                    }
            });
            if !exists && tables_to_fetch.len() < 8 {
                tables_to_fetch.push((eff_sc, tbl));
            }
        };

        for col in columns.iter() {
            if let Some(ref tbl) = col.source_table
                && !tbl.trim().is_empty()
            {
                push_table(None, tbl.clone());
            }
        }
        if let Some(ref plan) = parsed {
            for (sc, tbl) in &plan.tables {
                push_table(sc.clone(), tbl.clone());
            }
        }
        if tables_to_fetch.is_empty() {
            return;
        }

        let fetches = tables_to_fetch.into_iter().map(|(sc, tbl)| async move {
            let fut = self
                .metadata
                .object_detail_shared(profile.id, sc.as_deref(), &tbl);
            match tokio::time::timeout(Duration::from_millis(800), fut).await {
                Ok(Ok(detail)) => Some((sc, detail)),
                _ => None,
            }
        });
        let loaded_details: Vec<(Option<String>, Arc<zql_core::ObjectDetail>)> =
            futures::future::join_all(fetches)
                .await
                .into_iter()
                .flatten()
                .collect();
        if loaded_details.is_empty() {
            return;
        }

        let find_in_table = |sc_hint: Option<&str>,
                             tbl_name: &str,
                             col_name: &str|
         -> Option<(&zql_core::ObjectDetail, &zql_core::ColumnInfo)> {
            let (_, detail) = loaded_details.iter().find(|(sc, d)| {
                d.name.eq_ignore_ascii_case(tbl_name)
                    && sc_hint.is_none_or(|want| {
                        sc.as_deref()
                            .is_some_and(|have| have.eq_ignore_ascii_case(want))
                    })
            })?;
            let col_meta = detail
                .columns
                .iter()
                .find(|c| c.name == col_name)
                .or_else(|| detail.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col_name)))?;
            Some((detail.as_ref(), col_meta))
        };

        let find_unqualified_unique =
            |col_name: &str| -> Option<(&zql_core::ObjectDetail, &zql_core::ColumnInfo)> {
                let mut matched = None;
                for (_, detail) in &loaded_details {
                    if let Some(c) = detail
                        .columns
                        .iter()
                        .find(|c| c.name == col_name)
                        .or_else(|| detail.columns.iter().find(|c| c.name.eq_ignore_ascii_case(col_name)))
                    {
                        if matched.is_some() {
                            return None; // 多表存在同名未限定字段，避免误贴备注
                        }
                        matched = Some((detail.as_ref(), c));
                    }
                }
                matched
            };

        for (idx, col) in columns.iter_mut().enumerate() {
            let resolved = if let (Some(src_tbl), Some(src_col)) =
                (col.source_table.as_deref(), col.source_column.as_deref())
            {
                find_in_table(None, src_tbl, src_col)
            } else if let Some(ref plan) = parsed {
                match plan.column_hints.as_ref().and_then(|h| h.get(idx)) {
                    Some(QueryColHint::Computed) => None,
                    Some(QueryColHint::Unqualified(name)) => find_unqualified_unique(name),
                    Some(QueryColHint::Qualified(qual, name)) => plan
                        .resolve_qualifier(qual)
                        .and_then(|(sc, tbl)| find_in_table(sc, tbl, name))
                        .or_else(|| find_in_table(None, qual, name)),
                    Some(QueryColHint::SchemaQualified(sc, tbl, name)) => {
                        find_in_table(Some(sc.as_str()), tbl, name)
                    }
                    None if plan.has_wildcard => find_unqualified_unique(&col.label),
                    None => None,
                }
            } else {
                None
            };

            if let Some((detail, meta)) = resolved {
                let formatted_ty = format_column_info_full_type(meta);
                if !formatted_ty.is_empty() {
                    col.type_name = Some(formatted_ty);
                }
                if col.remarks.is_none() {
                    col.remarks = meta
                        .remarks
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                }
                if col.source_table.is_none() {
                    col.source_table = Some(detail.name.clone());
                }
                if col.source_column.is_none() {
                    col.source_column = Some(meta.name.clone());
                }
            }
        }
    }
}

fn format_column_info_full_type(meta: &zql_core::ColumnInfo) -> String {
    let raw = meta.type_name.trim();
    if raw.is_empty() || raw.contains('(') {
        return raw.to_string();
    }
    let up = raw.to_ascii_uppercase();
    if matches!(
        up.as_str(),
        "DECIMAL" | "NUMERIC" | "DEC" | "NUMBER"
    ) && let Some(prec) = meta.column_size.filter(|&n| n > 0 && n <= 128)
    {
        if let Some(scale) = meta.decimal_digits.filter(|&d| d > 0) {
            return format!("{raw}({prec},{scale})");
        }
        return format!("{raw}({prec})");
    }
    if matches!(
        up.as_str(),
        "VARCHAR"
            | "NVARCHAR"
            | "VARCHAR2"
            | "NVARCHAR2"
            | "CHAR"
            | "NCHAR"
            | "CHARACTER VARYING"
            | "CHARACTER"
            | "VARBINARY"
            | "BINARY"
            | "BIT"
    ) && let Some(sz) = meta.column_size.filter(|&n| n > 0 && n < 1_000_000)
    {
        return format!("{raw}({sz})");
    }
    raw.to_string()
}

#[derive(Debug)]
enum QueryColHint {
    Unqualified(String),
    Qualified(String, String),
    SchemaQualified(String, String, String),
    Computed,
}

#[derive(Debug)]
struct ParsedQuerySources {
    tables: Vec<(Option<String>, String)>,
    alias_to_table: HashMap<String, usize>,
    has_wildcard: bool,
    column_hints: Option<Vec<QueryColHint>>,
}

impl ParsedQuerySources {
    fn resolve_qualifier(&self, qualifier: &str) -> Option<(Option<&str>, &str)> {
        let idx = *self
            .alias_to_table
            .get(&qualifier.to_ascii_lowercase())?;
        let (sc, tbl) = self.tables.get(idx)?;
        Some((sc.as_deref(), tbl.as_str()))
    }
}

fn parse_query_column_sources(
    sql: &str,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> Option<ParsedQuerySources> {
    let statements = parse_dialect_ast(sql.trim().trim_end_matches(';'), dialect.db_type())?;
    let [stmt] = statements.as_slice() else {
        return None;
    };
    parse_query_column_sources_from_ast(stmt, dialect)
}

fn parse_query_column_sources_from_ast(
    stmt: &SqlAstStatement,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> Option<ParsedQuerySources> {
    use sqlparser::ast::{Expr, Ident, SelectItem, SetExpr, Statement, TableFactor};

    let Statement::Query(query) = stmt else {
        return None;
    };
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };

    let fold = |id: &Ident| match id.quote_style {
        Some(_) => id.value.clone(),
        None => dialect.fold_unquoted_identifier(&id.value),
    };

    let mut tables: Vec<(Option<String>, String)> = Vec::new();
    let mut alias_to_table: HashMap<String, usize> = HashMap::new();
    let mut register_factor = |factor: &TableFactor| {
        if let TableFactor::Table { name, alias, .. } = factor {
            let parsed_name = match name.0.as_slice() {
                [tbl] => tbl.as_ident().map(|t| (None, fold(t))),
                [sc, tbl] => sc
                    .as_ident()
                    .zip(tbl.as_ident())
                    .map(|(s, t)| (Some(fold(s)), fold(t))),
                [_, sc, tbl] => sc
                    .as_ident()
                    .zip(tbl.as_ident())
                    .map(|(s, t)| (Some(fold(s)), fold(t))),
                _ => None,
            };
            if let Some((sc, tbl)) = parsed_name {
                let idx = tables
                    .iter()
                    .position(|(s, t)| s == &sc && t.eq_ignore_ascii_case(&tbl))
                    .unwrap_or_else(|| {
                        tables.push((sc, tbl.clone()));
                        tables.len() - 1
                    });
                alias_to_table
                    .entry(tbl.to_ascii_lowercase())
                    .or_insert(idx);
                if let Some(al) = alias {
                    alias_to_table.insert(fold(&al.name).to_ascii_lowercase(), idx);
                }
            }
        }
    };

    for twj in &select.from {
        register_factor(&twj.relation);
        for join in &twj.joins {
            register_factor(&join.relation);
        }
    }
    if tables.is_empty() {
        return None;
    }

    let mut has_wildcard = false;
    let mut hints = Vec::with_capacity(select.projection.len());
    for item in &select.projection {
        let expr = match item {
            SelectItem::UnnamedExpr(e) | SelectItem::ExprWithAlias { expr: e, .. } => e,
            SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(_, _) => {
                has_wildcard = true;
                break;
            }
            _ => {
                hints.push(QueryColHint::Computed);
                continue;
            }
        };
        let hint = match expr {
            Expr::Identifier(id) => QueryColHint::Unqualified(fold(id)),
            Expr::CompoundIdentifier(parts) => match parts.as_slice() {
                [qual, col] => QueryColHint::Qualified(fold(qual), fold(col)),
                [sc, tbl, col] => QueryColHint::SchemaQualified(fold(sc), fold(tbl), fold(col)),
                _ => QueryColHint::Computed,
            },
            _ => QueryColHint::Computed,
        };
        hints.push(hint);
    }

    Some(ParsedQuerySources {
        tables,
        alias_to_table,
        has_wildcard,
        column_hints: (!has_wildcard).then_some(hints),
    })
}

/// Redact bound parameter values from error messages before persisting to `sql_history`.
pub(crate) fn sanitize_error_for_history(
    error_message: &str,
    params: Option<&HashMap<String, CellValue>>,
) -> String {
    let Some(map) = params else {
        return error_message.to_string();
    };
    let mut sanitized = error_message.to_string();
    for val in map.values() {
        if let CellValue::String(s) = val {
            let trimmed = s.trim();
            // Redact non-trivial parameter strings (>= 3 chars) so secrets / PII never leak into history errors
            if trimmed.len() >= 3 {
                sanitized = sanitized.replace(trimmed, "***");
            }
        }
    }
    sanitized
}

/// Append a server-side row cap (`max_rows + 1`) directly onto a top-level `SELECT` / `WITH`
/// query that does not already specify a limit/fetch/top/locking/into clause.
///
/// Using a direct outer limit instead of wrapping `SELECT * FROM (...)` preserves index/streaming
/// plans and avoids duplicate-column errors on `JOIN` queries while letting the database engine
/// stop scanning and transmitting rows after `max_rows + 1` (preserving exact `has_more` detection).
#[cfg(test)]
pub(crate) fn apply_auto_row_limit(
    sql: &str,
    dialect: &dyn zql_dialects::DatabaseDialect,
    max_rows: usize,
) -> Option<String> {
    apply_auto_row_limit_with_ast(sql, None, dialect, max_rows)
}

fn apply_auto_row_limit_with_ast(
    sql: &str,
    ast: Option<&SqlAstStatement>,
    dialect: &dyn zql_dialects::DatabaseDialect,
    max_rows: usize,
) -> Option<String> {
    use sqlparser::ast::{SetExpr, Statement};

    if max_rows == 0 || dialect.pagination_helper_column().is_some() {
        return None;
    }
    let trimmed = sql.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed_owned;
    let stmt = match ast {
        Some(s) => s,
        None => {
            parsed_owned = parse_dialect_ast(trimmed, dialect.db_type())?;
            let [single] = parsed_owned.as_slice() else {
                return None;
            };
            single
        }
    };
    let Statement::Query(query) = stmt else {
        return None;
    };
    if query.limit_clause.is_some()
        || query.fetch.is_some()
        || !query.locks.is_empty()
        || query.for_clause.is_some()
        || query.settings.is_some()
        || query.format_clause.is_some()
    {
        return None;
    }
    if let SetExpr::Select(sel) = query.body.as_ref()
        && (sel.top.is_some() || sel.into.is_some())
    {
        return None;
    }

    let fetch = max_rows.saturating_add(1);
    if dialect.db_type() == DbType::SqlServer {
        if query.order_by.is_some() {
            Some(format!("{trimmed}\nOFFSET 0 ROWS FETCH NEXT {fetch} ROWS ONLY"))
        } else {
            Some(format!(
                "{trimmed}\nORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT {fetch} ROWS ONLY"
            ))
        }
    } else {
        Some(format!("{trimmed}\nLIMIT {fetch}"))
    }
}

struct EditableProjection {
    schema: Option<String>,
    table: String,
    // None 表示唯一的 *；列表中的 None 表示不允许编辑的投影。
    names: Option<Vec<Option<String>>>,
}

fn editable_projection(
    sql: &str,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> Option<EditableProjection> {
    let statements = parse_dialect_ast(sql, dialect.db_type())?;
    let [stmt] = statements.as_slice() else {
        return None;
    };
    editable_projection_from_ast(stmt, dialect)
}

fn editable_projection_from_ast(
    stmt: &SqlAstStatement,
    dialect: &dyn zql_dialects::DatabaseDialect,
) -> Option<EditableProjection> {
    use sqlparser::ast::{
        Expr, GroupByExpr, Ident, SelectItem, SelectItemQualifiedWildcardKind, SetExpr, Statement,
        TableFactor,
    };

    let Statement::Query(query) = stmt else {
        return None;
    };
    let SetExpr::Select(select) = query.body.as_ref() else { return None };
    let [from] = select.from.as_slice() else { return None };
    if !from.joins.is_empty() || query.with.is_some() || select.distinct.is_some()
        || select.into.is_some() || select.having.is_some()
        || !matches!(&select.group_by, GroupByExpr::Expressions(exprs, mods) if exprs.is_empty() && mods.is_empty())
    {
        return None;
    }
    let TableFactor::Table { name, alias, args: None, version: None, .. } = &from.relation else {
        return None;
    };
    if alias.as_ref().is_some_and(|a| !a.columns.is_empty()) {
        return None;
    }
    let fold = |id: &Ident| match id.quote_style {
        Some(_) => id.value.clone(),
        None => dialect.fold_unquoted_identifier(&id.value),
    };
    let (schema, table) = match name.0.as_slice() {
        [table] => (None, fold(table.as_ident()?)),
        [schema, table] => (Some(fold(schema.as_ident()?)), fold(table.as_ident()?)),
        _ => return None,
    };
    let qualifier = alias.as_ref().map(|a| fold(&a.name)).unwrap_or_else(|| table.clone());
    let names = match select.projection.as_slice() {
        [SelectItem::Wildcard(opts)] if opts.to_string().is_empty() => None,
        [SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(obj), opts)]
            if opts.to_string().is_empty() =>
        {
            let matches_target = match obj.0.as_slice() {
                [prefix] => prefix.as_ident().is_some_and(|id| {
                    let f = fold(id);
                    f.eq_ignore_ascii_case(&qualifier) || f.eq_ignore_ascii_case(&table)
                }),
                [sc, tbl] => {
                    let sc_ok = match (&schema, sc.as_ident()) {
                        (Some(s), Some(id)) => fold(id).eq_ignore_ascii_case(s),
                        _ => false,
                    };
                    let tbl_ok = tbl
                        .as_ident()
                        .is_some_and(|id| fold(id).eq_ignore_ascii_case(&table));
                    sc_ok && tbl_ok
                }
                _ => false,
            };
            if matches_target {
                None
            } else {
                return None;
            }
        }
        items => {
            let mut names = Vec::new();
            for item in items {
                names.push(match item {
                    SelectItem::UnnamedExpr(Expr::Identifier(id)) => Some(fold(id)),
                    SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => match parts.as_slice() {
                        [prefix, id] if fold(prefix).eq_ignore_ascii_case(&qualifier) => Some(fold(id)),
                        _ => return None,
                    },
                    SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(_, _) => return None,
                    _ => None,
                });
            }
            Some(names)
        }
    };
    Some(EditableProjection { schema, table, names })
}

async fn fetch_compilation_errors(
    session: &Arc<dyn DbSession>,
    sql: &str,
    schema: Option<&str>,
    name: &str,
    obj_type: &str,
) -> Vec<CompilationError> {
    let params = [
        schema.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null),
        CellValue::String(name.to_string()),
        CellValue::String(obj_type.to_string()),
    ];
    let Ok(res) = session
        .execute_query(sql, &params, 200, 10, CancellationToken::new())
        .await
    else {
        return vec![];
    };
    res.rows
        .into_iter()
        .filter_map(|r| {
            let line = match r.first()? {
                CellValue::Int(n) => *n as i32,
                CellValue::String(s) => s.parse().ok()?,
                _ => 0,
            };
            let position = match r.get(1) {
                Some(CellValue::Int(n)) => *n as i32,
                Some(CellValue::String(s)) => s.parse().unwrap_or(0),
                _ => 0,
            };
            let text = r.get(2)?.as_display_string();
            Some(CompilationError { line, position, text })
        })
        .collect()
}

fn statement_kind_rank(kind: StatementKind) -> u8 {
    match kind {
        StatementKind::Query => 0,
        StatementKind::Unknown => 1,
        StatementKind::Mutation => 2,
        StatementKind::Ddl => 3,
    }
}

fn merge_worst_statement_kind(a: StatementKind, b: StatementKind) -> StatementKind {
    if statement_kind_rank(b) > statement_kind_rank(a) {
        b
    } else {
        a
    }
}

fn analyze_explain_rows(rows: &[Vec<CellValue>]) -> Vec<ExplainInsight> {
    let joined: String = rows
        .iter()
        .flat_map(|r| r.iter())
        .map(|v| v.as_display_string())
        .collect::<Vec<_>>()
        .join("\n");
    let upper = joined.to_ascii_uppercase();
    let mut insights = Vec::new();
    if upper.contains("SEQ SCAN")
        || upper.contains("TABLE ACCESS FULL")
        || upper.contains("SCAN TABLE")
        || upper.contains("PHYSICALOP=\"TABLE SCAN\"")
        || upper.contains("PHYSICALOP=\"CLUSTERED INDEX SCAN\"")
        || upper.contains("PHYSICALOP=\"INDEX SCAN\"")
        || upper.contains("SCAN ")
            && !upper.contains("SEARCH ")
    {
        insights.push(ExplainInsight {
            severity: "warning".into(),
            title: SqlMsg::ExplainFullScanTitle.text().into(),
            detail: SqlMsg::ExplainFullScanDetail.text().into(),
        });
    }
    if upper.contains("USING TEMPORARY")
        || upper.contains("USING FILESORT")
        || upper.contains("USE TEMP B-TREE")
        || upper.contains("PHYSICALOP=\"SORT\"")
    {
        insights.push(ExplainInsight {
            severity: "warning".into(),
            title: SqlMsg::ExplainTempSortTitle.text().into(),
            detail: SqlMsg::ExplainTempSortDetail.text().into(),
        });
    }
    if upper.contains("<MISSINGINDEXES>") {
        insights.push(ExplainInsight {
            severity: "warning".into(),
            title: SqlMsg::ExplainMissingIndexTitle.text().into(),
            detail: SqlMsg::ExplainMissingIndexDetail.text().into(),
        });
    }
    if insights.is_empty() && !rows.is_empty() {
        insights.push(ExplainInsight {
            severity: "info".into(),
            title: SqlMsg::ExplainGeneratedTitle.text().into(),
            detail: SqlMsg::ExplainGeneratedDetail.text().into(),
        });
    }
    insights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn duplicate_id_does_not_replace_live_execution_and_drop_releases_it() {
        let registry = SqlExecutionRegistry::default();
        let first = registry.acquire("query").unwrap();
        assert!(registry.acquire("query").is_err());
        assert!(registry.cancel("query").await);
        assert!(first.token.is_cancelled());
        drop(first);
        assert!(!registry.cancel("query").await);
        let second = registry.acquire("query").unwrap();
        assert!(!second.token.is_cancelled());
    }

    #[test]
    fn analyze_explain_rows_extracts_mssql_xml_showplan_insights() {
        let xml_plan = r#"<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan">
            <BatchSequence><Batch><Statements><StmtSimple>
                <QueryPlan>
                    <MissingIndexes><MissingIndexGroup Impact="85.2"/></MissingIndexes>
                    <RelOp PhysicalOp="Sort" LogicalOp="Sort">
                        <RelOp PhysicalOp="Clustered Index Scan" LogicalOp="Clustered Index Scan"/>
                    </RelOp>
                </QueryPlan>
            </StmtSimple></Statements></Batch></BatchSequence>
        </ShowPlanXML>"#;
        use zql_core::i18n::{Locale, contains_cjk, with_locale};

        for &loc in Locale::ALL {
            with_locale(loc, || {
                let insights = analyze_explain_rows(&[vec![CellValue::String(xml_plan.into())]]);
                assert_eq!(insights.len(), 3);
                assert!(insights.iter().all(|i| i.severity == "warning"));
                assert!(
                    insights
                        .iter()
                        .any(|i| i.title == SqlMsg::ExplainFullScanTitle.get(loc))
                );
                assert!(
                    insights
                        .iter()
                        .any(|i| i.title == SqlMsg::ExplainTempSortTitle.get(loc))
                );
                assert!(
                    insights
                        .iter()
                        .any(|i| i.title == SqlMsg::ExplainMissingIndexTitle.get(loc))
                );
                if loc == Locale::En {
                    for i in &insights {
                        assert!(!contains_cjk(&i.title));
                        assert!(!contains_cjk(&i.detail));
                    }
                }
            });
        }

        let seek_xml = r#"<ShowPlanXML><RelOp PhysicalOp="Clustered Index Seek"/></ShowPlanXML>"#;
        for &loc in Locale::ALL {
            with_locale(loc, || {
                let seek_insights =
                    analyze_explain_rows(&[vec![CellValue::String(seek_xml.into())]]);
                assert_eq!(seek_insights.len(), 1);
                assert_eq!(seek_insights[0].severity, "info");
                assert_eq!(seek_insights[0].title, SqlMsg::ExplainGeneratedTitle.get(loc));
                if loc == Locale::En {
                    assert!(!contains_cjk(&seek_insights[0].title));
                    assert!(!contains_cjk(&seek_insights[0].detail));
                }
            });
        }
    }

    #[test]
    fn editable_projection_accepts_qualified_table_and_alias_wildcards() {
        let registry = DialectRegistry::new();
        let mysql = registry.dialect_for(DbType::MySql, "");
        let aliased = editable_projection("SELECT t.* FROM orders t WHERE t.id > 0", mysql.as_ref())
            .expect("alias wildcard should be editable");
        assert_eq!(aliased.table, "orders");
        assert!(aliased.names.is_none());

        let schema_qual = editable_projection(
            "SELECT app.orders.* FROM app.orders",
            mysql.as_ref(),
        )
        .expect("schema.table wildcard should be editable");
        assert_eq!(schema_qual.schema.as_deref(), Some("app"));
        assert_eq!(schema_qual.table, "orders");
        assert!(schema_qual.names.is_none());

        let foreign_prefix = editable_projection(
            "SELECT other.* FROM orders t",
            mysql.as_ref(),
        );
        assert!(foreign_prefix.is_none());
    }

    #[test]
    fn apply_auto_row_limit_pushes_down_unbounded_selects_safely() {
        let registry = DialectRegistry::new();
        let mysql = registry.dialect_for(DbType::MySql, "");
        let mssql = registry.dialect_for(DbType::SqlServer, "");
        let oracle = registry.dialect_for(DbType::Oracle, "");

        assert_eq!(
            apply_auto_row_limit("SELECT * FROM bill_record;", mysql.as_ref(), 500).as_deref(),
            Some("SELECT * FROM bill_record\nLIMIT 501")
        );
        // Trailing line comment must not swallow the appended LIMIT
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM bill_record -- trailing", mysql.as_ref(), 500)
                .as_deref(),
            Some("SELECT * FROM bill_record -- trailing\nLIMIT 501")
        );
        // JOIN with duplicate column names works without derived-table wrapping
        assert_eq!(
            apply_auto_row_limit("SELECT a.id, b.id FROM a JOIN b ON a.id = b.id", mysql.as_ref(), 500)
                .as_deref(),
            Some("SELECT a.id, b.id FROM a JOIN b ON a.id = b.id\nLIMIT 501")
        );
        // Existing LIMIT / FOR UPDATE / SHOW are left untouched
        assert!(apply_auto_row_limit("SELECT * FROM bill_record LIMIT 10", mysql.as_ref(), 500).is_none());
        assert!(apply_auto_row_limit("SELECT * FROM bill_record FOR UPDATE", mysql.as_ref(), 500).is_none());
        assert!(apply_auto_row_limit("SHOW TABLES", mysql.as_ref(), 500).is_none());
        // SQL Server appends OFFSET/FETCH with or without ORDER BY
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM t ORDER BY id", mssql.as_ref(), 500).as_deref(),
            Some("SELECT * FROM t ORDER BY id\nOFFSET 0 ROWS FETCH NEXT 501 ROWS ONLY")
        );
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM t", mssql.as_ref(), 500).as_deref(),
            Some("SELECT * FROM t\nORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT 501 ROWS ONLY")
        );
        // Existing TOP in MSSQL is left untouched
        assert!(apply_auto_row_limit("SELECT TOP 20 * FROM t", mssql.as_ref(), 500).is_none());
        // Oracle keeps helper-based pagination / driver maxRows without rewriting
        assert!(apply_auto_row_limit("SELECT * FROM t", oracle.as_ref(), 500).is_none());
    }

    #[test]
    fn parses_query_column_sources_for_aliases_joins_and_marks_aggregates_computed() {
        let registry = DialectRegistry::new();
        let mysql = registry.dialect_for(DbType::MySql, "");
        let parsed = parse_query_column_sources(
            "SELECT u.customer_name AS 客户名, o.pay_amount, COUNT(*) AS id \
             FROM customer_profile u JOIN bill_record o ON o.customer_id = u.id",
            mysql.as_ref(),
        )
        .expect("should parse join projection");

        assert_eq!(parsed.tables.len(), 2);
        assert_eq!(
            parsed.resolve_qualifier("u"),
            Some((None, "customer_profile"))
        );
        assert_eq!(parsed.resolve_qualifier("o"), Some((None, "bill_record")));
        let hints = parsed.column_hints.as_ref().expect("explicit hints");
        assert!(matches!(&hints[0], QueryColHint::Qualified(q, c) if q == "u" && c == "customer_name"));
        assert!(matches!(&hints[1], QueryColHint::Qualified(q, c) if q == "o" && c == "pay_amount"));
        assert!(matches!(&hints[2], QueryColHint::Computed));

        let dec_col = zql_core::ColumnInfo {
            name: "pay_amount".into(),
            type_name: "DECIMAL".into(),
            column_size: Some(12),
            decimal_digits: Some(2),
            nullable: true,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: Some("实付金额".into()),
            extra: None,
        };
        assert_eq!(format_column_info_full_type(&dec_col), "DECIMAL(12,2)");
    }
}
