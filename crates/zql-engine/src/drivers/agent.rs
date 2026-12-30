//! Out-of-process JSON-RPC 2.0 driver agent client (`stdin`/`stdout` NDJSON).
//!
//! Used for both Tier 2 standalone native binary agents (e.g. `zql-agent-oracle`)
//! and Tier 3 generic JDBC Agent (`zql-jdbc-agent.jar`). Keeps the ZQL core binary
//! 100% pure Rust while isolating vendor C/JVM runtimes in managed child processes.

use super::{
    AgentProbeInfo, AgentRoutineInvokeParams, AgentRoutineInvokeResult, ConnectParams,
    DatabaseServerInfo, DbParam, DbSession, RawObjectSummary, RawQueryResult,
};
use crate::i18n::drivers::{
    DriverMsg, format_agent_build_open_params_failed, format_agent_channel_closed,
    format_agent_exited_retry, format_agent_missing_stdin, format_agent_missing_stdout,
    format_agent_parse_method_failed, format_agent_parse_open_failed,
    format_agent_parse_ping_failed, format_agent_response_timeout, format_agent_send_failed,
    format_agent_send_timeout, format_agent_serialize_failed, format_agent_spawn_failed,
    format_agent_unexpected_exit, format_sql_timeout,
};
use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ExtraResultSet, ForeignKeyInfo, IndexInfo,
    ResultColumn, RoutineParameterMeta, RoutineParameterMode, SchemaObjectKind, ZqlError,
    ZqlResult,
};

const DEFAULT_RPC_TIMEOUT_SECS: u64 = 30;
const METADATA_RPC_TIMEOUT_SECS: u64 = 60;
const CANCEL_RPC_TIMEOUT_SECS: u64 = 3;
const STDIN_WRITE_TIMEOUT_SECS: u64 = 5;
pub const DEFAULT_AGENT_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const AGENT_REAPER_SWEEP_INTERVAL: Duration = Duration::from_secs(30);

static MONOTONIC_ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

fn monotonic_now_ms() -> u64 {
    MONOTONIC_ORIGIN.elapsed().as_millis() as u64
}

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
    jdbc_fingerprint: Option<String>,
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
    /// Preserved as raw JSON text so large `session.query` payloads deserialize straight into
    /// typed `RawQueryResult` structs without allocating an intermediate `serde_json::Value` DOM.
    result: Option<Box<RawValue>>,
    error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    code: i64,
    message: String,
    #[serde(default)]
    data: Option<Value>,
}

type RpcResult = Result<Option<Box<RawValue>>, JsonRpcError>;
type PendingRpcMap = Arc<Mutex<HashMap<u64, oneshot::Sender<RpcResult>>>>;

struct AgentProcess {
    key: AgentLaunchKey,
    driver_label: String,
    jdbc_fingerprint: Option<String>,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: PendingRpcMap,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
    last_used_ms: AtomicU64,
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
        // Provide ZQL_LANG as a startup fallback for frame-level parse diagnostics without
        // embedding it into `spec.envs` (so switching UI/request locale reuses the pooled process).
        if !spec.envs.iter().any(|(k, _)| k == "ZQL_LANG") {
            cmd.env("ZQL_LANG", zql_core::i18n::current_locale().code());
        }

