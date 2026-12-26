//! Async newline-delimited JSON-RPC 2.0 server (`stdin`/`stdout` NDJSON).
//!
//! Credentials arrive exclusively through `stdin` JSON payloads and are never printed to stderr.

use crate::i18n::{self, Locale};
use crate::protocol::{
    CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, JsonRpcRequest,
    OpenSessionRequest, PROTOCOL_VERSION, QueryResponsePayload, RawObjectSummary,
    RoutineInvokeParams, RoutineInvokeResult, RoutineParameterInfo, RpcError, RpcResult,
    UpdateResponsePayload, success_response,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[async_trait]
pub trait AgentSessionHandle: Send + Sync {
    async fn ping(&self) -> RpcResult<()>;
    async fn server_info(&self) -> RpcResult<DatabaseServerInfo>;

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> RpcResult<QueryResponsePayload>;

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> RpcResult<UpdateResponsePayload>;

    async fn execute_batch(&self, sql: &str) -> RpcResult<()>;

    async fn begin_transaction(&self) -> RpcResult<()>;
    async fn commit_transaction(&self) -> RpcResult<()>;
    async fn rollback_transaction(&self) -> RpcResult<()>;

    async fn current_namespace(&self) -> RpcResult<Option<String>>;
    async fn activate_namespace(&self, namespace: &str) -> RpcResult<()>;
    async fn list_namespaces(&self) -> RpcResult<Vec<String>>;
    async fn list_objects(&self, namespace: Option<&str>) -> RpcResult<Vec<RawObjectSummary>>;

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<ColumnInfo>>;

    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<IndexInfo>>;

    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<ForeignKeyInfo>>;

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        object_type: Option<&str>,
    ) -> RpcResult<Option<String>>;

    async fn invoke_routine(
        &self,
        req: &RoutineInvokeParams,
        cancel: CancellationToken,
    ) -> RpcResult<RoutineInvokeResult>;

    async fn inspect_routine_parameters(
        &self,
        kind: Option<&str>,
        schema_name: Option<&str>,
        name: &str,
        specific_name: Option<&str>,
    ) -> RpcResult<Vec<RoutineParameterInfo>>;

    async fn close(&self) {}
}

#[async_trait]
pub trait AgentBackend: Send + Sync {
    fn agent_name(&self) -> &'static str;
    fn supported_db_types(&self) -> &'static [&'static str];
    fn runtime_capabilities(&self) -> Value;
    async fn open_session(&self, req: OpenSessionRequest) -> RpcResult<Arc<dyn AgentSessionHandle>>;
}

pub struct AgentDispatcher {
    backend: Arc<dyn AgentBackend>,
    default_locale: Locale,
    sessions: RwLock<HashMap<String, Arc<dyn AgentSessionHandle>>>,
    session_locales: RwLock<HashMap<String, Locale>>,
    active_cancels: Arc<StdMutex<HashMap<(String, String), CancellationToken>>>,
}

/// RAII guard that deterministically removes an in-flight cancel token even on early return,
/// future cancellation, or panic.
struct CancelRegistrationGuard {
    map: Arc<StdMutex<HashMap<(String, String), CancellationToken>>>,
    key: (String, String),
}

impl Drop for CancelRegistrationGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.key);
        }
    }
}

fn extract_locale_from_params(params: &Value) -> Option<Locale> {
    Locale::parse_optional(params.get("locale").and_then(Value::as_str))
}

fn extract_locale_from_raw_json(raw: &str) -> Option<Locale> {
    let val: Value = serde_json::from_str(raw).ok()?;
    val.get("params")
        .and_then(extract_locale_from_params)
        .or_else(|| Locale::parse_optional(val.get("locale").and_then(Value::as_str)))
}

impl AgentDispatcher {
    pub fn new(backend: Arc<dyn AgentBackend>) -> Self {
        Self::with_default_locale(backend, Locale::from_env())
    }

