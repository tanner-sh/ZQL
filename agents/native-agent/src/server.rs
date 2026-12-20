//! Async newline-delimited JSON-RPC 2.0 server (`stdin`/`stdout` NDJSON).
//!
//! Credentials arrive exclusively through `stdin` JSON payloads and are never printed to stderr.

use crate::protocol::{
    CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, JsonRpcRequest,
    OpenSessionRequest, PROTOCOL_VERSION, QueryResponsePayload, RawObjectSummary,
    RoutineInvokeParams, RoutineInvokeResult, RoutineParameterInfo, RpcError, RpcResult,
    UpdateResponsePayload, success_response,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, RwLock};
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
    sessions: RwLock<HashMap<String, Arc<dyn AgentSessionHandle>>>,
    active_cancels: Mutex<HashMap<(String, String), CancellationToken>>,
}

impl AgentDispatcher {
    pub fn new(backend: Arc<dyn AgentBackend>) -> Self {
        Self {
            backend,
            sessions: RwLock::new(HashMap::new()),
            active_cancels: Mutex::new(HashMap::new()),
        }
    }

    pub async fn close_all(&self) {
        let drained: Vec<Arc<dyn AgentSessionHandle>> = {
            let mut guard = self.sessions.write().await;
            guard.drain().map(|(_, s)| s).collect()
        };
        let tokens: Vec<CancellationToken> = {
            let mut guard = self.active_cancels.lock().await;
            guard.drain().map(|(_, t)| t).collect()
        };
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
                return RpcError::bad_request(format!("无法解析 JSON-RPC 2.0 请求：{err}"))
                    .to_response_value(None);
            }
        };
        let id = req.id.clone();
        match self.dispatch(&req.method, req.params).await {
            Ok(result) => success_response(id, result),
            Err(err) => err.to_response_value(id),
        }
    }

    pub async fn dispatch(&self, method: &str, params: Value) -> RpcResult<Value> {
        match method {
            "session.open" | "open" => self.handle_open(params).await,
            "session.close" | "close" => self.handle_close(params).await,
            "session.ping" | "ping" => self.handle_ping(params).await,
            "session.server_info" | "serverInfo" => self.handle_server_info(params).await,
            "session.query"
            | "session.multi_query"
            | "query"
            | "executeQuery"
            | "executeMultiQuery" => self.handle_query(params).await,
            "session.update" | "update" | "execute" => self.handle_update(params).await,
            "session.batch" | "batch" => self.handle_batch(params).await,
            "session.cancel" | "cancel" => self.handle_cancel(params).await,
            "session.tx_begin" | "beginTx" => self.handle_tx(params, TxOp::Begin).await,
            "session.tx_commit" | "commit" => self.handle_tx(params, TxOp::Commit).await,
            "session.tx_rollback" | "rollback" => self.handle_tx(params, TxOp::Rollback).await,
            "session.current_namespace" | "currentNamespace" => {
                self.handle_current_namespace(params).await
            }
            "session.activate_namespace" | "activateNamespace" => {
                self.handle_activate_namespace(params).await
            }
            "session.list_namespaces" | "listNamespaces" => {
                self.handle_list_namespaces(params).await
            }
            "session.list_objects" | "listObjects" => self.handle_list_objects(params).await,
            "session.inspect_columns" | "inspectColumns" => {
                self.handle_inspect_columns(params).await
            }
            "session.inspect_indexes" | "inspectIndexes" => {
                self.handle_inspect_indexes(params).await
            }
            "session.inspect_foreign_keys" | "inspectForeignKeys" => {
                self.handle_inspect_foreign_keys(params).await
            }
            "session.inspect_ddl" | "inspectDdl" => self.handle_inspect_ddl(params).await,
            "session.invoke_routine" | "invokeRoutine" => {
                self.handle_invoke_routine(params).await
            }
            "session.inspect_routine_parameters" | "inspectRoutineParameters" => {
                self.handle_inspect_routine_parameters(params).await
            }
            other => Err(RpcError::method_not_found(other)),
        }
    }

    async fn require_session(&self, params: &Value) -> RpcResult<(String, Arc<dyn AgentSessionHandle>)> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| RpcError::bad_request("缺少 sessionId 参数"))?
            .to_string();
        let sess = self
            .sessions
            .read()
            .await
            .get(&session_id)
            .cloned()
            .ok_or_else(|| {
                RpcError::bad_gateway(format!("外部驱动会话不存在或已关闭：{session_id}"))
            })?;
        Ok((session_id, sess))
    }

    async fn register_cancel(&self, session_id: &str, request_id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        self.active_cancels
            .lock()
            .await
            .insert((session_id.to_string(), request_id.to_string()), token.clone());
        token
    }

    async fn unregister_cancel(&self, session_id: &str, request_id: &str) {
        self.active_cancels
            .lock()
            .await
            .remove(&(session_id.to_string(), request_id.to_string()));
    }

    async fn handle_open(&self, params: Value) -> RpcResult<Value> {
        let req: OpenSessionRequest = serde_json::from_value(params)
            .map_err(|e| RpcError::bad_request(format!("session.open 参数无效：{e}")))?;
        if req.jdbc_url.trim().is_empty() {
            return Err(RpcError::bad_request("jdbcUrl 不能为空"));
        }
        let handle = self.backend.open_session(req).await?;
        let session_id = format!("{}-{}", self.backend.agent_name(), Uuid::new_v4());
        self.sessions
            .write()
            .await
            .insert(session_id.clone(), handle);
        Ok(json!({ "sessionId": session_id }))
    }

    async fn handle_close(&self, params: Value) -> RpcResult<Value> {
        if let Some(session_id) = params.get("sessionId").and_then(Value::as_str) {
            let removed = self.sessions.write().await.remove(session_id);
            if let Some(sess) = removed {
                sess.close().await;
            }
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_ping(&self, params: Value) -> RpcResult<Value> {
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
        let (_, sess) = self.require_session(&params).await?;
        sess.ping().await?;
        Ok(json!({ "ok": true }))
    }

    async fn handle_server_info(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let info = sess.server_info().await?;
        serde_json::to_value(info).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_query(&self, params: Value) -> RpcResult<Value> {
        let (session_id, sess) = self.require_session(&params).await?;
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
            .map_err(|e| RpcError::bad_request(format!("params 参数格式无效：{e}")))?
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

        let cancel = self.register_cancel(&session_id, &request_id).await;
        let result = sess
            .execute_query(&sql, &bind_params, max_rows, timeout_secs, cancel)
            .await;
        self.unregister_cancel(&session_id, &request_id).await;

        let payload = result?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_update(&self, params: Value) -> RpcResult<Value> {
        let (session_id, sess) = self.require_session(&params).await?;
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
            .map_err(|e| RpcError::bad_request(format!("params 参数格式无效：{e}")))?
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

        let cancel = self.register_cancel(&session_id, &request_id).await;
        let result = sess
            .execute_update(&sql, &bind_params, timeout_secs, cancel)
            .await;
        self.unregister_cancel(&session_id, &request_id).await;

        let payload = result?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_batch(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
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
        let guard = self.active_cancels.lock().await;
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
        Ok(json!({ "cancelled": cancelled }))
    }

    async fn handle_tx(&self, params: Value, op: TxOp) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        match op {
            TxOp::Begin => sess.begin_transaction().await?,
            TxOp::Commit => sess.commit_transaction().await?,
            TxOp::Rollback => sess.rollback_transaction().await?,
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_current_namespace(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = sess.current_namespace().await?;
        Ok(json!({ "namespace": ns }))
    }

    async fn handle_activate_namespace(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !ns.trim().is_empty() {
            sess.activate_namespace(ns.trim()).await?;
        }
        Ok(json!({ "ok": true }))
    }

    async fn handle_list_namespaces(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let namespaces = sess.list_namespaces().await?;
        Ok(json!({ "namespaces": namespaces }))
    }

    async fn handle_list_objects(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let objects = sess.list_objects(ns).await?;
        Ok(json!({ "objects": objects }))
    }

    async fn handle_inspect_columns(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let columns = sess.inspect_columns(ns, table).await?;
        Ok(json!({ "columns": columns }))
    }

    async fn handle_inspect_indexes(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let indexes = sess.inspect_indexes(ns, table).await?;
        Ok(json!({ "indexes": indexes }))
    }

    async fn handle_inspect_foreign_keys(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
        let ns = params
            .get("namespace")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let table = params.get("table").and_then(Value::as_str).unwrap_or("");
        let foreign_keys = sess.inspect_foreign_keys(ns, table).await?;
        Ok(json!({ "foreignKeys": foreign_keys }))
    }

    async fn handle_inspect_ddl(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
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

    async fn handle_invoke_routine(&self, params: Value) -> RpcResult<Value> {
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let req: RoutineInvokeParams = serde_json::from_value(params)
            .map_err(|e| RpcError::bad_request(format!("invokeRoutine 参数无效：{e}")))?;
        let sess = self
            .sessions
            .read()
            .await
            .get(&req.session_id)
            .cloned()
            .ok_or_else(|| {
                RpcError::bad_gateway(format!("外部驱动会话不存在或已关闭：{}", req.session_id))
            })?;

        let cancel = self.register_cancel(&req.session_id, &request_id).await;
        let res = sess.invoke_routine(&req, cancel).await;
        self.unregister_cancel(&req.session_id, &request_id).await;

        let payload = res?;
        serde_json::to_value(payload).map_err(|e| RpcError::sql_error(e.to_string()))
    }

    async fn handle_inspect_routine_parameters(&self, params: Value) -> RpcResult<Value> {
        let (_, sess) = self.require_session(&params).await?;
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
            .ok_or_else(|| RpcError::bad_request("例程名称 name 不能为空"))?;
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
    let mut in_flight = Vec::new();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frame = trimmed.to_string();
        let disp = dispatcher.clone();
        let out = writer.clone();
        in_flight.push(tokio::spawn(async move {
            let resp = disp.handle_line(&frame).await;
            if let Ok(mut encoded) = serde_json::to_string(&resp) {
                encoded.push('\n');
                let mut guard = out.lock().await;
                let _ = guard.write_all(encoded.as_bytes()).await;
                let _ = guard.flush().await;
            }
        }));
    }

    for handle in in_flight {
        let _ = handle.await;
    }
    dispatcher.close_all().await;
    Ok(())
}