        let mut child = cmd.spawn().map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format_agent_spawn_failed(&spec.driver_label, spec.program.display(), e),
            )
        })?;

        let stdin = Arc::new(Mutex::new(
            child
                .stdin
                .take()
                .ok_or_else(|| ZqlError::internal(format_agent_missing_stdin(&spec.driver_label)))?,
        ));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| ZqlError::internal(format_agent_missing_stdout(&spec.driver_label)))?;
        let stderr = child.stderr.take();

        let pending: PendingRpcMap = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        let pending_reader = pending.clone();
        let alive_reader = alive.clone();
        let stdin_reader = stdin.clone();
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
                            let orphaned_raw = if let Some(tx) = tx {
                                let payload = if let Some(err) = resp.error {
                                    Err(err)
                                } else {
                                    Ok(resp.result)
                                };
                                match tx.send(payload) {
                                    Ok(()) => None,
                                    Err(Ok(raw)) => raw,
                                    Err(Err(_)) => None,
                                }
                            } else if resp.error.is_none() {
                                resp.result
                            } else {
                                None
                            };
                            // If a cancelled/timed-out `session.open` completes late, close the
                            // orphaned agent session immediately so it does not leak DB connections.
                            if let Some(raw) = orphaned_raw
                                && raw.get().contains("\"sessionId\"")
                                && let Ok(opened) = serde_json::from_str::<OpenResponse>(raw.get())
                            {
                                let close_frame = format!(
                                    "{}\n",
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": 0,
                                        "method": "session.close",
                                        "params": { "sessionId": opened.session_id },
                                    })
                                );
                                let stdin_close = stdin_reader.clone();
                                tokio::spawn(async move {
                                    let _ = tokio::time::timeout(Duration::from_secs(2), async {
                                        let mut guard = stdin_close.lock().await;
                                        let _ = guard.write_all(close_frame.as_bytes()).await;
                                        let _ = guard.flush().await;
                                    })
                                    .await;
                                });
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(
                            agent = %label_reader,
                            error = %err,
                            "external driver agent emitted non-JSON-RPC 2.0 frame; ignored"
                        );
                    }
                }
            }
            alive_reader.store(false, Ordering::Release);
            let mut guard = pending_reader.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(JsonRpcError {
                    code: -32099,
                    message: String::new(),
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
                        tracing::debug!(agent = %label_err, message = %trimmed, "driver agent stderr");
                    }
                }
            });
        }

        Ok(Arc::new(Self {
            key: spec.key(),
            driver_label: spec.driver_label.clone(),
            jdbc_fingerprint: spec.jdbc_fingerprint.clone(),
            stdin,
            pending,
            next_id: AtomicU64::new(1),
            alive,
            last_used_ms: AtomicU64::new(monotonic_now_ms()),
            child: Mutex::new(Some(child)),
        }))
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn touch(&self) {
        self.last_used_ms
            .store(monotonic_now_ms(), Ordering::Release);
    }

    fn idle_duration(&self) -> Duration {
        let last = self.last_used_ms.load(Ordering::Acquire);
        Duration::from_millis(monotonic_now_ms().saturating_sub(last))
    }

    async fn request_raw(
        &self,
        method: &str,
        params: Value,
        timeout_secs: u64,
        cancel: Option<(&str, CancellationToken)>,
    ) -> ZqlResult<Option<Box<RawValue>>> {
        if !self.is_alive() {
            return Err(ZqlError::new(
                502,
                ErrorCode::ConnectionOperationFailed,
                format_agent_exited_retry(&self.driver_label),
            ));
        }
        self.touch();

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req_id_str = id.to_string();
        let mut params_with_req = params;
        if let Some(obj) = params_with_req.as_object_mut() {
            if !obj.contains_key("requestId") {
                obj.insert("requestId".into(), Value::String(req_id_str.clone()));
            }
            if !obj.contains_key("locale") {
                obj.insert(
                    "locale".into(),
                    Value::String(zql_core::i18n::current_locale().code().to_string()),
                );
            }
        }

        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params_with_req,
        });
        let mut encoded = serde_json::to_string(&payload)
            .map_err(|e| ZqlError::internal(format_agent_serialize_failed(e)))?;
        encoded.push('\n');

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let write_timeout_secs = timeout_secs.clamp(1, STDIN_WRITE_TIMEOUT_SECS);
        let write_outcome = tokio::time::timeout(Duration::from_secs(write_timeout_secs), async {
            let mut stdin = self.stdin.lock().await;
            stdin.write_all(encoded.as_bytes()).await?;
            stdin.flush().await
        })
        .await;
        match write_outcome {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                self.pending.lock().await.remove(&id);
                self.shutdown().await;
                return Err(ZqlError::new(
                    502,
                    ErrorCode::ConnectionOperationFailed,
                    format_agent_send_failed(&self.driver_label, e),
                ));
            }
            Err(_) => {
                self.pending.lock().await.remove(&id);
                self.shutdown().await;
                return Err(ZqlError::new(
                    504,
                    ErrorCode::SqlTimeout,
                    format_agent_send_timeout(&self.driver_label, write_timeout_secs),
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
                    return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
                }
                _ = sleep => {
                    self.pending.lock().await.remove(&id);
                    self.send_cancel_best_effort(session_id, &req_id_str).await;
                    return Err(ZqlError::new(
                        408,
                        ErrorCode::SqlTimeout,
                        format_sql_timeout(timeout_secs),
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
                        format_agent_response_timeout(&self.driver_label, timeout_secs),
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
                    format_agent_channel_closed(&self.driver_label),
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

    async fn shutdown(&self) {
        self.alive.store(false, Ordering::Release);
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
        }
    }
}

fn map_rpc_error(err: JsonRpcError, driver_label: &str) -> ZqlError {
    if err.code == -32099 && err.message.is_empty() {
        return ZqlError::new(
            502,
            ErrorCode::ConnectionOperationFailed,
            format!(
                "[{driver_label}] {}",
                format_agent_unexpected_exit(driver_label)
            ),
        );
    }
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
static AGENT_REAPER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn ensure_agent_idle_reaper_spawned() {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    if AGENT_REAPER_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    handle.spawn(async move {
        loop {
            tokio::time::sleep(AGENT_REAPER_SWEEP_INTERVAL).await;
            let _ = reap_idle_agents(DEFAULT_AGENT_IDLE_TIMEOUT).await;
            let empty = AGENT_PROCESS_POOL.lock().await.is_empty();
            if empty {
                AGENT_REAPER_ACTIVE.store(false, Ordering::Release);
                // Re-check in case a process was inserted concurrently right before store(false)
                if !AGENT_PROCESS_POOL.lock().await.is_empty()
                    && AGENT_REAPER_ACTIVE
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    continue;
                }
                break;
            }
        }
    });
}

/// Reap dead or idle (`Arc::strong_count == 1` for at least `max_idle`) external driver agent
/// child processes, returning the number of processes evicted and terminated.
pub async fn reap_idle_agents(max_idle: Duration) -> usize {
    let evicted: Vec<Arc<AgentProcess>> = {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        let keys_to_remove: Vec<AgentLaunchKey> = pool
            .iter()
            .filter_map(|(k, proc_arc)| {
                let evict = !proc_arc.is_alive()
                    || (Arc::strong_count(proc_arc) == 1 && proc_arc.idle_duration() >= max_idle);
                evict.then(|| k.clone())
            })
            .collect();
        keys_to_remove
            .into_iter()
            .filter_map(|k| pool.remove(&k))
            .collect()
    };
    let count = evicted.len();
    for proc_arc in evicted {
        tracing::info!(
            agent = %proc_arc.driver_label,
            "external driver agent idle timeout or exited; reaping child process"
        );
        proc_arc.shutdown().await;
    }
    count
}

/// Force-terminate all pooled external driver agent processes (used during application shutdown).
pub async fn shutdown_all_agents() -> usize {
    let all: Vec<Arc<AgentProcess>> = {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        pool.drain().map(|(_, v)| v).collect()
    };
    let count = all.len();
    for proc_arc in all {
        proc_arc.shutdown().await;
    }
    count
}

// 进程池持有一个强引用。池锁内克隆的强引用就是租约，覆盖探测、打开中、
// 已打开、关闭中等状态，打开失败或请求取消时随 Future 自动释放。
async fn get_or_spawn_process(spec: &AgentLaunchSpec) -> ZqlResult<Arc<AgentProcess>> {
    let key = spec.key();
    let stale_idle = {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        if let Some(existing) = pool.get(&key) {
            if existing.is_alive() {
                if existing.jdbc_fingerprint == spec.jdbc_fingerprint
                    || Arc::strong_count(existing) > 1
                {
                    existing.touch();
                    return Ok(existing.clone());
                }
                pool.remove(&key)
            } else {
                pool.remove(&key);
                None
            }
        } else {
            None
        }
    };
    if let Some(stale) = stale_idle {
        stale.shutdown().await;
    }

    let spawned = AgentProcess::spawn(spec).await?;
    let outcome = {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        if let Some(existing) = pool.get(&key)
            && existing.is_alive()
            && (existing.jdbc_fingerprint == spec.jdbc_fingerprint
                || Arc::strong_count(existing) > 1)
        {
            existing.touch();
            Err((existing.clone(), spawned))
        } else {
            spawned.touch();
            pool.insert(key, spawned.clone());
            Ok(spawned)
        }
    };
    let chosen = match outcome {
        Ok(proc_arc) => proc_arc,
        Err((winner, extra)) => {
            extra.shutdown().await;
            winner
        }
    };
    ensure_agent_idle_reaper_spawned();
    Ok(chosen)
}

fn jdbc_jars_fingerprint(jdbc_dir: &Path, extra_jars: &[PathBuf]) -> String {
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(jdbc_dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
            {
                entries.push(path);
            }
        }
    }
    for extra in extra_jars {
        if extra.is_file() && !entries.contains(extra) {
            entries.push(extra.clone());
        }
    }
    entries.sort();
    entries
        .into_iter()
        .map(|path| {
            let meta = std::fs::metadata(&path).ok();
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            format!("{}@{mtime}:{size}", path.display())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

async fn evict_dead_process(proc_ref: &AgentProcess) {
    if !proc_ref.is_alive() {
        let mut pool = AGENT_PROCESS_POOL.lock().await;
        if pool
            .get(&proc_ref.key)
            .is_some_and(|p| std::ptr::eq(p.as_ref(), proc_ref))
        {
            pool.remove(&proc_ref.key);
        }
    }
}

/// Out-of-process `DbSession` backed by a JSON-RPC 2.0 agent subprocess.
pub struct AgentSession {
    process: Arc<AgentProcess>,
    session_id: String,
    db_type: DbType,
    broken: AtomicBool,
    last_warnings: StdMutex<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenResponse {
    session_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResultSetPayload {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    columns: Vec<ResultColumn>,
    #[serde(default)]
    rows: zql_core::CellRows,
    #[serde(default)]
    affected_rows: i64,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QueryResponsePayload {
    #[serde(default)]
    columns: Vec<ResultColumn>,
    #[serde(default)]
    rows: zql_core::CellRows,
    #[serde(default)]
    affected_rows: i64,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    extra_result_sets: Vec<ResultSetPayload>,
    /// Flat 0-based cell indices (`row_idx * col_count + col_idx`) whose driver value is real binary/BLOB.
    #[serde(default)]
    binary_cells: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateResponsePayload {
    affected_rows: i64,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineOutParamPayload {
    name: String,
    value: CellValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineInvokeResponsePayload {
    #[serde(default)]
    elapsed_ms: u64,
    #[serde(default)]
    return_value: Option<CellValue>,
    #[serde(default)]
    out_params: Vec<RoutineOutParamPayload>,
    #[serde(default)]
    result_sets: Vec<ResultSetPayload>,
    #[serde(default)]
    output_lines: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
    #[serde(default)]
    affected_rows: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineParameterPayload {
    name: String,
    #[serde(default)]
    mode: String,
    #[serde(default, alias = "dataType")]
    type_name: String,
    #[serde(default)]
    ordinal_position: i32,
    #[serde(default = "default_true_bool")]
    nullable: bool,
    #[serde(default)]
    default_value: Option<String>,
    #[serde(default)]
    specific_name: Option<String>,
    #[serde(default)]
    remarks: Option<String>,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoutineParametersResponse {
    #[serde(default)]
    parameters: Vec<RoutineParameterPayload>,
}

fn parse_routine_param_mode(raw: &str) -> RoutineParameterMode {
    match raw.trim().to_ascii_uppercase().as_str() {
        "IN" => RoutineParameterMode::In,
        "OUT" | "RESULT" => RoutineParameterMode::Out,
        "INOUT" | "IN/OUT" | "IN_OUT" => RoutineParameterMode::InOut,
        "RETURN" | "RETURN_VALUE" => RoutineParameterMode::Return,
        _ => RoutineParameterMode::In,
    }
}

fn routine_param_mode_str(mode: RoutineParameterMode) -> &'static str {
    mode.as_str()
}

fn routine_kind_str(kind: SchemaObjectKind) -> &'static str {
    match kind {
        SchemaObjectKind::Function => "FUNCTION",
        _ => "PROCEDURE",
    }
}

fn encode_agent_params(params: &[DbParam]) -> Vec<Value> {
    params
        .iter()
        .map(|p| match p {
            DbParam::Cell(c) => serde_json::to_value(c).unwrap_or(Value::Null),
            DbParam::Bytes(b) => json!({
                "$zqlBytes": base64::engine::general_purpose::STANDARD.encode(b),
            }),
        })
        .collect()
}

fn convert_query_payload(resp: QueryResponsePayload) -> RawQueryResult {
    let mut warnings = resp.warnings;
    let mut extra_result_sets = Vec::with_capacity(resp.extra_result_sets.len());
    for rs in resp.extra_result_sets {
        for w in rs.warnings {
            if !w.trim().is_empty() && !warnings.contains(&w) {
                warnings.push(w);
            }
        }
        extra_result_sets.push(ExtraResultSet {
            name: rs.name,
            columns: rs.columns,
            rows: rs.rows,
            affected_rows: rs.affected_rows,
            has_more: rs.has_more,
        });
    }
    let col_count = resp.columns.len();
    let total_cells = resp.rows.len().saturating_mul(col_count);
    let mut binary_cells: Option<Vec<u8>> = None;
    if col_count > 0 && !resp.binary_cells.is_empty() {
        for flat_idx in resp.binary_cells {
            if flat_idx < total_cells {
                zql_core::binary_cell_bit_set(
                    &mut binary_cells,
                    col_count,
                    flat_idx / col_count,
                    flat_idx % col_count,
                );
            }
        }
    }
    RawQueryResult {
        columns: resp.columns,
        rows: resp.rows,
        affected_rows: resp.affected_rows,
        has_more: resp.has_more,
        warnings,
        extra_result_sets,
        binary_cells,
    }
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
    fn binary_spec(binary_path: &Path) -> AgentLaunchSpec {
        let label = binary_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("zql-agent")
            .to_string();
        AgentLaunchSpec {
            program: binary_path.to_path_buf(),
            args: vec![],
            envs: vec![],
            driver_label: label,
            jdbc_fingerprint: None,
        }
    }

    fn jdbc_spec(
        java_bin: &Path,
        agent_jar: &Path,
        jdbc_dir: &Path,
        extra_jars: &[PathBuf],
    ) -> AgentLaunchSpec {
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
        AgentLaunchSpec {
            program: java_bin.to_path_buf(),
            args,
            envs: vec![],
            driver_label: "zql-jdbc-agent".to_string(),
            jdbc_fingerprint: Some(jdbc_jars_fingerprint(jdbc_dir, extra_jars)),
        }
    }

    /// Sessionless capability probe via `session.ping` (no `sessionId`) against a Tier 2 binary agent.
    pub async fn probe_binary(binary_path: &Path) -> ZqlResult<AgentProbeInfo> {
        let spec = Self::binary_spec(binary_path);
        Self::probe_with_spec(&spec).await
    }

    async fn jdbc_spec_async(
        java_bin: &Path,
        agent_jar: &Path,
        jdbc_dir: &Path,
        extra_jars: &[PathBuf],
    ) -> ZqlResult<AgentLaunchSpec> {
        let java_bin = java_bin.to_path_buf();
        let agent_jar = agent_jar.to_path_buf();
        let jdbc_dir = jdbc_dir.to_path_buf();
        let extra_jars = extra_jars.to_vec();
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                Self::jdbc_spec(&java_bin, &agent_jar, &jdbc_dir, &extra_jars)
            })
        })
        .await
        .map_err(|e| ZqlError::internal(format!("JDBC agent fingerprint task failed: {e}")))
    }

    /// Sessionless capability probe via `session.ping` (no `sessionId`) against the Tier 3 JDBC agent.
    pub async fn probe_jdbc(
        java_bin: &Path,
        agent_jar: &Path,
        jdbc_dir: &Path,
        extra_jars: &[PathBuf],
    ) -> ZqlResult<AgentProbeInfo> {
        let spec = Self::jdbc_spec_async(java_bin, agent_jar, jdbc_dir, extra_jars).await?;
        Self::probe_with_spec(&spec).await
    }

    async fn probe_with_spec(spec: &AgentLaunchSpec) -> ZqlResult<AgentProbeInfo> {
        let process = get_or_spawn_process(spec).await?;
        let res = match process
            .request_raw("session.ping", json!({}), 10, None)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                evict_dead_process(&process).await;
                return Err(e);
            }
        };
        serde_json::from_str(res.as_deref().map(RawValue::get).unwrap_or("null")).map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format_agent_parse_ping_failed(e),
            )
        })
    }

    /// Connect via a standalone native binary agent (Tier 2 extension slot).
    pub async fn connect_binary(binary_path: &Path, params: &ConnectParams) -> ZqlResult<Self> {
        let spec = Self::binary_spec(binary_path);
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
        let spec = Self::jdbc_spec_async(java_bin, agent_jar, jdbc_dir, extra_jars).await?;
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
            .map_err(|e| ZqlError::internal(format_agent_build_open_params_failed(e)))?;
        let timeout = params.connect_timeout_secs.max(10) + 10;
        let res = match process
            .request_raw("session.open", open_val, timeout, None)
            .await
        {
            Ok(v) => v,
            Err(e) => {
                // If `session.open` timed out, probe whether the agent JVM itself is wedged/starved;
                // only recycle the child process when the sessionless ping also fails so an
                // unreachable DB host does not disrupt healthy sessions on other connections.
                if e.code == ErrorCode::SqlTimeout && process.is_alive() {
                    let probe = process
                        .request_raw("session.ping", json!({}), 2, None)
                        .await;
                    if probe.is_err() {
                        process.shutdown().await;
                    }
                }
                evict_dead_process(&process).await;
                return Err(e);
            }
        };
        let parsed: OpenResponse = serde_json::from_str(
            res.as_deref().map(RawValue::get).unwrap_or("null"),
        )
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::ConnectionTestFailed,
                format_agent_parse_open_failed(e),
            )
        })?;

        Ok(Self {
            process,
            session_id: parsed.session_id,
            db_type: params.db_type,
            broken: AtomicBool::new(false),
            last_warnings: StdMutex::new(Vec::new()),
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
                // Mark session broken on cancel/timeout/transport failure so dirty sessions never return to pool (P1-9)
                if !self.process.is_alive() {
                    self.broken.store(true, Ordering::Release);
                    evict_dead_process(&self.process).await;
                } else if matches!(err.code, ErrorCode::SqlCancelled | ErrorCode::SqlTimeout)
                    || matches!(err.status, 502 | 504)
                {
                    self.broken.store(true, Ordering::Release);
                }
                return Err(err);
            }
        };
        serde_json::from_str(val.as_deref().map(RawValue::get).unwrap_or("null")).map_err(|e| {
            self.broken.store(true, Ordering::Release);
            ZqlError::new(
                502,
                ErrorCode::ConnectionOperationFailed,
                format_agent_parse_method_failed(method, e),
            )
        })
    }
}

