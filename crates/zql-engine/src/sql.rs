pub use crate::execution_policy::validate_managed_parsed;

use crate::drivers::{DbSession, uses_postgres_wire_protocol};
use crate::i18n::sql::{
    SqlMsg, format_explain_unsupported, format_manual_tx_statement_rejected,
    format_script_too_many_statements,
};
use crate::metadata::MetadataCacheService;
use crate::pool::PoolRegistry;
use crate::ssh::SshTunnelGuard;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::codec::{RowLocatorCodec, RowLocatorPayload};
use zql_core::{
    CellValue, CompilationError, DbType, ErrorCode, ExecutionGuard, MultiSqlResult,
    ScriptEofAction, ScriptTransactionMode, SqlResult, StatementKind, TableQuery, ZqlError,
    ZqlResult,
};
use zql_dialects::{
    ClassifiedStatement, DetailedStatementKind, DialectRegistry, ParsedSqlBatch, SqlAstStatement,
    SqlClassifier, SqlParameters, SqlResultPushdown, SqlSplitter, parse_dialect_ast,
};
use zql_store::{NewAuditEvent, Store};

pub const DEFAULT_SQL_MAX_ROWS: usize = 500;
pub const HARD_SQL_MAX_ROWS: usize = 10_000;
pub const DEFAULT_SQL_TIMEOUT_SECS: u64 = 60;
pub const MAX_SCRIPT_STATEMENTS: usize = 500;
pub const MANUAL_TX_IDLE_TIMEOUT_SECS: i64 = 300; // 5 minutes
pub const MANUAL_TX_REAP_INTERVAL_SECS: u64 = 60; // background periodic reaper interval
const MANUAL_TX_ROLLBACK_TIMEOUT_SECS: u64 = 10;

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

