//! Out-of-process JSON-RPC 2.0 driver agent client (`stdin`/`stdout` NDJSON).
//!
//! Used for both Tier 2 standalone native binary agents (e.g. `zql-agent-oracle`)
//! and Tier 3 generic JDBC Agent (`zql-jdbc-agent.jar`). Keeps the ZQL core binary
//! 100% pure Rust while isolating vendor C/JVM runtimes in managed child processes.

use super::{
    ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ResultColumn, ZqlError,
    ZqlResult,
};

const DEFAULT_RPC_TIMEOUT_SECS: u64 = 30;
const CANCEL_RPC_TIMEOUT_SECS: u64 = 3;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AgentLaunchKey {
    program: PathBuf,
    args: Vec<String>,
    env_fingerprint: String,
}

#[derive(Clone, Debug)]
struct AgentLaunchSpec {
    program: PathBuf,
    args: Vec<String>,
    envs: Vec<(String, String)>,
    driver_label: String,
}

impl AgentLaunchSpec {
    fn key(&self) -> AgentLaunchKey {
        let mut env_pairs = self.envs.clone();
        env_pairs.sort();
        let env_fingerprint = env_pairs
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n");
        AgentLaunchKey {
            program: self.program.clone(),
            args: self.args.clone(),
            env_fingerprint,
        }
    }
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<u64>,
    result: Option<Value>,
    error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

type RpcResult = Result<Value, JsonRpcError>;
type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<RpcResult>>>>;

struct AgentProcess {
    key: AgentLaunchKey,
    driver_label: String,
    stdin: Mutex<ChildStdin>,
    pending: PendingRpcMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    child: Mutex<Option<Child>>,
}

impl AgentProcess {
    async fn spawn(spec: &AgentLaunchSpec) -> ZqlResult<Arc<Self>> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &spec.envs {
            cmd.env(k, v);
        }