    pub fn with_default_locale(backend: Arc<dyn AgentBackend>, default_locale: Locale) -> Self {
        Self {
            backend,
            default_locale,
            sessions: RwLock::new(HashMap::new()),
            session_locales: RwLock::new(HashMap::new()),
            active_cancels: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    pub fn default_locale(&self) -> Locale {
        self.default_locale
    }

    pub fn active_cancel_count(&self) -> usize {
        self.active_cancels
            .lock()
            .map(|guard| guard.len())
            .unwrap_or(0)
    }

    pub async fn close_all(&self) {
        let drained: Vec<Arc<dyn AgentSessionHandle>> = {
            let mut guard = self.sessions.write().await;
            guard.drain().map(|(_, s)| s).collect()
        };
        self.session_locales.write().await.clear();
        let tokens: Vec<CancellationToken> = self
            .active_cancels
            .lock()
            .map(|mut guard| guard.drain().map(|(_, t)| t).collect())
            .unwrap_or_default();
        for tok in tokens {
            tok.cancel();
        }
        for sess in drained {
            sess.close().await;
        }
    }

    pub async fn handle_line(&self, raw: &str) -> Value {
        let req: JsonRpcRequest = match serde_json::from_str(raw) {
            Ok(r) => r,
            Err(err) => {
                let locale = extract_locale_from_raw_json(raw).unwrap_or(self.default_locale);
                return RpcError::bad_request(i18n::rpc_parse_error(locale, &err))
                    .to_response_value(None);
            }
        };
        let id = req.id.clone();
        match self
            .dispatch_with_top_locale(&req.method, req.params, req.locale.as_deref())
            .await
        {
            Ok(result) => success_response(id, result),
            Err(err) => err.to_response_value(id),
        }
    }

    pub async fn dispatch(&self, method: &str, params: Value) -> RpcResult<Value> {
        self.dispatch_with_top_locale(method, params, None).await
    }

    async fn resolve_request_locale(&self, params: &Value, top_locale: Option<&str>) -> Locale {
        if let Some(loc) = extract_locale_from_params(params)
            .or_else(|| Locale::parse_optional(top_locale))
        {
            return loc;
        }
        if let Some(sid) = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && let Some(cached) = self.session_locales.read().await.get(sid).copied()
        {
            return cached;
        }
        self.default_locale
    }

    async fn dispatch_with_top_locale(
        &self,
        method: &str,
        params: Value,
        top_locale: Option<&str>,
    ) -> RpcResult<Value> {
        let locale = self.resolve_request_locale(&params, top_locale).await;
        i18n::with_locale(locale, self.dispatch_inner(method, params, locale)).await
    }

    async fn dispatch_inner(
        &self,
        method: &str,
        params: Value,
        locale: Locale,
    ) -> RpcResult<Value> {
        match method {
            "session.open" | "open" => self.handle_open(params, locale).await,
            "session.close" | "close" => self.handle_close(params).await,
            "session.ping" | "ping" => self.handle_ping(params, locale).await,
            "session.server_info" | "serverInfo" => self.handle_server_info(params, locale).await,
            "session.query"
            | "session.multi_query"
            | "query"
            | "executeQuery"
            | "executeMultiQuery" => self.handle_query(params, locale).await,
            "session.update" | "update" | "execute" => self.handle_update(params, locale).await,
            "session.batch" | "batch" => self.handle_batch(params, locale).await,
            "session.cancel" | "cancel" => self.handle_cancel(params).await,
            "session.tx_begin" | "beginTx" => self.handle_tx(params, TxOp::Begin, locale).await,
            "session.tx_commit" | "commit" => self.handle_tx(params, TxOp::Commit, locale).await,
            "session.tx_rollback" | "rollback" => {
                self.handle_tx(params, TxOp::Rollback, locale).await
            }
            "session.current_namespace" | "currentNamespace" => {
                self.handle_current_namespace(params, locale).await
            }
            "session.activate_namespace" | "activateNamespace" => {
                self.handle_activate_namespace(params, locale).await
            }
            "session.list_namespaces" | "listNamespaces" => {
                self.handle_list_namespaces(params, locale).await
            }
            "session.list_objects" | "listObjects" => {
                self.handle_list_objects(params, locale).await
            }
            "session.inspect_columns" | "inspectColumns" => {
                self.handle_inspect_columns(params, locale).await
            }
            "session.inspect_indexes" | "inspectIndexes" => {
                self.handle_inspect_indexes(params, locale).await
            }
            "session.inspect_foreign_keys" | "inspectForeignKeys" => {
                self.handle_inspect_foreign_keys(params, locale).await
            }
            "session.inspect_ddl" | "inspectDdl" => self.handle_inspect_ddl(params, locale).await,
            "session.invoke_routine" | "invokeRoutine" => {
                self.handle_invoke_routine(params, locale).await
            }
            "session.inspect_routine_parameters" | "inspectRoutineParameters" => {
                self.handle_inspect_routine_parameters(params, locale).await
            }
            other => Err(RpcError::method_not_found_for(locale, other)),
        }
    }

    async fn require_session(
        &self,
        params: &Value,
        locale: Locale,
    ) -> RpcResult<(String, Arc<dyn AgentSessionHandle>)> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::bad_request(i18n::missing_session_id(locale)))?
            .to_string();
        let sess = self
            .sessions
            .read()
            .await
            .get(&session_id)
            .cloned()
            .ok_or_else(|| {
                RpcError::bad_gateway(i18n::session_not_found(locale, &session_id))
            })?;
        Ok((session_id, sess))
    }