impl Drop for AgentSession {
    fn drop(&mut self) {
        self.process.touch();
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
                process.touch();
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
        Ok(convert_query_payload(resp))
    }

    async fn execute_query_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let wire_params = encode_agent_params(params);
        let resp: QueryResponsePayload = self
            .call(
                "session.query",
                json!({
                    "sessionId": self.session_id,
                    "sql": sql,
                    "params": wire_params,
                    "maxRows": max_rows,
                    "timeoutSecs": timeout_secs.max(1),
                }),
                timeout_secs.max(1),
                Some(cancel),
            )
            .await?;
        Ok(convert_query_payload(resp))
    }

    async fn execute_multi_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let resp: QueryResponsePayload = self
            .call(
                "session.multi_query",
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
        Ok(convert_query_payload(resp))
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
        if !resp.warnings.is_empty()
            && let Ok(mut guard) = self.last_warnings.lock()
        {
            guard.extend(resp.warnings);
        }
        Ok(resp.affected_rows)
    }

    async fn execute_update_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let wire_params = encode_agent_params(params);
        let resp: UpdateResponsePayload = self
            .call(
                "session.update",
                json!({
                    "sessionId": self.session_id,
                    "sql": sql,
                    "params": wire_params,
                    "timeoutSecs": timeout_secs.max(1),
                }),
                timeout_secs.max(1),
                Some(cancel),
            )
            .await?;
        if !resp.warnings.is_empty()
            && let Ok(mut guard) = self.last_warnings.lock()
        {
            guard.extend(resp.warnings);
        }
        Ok(resp.affected_rows)
    }

    async fn clear_session_warnings(&self) {
        if let Ok(mut guard) = self.last_warnings.lock() {
            guard.clear();
        }
    }

    async fn drain_session_warnings(&self) -> Vec<String> {
        self.last_warnings
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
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
                METADATA_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.namespaces)
    }

    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let resp: ObjectsResponse = self
            .call(
                "session.list_objects",
                json!({
                    "sessionId": self.session_id,
                    "namespace": namespace,
                    "timeoutSecs": METADATA_RPC_TIMEOUT_SECS,
                }),
                METADATA_RPC_TIMEOUT_SECS,
                Some(CancellationToken::new()),
            )
            .await?;
        Ok(resp.objects)
    }

    async fn list_object_remarks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<HashMap<String, String>> {
        // Explicitly request remarks (`includeRemarks: true`) so JDBC Agent's Oracle/DM
        // table comment fallback (`fetchOracleTableComments`) is reachable on demand (P-05).
        let resp: ObjectsResponse = self
            .call(
                "session.list_objects",
                json!({
                    "sessionId": self.session_id,
                    "namespace": namespace,
                    "includeRemarks": true,
                    "timeoutSecs": METADATA_RPC_TIMEOUT_SECS,
                }),
                METADATA_RPC_TIMEOUT_SECS,
                Some(CancellationToken::new()),
            )
            .await?;
        Ok(resp
            .objects
            .into_iter()
            .filter_map(|obj| {
                let remarks = obj.remarks?.trim().to_string();
                (!remarks.is_empty()).then_some((obj.name, remarks))
            })
            .collect())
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
                METADATA_RPC_TIMEOUT_SECS,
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
                METADATA_RPC_TIMEOUT_SECS,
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
                METADATA_RPC_TIMEOUT_SECS,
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
        self.inspect_ddl_with_type(namespace, object_name, None)
            .await
    }

    async fn inspect_ddl_with_type(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        object_type: Option<&str>,
    ) -> ZqlResult<Option<String>> {
        let mut payload = json!({
            "sessionId": self.session_id,
            "namespace": namespace,
            "objectName": object_name,
        });
        if let Some(ot) = object_type.map(str::trim).filter(|s| !s.is_empty())
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("objectType".into(), Value::String(ot.to_string()));
        }
        let resp: DdlResponse = self
            .call(
                "session.inspect_ddl",
                payload,
                METADATA_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        Ok(resp.ddl)
    }

    async fn inspect_routine_parameters(
        &self,
        kind: SchemaObjectKind,
        namespace: Option<&str>,
        name: &str,
        specific_name: Option<&str>,
    ) -> ZqlResult<Option<Vec<RoutineParameterMeta>>> {
        let resp: RoutineParametersResponse = self
            .call(
                "session.inspect_routine_parameters",
                json!({
                    "sessionId": self.session_id,
                    "kind": routine_kind_str(kind),
                    "schemaName": namespace,
                    "name": name,
                    "specificName": specific_name,
                }),
                METADATA_RPC_TIMEOUT_SECS,
                None,
            )
            .await?;
        let params = resp
            .parameters
            .into_iter()
            .map(|p| RoutineParameterMeta {
                name: p.name,
                mode: parse_routine_param_mode(&p.mode),
                data_type: p.type_name,
                nullable: p.nullable,
                default_value: p.default_value,
                ordinal_position: usize::try_from(p.ordinal_position).unwrap_or(0),
                specific_name: p.specific_name,
                remarks: p.remarks,
            })
            .collect();
        Ok(Some(params))
    }

    async fn invoke_routine(
        &self,
        req: &AgentRoutineInvokeParams,
        cancel: CancellationToken,
    ) -> ZqlResult<Option<AgentRoutineInvokeResult>> {
        let wire_params: Vec<Value> = req
            .params
            .iter()
            .map(|p| {
                let mut obj = json!({
                    "name": p.name,
                    "mode": routine_param_mode_str(p.mode),
                    "value": p.value,
                });
                if let Some(ref st) = p.sql_type {
                    obj["sqlType"] = Value::String(st.clone());
                }
                if let Some(jt) = p.jdbc_type {
                    obj["jdbcType"] = Value::Number(jt.into());
                }
                obj
            })
            .collect();
        let timeout_secs = req.timeout_secs.max(1);
        let resp: RoutineInvokeResponsePayload = self
            .call(
                "session.invoke_routine",
                json!({
                    "sessionId": self.session_id,
                    "kind": routine_kind_str(req.kind),
                    "schemaName": req.schema_name,
                    "name": req.name,
                    "params": wire_params,
                    "maxRows": req.max_rows.max(1),
                    "timeoutSecs": timeout_secs,
                }),
                timeout_secs,
                Some(cancel),
            )
            .await?;
        let mut warnings = resp.warnings;
        let mut result_sets = Vec::with_capacity(resp.result_sets.len());
        for rs in resp.result_sets {
            for w in rs.warnings {
                if !w.trim().is_empty() && !warnings.contains(&w) {
                    warnings.push(w);
                }
            }
            result_sets.push(ExtraResultSet {
                name: rs.name,
                columns: rs.columns,
                rows: rs.rows,
                affected_rows: rs.affected_rows,
                has_more: rs.has_more,
            });
        }
        Ok(Some(AgentRoutineInvokeResult {
            elapsed_ms: resp.elapsed_ms,
            return_value: resp.return_value,
            out_params: resp
                .out_params
                .into_iter()
                .map(|o| (o.name, o.value))
                .collect(),
            result_sets,
            output_lines: resp.output_lines,
            warnings,
            affected_rows: resp.affected_rows,
        }))
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire) || !self.process.is_alive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use zql_core::DriverMode;

    #[cfg(unix)]
    #[tokio::test]
    async fn jdbc_reload_waits_for_opening_sessions() {
        let dir = std::env::temp_dir().join(format!("zql-reload-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("opening");
        let spec = AgentLaunchSpec {
            program: "python3".into(),
            args: vec![
                "-c".into(),
                r#"
import json, pathlib, sys, time
marker = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    req = json.loads(line)
    if req["method"] == "session.open":
        marker.touch()
        while marker.exists():
            time.sleep(.01)
    print(json.dumps({"id":req["id"],"result":{"sessionId":"test"}}), flush=True)
"#
                .into(),
                marker.display().to_string(),
            ],
            envs: vec![],
            driver_label: "mock".into(),
            jdbc_fingerprint: Some(jdbc_jars_fingerprint(&dir, &[])),
        };
        let params = ConnectParams {
            db_type: DbType::H2,
            jdbc_url: "jdbc:h2:mem:test".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::JdbcAgent,
            drivers_dir: Some(dir.clone()),
            readonly: false,
        };
        let before = spec.clone();
        let opening =
            tokio::spawn(async move { AgentSession::connect_with_spec(&before, &params).await });
        tokio::time::timeout(Duration::from_secs(3), async {
            while !marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("模拟代理未开始建连");
        std::fs::write(dir.join("new.jar"), b"test").unwrap();
        let after = AgentLaunchSpec {
            jdbc_fingerprint: Some(jdbc_jars_fingerprint(&dir, &[])),
            ..spec
        };
        let concurrent = get_or_spawn_process(&after).await.unwrap();
        std::fs::remove_file(&marker).unwrap();
        let session = opening.await.unwrap().unwrap();
        assert!(Arc::ptr_eq(&concurrent, &session.process));
        let old = Arc::downgrade(&concurrent);
        drop(session);
        drop(concurrent);
        tokio::time::timeout(Duration::from_secs(4), async {
            while old.strong_count() > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let replacement = get_or_spawn_process(&after).await.unwrap();
        assert!(old.upgrade().is_none());
        assert_eq!(replacement.jdbc_fingerprint, after.jdbc_fingerprint);
        replacement.shutdown().await;
        evict_dead_process(&replacement).await;
        std::fs::remove_dir_all(dir).unwrap();
    }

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
        if "sessionId" in p:
            res = {"ok": True}
        else:
            res = {
                "ok": True,
                "agent": "zql-agent-oracle",
                "protocolVersion": "2.0",
                "supportedDbTypes": ["oracle", "oceanbase-oracle"],
                "capabilities": {"multiResultSets": True, "invokeRoutine": True}
            }
    elif m == "session.server_info":
        res = {
            "dbType": "oracle",
            "productName": "Oracle Mock",
            "productVersion": "19c",
            "driverName": "mock-agent",
            "currentNamespace": "HR",
            "currentUser": "SYSTEM"
        }
    elif m in ("session.query", "session.multi_query"):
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
            "warnings": ["ORA-00000: sample warning"],
            "extraResultSets": [{
                "name": "ResultSet #2",
                "columns": [{
                    "key": "NAME", "label": "NAME", "typeName": "VARCHAR2",
                    "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False
                }],
                "rows": [["Alice"]],
                "affectedRows": 0,
                "hasMore": False,
                "warnings": []
            }] if m == "session.multi_query" else []
        }
    elif m == "session.inspect_ddl":
        ot = p.get("objectType", "TABLE")
        res = {"ddl": f"CREATE {ot} {p.get('objectName')} AS SELECT 1 FROM DUAL"}
    elif m == "session.inspect_routine_parameters":
        res = {
            "parameters": [
                {"name": "P_ID", "mode": "IN", "typeName": "NUMBER", "jdbcType": 2, "ordinalPosition": 1, "nullable": False, "specificName": None, "remarks": "user id"},
                {"name": "P_OUT", "mode": "OUT", "typeName": "VARCHAR2", "jdbcType": 12, "ordinalPosition": 2, "nullable": True, "specificName": None, "remarks": None},
                {"name": "P_CUR", "mode": "OUT", "typeName": "SYS_REFCURSOR", "jdbcType": -10, "ordinalPosition": 3, "nullable": True, "specificName": None, "remarks": None}
            ]
        }
    elif m == "session.invoke_routine":
        res = {
            "elapsedMs": 7,
            "returnValue": None,
            "outParams": [{"name": "P_OUT", "value": "OK"}],
            "resultSets": [{
                "name": "P_CUR",
                "columns": [{"key": "VAL", "label": "VAL", "typeName": "VARCHAR2", "nullable": True, "sourceTable": None, "sourceColumn": None, "editable": False}],
                "rows": [["cursor_row"]],
                "affectedRows": 0,
                "hasMore": False,
                "warnings": []
            }],
            "outputLines": ["DBMS_OUTPUT line 1"],
            "warnings": ["SQLWarning 1"],
            "affectedRows": 0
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
            readonly: false,
        };

        // Sessionless capability probe via session.ping
        let probe = AgentSession::probe_binary(&script_path).await.unwrap();
        assert!(probe.ok);
        assert_eq!(probe.agent.as_deref(), Some("zql-agent-oracle"));
        assert_eq!(probe.protocol_version.as_deref(), Some("2.0"));
        assert!(probe.supported_db_types.contains(&"oracle".to_string()));

        let sess = AgentSession::connect_binary(&script_path, &params)
            .await
            .unwrap();
        sess.ping().await.unwrap();
        let info = sess.server_info().await.unwrap();
        assert_eq!(info.product_name, "Oracle Mock");
        assert_eq!(info.db_type, DbType::Oracle);
        assert_eq!(sess.list_namespaces().await.unwrap(), vec!["HR", "SALES"]);
        assert_eq!(
            sess.current_namespace().await.unwrap().as_deref(),
            Some("HR")
        );

        let q = sess
            .execute_query("SELECT 1 FROM DUAL", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(q.rows.len(), 2);
        assert_eq!(q.rows[0][0], CellValue::Int(1));
        assert_eq!(q.warnings, vec!["ORA-00000: sample warning"]);

        // Multi-result set RPC
        let mq = sess
            .execute_multi_query("SELECT 1 FROM DUAL", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(mq.extra_result_sets.len(), 1);
        assert_eq!(
            mq.extra_result_sets[0].name.as_deref(),
            Some("ResultSet #2")
        );
        assert_eq!(
            mq.extra_result_sets[0].rows[0][0],
            CellValue::String("Alice".into())
        );

        // inspect_ddl with objectType
        let ddl = sess
            .inspect_ddl_with_type(Some("HR"), "V_EMP", Some("VIEW"))
            .await
            .unwrap()
            .unwrap();
        assert!(ddl.contains("CREATE VIEW V_EMP"));

        // inspect_routine_parameters RPC
        let rparams = sess
            .inspect_routine_parameters(SchemaObjectKind::Procedure, Some("HR"), "SP_DEMO", None)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rparams.len(), 3);
        assert_eq!(rparams[0].mode, RoutineParameterMode::In);
        assert_eq!(rparams[1].mode, RoutineParameterMode::Out);
        assert_eq!(rparams[2].data_type, "SYS_REFCURSOR");

        // invoke_routine RPC
        let invoked = sess
            .invoke_routine(
                &AgentRoutineInvokeParams {
                    kind: SchemaObjectKind::Procedure,
                    schema_name: Some("HR".into()),
                    name: "SP_DEMO".into(),
                    params: vec![super::super::AgentRoutineParam {
                        name: "P_ID".into(),
                        mode: RoutineParameterMode::In,
                        value: CellValue::Int(42),
                        sql_type: Some("NUMBER".into()),
                        jdbc_type: None,
                    }],
                    max_rows: 100,
                    timeout_secs: 5,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            invoked.out_params,
            vec![("P_OUT".into(), CellValue::String("OK".into()))]
        );
        assert_eq!(invoked.result_sets.len(), 1);
        assert_eq!(invoked.output_lines, vec!["DBMS_OUTPUT line 1"]);
        assert_eq!(invoked.warnings, vec!["SQLWarning 1"]);

        let upd = sess
            .execute_update(
                "UPDATE t SET a = ?",
                &[CellValue::Int(9)],
                5,
                CancellationToken::new(),
            )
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
        // Cancelled query must mark AgentSession broken even when agent process stays alive (P1-9)
        assert!(sess.is_broken());

        drop(sess);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_list_object_remarks_passes_include_remarks_true() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-remarks-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("remarks-agent.py");
        let script = r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {})
    if m == "session.open":
        res = {"sessionId": "remarks-sess-1"}
    elif m == "session.list_objects":
        if p.get("includeRemarks") is True:
            res = {"objects": [
                {"schemaName": "HR", "name": "EMPLOYEES", "objectType": "TABLE", "remarks": "Employee master"},
                {"schemaName": "HR", "name": "EMPTY_NOTE", "objectType": "TABLE", "remarks": ""}
            ]}
        else:
            res = {"objects": [
                {"schemaName": "HR", "name": "EMPLOYEES", "objectType": "TABLE", "remarks": None}
            ]}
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
            jdbc_url: "jdbc:oracle:thin:@//localhost:1521/ORCL".into(),
            username: "hr".into(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::ExternalAgent,
            drivers_dir: Some(dir.clone()),
            readonly: false,
        };
        let sess = AgentSession::connect_binary(&script_path, &params)
            .await
            .unwrap();
        let fast = sess.list_objects(Some("HR")).await.unwrap();
        assert_eq!(fast.len(), 1);
        assert!(fast[0].remarks.is_none());

        let remarks = sess.list_object_remarks(Some("HR")).await.unwrap();
        assert_eq!(
            remarks.get("EMPLOYEES").map(String::as_str),
            Some("Employee master")
        );
        assert!(!remarks.contains_key("EMPTY_NOTE"));

        let proc_arc = sess.process.clone();
        drop(sess);
        proc_arc.shutdown().await;
        evict_dead_process(&proc_arc).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_stdin_write_timeout_terminates_stalled_process_without_deadlock() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-stall-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("stall-agent.py");
        // Never reads stdin after startup; sleeps so a large payload fills OS pipe buffer and stalls write_all
        let script = r#"#!/usr/bin/env python3
import time
time.sleep(30)
"#;
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let spec = AgentLaunchSpec {
            program: script_path.clone(),
            args: vec![],
            envs: vec![],
            driver_label: "stall-mock".into(),
            jdbc_fingerprint: None,
        };
        let process = AgentProcess::spawn(&spec).await.unwrap();
        // Send a 2 MiB payload to saturate macOS/Linux pipe buffer with 1s timeout
        let huge = "x".repeat(2 * 1024 * 1024);
        let err = tokio::time::timeout(
            Duration::from_secs(4),
            process.request_raw("session.query", json!({ "sql": huge }), 1, None),
        )
        .await
        .expect("stdin write must time out rather than deadlock")
        .unwrap_err();
        assert!(matches!(
            err.code,
            ErrorCode::SqlTimeout | ErrorCode::ConnectionOperationFailed
        ));
        assert!(!process.is_alive());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn idle_agent_reaper_preserves_active_sessions_and_evicts_idle_process() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("zql-idle-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("idle-agent.py");
        let script = r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    if m == "session.open":
        res = {"sessionId": "idle-sess-1"}
    else:
        res = {"ok": True, "agent": "idle-mock", "protocolVersion": "2.0", "supportedDbTypes": ["h2"]}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}) + "\n")
    sys.stdout.flush()
"#;
        std::fs::write(&script_path, script).unwrap();
        let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script_path, perms).unwrap();

        let params = ConnectParams {
            db_type: DbType::H2,
            jdbc_url: "jdbc:h2:mem:idle_test".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::ExternalAgent,
            drivers_dir: Some(dir.clone()),
            readonly: false,
        };

        let sess = AgentSession::connect_binary(&script_path, &params)
            .await
            .unwrap();
        let proc_weak = Arc::downgrade(&sess.process);

        // While session is live, strong_count > 1 so even zero-TTL reaper must NOT kill it
        tokio::time::sleep(Duration::from_millis(20)).await;
        reap_idle_agents(Duration::from_millis(5)).await;
        assert!(
            proc_weak.upgrade().is_some_and(|p| p.is_alive()),
            "active session must keep agent process alive"
        );

        // Drop session and wait for async session.close to release its Arc lease
        drop(sess);
        tokio::time::timeout(Duration::from_secs(3), async {
            while proc_weak.strong_count() > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("session.close lease should finish");

        tokio::time::sleep(Duration::from_millis(30)).await;
        let reaped = reap_idle_agents(Duration::from_millis(15)).await;
        assert!(reaped >= 1, "idle agent process should be reaped");
        assert!(
            proc_weak.upgrade().is_none(),
            "reaped agent process Arc must be dropped from pool"
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn agent_forwards_locale_param_and_zql_lang_without_duplicating_process() {
        use std::future::Future;
        use std::os::unix::fs::PermissionsExt;
        use std::pin::Pin;
        use std::task::{Context, Poll};
        use zql_core::i18n::{Locale, with_locale};

        struct WithLocaleFuture<F> {
            locale: Locale,
            future: Pin<Box<F>>,
        }
        impl<F: Future> Future for WithLocaleFuture<F> {
            type Output = F::Output;
            fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                let locale = self.locale;
                with_locale(locale, || self.future.as_mut().poll(cx))
            }
        }
        fn run_in_locale<F: Future>(locale: Locale, fut: F) -> WithLocaleFuture<F> {
            WithLocaleFuture {
                locale,
                future: Box::pin(fut),
            }
        }

        let dir = std::env::temp_dir().join(format!("zql-locale-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("locale-agent.py");
        let script = r#"#!/usr/bin/env python3
import json, os, sys
pid = os.getpid()
zql_lang = os.environ.get("ZQL_LANG", "")
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    req = json.loads(raw)
    rid = req.get("id")
    m = req.get("method")
    p = req.get("params", {})
    if m == "session.open":
        res = {"sessionId": "locale-sess-1"}
    elif m == "session.query":
        res = {
            "columns": [
                {"key": "LOCALE", "label": "LOCALE", "typeName": "VARCHAR", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False},
                {"key": "ENV_LANG", "label": "ENV_LANG", "typeName": "VARCHAR", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False},
                {"key": "PID", "label": "PID", "typeName": "INT", "nullable": False, "sourceTable": None, "sourceColumn": None, "editable": False}
            ],
            "rows": [[p.get("locale", ""), zql_lang, pid]],
            "affectedRows": 0,
            "hasMore": False,
            "warnings": []
        }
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
            db_type: DbType::H2,
            jdbc_url: "jdbc:h2:mem:locale_test".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::ExternalAgent,
            drivers_dir: Some(dir.clone()),
            readonly: false,
        };

        let sess = run_in_locale(
            Locale::ZhTw,
            AgentSession::connect_binary(&script_path, &params),
        )
        .await
        .unwrap();
        let mut observed_pids = Vec::new();
        for &loc in Locale::ALL {
            let res = run_in_locale(
                loc,
                sess.execute_query("SELECT 1", &[], 10, 5, CancellationToken::new()),
            )
            .await
            .unwrap();
            assert_eq!(res.rows[0][0], CellValue::String(loc.code().into()));
            assert_eq!(res.rows[0][1], CellValue::String("zh-TW".into()));
            observed_pids.push(res.rows[0][2].clone());
        }
        assert!(observed_pids.iter().all(|p| p == &observed_pids[0]));

        // Opening another session under a different locale must reuse the same pooled process
        let sess_en = run_in_locale(
            Locale::En,
            AgentSession::connect_binary(&script_path, &params),
        )
        .await
        .unwrap();
        assert!(Arc::ptr_eq(&sess.process, &sess_en.process));

        let proc_arc = sess.process.clone();
        drop(sess);
        drop(sess_en);
        proc_arc.shutdown().await;
        evict_dead_process(&proc_arc).await;
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn agent_binary_protocol_encodes_zql_bytes_and_decodes_binary_cells_bitmap() {
        let encoded = encode_agent_params(&[
            DbParam::Cell(CellValue::Int(7)),
            DbParam::Bytes(vec![0xAB, 0xCD]),
            DbParam::Bytes(Vec::new()),
            DbParam::Cell(CellValue::from("0xABCD")),
        ]);
        assert_eq!(encoded[0], json!(7));
        assert_eq!(encoded[1], json!({"$zqlBytes": "q80="}));
        assert_eq!(encoded[2], json!({"$zqlBytes": ""}));
        assert_eq!(encoded[3], json!("0xABCD"));

        let payload: QueryResponsePayload = serde_json::from_value(json!({
            "columns": [
                {"key": "id", "label": "id", "typeName": "INTEGER", "nullable": false, "sourceTable": null, "sourceColumn": null, "editable": false},
                {"key": "data", "label": "data", "typeName": "BLOB", "nullable": true, "sourceTable": null, "sourceColumn": null, "editable": false}
            ],
            "rows": [
                [1, "0xABCD"],
                [2, "0x"]
            ],
            "affectedRows": 0,
            "hasMore": false,
            "warnings": [],
            "binaryCells": [1, 3]
        }))
        .unwrap();
        let raw = convert_query_payload(payload);
        assert!(!raw.is_binary_cell(0, 0));
        assert!(raw.is_binary_cell(0, 1));
        assert!(!raw.is_binary_cell(1, 0));
        assert!(raw.is_binary_cell(1, 1));

        // Omitting binaryCells stays backward-compatible with zero allocation
        let legacy_payload: QueryResponsePayload = serde_json::from_value(json!({
            "columns": [
                {"key": "id", "label": "id", "typeName": "INTEGER", "nullable": false, "sourceTable": null, "sourceColumn": null, "editable": false}
            ],
            "rows": [[1]],
            "affectedRows": 0,
            "hasMore": false,
            "warnings": []
        }))
        .unwrap();
        let legacy_raw = convert_query_payload(legacy_payload);
        assert!(legacy_raw.binary_cells.is_none());
        assert!(!legacy_raw.is_binary_cell(0, 0));
    }
}