        let mut child = cmd.spawn().map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format!(
                    "启动外部驱动代理 {} 失败（{}）：{e}",
                    spec.driver_label,
                    spec.program.display()
                ),
            )
        })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            ZqlError::internal(format!("外部驱动代理 {} 缺少 stdin 管道", spec.driver_label))
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            ZqlError::internal(format!("外部驱动代理 {} 缺少 stdout 管道", spec.driver_label))
        })?;
        let stderr = child.stderr.take();

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let pending_reader = pending.clone();
        let alive_reader = alive.clone();
        let label_reader = spec.driver_label.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                match serde_json::from_str::<JsonRpcResponse>(trimmed) {
                    Ok(resp) => {
                        if let Some(id) = resp.id {
                            let tx = pending_reader.lock().await.remove(&id);
                            if let Some(tx) = tx {
                                let payload = if let Some(err) = resp.error {
                                    Err(err)
                                } else {
                                    Ok(resp.result.unwrap_or(Value::Null))
                                };
                                let _ = tx.send(payload);
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            agent = %label_reader,
                            error = %err,
                            "外部驱动代理输出了非 JSON-RPC 2.0 帧，已忽略"
                        );
                    }
                }
            }
            alive_reader.store(false, Ordering::Release);
            let mut guard = pending_reader.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(JsonRpcError {
                    code: -32099,
                    message: format!("外部驱动代理 {label_reader} 进程意外退出"),
                    data: None,
                }));
            }
        });

        if let Some(stderr) = stderr {
            let label_err = spec.driver_label.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        tracing::debug!(agent = %label_err, message = %trimmed, "驱动代理 stderr");
                    }
                }
            });
        }

        Ok(Arc::new(Self {
            key: spec.key(),
            driver_label: spec.driver_label.clone(),
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            alive,
            child: Mutex::new(Some(child)),
        }))
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    async fn request_raw(
        &self,
        method: &str,
        params: Value,
        timeout_secs: u64,
        cancel: Option<(&str, CancellationToken)>,
    ) -> ZqlResult<Value> {
        if !self.is_alive() {
            return Err(ZqlError::new(
                502,
                ErrorCode::ConnectionOperationFailed,
                format!("外部驱动代理 {} 已退出，请重试以自动拉起。", self.driver_label),
            ));
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req_id_str = id.to_string();
        let mut params_with_req = params;
        if let Some(obj) = params_with_req.as_object_mut()
            && !obj.contains_key("requestId")
        {
            obj.insert("requestId".into(), Value::String(req_id_str.clone()));
        }

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params_with_req,
        });
        let mut encoded = serde_json::to_string(&payload).map_err(|e| {
            ZqlError::internal(format!("序列化驱动代理请求失败：{e}"))
        })?;
        encoded.push('\n');

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        {
            let mut stdin = self.stdin.lock().await;
            let write_res = match stdin.write_all(encoded.as_bytes()).await {
                Ok(()) => stdin.flush().await,
                Err(e) => Err(e),
            };
            if let Err(e) = write_res {
                self.pending.lock().await.remove(&id);
                self.alive.store(false, Ordering::Release);
                return Err(ZqlError::new(
                    502,
                    ErrorCode::ConnectionOperationFailed,
                    format!("向外部驱动代理 {} 发送请求失败：{e}", self.driver_label),
                ));
            }
        }

        let sleep = tokio::time::sleep(Duration::from_secs(timeout_secs.max(1)));
        let outcome = if let Some((session_id, cancel_tok)) = cancel {
            tokio::select! {
                res = rx => res,
                _ = cancel_tok.cancelled() => {
                    self.pending.lock().await.remove(&id);
                    self.send_cancel_best_effort(session_id, &req_id_str).await;
                    return Err(ZqlError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"));
                }
                _ = sleep => {
                    self.pending.lock().await.remove(&id);
                    self.send_cancel_best_effort(session_id, &req_id_str).await;
                    return Err(ZqlError::new(
                        408,
                        ErrorCode::SqlTimeout,
                        format!("SQL 执行超时（超过 {timeout_secs} 秒）。"),
                    ));
                }
            }
        } else {
            tokio::select! {
                res = rx => res,
                _ = sleep => {
                    self.pending.lock().await.remove(&id);
                    return Err(ZqlError::new(
                        504,
                        ErrorCode::SqlTimeout,
                        format!("外部驱动代理 {} 响应超时（超过 {timeout_secs} 秒）。", self.driver_label),
                    ));
                }
            }
        };

        match outcome {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(rpc_err)) => Err(map_rpc_error(rpc_err, &self.driver_label)),
            Err(_) => {
                self.alive.store(false, Ordering::Release);
                Err(ZqlError::new(
                    502,
                    ErrorCode::ConnectionOperationFailed,
                    format!("外部驱动代理 {} 通道已关闭。", self.driver_label),
                ))
            }
        }
    }

    async fn send_cancel_best_effort(&self, session_id: &str, target_request_id: &str) {
        if !self.is_alive() {
            return;
        }
        let _ = Box::pin(self.request_raw(
            "session.cancel",
            json!({
                "sessionId": session_id,
                "targetRequestId": target_request_id,
            }),
            CANCEL_RPC_TIMEOUT_SECS,
            None,
        ))
        .await;
    }

    #[allow(dead_code)]
    async fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
        }
    }
}

fn map_rpc_error(err: JsonRpcError, driver_label: &str) -> ZqlError {
    let status = err
        .data
        .as_ref()
        .and_then(|d| d.get("httpStatus"))
        .and_then(Value::as_u64)
        .and_then(|s| u16::try_from(s).ok())
        .unwrap_or(match err.code {
            -32001 => 501,
            -32002 => 502,
            -32008 => 408,
            -32009 => 409,
            _ => 400,
        });
    let code = match status {
        408 => ErrorCode::SqlTimeout,
        409 => ErrorCode::SqlCancelled,
        501 | 502 => ErrorCode::ConnectionTestFailed,
        _ => ErrorCode::BadRequest,
    };
    ZqlError::new(status, code, format!("[{driver_label}] {}", err.message))
}