    fn register_cancel(&self, session_id: &str, request_id: &str) -> (CancellationToken, CancelRegistrationGuard) {
        let token = CancellationToken::new();
        let key = (session_id.to_string(), request_id.to_string());
        if let Ok(mut guard) = self.active_cancels.lock() {
            guard.insert(key.clone(), token.clone());
        }
        (
            token,
            CancelRegistrationGuard {
                map: self.active_cancels.clone(),
                key,
            },
        )
    }

    async fn handle_open(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let req: OpenSessionRequest = serde_json::from_value(params)
            .map_err(|e| RpcError::bad_request(i18n::invalid_open_params(locale, &e)))?;
        if req.jdbc_url.trim().is_empty() {
            return Err(RpcError::bad_request(i18n::empty_jdbc_url(locale)));
        }
        let handle = self.backend.open_session(req).await?;
        let session_id = format!("{}-{}", self.backend.agent_name(), Uuid::new_v4());
        self.sessions
            .write()
            .await
            .insert(session_id.clone(), handle);
        self.session_locales
            .write()
            .await
            .insert(session_id.clone(), locale);
        Ok(json!({ "sessionId": session_id }))
    }

    async fn handle_close(&self, params: Value) -> RpcResult<Value> {
        if let Some(session_id) = params.get("sessionId").and_then(Value::as_str) {
            self.session_locales.write().await.remove(session_id);
            let tokens: Vec<CancellationToken> = self
                .active_cancels
                .lock()
                .map(|mut guard| {
                    let keys: Vec<(String, String)> = guard
                        .keys()
                        .filter(|(sid, _)| sid == session_id)
                        .cloned()
                        .collect();
                    keys.into_iter()
                        .filter_map(|k| guard.remove(&k))
                        .collect()
                })
                .unwrap_or_default();
            for tok in tokens {
                tok.cancel();
            }
            let removed = self.sessions.write().await.remove(session_id);
            if let Some(sess) = removed {
                sess.close().await;
            }
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_ping(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let has_session = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if !has_session {
            return Ok(json!({
                "ok": true,
                "agent": self.backend.agent_name(),
                "protocolVersion": PROTOCOL_VERSION,
                "supportedDbTypes": self.backend.supported_db_types(),
                "capabilities": self.backend.runtime_capabilities(),
            }));
        }
        let (_, sess) = self.require_session(&params, locale).await?;
        sess.ping().await?;
        Ok(json!({ "ok": true }))
    }

    async fn handle_server_info(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let info = sess.server_info().await?;
        serde_json::to_value(info).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_query(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (session_id, sess) = self.require_session(&params, locale).await?;
        let sql = params
            .get("sql")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let bind_params: Vec<CellValue> = params
            .get("params")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| RpcError::bad_request(i18n::invalid_bind_params(locale, &e)))?
            .unwrap_or_default();
        let max_rows = params
            .get("maxRows")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        let timeout_secs = params
            .get("timeoutSecs")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .max(1);
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let (cancel, _cancel_guard) = self.register_cancel(&session_id, &request_id);
        let payload = sess
            .execute_query(&sql, &bind_params, max_rows, timeout_secs, cancel)
            .await?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_update(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (session_id, sess) = self.require_session(&params, locale).await?;
        let sql = params
            .get("sql")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let bind_params: Vec<CellValue> = params
            .get("params")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| RpcError::bad_request(i18n::invalid_bind_params(locale, &e)))?
            .unwrap_or_default();
        let timeout_secs = params
            .get("timeoutSecs")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .max(1);
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let (cancel, _cancel_guard) = self.register_cancel(&session_id, &request_id);
        let payload = sess
            .execute_update(&sql, &bind_params, timeout_secs, cancel)
            .await?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_batch(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let sql = params.get("sql").and_then(Value::as_str).unwrap_or("");
        sess.execute_batch(sql).await?;
        Ok(json!({ "ok": true }))
    }

    async fn handle_cancel(&self, params: Value) -> RpcResult<Value> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let target_req_id = params.get("targetRequestId").and_then(Value::as_str);

        let mut cancelled = false;
        if let Ok(guard) = self.active_cancels.lock() {
            if let Some(target_id) = target_req_id {
                if let Some(tok) = guard.get(&(session_id.to_string(), target_id.to_string())) {
                    tok.cancel();
                    cancelled = true;
                }
            } else {
                for ((sid, _), tok) in guard.iter() {
                    if sid == session_id {
                        tok.cancel();
                        cancelled = true;
                    }
                }
            }
        }
        Ok(json!({ "cancelled": cancelled }))
    }

    async fn handle_tx(&self, params: Value, op: TxOp, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        match op {
            TxOp::Begin => sess.begin_transaction().await?,
            TxOp::Commit => sess.commit_transaction().await?,
            TxOp::Rollback => sess.rollback_transaction().await?,
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_current_namespace(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = sess.current_namespace().await?;
        Ok(json!({ "namespace": ns }))
    }

    async fn handle_activate_namespace(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !ns.trim().is_empty() {
            sess.activate_namespace(ns.trim()).await?;
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_list_namespaces(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let namespaces = sess.list_namespaces().await?;
        Ok(json!({ "namespaces": namespaces }))
    }

    async fn handle_list_objects(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let objects = sess.list_objects(ns).await?;
        Ok(json!({ "objects": objects }))
    }

    async fn handle_inspect_columns(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let columns = sess.inspect_columns(ns, table).await?;
        Ok(json!({ "columns": columns }))
    }

    async fn handle_inspect_indexes(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let indexes = sess.inspect_indexes(ns, table).await?;
        Ok(json!({ "indexes": indexes }))
    }

    async fn handle_inspect_foreign_keys(
        &self,
        params: Value,
        locale: Locale,
    ) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let foreign_keys = sess.inspect_foreign_keys(ns, table).await?;
        Ok(json!({ "foreignKeys": foreign_keys }))
    }

    async fn handle_inspect_ddl(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let object_name = params
            .get("objectName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let object_type = params
            .get("objectType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let ddl = sess.inspect_ddl(ns, object_name, object_type).await?;
        Ok(json!({ "ddl": ddl }))
    }

    async fn handle_invoke_routine(&self, params: Value, locale: Locale) -> RpcResult<Value> {
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let req: RoutineInvokeParams = serde_json::from_value(params)
            .map_err(|e| RpcError::bad_request(i18n::invalid_invoke_routine_params(locale, &e)))?;
        let sess = self
            .sessions
            .read()
            .await
            .get(&req.session_id)
            .cloned()
            .ok_or_else(|| {
                RpcError::bad_gateway(i18n::session_not_found(locale, &req.session_id))
            })?;

        let (cancel, _cancel_guard) = self.register_cancel(&req.session_id, &request_id);
        let payload = sess.invoke_routine(&req, cancel).await?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_inspect_routine_parameters(
        &self,
        params: Value,
        locale: Locale,
    ) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params, locale).await?;
        let kind = params
            .get("kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let schema_name = params
            .get("schemaName")
            .or_else(|| params.get("namespace"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::bad_request(i18n::empty_routine_name(locale)))?;
        let specific_name = params
            .get("specificName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let parameters = sess
            .inspect_routine_parameters(kind, schema_name, name, specific_name)
            .await?;
        Ok(json!({ "parameters": parameters }))
    }
}

enum TxOp {
    Begin,
    Commit,
    Rollback,
}

/// Run the JSON-RPC 2.0 NDJSON loop on `stdin`/`stdout`.
pub async fn run_stdio_server(backend: Arc<dyn AgentBackend>) -> std::io::Result<()> {
    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    serve_io(backend, stdin, stdout).await
}

/// Generic NDJSON server loop over any async reader/writer pair (used by both stdio and tests).
pub async fn serve_io<R, W>(
    backend: Arc<dyn AgentBackend>,
    reader: R,
    writer: W,
) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Send + Unpin + 'static,
{
    let dispatcher = Arc::new(AgentDispatcher::new(backend));
    let writer = Arc::new(Mutex::new(writer));
    let mut lines = reader.lines();
    let mut in_flight: JoinSet<()> = JoinSet::new();

    while let Some(line) = lines.next_line().await? {
        // Reap finished request tasks so long-lived pooled agent processes never leak handles.
        while in_flight.try_join_next().is_some() {}

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frame = trimmed.to_string();
        let disp = dispatcher.clone();
        let out = writer.clone();
        in_flight.spawn(async move {
            let resp = disp.handle_line(&frame).await;
            if let Ok(mut encoded) = serde_json::to_string(&resp) {
                encoded.push('\n');
                let mut guard = out.lock().await;
                let _ = guard.write_all(encoded.as_bytes()).await;
                let _ = guard.flush().await;
            }
        });
    }

    while in_flight.join_next().await.is_some() {}
    dispatcher.close_all().await;
    Ok(())
}