/// Merge a pre-parsed batch using P1-1 strict ranking: `Dml` ranks BELOW `Other`,
/// `RoutineCall`, `TransactionControl`, and `Ddl` so a SQL Server `;` batch like
/// `COMMIT; INSERT ...`, `EXEC sp; INSERT ...`, or `KILL 55; INSERT ...` can NEVER
/// be downgraded to `Dml` and smuggled past manual transaction or policy gates.
fn classify_parsed_batch(batch: &ParsedSqlBatch) -> ClassifiedStatement {
    fn kind_rank(k: StatementKind) -> u8 {
        match k {
            StatementKind::Query => 0,
            StatementKind::Unknown => 1,
            StatementKind::Mutation => 2,
            StatementKind::Ddl => 3,
        }
    }

    fn detailed_rank(k: DetailedStatementKind) -> u8 {
        match k {
            DetailedStatementKind::Query => 0,
            DetailedStatementKind::Dml => 1,
            DetailedStatementKind::Other => 2,
            DetailedStatementKind::RoutineCall => 3,
            DetailedStatementKind::TransactionControl => 4,
            DetailedStatementKind::Ddl => 5,
        }
    }

    let count = batch.statements.len();
    if count <= 1 {
        let mut merged = batch.merged.clone();
        if count == 0 {
            merged.readonly_safe = false;
        }
        return merged;
    }

    let mut worst_detailed = DetailedStatementKind::Query;
    let mut worst_kind = batch.merged.kind;
    let mut routine_header = batch.merged.routine_header.clone();

    for stmt in &batch.statements {
        let c = &stmt.classified;
        if detailed_rank(c.detailed_kind) > detailed_rank(worst_detailed) {
            worst_detailed = c.detailed_kind;
        }
        if kind_rank(c.kind) > kind_rank(worst_kind) {
            worst_kind = c.kind;
        }
        if routine_header.is_none() && c.routine_header.is_some() {
            routine_header = c.routine_header.clone();
        }
    }

    ClassifiedStatement {
        detailed_kind: worst_detailed,
        kind: worst_kind,
        readonly_safe: false,
        is_unscoped_mutation: !batch.unscoped_mutations.is_empty()
            || batch.merged.is_unscoped_mutation,
        routine_header,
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
    let merged = classify_parsed_batch(&batch);
    (merged, batch.unscoped_mutations, count)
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

fn remove_tx_owner_if_matches(
    tx_owners: &StdMutex<HashMap<(String, i64), TxOwnerEntry>>,
    owner_key: &(String, i64),
    tx_id: &str,
) {
    if let Ok(mut owners) = tx_owners.lock()
        && matches!(
            owners.get(owner_key),
            Some(TxOwnerEntry::Active(info)) if info.id == tx_id
        )
    {
        owners.remove(owner_key);
    }
}

async fn reap_idle_transactions_inner(
    transactions: &RwLock<HashMap<String, Arc<Mutex<ActiveTransaction>>>>,
    tx_owners: &StdMutex<HashMap<(String, i64), TxOwnerEntry>>,
    store: &Store,
) {
    let now = Utc::now();
    let candidates: Vec<(String, Arc<Mutex<ActiveTransaction>>)> = {
        let guard = transactions.read().await;
        let mut out = Vec::new();
        for (id, tx_arc) in guard.iter() {
            if let Ok(tx) = tx_arc.try_lock()
                && !tx.finishing
                && (now - tx.last_used_at).num_seconds() >= MANUAL_TX_IDLE_TIMEOUT_SECS
            {
                out.push((id.clone(), Arc::clone(tx_arc)));
            }
        }
        out
    };

    for (id, candidate_arc) in candidates {
        // Re-verify `last_used_at` and `finishing` under write lock + tx mutex to eliminate TOCTOU (P1-10 / R-05)
        let expired_tx = {
            let mut guard = transactions.write().await;
            let Some(cur_arc) = guard.get(&id) else {
                continue;
            };
            if !Arc::ptr_eq(cur_arc, &candidate_arc) {
                continue;
            }
            let Ok(mut tx) = candidate_arc.try_lock() else {
                // Transaction became active concurrently; skip reaping
                continue;
            };
            if tx.finishing
                || (Utc::now() - tx.last_used_at).num_seconds() < MANUAL_TX_IDLE_TIMEOUT_SECS
            {
                continue;
            }
            tx.finishing = true;
            let actor = tx.actor.clone();
            let connection_id = tx.connection_id;
            let session = Arc::clone(&tx.session);
            let owner_key = (actor.clone(), connection_id);
            guard.remove(&id);
            remove_tx_owner_if_matches(tx_owners, &owner_key, &id);
            drop(tx);
            Some((actor, connection_id, session, candidate_arc))
        };

        if let Some((actor, connection_id, session, tx_arc)) = expired_tx {
            if !session.is_broken() {
                let _ = tokio::time::timeout(
                    Duration::from_secs(MANUAL_TX_ROLLBACK_TIMEOUT_SECS),
                    session.rollback_transaction(),
                )
                .await;
            }
            drop(session);
            drop(tx_arc);
            let _ = store.append_audit_log(&NewAuditEvent {
                actor,
                action: "SQL_TRANSACTION_TIMEOUT".into(),
                connection_id: Some(connection_id),
                target: Some(format!("connection:{connection_id}")),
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
    pub async fn execute(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
    ) -> ZqlResult<SqlResult> {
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
        self.execute_multi_inner(req, readonly_only, false, None)
            .await
    }

    /// 桌面端单条执行入口：按需延后 `row_locators` 预编码，避免为未编辑的大结果集分配和签名数千个定位令牌。
    pub async fn execute_multi_lazy(
        &self,
        req: &SqlExecuteRequest,
        readonly_only: bool,
    ) -> ZqlResult<MultiSqlResult> {
        self.execute_multi_inner(req, readonly_only, true, None)
            .await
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let sql_trimmed = req.sql.trim().trim_end_matches(';');
        if sql_trimmed.is_empty() {
            return Err(ZqlError::bad_request(SqlMsg::SqlStatementEmpty.text()));
        }

        let batch = pre_parsed
            .unwrap_or_else(|| SqlClassifier::parse_batch(sql_trimmed, profile.db_type, None));
        let classified = classify_parsed_batch(&batch);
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
            let bound =
                SqlParameters::bind_for_dialect(sql_trimmed, param_map, numbered, profile.db_type)?;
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
        let mut pooled = self.pools.borrow_cancellable(profile.id, &cancel).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled
            .select_namespace_cancellable(req.schema_name.as_deref(), &cancel)
            .await?;
        pooled.session().clear_session_warnings().await;

        let res = if classified.detailed_kind == DetailedStatementKind::Query {
            let query_sql =
                apply_auto_row_limit_with_ast(&exec_sql, query_ast, dialect.as_ref(), max_rows)
                    .unwrap_or_else(|| exec_sql.clone());
            pooled
                .session()
                .execute_multi_query(&query_sql, &bind_vals, max_rows, timeout_secs, cancel)
                .await
        } else if classified.detailed_kind == DetailedStatementKind::RoutineCall {
            // R-09: Route CALL / EXEC through `execute_multi_query` (without auto row-limit rewrite)
            // so stored procedure result sets are preserved instead of discarded by `execute_update`.
            let call_res = pooled
                .session()
                .execute_multi_query(&exec_sql, &bind_vals, max_rows, timeout_secs, cancel)
                .await;
            match call_res {
                Ok(mut raw) => {
                    for w in pooled.session().drain_session_warnings().await {
                        if !w.trim().is_empty() && !raw.warnings.contains(&w) {
                            raw.warnings.push(w);
                        }
                    }
                    Ok(raw)
                }
                Err(e) => Err(e),
            }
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
                        rows: zql_core::CellRows::new(),
                        affected_rows: affected,
                        has_more: false,
                        warnings,
                        extra_result_sets: vec![],
                        binary_cells: None,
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
                let action = if readonly_only {
                    "SQL_QUERY"
                } else {
                    "SQL_EXECUTE"
                };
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
                    && let Some(err_sql) = dialect.compilation_errors_sql()
                {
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
                            raw.binary_cells.as_deref(),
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
                if classified.detailed_kind == DetailedStatementKind::Query
                    && !raw.columns.is_empty()
                {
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
                    binary_cells: raw.binary_cells,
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
    pub async fn execute_script_lazy(
        &self,
        req: &SqlScriptRequest,
    ) -> ZqlResult<SqlScriptResponse> {
        self.execute_script_inner(req, true).await
    }

    async fn execute_script_inner(
        &self,
        req: &SqlScriptRequest,
        lazy_locators: bool,
    ) -> ZqlResult<SqlScriptResponse> {
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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

        let (session, _tunnel) = self
            .pools
            .open_dedicated_cancellable(profile.id, &cancel)
            .await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        if let Some(ns) = req.schema_name.as_deref().filter(|s| !s.is_empty()) {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        crate::i18n::drivers::DriverMsg::SqlCancelled.text(),
                    ));
                }
                res = session.activate_namespace(ns) => res?,
            }
        }

        let use_tx = req.transaction_mode == ScriptTransactionMode::Script;
        if use_tx {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Err(ZqlError::new(
                        409,
                        ErrorCode::SqlCancelled,
                        crate::i18n::drivers::DriverMsg::SqlCancelled.text(),
                    ));
                }
                res = session.begin_transaction() => res?,
            }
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
            } else if c.detailed_kind == DetailedStatementKind::RoutineCall {
                // R-09: Preserve result sets from CALL / EXEC statements inside scripts
                session
                    .execute_multi_query(&span.sql, &[], max_rows, timeout_secs, cancel.clone())
                    .await
            } else {
                session
                    .execute_update(&span.sql, &[], timeout_secs, cancel.clone())
                    .await
                    .map(|affected| crate::drivers::RawQueryResult {
                        columns: vec![],
                        rows: zql_core::CellRows::new(),
                        affected_rows: affected,
                        has_more: false,
                        warnings: vec![],
                        extra_result_sets: vec![],
                        binary_cells: None,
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
                            binary_cells: raw.binary_cells,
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
                // P2-5: Check `is_broken()`, guard rollback with timeout, and never swallow
                // partial `results` if rollback fails after a statement already failed.
                if session.is_broken() {
                    Some("ROLLED_BACK".into())
                } else {
                    let rb = tokio::time::timeout(
                        Duration::from_secs(MANUAL_TX_ROLLBACK_TIMEOUT_SECS),
                        session.rollback_transaction(),
                    )
                    .await;
                    match rb {
                        Ok(Ok(())) => Some("ROLLED_BACK".into()),
                        Ok(Err(rb_err)) => {
                            tracing::warn!(
                                connection_id = profile.id,
                                error = %rb_err.message,
                                "script transaction rollback failed; dropping dedicated session"
                            );
                            if !failed {
                                return Err(rb_err);
                            }
                            Some("ROLLBACK_FAILED".into())
                        }
                        Err(_) => {
                            tracing::warn!(
                                connection_id = profile.id,
                                "script transaction rollback timed out; dropping dedicated session"
                            );
                            if !failed {
                                return Err(ZqlError::new(
                                    408,
                                    ErrorCode::SqlTimeout,
                                    crate::i18n::drivers::format_sql_timeout(
                                        MANUAL_TX_ROLLBACK_TIMEOUT_SECS,
                                    ),
                                ));
                            }
                            Some("ROLLBACK_FAILED".into())
                        }
                    }
                }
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
                            res.binary_cells.as_deref(),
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
            status: if failed {
                "FAILED".into()
            } else {
                "SUCCESS".into()
            },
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
            let b = SqlParameters::bind_for_dialect(base_sql, pmap, numbered, profile.db_type)?;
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
            bind_vals.push(CellValue::from(s));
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

        let mut pooled = self.pools.borrow_cancellable(profile.id, &cancel).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled
            .select_namespace_cancellable(req.schema_name.as_deref(), &cancel)
            .await?;
        let raw_res = pooled
            .session()
            .execute_query(
                &paged_sql,
                &bind_vals,
                page_size + 1,
                DEFAULT_SQL_TIMEOUT_SECS,
                cancel,
            )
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
            raw.remove_column(pos);
        }

        let has_more = raw.rows.len() > page_size;
        raw.truncate_rows(page_size);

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
                    raw.binary_cells.as_deref(),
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
            binary_cells: raw.binary_cells,
        })
    }

    /// Run dialect-specific `EXPLAIN` and synthesize static `ExplainInsight` warnings.
    pub async fn explain(&self, req: &SqlExecuteRequest) -> ZqlResult<ExplainResponse> {
        let conn_ver = self.store.connections_version();
        let profile = self.store.get_connection(req.connection_id)?;
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
            let bound =
                SqlParameters::bind_for_dialect(sql_trimmed, param_map, numbered, profile.db_type)?;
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
            dialect
                .explain_sql(&bound_source_sql)
                .ok_or_else(|| ZqlError::bad_request(format_explain_unsupported(profile.db_type)))?
        };

        let exec_id = req
            .execution_id
            .clone()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let lease = self.executions.acquire(&exec_id)?;
        let cancel = lease.token.clone();

        let started = Instant::now();
        let mut pooled = self.pools.borrow_cancellable(profile.id, &cancel).await?;
        self.pools.ensure_current_since(&profile, conn_ver)?;
        let orig_ns = pooled
            .select_namespace_cancellable(req.schema_name.as_deref(), &cancel)
            .await?;

        let raw_res = if let Some((prepare_sql, fetch_sql)) = two_step_plan {
            // Two-step EXPLAIN (Oracle / OceanBase-Oracle):
            // 1. EXPLAIN PLAN SET STATEMENT_ID = '...' FOR <sql>
            // 2. SELECT PLAN_TABLE_OUTPUT FROM TABLE(DBMS_XPLAN.DISPLAY(...))
            // 3. Always clean up PLAN_TABLE rows for statement_id
            let prep_res = pooled
                .session()
                .execute_update(
                    &prepare_sql,
                    &bind_vals,
                    DEFAULT_SQL_TIMEOUT_SECS,
                    cancel.clone(),
                )
                .await;
            match prep_res {
                Ok(_) => {
                    let fetch_res = pooled
                        .session()
                        .execute_query(&fetch_sql, &[], 500, DEFAULT_SQL_TIMEOUT_SECS, cancel)
                        .await;
                    let fetch_desynced = matches!(
                        &fetch_res,
                        Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                    );
                    if fetch_desynced || pooled.is_broken() {
                        pooled.mark_broken();
                    } else if let Some(ref cleanup_sql) = cleanup_plan_sql {
                        let _ = pooled
                            .session()
                            .execute_update(cleanup_sql, &[], 10, CancellationToken::new())
                            .await;
                    }
                    fetch_res
                }
                Err(err) => {
                    if matches!(err.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                        || pooled.is_broken()
                    {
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
            if let Err(err) = tokio::time::timeout(
                Duration::from_secs(10),
                pooled.session().execute_session_batch(setup),
            )
            .await
            .map_err(|_| {
                ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    crate::i18n::drivers::format_sql_timeout(10),
                )
            })
            .and_then(|r| r)
            {
                pooled.mark_broken();
                Err(err)
            } else {
                let query_res = pooled
                    .session()
                    .execute_query(&exec_sql, &bind_vals, 500, DEFAULT_SQL_TIMEOUT_SECS, cancel)
                    .await;
                let query_desynced = matches!(
                    &query_res,
                    Err(e) if matches!(e.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                );
                // P2-3: Never issue unbounded teardown batch on an already broken/timed-out session;
                // wrap teardown in a short timeout and discard the session if teardown fails.
                if query_desynced || pooled.is_broken() {
                    pooled.mark_broken();
                } else {
                    match teardown_sql {
                        Some(teardown) => {
                            let td = tokio::time::timeout(
                                Duration::from_secs(5),
                                pooled.session().execute_session_batch(teardown),
                            )
                            .await;
                            if !matches!(td, Ok(Ok(()))) {
                                pooled.mark_broken();
                            }
                        }
                        None => {
                            pooled.mark_broken();
                        }
                    }
                }
                query_res
            }
        } else {
            let query_res = pooled
                .session()
                .execute_query(&exec_sql, &bind_vals, 500, DEFAULT_SQL_TIMEOUT_SECS, cancel)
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

        let insights = analyze_explain_rows(&raw.rows, profile.db_type);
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
                binary_cells: raw.binary_cells,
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

    /// Return all active manual transactions currently bound to `connection_id` across all actors (R-11).
    pub async fn active_transactions_for_connection(
        &self,
        connection_id: i64,
    ) -> Vec<SqlTransactionInfo> {
        self.reap_idle_transactions().await;
        let Ok(guard) = self.tx_owners.lock() else {
            return Vec::new();
        };
        guard
            .iter()
            .filter_map(|((_, cid), entry)| {
                if *cid != connection_id {
                    return None;
                }
                match entry {
                    TxOwnerEntry::Active(info) => Some(info.clone()),
                    TxOwnerEntry::Starting => None,
                }
            })
            .collect()
    }

    /// Check whether `connection_id` has any active or starting manual transaction (R-11).
    pub async fn has_active_transaction_for_connection(&self, connection_id: i64) -> bool {
        self.reap_idle_transactions().await;
        let Ok(guard) = self.tx_owners.lock() else {
            return false;
        };
        guard.keys().any(|(_, cid)| *cid == connection_id)
    }

    /// Guard that rejects connection mutation/deletion/pool eviction while any manual transaction
    /// is open on `connection_id` (R-11).
    pub async fn ensure_no_active_transaction(&self, connection_id: i64) -> ZqlResult<()> {
        if self
            .has_active_transaction_for_connection(connection_id)
            .await
        {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionTransactionOpen,
                SqlMsg::ConnectionHasActiveManualTx.text(),
            ));
        }
        Ok(())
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
        self.execute_in_transaction_with_params(
            tx_id,
            sql,
            None,
            actor,
            unscoped_mutation_confirmed,
            execution_id,
            max_rows,
        )
        .await
    }

    /// Execute one or more queries/DML statements inside an active manual transaction with optional
    /// `:param` parameter bindings (compatible API for Wave 2B/3).
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_in_transaction_with_params(
        &self,
        tx_id: &str,
        sql: &str,
        params: Option<&HashMap<String, CellValue>>,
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
        if tx.session.is_broken() {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionOperationFailed,
                SqlMsg::ManualTxSessionBroken.text(),
            ));
        }
        tx.check_configuration(&self.store)?;
        let profile = tx.profile.clone();
        let spans = SqlSplitter::split(sql, profile.db_type, None);
        if spans.is_empty() {
            return Err(ZqlError::bad_request(SqlMsg::SqlStatementEmpty.text()));
        }

        // Reject DDL, transaction control, routine calls, and `Other` statements inside manual
        // transaction — validating EVERY sub-statement in SQL Server `;` batches (P1-1) in one pass.
        let mut parsed_tx_spans = Vec::with_capacity(spans.len());
        let mut unscoped = Vec::new();
        for span in &spans {
            let batch = SqlClassifier::parse_batch(&span.sql, profile.db_type, None);
            let merged = classify_parsed_batch(&batch);
            if !matches!(
                merged.detailed_kind,
                DetailedStatementKind::Query | DetailedStatementKind::Dml
            ) {
                return Err(ZqlError::new(
                    400,
                    ErrorCode::TransactionStatementUnsupported,
                    format_manual_tx_statement_rejected(merged.detailed_kind),
                ));
            }
            for sub in &batch.statements {
                if !matches!(
                    sub.classified.detailed_kind,
                    DetailedStatementKind::Query | DetailedStatementKind::Dml
                ) {
                    return Err(ZqlError::new(
                        400,
                        ErrorCode::TransactionStatementUnsupported,
                        format_manual_tx_statement_rejected(sub.classified.detailed_kind),
                    ));
                }
            }
            crate::execution_policy::validate_pooled_batch(&batch, profile.db_type)?;
            unscoped.extend(batch.unscoped_mutations.iter().cloned());
            parsed_tx_spans.push((batch, merged.detailed_kind));
        }
        ExecutionGuard::check_unscoped_mutations(&unscoped, unscoped_mutation_confirmed)?;

        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let mut prepared_spans = Vec::with_capacity(spans.len());
        for (span, (parsed_batch, detailed_kind)) in spans.iter().zip(parsed_tx_spans) {
            let (exec_sql, bind_vals, query_ast) = if let Some(param_map) = params {
                let bound = SqlParameters::bind_for_dialect(
                    &span.sql,
                    param_map,
                    numbered,
                    profile.db_type,
                )?;
                let bound_ast = if detailed_kind == DetailedStatementKind::Query {
                    parse_dialect_ast(&bound.sql, profile.db_type)
                        .and_then(|mut v| (v.len() == 1).then(|| v.pop()).flatten())
                } else {
                    None
                };
                (bound.sql, bound.values, bound_ast)
            } else {
                let single_ast = (parsed_batch.statements.len() == 1)
                    .then(|| {
                        parsed_batch
                            .statements
                            .into_iter()
                            .next()
                            .and_then(|s| s.ast)
                    })
                    .flatten();
                (span.sql.clone(), Vec::new(), single_ast)
            };
            prepared_spans.push((span, exec_sql, bind_vals, detailed_kind, query_ast));
        }

        let exec_key = execution_id.unwrap_or(tx_id).to_string();
        let lease = self.executions.acquire(&exec_key)?;
        let cancel = lease.token.clone();

        let max_rows = max_rows
            .unwrap_or(DEFAULT_SQL_MAX_ROWS)
            .clamp(1, HARD_SQL_MAX_ROWS);
        let started = Instant::now();
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let mut results = Vec::new();
        let mut failed = false;
        for (span, exec_sql, bind_vals, detailed_kind, query_ast) in prepared_spans {
            tx.check_configuration(&self.store)?;
            let sql_type_label = format!("{detailed_kind:?}");
            let s_start = Instant::now();
            let r = if detailed_kind == DetailedStatementKind::Query {
                let query_sql = apply_auto_row_limit_with_ast(
                    &exec_sql,
                    query_ast.as_ref(),
                    dialect.as_ref(),
                    max_rows,
                )
                .unwrap_or_else(|| exec_sql.clone());
                tx.session
                    .execute_query(
                        &query_sql,
                        &bind_vals,
                        max_rows,
                        DEFAULT_SQL_TIMEOUT_SECS,
                        cancel.clone(),
                    )
                    .await
            } else {
                tx.session
                    .execute_update(
                        &exec_sql,
                        &bind_vals,
                        DEFAULT_SQL_TIMEOUT_SECS,
                        cancel.clone(),
                    )
                    .await
                    .map(|aff| crate::drivers::RawQueryResult {
                        columns: vec![],
                        rows: zql_core::CellRows::new(),
                        affected_rows: aff,
                        has_more: false,
                        warnings: vec![],
                        extra_result_sets: vec![],
                        binary_cells: None,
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
                            pageable: detailed_kind == DetailedStatementKind::Query,
                            editable: false,
                            edit_schema: None,
                            edit_table: None,
                            warnings: raw.warnings,
                            compilation_errors: vec![],
                            binary_cells: raw.binary_cells,
                        }),
                        error: None,
                    });
                }
                Err(e) => {
                    failed = true;
                    let sanitized_err = sanitize_error_for_history(&e.message, params);
                    let _ = self.store.insert_sql_history(
                        profile.id,
                        &span.sql,
                        &sql_type_label,
                        "FAILED",
                        s_ms as i64,
                        Some(&sanitized_err),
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
            status: if failed {
                "FAILED".into()
            } else {
                "SUCCESS".into()
            },
            elapsed_ms: started.elapsed().as_millis() as u64,
            executed_count: results.len(),
            results,
            metadata_changed: false,
        })
    }

    /// Execute a server-side paged/filtered/sorted query inside an active manual transaction so
    /// uncommitted transaction writes remain visible during pagination/pushdown (Wave 2B/3, #13 P1-5).
    pub async fn query_page_in_transaction(
        &self,
        tx_id: &str,
        req: &SqlPageRequest,
        actor: &str,
    ) -> ZqlResult<SqlResult> {
        self.query_page_in_transaction_inner(tx_id, req, actor, false)
            .await
    }

    pub async fn query_page_in_transaction_lazy(
        &self,
        tx_id: &str,
        req: &SqlPageRequest,
        actor: &str,
    ) -> ZqlResult<SqlResult> {
        self.query_page_in_transaction_inner(tx_id, req, actor, true)
            .await
    }

    async fn query_page_in_transaction_inner(
        &self,
        tx_id: &str,
        req: &SqlPageRequest,
        actor: &str,
        lazy_locators: bool,
    ) -> ZqlResult<SqlResult> {
        if req.offset > 1_000_000 {
            return Err(ZqlError::bad_request(SqlMsg::PageOffsetExceeded.text()));
        }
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
        if tx.connection_id != req.connection_id {
            return Err(ZqlError::bad_request(
                SqlMsg::ManualTxConnectionMismatch.text(),
            ));
        }
        if tx.session.is_broken() {
            return Err(ZqlError::conflict(
                ErrorCode::ConnectionOperationFailed,
                SqlMsg::ManualTxSessionBroken.text(),
            ));
        }
        tx.check_configuration(&self.store)?;

        let profile = tx.profile.clone();
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
        let base_sql = req.sql.trim().trim_end_matches(';');
        let (classified, _, stmt_count) = classify_sql_batch(base_sql, profile.db_type);
        if stmt_count != 1 || !classified.readonly_safe {
            return Err(ZqlError::forbidden(
                ErrorCode::ReadonlyQueryRequired,
                SqlMsg::PageQueryReadonlySelectOnly.text(),
            ));
        }

        let numbered = uses_postgres_wire_protocol(profile.db_type, &profile.jdbc_url);
        let (effective_base, mut bind_vals) = if let Some(ref pmap) = req.params {
            let b = SqlParameters::bind_for_dialect(base_sql, pmap, numbered, profile.db_type)?;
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
            bind_vals.push(CellValue::from(s));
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

        let raw_res = tx
            .session
            .execute_query(
                &paged_sql,
                &bind_vals,
                page_size + 1,
                DEFAULT_SQL_TIMEOUT_SECS,
                cancel,
            )
            .await;
        drop(lease);

        let mut raw = raw_res?;
        tx.last_used_at = Utc::now();
        let tx_schema = tx.schema_name.clone();
        let info = tx.info();
        if let Ok(mut owners) = self.tx_owners.lock() {
            owners.insert(
                (tx.actor.clone(), tx.connection_id),
                TxOwnerEntry::Active(info),
            );
        }
        drop(tx);

        if let Some(helper) = dialect.pagination_helper_column()
            && let Some(pos) = raw
                .columns
                .iter()
                .position(|c| c.label.eq_ignore_ascii_case(helper))
        {
            raw.remove_column(pos);
        }

        let has_more = raw.rows.len() > page_size;
        raw.truncate_rows(page_size);

        if !raw.columns.is_empty() {
            self.enrich_result_columns_metadata(
                &profile,
                req.schema_name.as_deref().or(tx_schema.as_deref()),
                base_sql,
                None,
                &mut raw.columns,
            )
            .await;
        }

        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: "SQL_QUERY_PAGE".into(),
            connection_id: Some(profile.id),
            target: Some(format!("connection:{}", profile.id)),
            detail: Some(format!(
                "tx={tx_id}, offset={}, pageSize={page_size}",
                req.offset
            )),
            ..Default::default()
        });

        let row_count = raw.rows.len();
        Ok(SqlResult {
            columns: raw.columns,
            rows: raw.rows,
            row_locators: if lazy_locators {
                Vec::new()
            } else {
                vec![None; row_count]
            },
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: started.elapsed().as_millis() as u64,
            has_more,
            offset: req.offset,
            page_size,
            pageable: true,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: raw.warnings,
            compilation_errors: vec![],
            binary_cells: raw.binary_cells,
        })
    }

    pub async fn finish_transaction(
        &self,
        tx_id: &str,
        commit: bool,
        actor: &str,
    ) -> ZqlResult<SqlTransactionInfo> {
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
            ZqlError::conflict(ErrorCode::TransactionBusy, SqlMsg::ManualTxBusyRetry.text())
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
            match tokio::time::timeout(
                Duration::from_secs(MANUAL_TX_ROLLBACK_TIMEOUT_SECS),
                tx.session.rollback_transaction(),
            )
            .await
            {
                Ok(res) => res,
                Err(_) => Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    crate::i18n::drivers::format_sql_timeout(MANUAL_TX_ROLLBACK_TIMEOUT_SECS),
                )),
            }
        };

        if let Err(err) = finish_result {
            if commit {
                // Keep transaction open on commit failure so the user can still inspect or roll back.
                tx.finishing = false;
                return Err(err);
            }
            // P1-10: On rollback failure, STILL unregister `transactions` & `tx_owners` and drop
            // the broken dedicated session (DB rolls back on disconnect) to prevent 5-minute 409 lockout.
            let connection_id = tx.connection_id;
            let statement_count = tx.statement_count;
            let owner_key = (tx.actor.clone(), connection_id);
            drop(tx);
            self.transactions.write().await.remove(tx_id);
            remove_tx_owner_if_matches(&self.tx_owners, &owner_key, tx_id);
            drop(tx_arc);
            if statement_count > 0 {
                self.metadata.invalidate_connection(connection_id).await;
            }
            let _ = self.store.append_audit_log(&NewAuditEvent {
                actor: actor.into(),
                action: "SQL_TRANSACTION_ROLLBACK".into(),
                connection_id: Some(connection_id),
                target: Some(format!("connection:{connection_id}")),
                detail: Some(format!(
                    "tx={tx_id}, statements={statement_count}, forcedDiscard=true"
                )),
                ..Default::default()
            });
            return Err(err);
        }

        let info = tx.info();
        let connection_id = tx.connection_id;
        let statement_count = tx.statement_count;
        let owner_key = (tx.actor.clone(), connection_id);
        drop(tx);
        self.transactions.write().await.remove(tx_id);
        remove_tx_owner_if_matches(&self.tx_owners, &owner_key, tx_id);
        if statement_count > 0 {
            self.metadata.invalidate_connection(connection_id).await;
        }
        let _ = self.store.append_audit_log(&NewAuditEvent {
            actor: actor.into(),
            action: if commit {
                "SQL_TRANSACTION_COMMIT"
            } else {
                "SQL_TRANSACTION_ROLLBACK"
            }
            .into(),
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
        rows: &zql_core::CellRows,
        binary_cells: Option<&[u8]>,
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
            detail
                .columns
                .iter()
                .map(|c| Some(c.name.clone()))
                .collect()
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
            let Some(meta) = detail.columns.iter().find(|c| c.name == name).or_else(|| {
                detail
                    .columns
                    .iter()
                    .find(|c| c.name.eq_ignore_ascii_case(&name))
            }) else {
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
            if column
                .type_name
                .as_deref()
                .is_none_or(|t| t.trim().is_empty())
                && !meta.type_name.trim().is_empty()
            {
                column.type_name = Some(meta.type_name.clone());
            }
            if meta.primary_key {
                pk_indices.push((meta.name.clone(), pos));
            }
        }
        if pk_indices.len() != detail.primary_keys.len() {
            return disabled();
        }
        for column in columns.iter_mut() {
            column.editable = column
                .source_column
                .as_ref()
                .and_then(|name| detail.columns.iter().find(|c| &c.name == name))
                .is_some_and(|meta| {
                    !meta.primary_key
                        && !meta.auto_increment
                        && !crate::data_edit::is_non_editable_binary_type(&meta.type_name)
                });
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
        let col_count = columns.len();
        let pk_has_binary_col = pk_indices.iter().any(|(name, _)| {
            detail.columns.iter().any(|c| {
                c.name.eq_ignore_ascii_case(name)
                    && crate::data_edit::is_non_editable_binary_type(&c.type_name)
            })
        });
        let col_meta_by_pos: Vec<Option<&zql_core::ColumnInfo>> = columns
            .iter()
            .map(|c| {
                c.source_column
                    .as_deref()
                    .and_then(|name| detail.columns.iter().find(|m| m.name == name))
            })
            .collect();
        let has_binary_bitmap = binary_cells.is_some();
        let locators = rows
            .iter()
            .enumerate()
            .map(|(row_idx, r)| {
                let keys: Vec<(String, CellValue)> = pk_indices
                    .iter()
                    .map(|(k, i)| (k.clone(), r.get(*i).cloned().unwrap_or(CellValue::Null)))
                    .collect();
                if keys.iter().any(|(_, value)| value.is_null()) {
                    return None;
                }
                let key_is_binary: Vec<bool> = pk_indices
                    .iter()
                    .map(|(_, i)| {
                        zql_core::binary_cell_bit_get(binary_cells, col_count, row_idx, *i)
                    })
                    .collect();
                // Defensive fail-closed: only emit explicit `false` on SQLite BLOB columns when
                // the caller actually supplied a tracked `binary_cells` bitmap (`Some(...)`).
                // When `binary_cells` is `None`, leave flags empty so `resolve_typed_param`
                // refuses ambiguous hex-like SQLite BLOB values instead of mis-signing BLOB as TEXT.
                let emit_key_flags = has_binary_bitmap
                    && (key_is_binary.iter().any(|&b| b)
                        || (profile.db_type == DbType::Sqlite && pk_has_binary_col));
                let mut original_binary_cols = std::collections::BTreeMap::new();
                if has_binary_bitmap {
                    for (col_idx, meta_opt) in col_meta_by_pos.iter().enumerate() {
                        if pk_indices.iter().any(|(_, pk_i)| *pk_i == col_idx) {
                            continue;
                        }
                        let Some(meta) = meta_opt else {
                            continue;
                        };
                        if r.get(col_idx).is_none_or(CellValue::is_null) {
                            continue;
                        }
                        let is_bin = zql_core::binary_cell_bit_get(
                            binary_cells,
                            col_count,
                            row_idx,
                            col_idx,
                        );
                        if is_bin {
                            original_binary_cols.insert(meta.name.to_ascii_lowercase(), true);
                        } else if profile.db_type == DbType::Sqlite
                            && crate::data_edit::is_non_editable_binary_type(&meta.type_name)
                        {
                            original_binary_cols.insert(meta.name.to_ascii_lowercase(), false);
                        }
                    }
                }
                RowLocatorCodec::encode(
                    &RowLocatorPayload {
                        connection_id,
                        schema_name: eff_schema.map(Into::into),
                        table_name: canonical_table.clone(),
                        keys,
                        key_is_binary: if emit_key_flags {
                            key_is_binary
                        } else {
                            Vec::new()
                        },
                        original_binary_cols,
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
        let dialect = self
            .dialects
            .dialect_for(profile.db_type, &profile.jdbc_url);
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
                .or_else(|| {
                    detail
                        .columns
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(col_name))
                })?;
            Some((detail.as_ref(), col_meta))
        };

        let find_unqualified_unique =
            |col_name: &str| -> Option<(&zql_core::ObjectDetail, &zql_core::ColumnInfo)> {
                let mut matched = None;
                for (_, detail) in &loaded_details {
                    if let Some(c) =
                        detail
                            .columns
                            .iter()
                            .find(|c| c.name == col_name)
                            .or_else(|| {
                                detail
                                    .columns
                                    .iter()
                                    .find(|c| c.name.eq_ignore_ascii_case(col_name))
                            })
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
    if matches!(up.as_str(), "DECIMAL" | "NUMERIC" | "DEC" | "NUMBER")
        && let Some(prec) = meta.column_size.filter(|&n| n > 0 && n <= 128)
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
        let idx = *self.alias_to_table.get(&qualifier.to_ascii_lowercase())?;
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
    let cleaned = strip_trailing_semicolons_for_append(sql, dialect.db_type());
    let trimmed = cleaned.trim();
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
            Some(format!(
                "{trimmed}\nOFFSET 0 ROWS FETCH NEXT {fetch} ROWS ONLY"
            ))
        } else {
            // P2-4: Align with Wave 1 `SqlServerDialect`: SQL Server rejects `ORDER BY (SELECT NULL)`
            // on `SELECT DISTINCT` (Error 145) and `UNION`/`INTERSECT`/`EXCEPT` (Error 104).
            // Skip auto-rewrite and fall back to streaming row cap so queries never fail.
            let is_distinct = matches!(
                query.body.as_ref(),
                SetExpr::Select(sel) if sel.distinct.is_some()
            );
            let is_set_op_or_nested = matches!(
                query.body.as_ref(),
                SetExpr::SetOperation { .. } | SetExpr::Query(_)
            );
            if is_distinct || is_set_op_or_nested {
                None
            } else {
                Some(format!(
                    "{trimmed}\nORDER BY (SELECT NULL) OFFSET 0 ROWS FETCH NEXT {fetch} ROWS ONLY"
                ))
            }
        }
    } else {
        Some(format!("{trimmed}\nLIMIT {fetch}"))
    }
}

/// Remove trailing top-level `;` terminators even when followed by `--`, `#`, or `/* ... */`
/// comments so appending `\nLIMIT ...` / `\nOFFSET ... FETCH ...` always produces valid SQL.
fn strip_trailing_semicolons_for_append(sql: &str, db_type: DbType) -> String {
    let trimmed = sql.trim();
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let is_mysql_family = db_type.is_mysql_compatible();
    let escape_backslash = is_mysql_family || db_type == DbType::ClickHouse;
    let nested_comments = matches!(
        db_type,
        DbType::PostgreSql | DbType::SqlServer | DbType::ClickHouse
    );
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut trailing_semis: Vec<usize> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // `--` line comment (MySQL requires whitespace/control/EOF after `--`)
        if b == b'-'
            && i + 1 < len
            && bytes[i + 1] == b'-'
            && (!is_mysql_family
                || i + 2 >= len
                || bytes[i + 2].is_ascii_whitespace()
                || bytes[i + 2].is_ascii_control())
        {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // MySQL `#` line comment
        if is_mysql_family && b == b'#' {
            i += 1;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment `/* ... */` (nested for PG/MSSQL/ClickHouse)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            // Do not skip MySQL executable conditional comments `/*!...*/` / `/*M!...*/`
            let is_cond = is_mysql_family
                && ((i + 2 < len && bytes[i + 2] == b'!')
                    || (i + 3 < len && bytes[i + 2] == b'M' && bytes[i + 3] == b'!'));
            if is_cond {
                trailing_semis.clear();
                i += 2;
                continue;
            }
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if nested_comments && bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    i += 2;
                    depth += 1;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    i += 2;
                    depth -= 1;
                } else {
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }

        if b == b';' && paren_depth == 0 {
            trailing_semis.push(i);
            i += 1;
            continue;
        }
        trailing_semis.clear();

        // PostgreSQL `E'...'` / `e'...'` escape string
        if db_type == DbType::PostgreSql
            && matches!(b, b'E' | b'e')
            && i + 1 < len
            && bytes[i + 1] == b'\''
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            i += 2;
            while i < len {
                if bytes[i] == b'\\' {
                    i += 1;
                    if let Some(next) = trimmed[i..].chars().next() {
                        i += next.len_utf8();
                    }
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            i += 1;
            while i < len {
                if escape_backslash && bytes[i] == b'\\' {
                    i += 1;
                    if let Some(next) = trimmed[i..].chars().next() {
                        i += next.len_utf8();
                    }
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        // Quoted identifiers (`"`, `` ` ``, or SQL Server `[...]`)
        if b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while i < len {
                if bytes[i] == q {
                    if i + 1 < len && bytes[i + 1] == q {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        if db_type == DbType::SqlServer && b == b'[' {
            i += 1;
            while i < len {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        // PostgreSQL dollar-quoted string `$tag$...$tag$`
        if db_type == DbType::PostgreSql && b == b'$' {
            let mut j = i + 1;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j < len && bytes[j] == b'$' {
                let tag = &trimmed[i..=j];
                i = j + 1;
                if let Some(rel) = trimmed[i..].find(tag) {
                    i += rel + tag.len();
                } else {
                    i = len;
                }
                continue;
            }
        }
        if b == b'(' {
            paren_depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
    }

    if trailing_semis.is_empty() {
        return trimmed.to_string();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut cursor = 0usize;
    for pos in trailing_semis {
        out.push_str(&trimmed[cursor..pos]);
        cursor = pos + 1;
    }
    out.push_str(&trimmed[cursor..]);
    out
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
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };
    let [from] = select.from.as_slice() else {
        return None;
    };
    if !from.joins.is_empty()
        || query.with.is_some()
        || select.distinct.is_some()
        || select.into.is_some()
        || select.having.is_some()
        || !matches!(&select.group_by, GroupByExpr::Expressions(exprs, mods) if exprs.is_empty() && mods.is_empty())
    {
        return None;
    }
    let TableFactor::Table {
        name,
        alias,
        args: None,
        version: None,
        ..
    } = &from.relation
    else {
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
    let qualifier = alias
        .as_ref()
        .map(|a| fold(&a.name))
        .unwrap_or_else(|| table.clone());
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
                    SelectItem::UnnamedExpr(Expr::CompoundIdentifier(parts)) => {
                        match parts.as_slice() {
                            [prefix, id] if fold(prefix).eq_ignore_ascii_case(&qualifier) => {
                                Some(fold(id))
                            }
                            _ => return None,
                        }
                    }
                    SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(_, _) => return None,
                    _ => None,
                });
            }
            Some(names)
        }
    };
    Some(EditableProjection {
        schema,
        table,
        names,
    })
}

async fn fetch_compilation_errors(
    session: &Arc<dyn DbSession>,
    sql: &str,
    schema: Option<&str>,
    name: &str,
    obj_type: &str,
) -> Vec<CompilationError> {
    let params = [
        schema.map(CellValue::from).unwrap_or(CellValue::Null),
        CellValue::from(name),
        CellValue::from(obj_type),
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
            Some(CompilationError {
                line,
                position,
                text,
            })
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

fn analyze_explain_rows<R: zql_core::CellRowSource + ?Sized>(
    rows: &R,
    db_type: DbType,
) -> Vec<ExplainInsight> {
    let joined: String = (0..rows.row_len())
        .flat_map(|i| rows.row_at(i).unwrap_or(&[]).iter())
        .map(|v| v.as_display_string())
        .collect::<Vec<_>>()
        .join("\n");
    let upper = joined.to_ascii_uppercase();
    let mut insights = Vec::new();

    // R-04: Dialect-aware full-table-scan detection so healthy PostgreSQL `Index Scan` /
    // `Bitmap Index Scan` / `Index Only Scan` are never misreported as full table scans.
    let has_full_scan = match db_type {
        DbType::PostgreSql => upper.contains("SEQ SCAN"),
        DbType::Sqlite => {
            upper.contains("SCAN TABLE")
                || (0..rows.row_len()).any(|i| {
                    rows.row_at(i).unwrap_or(&[]).iter().any(|c| {
                        let cell = c.as_display_string().to_ascii_uppercase();
                        cell.contains("SCAN ")
                            && !cell.contains("SEARCH ")
                            && !cell.contains("USING INDEX")
                            && !cell.contains("USING COVERING INDEX")
                            && !cell.contains("SUBQUERY")
                    })
                })
        }
        DbType::SqlServer => {
            upper.contains("PHYSICALOP=\"TABLE SCAN\"")
                || upper.contains("PHYSICALOP=\"CLUSTERED INDEX SCAN\"")
        }
        db if db.is_oracle_family() => {
            upper.contains("TABLE ACCESS FULL")
                || upper.contains("TABLE FULL SCAN")
                || upper.contains("CSCN2")
        }
        db if db.is_mysql_compatible() => {
            upper.contains("TABLE SCAN")
                || upper.contains("\"ACCESS_TYPE\": \"ALL\"")
                || (0..rows.row_len()).any(|i| {
                    // Standard MySQL tabular EXPLAIN places access type in column index 4 (`type = ALL`)
                    rows.row_at(i)
                        .and_then(|r| r.get(4))
                        .is_some_and(|c| c.as_display_string().trim().eq_ignore_ascii_case("ALL"))
                })
        }
        _ => {
            upper.contains("SEQ SCAN")
                || upper.contains("TABLE ACCESS FULL")
                || upper.contains("SCAN TABLE")
                || upper.contains("TABLE SCAN")
        }
    };

    if has_full_scan {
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
    if insights.is_empty() && !rows.is_empty_rows() {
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
                let insights = analyze_explain_rows(
                    &[vec![CellValue::String(xml_plan.into())]],
                    DbType::SqlServer,
                );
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
                let seek_insights = analyze_explain_rows(
                    &[vec![CellValue::String(seek_xml.into())]],
                    DbType::SqlServer,
                );
                assert_eq!(seek_insights.len(), 1);
                assert_eq!(seek_insights[0].severity, "info");
                assert_eq!(
                    seek_insights[0].title,
                    SqlMsg::ExplainGeneratedTitle.get(loc)
                );
                if loc == Locale::En {
                    assert!(!contains_cjk(&seek_insights[0].title));
                    assert!(!contains_cjk(&seek_insights[0].detail));
                }
            });
        }
    }

    #[test]
    fn analyze_explain_rows_distinguishes_postgres_index_scans_from_seq_scans() {
        // R-04: Healthy PostgreSQL Index Scan / Bitmap Index Scan must NOT trigger full table scan warning
        for plan in [
            "Index Scan using idx_orders_user on orders  (cost=0.42..8.44 rows=1 width=64)",
            "Bitmap Index Scan on idx_orders_status  (cost=0.00..4.50 rows=20 width=0)",
            "Index Only Scan using orders_pkey on orders  (cost=0.15..4.17 rows=1 width=8)",
        ] {
            let insights =
                analyze_explain_rows(&[vec![CellValue::String(plan.into())]], DbType::PostgreSql);
            assert_eq!(insights.len(), 1, "plan={plan}, insights={insights:?}");
            assert_eq!(insights[0].severity, "info", "plan={plan}");
        }

        // PostgreSQL Seq Scan MUST trigger full scan warning
        let seq = analyze_explain_rows(
            &[vec![CellValue::String(
                "Seq Scan on orders  (cost=0.00..450.00 rows=20000 width=64)".into(),
            )]],
            DbType::PostgreSql,
        );
        assert!(seq.iter().any(|i| i.severity == "warning"));

        // MySQL tabular EXPLAIN with type=ALL triggers full scan warning; type=ref does not
        let mysql_all = analyze_explain_rows(
            &[vec![
                CellValue::Int(1),
                CellValue::String("SIMPLE".into()),
                CellValue::String("orders".into()),
                CellValue::Null,
                CellValue::String("ALL".into()),
            ]],
            DbType::MySql,
        );
        assert!(mysql_all.iter().any(|i| i.severity == "warning"));
        let mysql_ref = analyze_explain_rows(
            &[vec![
                CellValue::Int(1),
                CellValue::String("SIMPLE".into()),
                CellValue::String("orders".into()),
                CellValue::Null,
                CellValue::String("ref".into()),
            ]],
            DbType::MySql,
        );
        assert!(mysql_ref.iter().all(|i| i.severity == "info"));
    }

    #[test]
    fn classify_sql_batch_prevents_sqlserver_dml_from_masking_tx_control_routine_or_other() {
        // P1-1: None of these SQL Server `;` batches may ever downgrade to `Dml`
        for (batch, expected) in [
            (
                "COMMIT; INSERT INTO t VALUES (1)",
                DetailedStatementKind::TransactionControl,
            ),
            (
                "ROLLBACK; INSERT INTO t VALUES (1)",
                DetailedStatementKind::TransactionControl,
            ),
            (
                "EXEC sp_evil; INSERT INTO t VALUES (1)",
                DetailedStatementKind::RoutineCall,
            ),
            (
                "KILL 55; INSERT INTO t VALUES (1)",
                DetailedStatementKind::Other,
            ),
            (
                "DBCC CHECKDB; INSERT INTO t VALUES (1)",
                DetailedStatementKind::Other,
            ),
            (
                "DENY SELECT ON dbo.t TO u; INSERT INTO t VALUES (1)",
                DetailedStatementKind::Ddl,
            ),
            (
                "SET NOCOUNT ON; INSERT INTO t VALUES (1)",
                DetailedStatementKind::Other,
            ),
            (
                "PRINT 'hi'; INSERT INTO t VALUES (1)",
                DetailedStatementKind::Other,
            ),
        ] {
            let (cls, _, _) = classify_sql_batch(batch, DbType::SqlServer);
            assert_eq!(cls.detailed_kind, expected, "batch={batch}");
            assert!(
                !matches!(
                    cls.detailed_kind,
                    DetailedStatementKind::Query | DetailedStatementKind::Dml
                ),
                "batch={batch} must never pass manual-tx Query|Dml gate"
            );
        }
    }

    #[test]
    fn editable_projection_accepts_qualified_table_and_alias_wildcards() {
        let registry = DialectRegistry::new();
        let mysql = registry.dialect_for(DbType::MySql, "");
        let aliased =
            editable_projection("SELECT t.* FROM orders t WHERE t.id > 0", mysql.as_ref())
                .expect("alias wildcard should be editable");
        assert_eq!(aliased.table, "orders");
        assert!(aliased.names.is_none());

        let schema_qual =
            editable_projection("SELECT app.orders.* FROM app.orders", mysql.as_ref())
                .expect("schema.table wildcard should be editable");
        assert_eq!(schema_qual.schema.as_deref(), Some("app"));
        assert_eq!(schema_qual.table, "orders");
        assert!(schema_qual.names.is_none());

        let foreign_prefix = editable_projection("SELECT other.* FROM orders t", mysql.as_ref());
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
        // Trailing semicolon before trailing `--` / `#` / `/* */` comment must be stripped
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM bill_record; -- note", mysql.as_ref(), 500)
                .as_deref(),
            Some("SELECT * FROM bill_record -- note\nLIMIT 501")
        );
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM bill_record; /* note */", mysql.as_ref(), 500)
                .as_deref(),
            Some("SELECT * FROM bill_record /* note */\nLIMIT 501")
        );
        assert_eq!(
            apply_auto_row_limit("SELECT * FROM bill_record; # note", mysql.as_ref(), 500)
                .as_deref(),
            Some("SELECT * FROM bill_record # note\nLIMIT 501")
        );
        // JOIN with duplicate column names works without derived-table wrapping
        assert_eq!(
            apply_auto_row_limit(
                "SELECT a.id, b.id FROM a JOIN b ON a.id = b.id",
                mysql.as_ref(),
                500
            )
            .as_deref(),
            Some("SELECT a.id, b.id FROM a JOIN b ON a.id = b.id\nLIMIT 501")
        );
        // Existing LIMIT / FOR UPDATE / SHOW are left untouched
        assert!(
            apply_auto_row_limit("SELECT * FROM bill_record LIMIT 10", mysql.as_ref(), 500)
                .is_none()
        );
        assert!(
            apply_auto_row_limit("SELECT * FROM bill_record FOR UPDATE", mysql.as_ref(), 500)
                .is_none()
        );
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
        // P2-4: SQL Server DISTINCT and UNION/INTERSECT/EXCEPT without ORDER BY skip auto-rewrite
        assert!(
            apply_auto_row_limit("SELECT DISTINCT status FROM t", mssql.as_ref(), 500).is_none()
        );
        assert!(
            apply_auto_row_limit(
                "SELECT id FROM t1 UNION SELECT id FROM t2",
                mssql.as_ref(),
                500
            )
            .is_none()
        );
        assert!(
            apply_auto_row_limit(
                "SELECT id FROM t1 INTERSECT SELECT id FROM t2",
                mssql.as_ref(),
                500
            )
            .is_none()
        );
        assert!(
            apply_auto_row_limit(
                "SELECT id FROM t1 EXCEPT SELECT id FROM t2",
                mssql.as_ref(),
                500
            )
            .is_none()
        );
        // SQL Server DISTINCT / UNION WITH explicit ORDER BY still accepts OFFSET/FETCH
        assert_eq!(
            apply_auto_row_limit(
                "SELECT DISTINCT status FROM t ORDER BY status",
                mssql.as_ref(),
                500
            )
            .as_deref(),
            Some(
                "SELECT DISTINCT status FROM t ORDER BY status\nOFFSET 0 ROWS FETCH NEXT 501 ROWS ONLY"
            )
        );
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
        assert!(
            matches!(&hints[0], QueryColHint::Qualified(q, c) if q == "u" && c == "customer_name")
        );
        assert!(
            matches!(&hints[1], QueryColHint::Qualified(q, c) if q == "o" && c == "pay_amount")
        );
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
            generated_expression: None,
        };
        assert_eq!(format_column_info_full_type(&dec_col), "DECIMAL(12,2)");
    }

    #[tokio::test]
    async fn broken_tx_rollback_failure_still_unregisters_tx_and_reaper_avoids_toctou() {
        use crate::drivers::{DatabaseServerInfo, RawObjectSummary, RawQueryResult};
        use async_trait::async_trait;
        use zql_core::{
            ColumnInfo, ConnectionRequest, DriverMode, Environment, ForeignKeyInfo, IndexInfo,
        };

        struct FailingRollbackSession {
            broken: AtomicBool,
        }

        #[async_trait]
        impl DbSession for FailingRollbackSession {
            async fn ping(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
                Ok(DatabaseServerInfo {
                    db_type: DbType::Sqlite,
                    product_name: "Mock".into(),
                    product_version: "1".into(),
                    driver_name: "mock".into(),
                    current_namespace: None,
                    current_user: None,
                })
            }
            async fn execute_query(
                &self,
                _sql: &str,
                _params: &[CellValue],
                _max_rows: usize,
                _timeout_secs: u64,
                _cancel: CancellationToken,
            ) -> ZqlResult<RawQueryResult> {
                Ok(RawQueryResult::default())
            }
            async fn execute_update(
                &self,
                _sql: &str,
                _params: &[CellValue],
                _timeout_secs: u64,
                _cancel: CancellationToken,
            ) -> ZqlResult<i64> {
                Ok(0)
            }
            async fn begin_transaction(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn commit_transaction(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn rollback_transaction(&self) -> ZqlResult<()> {
                Err(ZqlError::new(
                    502,
                    ErrorCode::ConnectionOperationFailed,
                    "simulated broken socket during rollback",
                ))
            }
            async fn current_namespace(&self) -> ZqlResult<Option<String>> {
                Ok(None)
            }
            async fn activate_namespace(&self, _ns: &str) -> ZqlResult<()> {
                Ok(())
            }
            async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
                Ok(vec![])
            }
            async fn list_objects(&self, _ns: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
                Ok(vec![])
            }
            async fn inspect_columns(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<ColumnInfo>> {
                Ok(vec![])
            }
            async fn inspect_indexes(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<IndexInfo>> {
                Ok(vec![])
            }
            async fn inspect_foreign_keys(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<ForeignKeyInfo>> {
                Ok(vec![])
            }
            async fn inspect_ddl(&self, _ns: Option<&str>, _o: &str) -> ZqlResult<Option<String>> {
                Ok(None)
            }
            fn is_broken(&self) -> bool {
                self.broken.load(Ordering::Acquire)
            }
        }

        let store = Arc::new(Store::open_in_memory("tx-cleanup-test-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let executions = Arc::new(SqlExecutionRegistry::default());
        let sql_svc = SqlService::new(store.clone(), pools, dialects, metadata, executions);

        let conn = store
            .create_connection(&ConnectionRequest {
                name: "tx-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        // Inject an active transaction whose session fails on rollback (P1-10)
        let broken_id = "tx-broken-1".to_string();
        let now = Utc::now();
        let active = ActiveTransaction {
            profile: conn.clone(),
            id: broken_id.clone(),
            connection_id: conn.id,
            schema_name: None,
            actor: "alice".into(),
            started_at: now,
            last_used_at: now,
            statement_count: 1,
            finishing: false,
            session: Arc::new(FailingRollbackSession {
                broken: AtomicBool::new(false),
            }),
            _tunnel: None,
        };
        let info = active.info();
        sql_svc
            .transactions
            .write()
            .await
            .insert(broken_id.clone(), Arc::new(Mutex::new(active)));
        sql_svc
            .tx_owners
            .lock()
            .unwrap()
            .insert(("alice".into(), conn.id), TxOwnerEntry::Active(info));

        // Rollback returns the driver error, yet MUST unregister transactions & tx_owners immediately
        assert!(
            sql_svc
                .finish_transaction(&broken_id, false, "alice")
                .await
                .is_err()
        );
        assert!(sql_svc.active_transaction(conn.id, "alice").await.is_none());
        assert!(!sql_svc.has_active_transaction_for_connection(conn.id).await);
        // Opening a fresh transaction immediately succeeds (no 5-minute 409 lockout!)
        let fresh = sql_svc
            .begin_transaction(conn.id, None, "alice", None)
            .await
            .unwrap();

        // R-05 TOCTOU test: insert an old stale tx under the same (actor, conn.id) in `transactions`
        // while `tx_owners` already points to `fresh.id`. Reaping the old tx must NOT evict `fresh`!
        let stale_id = "tx-stale-old".to_string();
        let old_ts = Utc::now() - chrono::Duration::seconds(MANUAL_TX_IDLE_TIMEOUT_SECS + 60);
        let stale_tx = ActiveTransaction {
            profile: conn.clone(),
            id: stale_id.clone(),
            connection_id: conn.id,
            schema_name: None,
            actor: "alice".into(),
            started_at: old_ts,
            last_used_at: old_ts,
            statement_count: 0,
            finishing: false,
            session: Arc::new(FailingRollbackSession {
                broken: AtomicBool::new(true),
            }),
            _tunnel: None,
        };
        sql_svc
            .transactions
            .write()
            .await
            .insert(stale_id.clone(), Arc::new(Mutex::new(stale_tx)));
        sql_svc.reap_idle_transactions().await;
        assert!(!sql_svc.transactions.read().await.contains_key(&stale_id));
        assert_eq!(
            sql_svc
                .active_transaction(conn.id, "alice")
                .await
                .map(|t| t.id),
            Some(fresh.id.clone()),
            "reaper must not blindly delete tx_owners belonging to a newer tx_id"
        );
        sql_svc
            .finish_transaction(&fresh.id, false, "alice")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn execute_script_preserves_sqlite_binary_cells_and_fails_closed_without_bitmap() {
        use crate::data_edit::{
            DataChangeBatch, DataEditService, RowDeleteChange, RowUpdateChange,
        };
        use zql_core::{ConnectionRequest, DriverMode, Environment};

        let dir = std::env::temp_dir().join(format!(
            "zql-sql-script-blob-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("script_blob.db");

        let store = Arc::new(Store::open_in_memory("script-blob-test-key").unwrap());
        let dialects = Arc::new(DialectRegistry::new());
        let pools = Arc::new(PoolRegistry::new(store.clone()));
        let metadata = Arc::new(MetadataCacheService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
        ));
        let executions = Arc::new(SqlExecutionRegistry::default());
        let sql_svc = SqlService::new(
            store.clone(),
            pools.clone(),
            dialects.clone(),
            metadata.clone(),
            executions,
        );
        let edit_svc = DataEditService::new(store.clone(), pools.clone(), dialects, metadata);

        let conn = store
            .create_connection(&ConnectionRequest {
                name: "script-blob-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: format!("jdbc:sqlite:{}", db_path.display()),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Native,
                group_name: None,
                tags: None,
                default_schema: Some("main".into()),
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let exec = |sql: &str| {
            let pools = pools.clone();
            let cid = conn.id;
            let sql = sql.to_string();
            async move {
                let p = pools.borrow(cid).await.unwrap();
                p.session()
                    .execute_update(&sql, &[], 10, CancellationToken::new())
                    .await
                    .unwrap();
            }
        };
        let query_rows = |sql: &str| {
            let pools = pools.clone();
            let cid = conn.id;
            let sql = sql.to_string();
            async move {
                let p = pools.borrow(cid).await.unwrap();
                p.session()
                    .execute_query(&sql, &[], 100, 10, CancellationToken::new())
                    .await
                    .unwrap()
                    .rows
                    .into_vec_rows()
            }
        };

        // 1. Mixed BLOB PRIMARY KEY holding both TEXT '0x1234' and BLOB X'1234'
        exec("CREATE TABLE pk_blob (k BLOB PRIMARY KEY, note TEXT)").await;
        exec("INSERT INTO pk_blob VALUES ('0x1234', 'same'), (X'1234', 'same')").await;

        // 2. Non-PK BLOB column holding mixed TEXT '0xABCD' and BLOB X'ABCD'
        exec("CREATE TABLE mixed_blob (id INTEGER PRIMARY KEY, data BLOB, note TEXT)").await;
        exec(
            "INSERT INTO mixed_blob VALUES \
             (1, '0xABCD', 't-ok'), \
             (2, '0xABCD', 't-flip'), \
             (3, X'ABCD', 'b-ok'), \
             (4, X'ABCD', 'b-flip')",
        )
        .await;

        // 3. BLOB column holding ONLY TEXT '0xABCD' (zero binary cells in result set)
        exec("CREATE TABLE text_only_blob (id INTEGER PRIMARY KEY, data BLOB, note TEXT)").await;
        exec("INSERT INTO text_only_blob VALUES (1, '0xABCD', 'only-text'), (2, '0xABCD', 'only-flip')")
            .await;

        let script_resp = sql_svc
            .execute_script(&SqlScriptRequest {
                connection_id: conn.id,
                schema_name: Some("main".into()),
                script: "\
                    SELECT k, note FROM pk_blob ORDER BY k;\n\
                    SELECT id, data, note FROM mixed_blob ORDER BY id;\n\
                    SELECT id, data, note FROM text_only_blob ORDER BY id;\
                "
                .into(),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(script_resp.status, "SUCCESS");
        assert_eq!(script_resp.results.len(), 3);

        let pk_res = script_resp.results[0].result.as_ref().unwrap();
        let mixed_res = script_resp.results[1].result.as_ref().unwrap();
        let text_only_res = script_resp.results[2].result.as_ref().unwrap();

        // External JSON serialization must NOT expose #[serde(skip)] binary_cells
        let pk_json = serde_json::to_string(pk_res).unwrap();
        assert!(!pk_json.contains("binaryCells"));
        assert!(!pk_json.contains("binary_cells"));

        // Tracked zero-binary result uses Some(Vec::new()) with zero heap allocation
        assert_eq!(text_only_res.binary_cells.as_deref(), Some(&[][..]));
        assert_eq!(text_only_res.binary_cells.as_ref().unwrap().capacity(), 0);

        // --- A: Mixed BLOB PRIMARY KEY edit & delete via execute_script locators ---
        assert!(pk_res.editable);
        assert!(!pk_res.is_binary_cell(0, 0));
        assert!(pk_res.is_binary_cell(1, 0));
        let pk_blob_loc = pk_res.row_locators[1].clone().unwrap();

        // Update ONLY the BLOB PK row's `note`
        let upd_pk = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "pk_blob".into(),
            updates: vec![RowUpdateChange {
                row_locator: pk_blob_loc.clone(),
                original_values: HashMap::from([("note".into(), CellValue::from("same"))]),
                updates: HashMap::from([("note".into(), CellValue::from("blob-edited"))]),
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&upd_pk).await.unwrap().updated, 1);
        assert_eq!(
            query_rows("SELECT typeof(k), note FROM pk_blob ORDER BY k").await,
            vec![
                vec![CellValue::from("text"), CellValue::from("same")],
                vec![CellValue::from("blob"), CellValue::from("blob-edited")],
            ]
        );

        // Delete ONLY the BLOB PK row -> TEXT PK row must survive intact
        let del_pk = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "pk_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: pk_blob_loc,
                original_values: HashMap::from([("note".into(), CellValue::from("blob-edited"))]),
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&del_pk).await.unwrap().deleted, 1);
        assert_eq!(
            query_rows("SELECT typeof(k), k, note FROM pk_blob").await,
            vec![vec![
                CellValue::from("text"),
                CellValue::from("0x1234"),
                CellValue::from("same"),
            ]]
        );

        // --- B: Non-PK BLOB column unchanged & concurrent storage-class flips ---
        assert!(mixed_res.editable);
        assert!(!mixed_res.is_binary_cell(0, 1));
        assert!(!mixed_res.is_binary_cell(1, 1));
        assert!(mixed_res.is_binary_cell(2, 1));
        assert!(mixed_res.is_binary_cell(3, 1));

        let mixed_orig = |row_idx: usize| -> HashMap<String, CellValue> {
            mixed_res
                .columns
                .iter()
                .zip(&mixed_res.rows[row_idx])
                .map(|(c, v)| (c.label.clone(), v.clone()))
                .collect()
        };

        // Row 1 unchanged TEXT '0xABCD' -> update & delete succeed
        let upd_r1 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            updates: vec![RowUpdateChange {
                row_locator: mixed_res.row_locators[0].clone().unwrap(),
                original_values: mixed_orig(0),
                updates: HashMap::from([("note".into(), CellValue::from("t-ok-2"))]),
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&upd_r1).await.unwrap().updated, 1);

        // Row 2 concurrently flipped TEXT '0xABCD' -> BLOB X'ABCD' -> MUST conflict
        exec("UPDATE mixed_blob SET data = X'ABCD' WHERE id = 2").await;
        let del_r2 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: mixed_res.row_locators[1].clone().unwrap(),
                original_values: mixed_orig(1),
            }],
            ..Default::default()
        };
        assert_eq!(
            edit_svc.commit_changes(&del_r2).await.unwrap_err().code,
            ErrorCode::DataEditConflict
        );

        // Row 3 unchanged BLOB X'ABCD' -> update succeeds, then delete succeeds
        let upd_r3 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            updates: vec![RowUpdateChange {
                row_locator: mixed_res.row_locators[2].clone().unwrap(),
                original_values: mixed_orig(2),
                updates: HashMap::from([("note".into(), CellValue::from("b-ok-2"))]),
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&upd_r3).await.unwrap().updated, 1);
        let mut r3_after = mixed_orig(2);
        r3_after.insert("note".into(), CellValue::from("b-ok-2"));
        let del_r3 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: mixed_res.row_locators[2].clone().unwrap(),
                original_values: r3_after,
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&del_r3).await.unwrap().deleted, 1);

        // Row 4 concurrently flipped BLOB X'ABCD' -> TEXT '0xABCD' -> MUST conflict & keep row
        exec("UPDATE mixed_blob SET data = '0xABCD' WHERE id = 4").await;
        let upd_r4 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            updates: vec![RowUpdateChange {
                row_locator: mixed_res.row_locators[3].clone().unwrap(),
                original_values: mixed_orig(3),
                updates: HashMap::from([("note".into(), CellValue::from("overwrite"))]),
            }],
            ..Default::default()
        };
        assert_eq!(
            edit_svc.commit_changes(&upd_r4).await.unwrap_err().code,
            ErrorCode::DataEditConflict
        );
        assert_eq!(
            query_rows("SELECT id, typeof(data), note FROM mixed_blob ORDER BY id").await,
            vec![
                vec![
                    CellValue::Int(1),
                    CellValue::from("text"),
                    CellValue::from("t-ok-2"),
                ],
                vec![
                    CellValue::Int(2),
                    CellValue::from("blob"),
                    CellValue::from("t-flip"),
                ],
                vec![
                    CellValue::Int(4),
                    CellValue::from("text"),
                    CellValue::from("b-flip"),
                ],
            ]
        );

        // --- C: Text-only BLOB column table (zero binary cells in page) ---
        let text_only_orig = |row_idx: usize| -> HashMap<String, CellValue> {
            text_only_res
                .columns
                .iter()
                .zip(&text_only_res.rows[row_idx])
                .map(|(c, v)| (c.label.clone(), v.clone()))
                .collect()
        };
        let del_to1 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "text_only_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: text_only_res.row_locators[0].clone().unwrap(),
                original_values: text_only_orig(0),
            }],
            ..Default::default()
        };
        assert_eq!(edit_svc.commit_changes(&del_to1).await.unwrap().deleted, 1);

        exec("UPDATE text_only_blob SET data = X'ABCD' WHERE id = 2").await;
        let del_to2 = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "text_only_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: text_only_res.row_locators[1].clone().unwrap(),
                original_values: text_only_orig(1),
            }],
            ..Default::default()
        };
        assert_eq!(
            edit_svc.commit_changes(&del_to2).await.unwrap_err().code,
            ErrorCode::DataEditConflict
        );

        // --- D: Defensive fail-closed when resolve_result_editability gets binary_cells = None ---
        // Re-insert X'1234' row so pk_blob has a real BLOB PK again
        exec("INSERT INTO pk_blob VALUES (X'1234', 'blob-row')").await;
        let mut pk_cols = pk_res.columns.clone();
        let (_, _, _, untyped_pk_locs, _) = sql_svc
            .resolve_result_editability(
                &conn,
                Some("main"),
                "SELECT k, note FROM pk_blob ORDER BY k",
                None,
                &mut pk_cols,
                &pk_res.rows,
                None,
                false,
            )
            .await;
        let untyped_pk_payload = RowLocatorCodec::decode(
            untyped_pk_locs[1].as_deref().unwrap(),
            store.crypto().key_bytes(),
        )
        .unwrap();
        assert!(
            untyped_pk_payload.key_is_binary.is_empty(),
            "binary_cells=None must NEVER sign explicit false on SQLite BLOB PK"
        );
        let del_untyped_pk = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "pk_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: untyped_pk_locs[1].clone().unwrap(),
                original_values: HashMap::from([("note".into(), CellValue::from("blob-row"))]),
            }],
            ..Default::default()
        };
        assert_eq!(
            edit_svc
                .commit_changes(&del_untyped_pk)
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );

        let mut mixed_cols = mixed_res.columns.clone();
        let (_, _, _, untyped_mixed_locs, _) = sql_svc
            .resolve_result_editability(
                &conn,
                Some("main"),
                "SELECT id, data, note FROM mixed_blob ORDER BY id",
                None,
                &mut mixed_cols,
                &mixed_res.rows,
                None,
                false,
            )
            .await;
        let untyped_mixed_payload = RowLocatorCodec::decode(
            untyped_mixed_locs[1].as_deref().unwrap(),
            store.crypto().key_bytes(),
        )
        .unwrap();
        assert!(
            untyped_mixed_payload.original_binary_cols.is_empty(),
            "binary_cells=None must NEVER sign explicit false on SQLite non-PK BLOB column"
        );
        let del_untyped_mixed = DataChangeBatch {
            connection_id: conn.id,
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            deletes: vec![RowDeleteChange {
                row_locator: untyped_mixed_locs[1].clone().unwrap(),
                original_values: mixed_orig(1),
            }],
            ..Default::default()
        };
        assert_eq!(
            edit_svc
                .commit_changes(&del_untyped_mixed)
                .await
                .unwrap_err()
                .code,
            ErrorCode::BadRequest
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn cancel_aborts_execute_multi_lazy_immediately_during_pool_borrow() {
        let store = Arc::new(Store::open_in_memory("sql-cancel-borrow-key").unwrap());
        store.update_remote_pool_settings(1).unwrap();
        let conn = store
            .create_connection(&zql_core::ConnectionRequest {
                name: "cancel-borrow-sqlite".into(),
                db_type: DbType::Sqlite,
                jdbc_url: "jdbc:sqlite::memory:".into(),
                username: String::new(),
                password: None,
                environment: zql_core::Environment::Dev,
                readonly: false,
                driver_mode: zql_core::DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();

        let pools = Arc::new(PoolRegistry::new(Arc::clone(&store)));
        let dialects = Arc::new(DialectRegistry::new());
        let metadata = Arc::new(MetadataCacheService::new(
            Arc::clone(&store),
            Arc::clone(&pools),
            Arc::clone(&dialects),
        ));
        let sql_svc = Arc::new(SqlService::new(
            Arc::clone(&store),
            Arc::clone(&pools),
            dialects,
            metadata,
            Arc::new(SqlExecutionRegistry::default()),
        ));

        // Exhaust the 1-slot pool so the query blocks in `borrow_cancellable`.
        let held = pools.borrow(conn.id).await.unwrap();
        let exec_id = "cancel-during-borrow-1".to_string();
        let svc_for_cancel = Arc::clone(&sql_svc);
        let id_for_cancel = exec_id.clone();
        tokio::spawn(async move {
            for _ in 0..50 {
                if svc_for_cancel.cancel(&id_for_cancel).await {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });

        let req = SqlExecuteRequest {
            connection_id: conn.id,
            schema_name: None,
            sql: "SELECT 1".into(),
            execution_id: Some(exec_id.clone()),
            max_rows: Some(100),
            timeout_secs: Some(30),
            params: None,
            production_confirmation: None,
            unscoped_mutation_confirmed: false,
            actor: Some("desktop".into()),
        };

        let started = Instant::now();
        let err = sql_svc.execute_multi_lazy(&req, false).await.unwrap_err();
        assert_eq!(err.status, 409);
        assert_eq!(err.code, ErrorCode::SqlCancelled);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "cancel during borrow should return immediately, took {:?}",
            started.elapsed()
        );
        assert_eq!(sql_svc.executions.active_count(), 0);
        drop(held);
    }
}