static AGENT_PROCESS_POOL: LazyLock<Mutex<HashMap<AgentLaunchKey, Arc<AgentProcess>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

async fn get_or_spawn_process(spec: &AgentLaunchSpec) -> ZqlResult<Arc<AgentProcess>> {
    let key = spec.key();
    {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        if let Some(existing) = pool.get(&key) {
            if existing.is_alive() {
                return Ok(existing.clone());
            }
            pool.remove(&key);
        }
    }

    let spawned = AgentProcess::spawn(spec).await?;
    let mut pool = AGENT_PROCESS_POOL.lock().await;
    if let Some(existing) = pool.get(&key)
        && existing.is_alive()
    {
        return Ok(existing.clone());
    }
    pool.insert(key, spawned.clone());
    Ok(spawned)
}

async fn evict_dead_process(proc_ref: &AgentProcess) {
    if !proc_ref.is_alive() {
        AGENT_PROCESS_POOL.lock().await.remove(&proc_ref.key);
    }
}

/// Out-of-process `DbSession` backed by a JSON-RPC 2.0 agent subprocess.
pub struct AgentSession {
    process: Arc<AgentProcess>,
    session_id: String,
    db_type: DbType,
    broken: AtomicBool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenResponse {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryResponsePayload {
    columns: Vec<ResultColumn>,
    rows: Vec<Vec<CellValue>>,
    #[serde(default)]
    affected_rows: i64,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateResponsePayload {
    affected_rows: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamespaceResponse {
    namespace: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NamespacesResponse {
    namespaces: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObjectsResponse {
    objects: Vec<RawObjectSummary>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ColumnsResponse {
    columns: Vec<ColumnInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IndexesResponse {
    indexes: Vec<IndexInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForeignKeysResponse {
    foreign_keys: Vec<ForeignKeyInfo>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DdlResponse {
    ddl: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenRequestPayload<'a> {
    db_type: &'a str,
    jdbc_url: &'a str,
    username: &'a str,
    password: &'a str,
    default_schema: Option<&'a str>,
    connect_timeout_secs: u64,
}

impl AgentSession {
    /// Connect via a standalone native binary agent (Tier 2 extension slot).
    pub async fn connect_binary(binary_path: &Path, params: &ConnectParams) -> ZqlResult<Self> {
        let label = binary_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("zql-agent")
            .to_string();
        let spec = AgentLaunchSpec {
            program: binary_path.to_path_buf(),
            args: vec![],
            envs: vec![],
            driver_label: label,
        };
        Self::connect_with_spec(&spec, params).await
    }

    /// Connect via the generic JVM JDBC Agent (Tier 3 / compatibility fallback).
    pub async fn connect_jdbc(
        java_bin: &Path,
        agent_jar: &Path,
        jdbc_dir: &Path,
        extra_jars: &[PathBuf],
        params: &ConnectParams,
    ) -> ZqlResult<Self> {
        let mut args = vec![
            "-Xms32m".to_string(),
            "-Xmx256m".to_string(),
            "-Dfile.encoding=UTF-8".to_string(),
            "-jar".to_string(),
            agent_jar.display().to_string(),
            "--drivers-dir".to_string(),
            jdbc_dir.display().to_string(),
        ];
        if !extra_jars.is_empty() {
            let joined = std::env::join_paths(extra_jars)
                .map(|os| os.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !joined.is_empty() {
                args.push("--extra-jars".to_string());
                args.push(joined);
            }
        }
        let spec = AgentLaunchSpec {
            program: java_bin.to_path_buf(),
            args,
            envs: vec![],
            driver_label: "zql-jdbc-agent".to_string(),
        };
        Self::connect_with_spec(&spec, params).await
    }

    async fn connect_with_spec(spec: &AgentLaunchSpec, params: &ConnectParams) -> ZqlResult<Self> {
        let process = get_or_spawn_process(spec).await?;
        let open_payload = OpenRequestPayload {
            db_type: params.db_type.code(),
            jdbc_url: &params.jdbc_url,
            username: &params.username,
            password: &params.password,
            default_schema: params.default_schema.as_deref(),
            connect_timeout_secs: params.connect_timeout_secs.max(1),
        };
        let open_val = serde_json::to_value(&open_payload)
            .map_err(|e| ZqlError::internal(format!("构造会话参数失败：{e}")))?;
        let timeout = params.connect_timeout_secs.max(10) + 10;
        let res = match process
            .request_raw("session.open", open_val, timeout, None)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                evict_dead_process(&process).await;
                return Err(e);
            }
        };
        let parsed: OpenResponse = serde_json::from_value(res).map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format!("解析外部驱动代理 session.open 响应失败：{e}"),
            )
        })?;

        Ok(Self {
            process,
            session_id: parsed.session_id,
            db_type: params.db_type,
            broken: AtomicBool::new(false),
        })
    }

    async fn call<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        params: Value,
        timeout_secs: u64,
        cancel: Option<CancellationToken>,
    ) -> ZqlResult<T> {
        let cancel_ctx = cancel.map(|c| (self.session_id.as_str(), c));
        let val = match self
            .process
            .request_raw(method, params, timeout_secs, cancel_ctx)
            .await
        {
            Ok(v) => v,
            Err(err) => {
                if !self.process.is_alive() {
                    self.broken.store(true, Ordering::Release);
                    evict_dead_process(&self.process).await;
                }
                return Err(err);
            }
        };
        serde_json::from_value(val).map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionOperationFailed,
                format!("解析外部驱动代理 {method} 响应失败：{e}"),
            )
        })
    }
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        if !self.process.is_alive() {
            return;
        }
        let process = self.process.clone();
        let session_id = self.session_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = process
                    .request_raw("session.close", json!({ "sessionId": session_id }), 3, None)
                    .await;
            });
        }
    }
}

#[async_trait]
impl DbSession for AgentSession {
    async fn ping(&self) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.ping",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let mut info: DatabaseServerInfo = self
            .call(
                "session.server_info",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        info.db_type = self.db_type;
        Ok(info)
    }

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let resp: QueryResponsePayload = self
            .call(
                "session.query",
                json!({
                    "sessionId": self.session_id,
                    "sql": sql,
                    "params": params,
                    "maxRows": max_rows,
                    "timeoutSecs": timeout_secs.max(1),
                }),
                timeout_secs.max(1),
                Some(cancel),
            )
            .await?;
        Ok(RawQueryResult {
            columns: resp.columns,
            rows: resp.rows,
            affected_rows: resp.affected_rows,
            has_more: resp.has_more,
            warnings: resp.warnings,
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let resp: UpdateResponsePayload = self
            .call(
                "session.update",
                json!({
                    "sessionId": self.session_id,
                    "sql": sql,
                    "params": params,
                    "timeoutSecs": timeout_secs.max(1),
                }),
                timeout_secs.max(1),
                Some(cancel),
            )
            .await?;
        Ok(resp.affected_rows)
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.tx_begin",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.tx_commit",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.tx_rollback",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn execute_session_batch(&self, sql: &str) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.batch",
                json!({ "sessionId": self.session_id, "sql": sql }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        let resp: NamespaceResponse = self
            .call(
                "session.current_namespace",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.namespace)
    }

    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        let _: Value = self
            .call(
                "session.activate_namespace",
                json!({ "sessionId": self.session_id, "namespace": namespace }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(())
    }

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let resp: NamespacesResponse = self
            .call(
                "session.list_namespaces",
                json!({ "sessionId": self.session_id }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.namespaces)
    }

    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let resp: ObjectsResponse = self
            .call(
                "session.list_objects",
                json!({ "sessionId": self.session_id, "namespace": namespace }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.objects)
    }

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>> {
        let resp: ColumnsResponse = self
            .call(
                "session.inspect_columns",
                json!({ "sessionId": self.session_id, "namespace": namespace, "table": table }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.columns)
    }

    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>> {
        let resp: IndexesResponse = self
            .call(
                "session.inspect_indexes",
                json!({ "sessionId": self.session_id, "namespace": namespace, "table": table }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.indexes)
    }

    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>> {
        let resp: ForeignKeysResponse = self
            .call(
                "session.inspect_foreign_keys",
                json!({ "sessionId": self.session_id, "namespace": namespace, "table": table }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.foreign_keys)
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>> {
        let resp: DdlResponse = self
            .call(
                "session.inspect_ddl",
                json!({ "sessionId": self.session_id, "namespace": namespace, "objectName": object_name }),
                DEFAULT_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.ddl)
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire) || !self.process.is_alive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::DriverMode;

    #[cfg(unix)]
    #[tokio::test]
    async fn mock_jsonrpc_agent_session_roundtrip_and_cancel() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-mock-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("mock-agent.py");
        let script = r#"#!/usr/bin/env python3
import json, sys, time

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {})
    if m == "session.open":
        res = {"sessionId": "mock-sess-1"}
    elif m == "session.ping":
        res = {"ok": True}
    elif m == "session.server_info":
        res = {
            "dbType": "oracle",
            "productName": "Oracle Mock",
            "productVersion": "19c",
            "driverName": "mock-agent",
            "currentNamespace": "HR",
            "currentUser": "SYSTEM"
        }
    elif m == "session.query":
        if "SLEEP" in p.get("sql", ""):
            time.sleep(5)
        res = {
            "columns": [{
                "key": "ID", "label": "ID", "typeName": "NUMBER",
                "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False
            }],
            "rows": [[1], [2]],
            "affectedRows": 0,
            "hasMore": False,
            "warnings": []
        }
    elif m == "session.update":
        res = {"affectedRows": 3}
    elif m == "session.list_namespaces":
        res = {"namespaces": ["HR", "SALES"]}
    elif m == "session.current_namespace":
        res = {"namespace": "HR"}
    elif m == "session.cancel":
        res = {"cancelled": True}
    else:
        res = {"ok": True}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}) + "\n")
    sys.stdout.flush()
"#;
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let params = ConnectParams {
            db_type: DbType::Oracle,
            jdbc_url: "jdbc:oracle:thin:@//localhost:1521/ORCLPDB1".into(),
            username: "system".into(),
            password: "secret".into(),
            default_schema: Some("HR".into()),
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::ExternalAgent,
            drivers_dir: Some(dir.clone()),
        };

        let sess = AgentSession::connect_binary(&script_path, &params)
            .await
            .unwrap();
        sess.ping().await.unwrap();
        let info = sess.server_info().await.unwrap();
        assert_eq!(info.product_name, "Oracle Mock");
        assert_eq!(info.db_type, DbType::Oracle);
        assert_eq!(sess.list_namespaces().await.unwrap(), vec!["HR", "SALES"]);
        assert_eq!(sess.current_namespace().await.unwrap().as_deref(), Some("HR"));

        let q = sess
            .execute_query("SELECT 1 FROM DUAL", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(q.rows.len(), 2);
        assert_eq!(q.rows[0][0], CellValue::Int(1));

        let upd = sess
            .execute_update("UPDATE t SET a = ?", &[CellValue::Int(9)], 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(upd, 3);

        // Cancellation returns 409 SqlCancelled cleanly
        let cancel_tok = CancellationToken::new();
        let tok_clone = cancel_tok.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(80)).await;
            tok_clone.cancel();
        });
        let err = sess
            .execute_query("SELECT SLEEP(5)", &[], 10, 10, cancel_tok)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SqlCancelled);

        drop(sess);
        let _ = std::fs::remove_dir_all(dir);
    }
}
