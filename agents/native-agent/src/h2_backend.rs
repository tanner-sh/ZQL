//! Tier 2 H2 standalone native backend (`zql-agent-h2`).
//!
//! - Connects natively to H2 PostgreSQL Wire Server (`pgServer`, `jdbc:postgresql://...`,
//!   `postgres://...`, or `jdbc:h2:pg://...`) via `tokio-postgres` without requiring JVM.
//! - For embedded file/mem URLs (`jdbc:h2:mem:...`, `jdbc:h2:file:...`) and native H2 TCP URLs,
//!   provides clear, structured HTTP 501 guidance to either enable H2 `-pg` server or route via
//!   Tier 3 `zql-jdbc-agent` (`h2-*.jar`).

use crate::i18n::{self, Locale};
#[cfg(feature = "h2")]
use crate::protocol::{
    CellValue, ColumnInfo, DatabaseServerInfo, ForeignKeyInfo, IndexInfo, QueryResponsePayload,
    RawObjectSummary, ResultColumn, ResultSetPayload, RoutineInvokeParams, RoutineInvokeResult,
    RoutineParameterInfo, UpdateResponsePayload,
};
use crate::protocol::{OpenSessionRequest, RpcError, RpcResult};
use crate::server::{AgentBackend, AgentSessionHandle};
use crate::sql_util::format_host_port;
#[cfg(feature = "h2")]
use crate::sql_util::{
    PlaceholderStyle, format_qualified_routine_name, inline_pg_dollar_params,
    namespace_candidates, quote_double_ident, quote_sql_literal, rewrite_qmark_placeholders,
};
use crate::url::{H2Endpoint, parse_h2_url_for};
use async_trait::async_trait;
#[cfg(feature = "h2")]
use futures_core::Stream;
use serde_json::{Value, json};
use std::collections::HashMap;
#[cfg(feature = "h2")]
use std::collections::HashSet;
#[cfg(feature = "h2")]
use std::error::Error as StdError;
use std::sync::Arc;
use std::time::Duration;
#[cfg(feature = "h2")]
use std::time::Instant;
use tokio::net::TcpStream;
#[cfg(feature = "h2")]
use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};
#[cfg(feature = "h2")]
use tokio_postgres::{CancelToken, Client, NoTls, Row, SimpleQueryMessage};
#[cfg(feature = "h2")]
use tokio_util::sync::CancellationToken;
#[cfg(feature = "h2")]
use uuid::Uuid;

#[cfg(feature = "h2")]
const CANCEL_QUERY_TIMEOUT: Duration = Duration::from_secs(3);
#[cfg(feature = "h2")]
const PG_EPOCH_UNIX_DAYS: i64 = 10_957; // Days between 1970-01-01 and 2000-01-01
#[cfg(feature = "h2")]
const USEC_PER_SEC: i64 = 1_000_000;
#[cfg(feature = "h2")]
const USEC_PER_DAY: i64 = 86_400 * USEC_PER_SEC;

#[derive(Default)]
pub struct H2AgentBackend;

impl H2AgentBackend {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl AgentBackend for H2AgentBackend {
    fn agent_name(&self) -> &'static str {
        "zql-agent-h2"
    }

    fn supported_db_types(&self) -> &'static [&'static str] {
        &["h2"]
    }

    fn runtime_capabilities(&self) -> Value {
        json!({
            "pgWireLive": cfg!(feature = "h2"),
            "embeddedModeGuidance": true,
            "nativeCancel": cfg!(feature = "h2"),
            "multiResultSet": false,
            "invokeRoutine": cfg!(feature = "h2"),
            "inspectRoutineParameters": cfg!(feature = "h2"),
        })
    }

    async fn open_session(&self, req: OpenSessionRequest) -> RpcResult<Arc<dyn AgentSessionHandle>> {
        let locale = Locale::parse_optional(req.locale.as_deref())
            .unwrap_or_else(i18n::current_locale);
        let ep = parse_h2_url_for(&req.jdbc_url, locale).map_err(RpcError::bad_request)?;
        match ep {
            H2Endpoint::PgWire {
                host,
                port,
                database,
                params,
            } => {
                if let Some(requested_tls) = requested_tls_mode(&params) {
                    return Err(RpcError::not_implemented(i18n::h2_tls_unsupported(
                        locale,
                        &requested_tls,
                    )));
                }
                #[cfg(feature = "h2")]
                {
                    let sess = H2PgSession::connect(&host, port, &database, &req, locale).await?;
                    Ok(Arc::new(sess))
                }
                #[cfg(not(feature = "h2"))]
                {
                    Err(RpcError::not_implemented_with_details(
                        i18n::h2_diagnostic_no_h2_feature(locale, &host, port, &database),
                        json!({
                            "dbType": "h2",
                            "mode": "pg-wire",
                            "featureRequired": "h2",
                            "recommendedFallback": "jdbc-agent (h2-*.jar)",
                        }),
                    ))
                }
            }
            H2Endpoint::TcpServer { host, port, path } => {
                let addr = format_host_port(&host, port);
                let tcp_note = match tokio::time::timeout(
                    Duration::from_secs(req.connect_timeout_secs.clamp(1, 5)),
                    TcpStream::connect((host.as_str(), port)),
                )
                .await
                {
                    Ok(Ok(_)) => i18n::h2_tcp_reachable(locale, &addr),
                    Ok(Err(e)) => i18n::h2_tcp_unreachable(locale, &addr, &e),
                    Err(_) => i18n::h2_tcp_timeout(locale, &addr),
                };
                Err(RpcError::not_implemented_with_details(
                    i18n::h2_tcp_guidance(locale, &addr, &host, &path, &tcp_note),
                    json!({
                        "dbType": "h2",
                        "mode": "tcp",
                        "tcpProbe": tcp_note,
                        "suggestedPgUrl": format!("jdbc:postgresql://{}/{path}", format_host_port(&host, 5435)),
                        "recommendedFallback": "jdbc-agent (h2-*.jar)",
                    }),
                ))
            }
            H2Endpoint::Embedded { mode, target } => Err(RpcError::not_implemented_with_details(
                i18n::h2_embedded_guidance(locale, &mode, &target),
                json!({
                    "dbType": "h2",
                    "mode": mode,
                    "target": target,
                    "recommendedFallback": "jdbc-agent (h2-*.jar)",
                    "pgServerHint": "java -cp h2-*.jar org.h2.tools.Server -pg -pgAllowOthers",
                }),
            )),
        }
    }
}

#[cfg(feature = "h2")]
pub struct H2PgSession {
    client: Arc<Client>,
    cancel_token: CancelToken,
    username: String,
    default_schema: Option<String>,
    integer_datetimes: bool,
    binary_text_output: bool,
}

#[cfg(feature = "h2")]
impl H2PgSession {
    async fn connect(
        host: &str,
        port: u16,
        database: &str,
        req: &OpenSessionRequest,
        locale: Locale,
    ) -> RpcResult<Self> {
        let mut cfg = tokio_postgres::Config::new();
        cfg.host(host);
        cfg.port(port);
        if !database.is_empty() {
            cfg.dbname(database);
        }
        if !req.username.is_empty() {
            cfg.user(&req.username);
        }
        // Always set password (even empty string) so H2 PG Server's AuthenticationCleartextPassword
        // succeeds for default H2 accounts such as `sa` with an empty password.
        cfg.password(&req.password);
        cfg.connect_timeout(Duration::from_secs(req.connect_timeout_secs.max(1)));

        let (client, connection) = cfg.connect(NoTls).await.map_err(|e| {
            RpcError::bad_gateway(i18n::h2_pg_connect_failed(
                locale,
                host,
                port,
                &format_pg_error(&e),
            ))
        })?;

        let cancel_token = client.cancel_token();
        tokio::spawn(async move {
            let _ = connection.await;
        });

        let client = Arc::new(client);
        let integer_datetimes = probe_integer_datetimes(&client).await;
        let binary_text_output = probe_binary_text_output(&client).await;

        let sess = Self {
            client,
            cancel_token,
            username: req.username.clone(),
            default_schema: req.default_schema.clone(),
            integer_datetimes,
            binary_text_output,
        };

        if let Some(ns) = req.default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            sess.activate_namespace(ns).await.map_err(|err| {
                RpcError::bad_gateway(i18n::h2_default_schema_failed(locale, ns, &err.message))
            })?;
        }
        Ok(sess)
    }

    async fn send_cancel_bounded(&self) {
        let _ = tokio::time::timeout(CANCEL_QUERY_TIMEOUT, self.cancel_token.cancel_query(NoTls)).await;
    }

    /// Execute a metadata query using PostgreSQL Simple Query Protocol (text format),
    /// which H2 `PgServerThread` supports for all column types (including `VARCHAR`/`TEXT`/`UUID`
    /// where H2 rejects binary output format in Extended Query Protocol).
    async fn query_simple_rows(&self, sql: &str) -> RpcResult<Vec<Vec<Option<String>>>> {
        let msgs = self
            .client
            .simple_query(sql)
            .await
            .map_err(|e| RpcError::sql_error(format_pg_error(&e)))?;
        let mut out = Vec::new();
        for msg in msgs {
            if let SimpleQueryMessage::Row(row) = msg {
                let mut cells = Vec::with_capacity(row.len());
                for idx in 0..row.len() {
                    cells.push(row.get(idx).map(str::to_string));
                }
                out.push(cells);
            }
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_simple_query_streaming(
        &self,
        raw_sql: &str,
        rewritten_sql: &str,
        params: &[CellValue],
        col_types: &[Type],
        max_rows: usize,
        timeout_secs: u64,
        deadline: tokio::time::Instant,
        cancel: &CancellationToken,
        locale: Locale,
    ) -> RpcResult<(Vec<Vec<CellValue>>, bool)> {
        let exec_sql = if params.is_empty() {
            raw_sql.to_string()
        } else {
            inline_pg_dollar_params(rewritten_sql, params)?
        };
        let simple_fut = async {
            let stream = self
                .client
                .simple_query_raw(&exec_sql)
                .await
                .map_err(|e| RpcError::sql_error(format_pg_error(&e)))?;
            let mut stream = std::pin::pin!(stream);
            let mut rows =
                Vec::with_capacity(if max_rows > 0 { max_rows.min(4096) } else { 0 });
            let mut has_more = false;
            while let Some(item) =
                std::future::poll_fn(|cx| Stream::poll_next(stream.as_mut(), cx)).await
            {
                if let SimpleQueryMessage::Row(row) =
                    item.map_err(|e| RpcError::sql_error(format_pg_error(&e)))?
                {
                    if max_rows > 0 && rows.len() >= max_rows {
                        has_more = true;
                        break;
                    }
                    rows.push(decode_simple_pg_row(&row, col_types));
                }
            }
            Ok::<_, RpcError>((rows, has_more))
        };
        tokio::select! {
            res = simple_fut => res,
            _ = cancel.cancelled() => {
                self.send_cancel_bounded().await;
                Err(RpcError::cancelled(i18n::sql_cancelled(locale)))
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.send_cancel_bounded().await;
                Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)))
            }
        }
    }

    async fn run_cancellable<T, F>(
        &self,
        timeout_secs: u64,
        cancel: CancellationToken,
        fut: F,
    ) -> RpcResult<T>
    where
        F: std::future::Future<Output = Result<T, tokio_postgres::Error>>,
    {
        let locale = i18n::current_locale();
        let timeout = Duration::from_secs(timeout_secs.max(1));
        tokio::select! {
            res = fut => res.map_err(|e| RpcError::sql_error(format_pg_error(&e))),
            _ = cancel.cancelled() => {
                self.send_cancel_bounded().await;
                Err(RpcError::cancelled(i18n::sql_cancelled(locale)))
            }
            _ = tokio::time::sleep(timeout) => {
                self.send_cancel_bounded().await;
                Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)))
            }
        }
    }
}

#[cfg(feature = "h2")]
#[async_trait]
impl AgentSessionHandle for H2PgSession {
    async fn ping(&self) -> RpcResult<()> {
        let locale = i18n::current_locale();
        self.client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| RpcError::bad_gateway(i18n::h2_pg_ping_failed(locale, &format_pg_error(&e))))?;
        Ok(())
    }

    async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
        let ver = self
            .query_simple_rows("SELECT version()")
            .await
            .ok()
            .and_then(|rows| rows.into_iter().next())
            .and_then(|r| r.into_iter().next().flatten())
            .unwrap_or_else(|| "H2 PostgreSQL Wire".into());
        let cur_ns = self.current_namespace().await.ok().flatten();
        Ok(DatabaseServerInfo {
            db_type: "h2".into(),
            product_name: "H2 (PostgreSQL Wire)".into(),
            product_version: ver,
            driver_name: "zql-agent-h2 (tokio-postgres)".into(),
            current_namespace: cur_ns.or_else(|| self.default_schema.clone()),
            current_user: Some(self.username.clone()),
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> RpcResult<QueryResponsePayload> {
        let locale = i18n::current_locale();
        let rewritten = rewrite_qmark_placeholders(sql, PlaceholderStyle::PgDollar, false);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));

        let stmt = tokio::select! {
            res = self.client.prepare(&rewritten) => res.map_err(|e| RpcError::sql_error(format_pg_error(&e)))?,
            _ = cancel.cancelled() => {
                self.send_cancel_bounded().await;
                return Err(RpcError::cancelled(i18n::sql_cancelled(locale)));
            }
            _ = tokio::time::sleep_until(deadline) => {
                self.send_cancel_bounded().await;
                return Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)));
            }
        };

        let owned = OwnedPgParams::from_cells(params, stmt.params())?;
        let refs = owned.as_refs();
        let columns = build_pg_columns(stmt.columns());
        let integer_datetimes = self.integer_datetimes;
        let col_types: Vec<Type> = stmt.columns().iter().map(|c| c.type_().clone()).collect();

        // When connected to H2 PG Server (`!self.binary_text_output`) and the result schema
        // contains any column type H2 refuses to serialize in binary format (e.g. VARCHAR/TEXT/UUID),
        // route directly to streaming Simple Query Protocol BEFORE executing `query_raw` so
        // side-effecting routines (`CALL ...` / `SELECT fn(...)`) or DML `RETURNING` never execute twice.
        let prefer_simple_text = !self.binary_text_output
            && !col_types.iter().all(type_supports_h2_binary_output);

        let (rows, has_more) = if prefer_simple_text {
            self.execute_simple_query_streaming(
                sql,
                &rewritten,
                params,
                &col_types,
                max_rows,
                timeout_secs,
                deadline,
                &cancel,
                locale,
            )
            .await?
        } else {
            let stream_fut = async {
                let stream = self
                    .client
                    .query_raw(&stmt, refs.iter().copied())
                    .await
                    .map_err(|e| RpcError::sql_error(format_pg_error(&e)))?;
                let mut stream = std::pin::pin!(stream);
                let mut rows =
                    Vec::with_capacity(if max_rows > 0 { max_rows.min(4096) } else { 0 });
                let mut has_more = false;
                while let Some(item) =
                    std::future::poll_fn(|cx| Stream::poll_next(stream.as_mut(), cx)).await
                {
                    let row = item.map_err(|e| RpcError::sql_error(format_pg_error(&e)))?;
                    if max_rows > 0 && rows.len() >= max_rows {
                        has_more = true;
                        break;
                    }
                    rows.push(decode_pg_row(&row, integer_datetimes, locale)?);
                }
                Ok::<_, RpcError>((rows, has_more))
            };

            let binary_res = tokio::select! {
                res = stream_fut => res,
                _ = cancel.cancelled() => {
                    self.send_cancel_bounded().await;
                    return Err(RpcError::cancelled(i18n::sql_cancelled(locale)));
                }
                _ = tokio::time::sleep_until(deadline) => {
                    self.send_cancel_bounded().await;
                    return Err(RpcError::timeout(i18n::sql_timeout(locale, timeout_secs)));
                }
            };

            match binary_res {
                Ok(pair) => pair,
                Err(err) if err.message.contains("output binary format is undefined") => {
                    self.execute_simple_query_streaming(
                        sql,
                        &rewritten,
                        params,
                        &col_types,
                        max_rows,
                        timeout_secs,
                        deadline,
                        &cancel,
                        locale,
                    )
                    .await?
                }
                Err(err) => return Err(err),
            }
        };

        Ok(QueryResponsePayload {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings: vec![],
            extra_result_sets: vec![],
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> RpcResult<UpdateResponsePayload> {
        let rewritten = rewrite_qmark_placeholders(sql, PlaceholderStyle::PgDollar, false);
        let stmt = self
            .run_cancellable(timeout_secs, cancel.clone(), self.client.prepare(&rewritten))
            .await?;
        let owned = OwnedPgParams::from_cells(params, stmt.params())?;
        let refs = owned.as_refs();
        let affected = self
            .run_cancellable(timeout_secs, cancel, self.client.execute(&stmt, &refs))
            .await?;
        Ok(UpdateResponsePayload {
            affected_rows: affected as i64,
            warnings: vec![],
        })
    }

    async fn execute_batch(&self, sql: &str) -> RpcResult<()> {
        self.client
            .batch_execute(sql)
            .await
            .map_err(|e| RpcError::sql_error(format_pg_error(&e)))
    }

    async fn begin_transaction(&self) -> RpcResult<()> {
        self.execute_batch("BEGIN").await
    }

    async fn commit_transaction(&self) -> RpcResult<()> {
        self.execute_batch("COMMIT").await
    }

    async fn rollback_transaction(&self) -> RpcResult<()> {
        self.execute_batch("ROLLBACK").await
    }

    async fn current_namespace(&self) -> RpcResult<Option<String>> {
        let rows = self.query_simple_rows("SELECT current_schema()").await?;
        Ok(rows
            .into_iter()
            .next()
            .and_then(|r| r.into_iter().next().flatten()))
    }

    async fn activate_namespace(&self, namespace: &str) -> RpcResult<()> {
        let trimmed = namespace.trim();
        let explicitly_quoted =
            trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"');
        let candidates = namespace_candidates(namespace, true);
        if candidates.is_empty() {
            return Ok(());
        }
        let mut last_err = None;
        for candidate in candidates {
            let quoted = quote_double_ident(&candidate);
            match self
                .client
                .batch_execute(&format!("SET SCHEMA {quoted}"))
                .await
            {
                Ok(()) => return Ok(()),
                Err(schema_err) => {
                    last_err = Some(format_pg_error(&schema_err));
                    // Fallback for PostgreSQL-compatible endpoints without `SET SCHEMA`,
                    // verifying that `current_schema()` actually resolved to the target schema
                    // (since `SET search_path` silently accepts non-existent schema names).
                    if self
                        .client
                        .batch_execute(&format!("SET search_path TO {quoted}"))
                        .await
                        .is_ok()
                        && let Ok(Some(actual)) = self.current_namespace().await
                    {
                        let matched = if explicitly_quoted {
                            actual == candidate
                        } else {
                            actual.eq_ignore_ascii_case(&candidate)
                        };
                        if matched {
                            return Ok(());
                        }
                    }
                }
            }
        }
        Err(RpcError::sql_error(last_err.unwrap_or_else(|| {
            format!("schema \"{trimmed}\" does not exist")
        })))
    }

    async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
        let rows = self
            .query_simple_rows(
                "SELECT schema_name FROM information_schema.schemata ORDER BY schema_name",
            )
            .await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .collect())
    }

    async fn list_objects(&self, namespace: Option<&str>) -> RpcResult<Vec<RawObjectSummary>> {
        let schema = match namespace {
            Some(ns) => ns.to_string(),
            None => self
                .current_namespace()
                .await?
                .unwrap_or_else(|| "PUBLIC".into()),
        };
        let schema_lit = quote_sql_literal(&schema)?;
        let sql = format!(
            "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE UPPER(table_schema) = UPPER({schema_lit}) ORDER BY table_name"
        );
        let rows = self.query_simple_rows(&sql).await?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let raw_type = r
                    .get(2)
                    .and_then(|v| v.as_deref())
                    .unwrap_or("TABLE")
                    .to_ascii_uppercase();
                let obj_type = if raw_type.contains("VIEW") {
                    "VIEW"
                } else {
                    "TABLE"
                };
                Some(RawObjectSummary {
                    schema_name: r.first().cloned().flatten(),
                    name: r.get(1).cloned().flatten()?,
                    object_type: obj_type.into(),
                    remarks: None,
                })
            })
            .collect())
    }

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<ColumnInfo>> {
        let schema = match namespace {
            Some(ns) => ns.to_string(),
            None => self
                .current_namespace()
                .await?
                .unwrap_or_else(|| "PUBLIC".into()),
        };
        let schema_lit = quote_sql_literal(&schema)?;
        let table_lit = quote_sql_literal(table)?;

        let pk_sql = format!(
            "SELECT kcu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
             WHERE tc.constraint_type = 'PRIMARY KEY' \
               AND UPPER(tc.table_schema) = UPPER({schema_lit}) \
               AND UPPER(tc.table_name) = UPPER({table_lit})"
        );
        let pk_rows = self.query_simple_rows(&pk_sql).await.unwrap_or_default();
        let pks: HashSet<String> = pk_rows
            .into_iter()
            .filter_map(|r| r.into_iter().next().flatten())
            .collect();

        let cols_sql = format!(
            "SELECT column_name, data_type, character_maximum_length, numeric_scale, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE UPPER(table_schema) = UPPER({schema_lit}) \
               AND UPPER(table_name) = UPPER({table_lit}) \
             ORDER BY ordinal_position"
        );
        let rows = self.query_simple_rows(&cols_sql).await?;

        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let name = r.first().cloned().flatten()?;
                let primary_key = pks.contains(&name);
                let default_value = r.get(5).cloned().flatten();
                let auto_increment = default_value.as_deref().is_some_and(|d| {
                    let dl = d.to_ascii_lowercase();
                    dl.contains("nextval")
                        || dl.contains("next value for")
                        || dl.contains("identity")
                });
                Some(ColumnInfo {
                    name,
                    type_name: r
                        .get(1)
                        .cloned()
                        .flatten()
                        .unwrap_or_else(|| "VARCHAR".into()),
                    column_size: r
                        .get(2)
                        .and_then(|v| v.as_deref())
                        .and_then(|s| s.parse::<i32>().ok()),
                    decimal_digits: r
                        .get(3)
                        .and_then(|v| v.as_deref())
                        .and_then(|s| s.parse::<i32>().ok()),
                    nullable: r
                        .get(4)
                        .and_then(|v| v.as_deref())
                        .map(|s| s.eq_ignore_ascii_case("YES"))
                        .unwrap_or(true),
                    default_value,
                    primary_key,
                    auto_increment,
                    remarks: None,
                    extra: if auto_increment {
                        Some("AUTO_INCREMENT".into())
                    } else {
                        None
                    },
                })
            })
            .collect())
    }

    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<IndexInfo>> {
        let schema = match namespace {
            Some(ns) => ns.to_string(),
            None => self
                .current_namespace()
                .await?
                .unwrap_or_else(|| "PUBLIC".into()),
        };
        let schema_lit = quote_sql_literal(&schema)?;
        let table_lit = quote_sql_literal(table)?;

        // H2 2.x schema layout (`information_schema.indexes` + `information_schema.index_columns`).
        let h2_v2_sql = format!(
            "SELECT i.index_name, i.index_type_name, ic.is_unique, ic.column_name \
             FROM information_schema.indexes i \
             JOIN information_schema.index_columns ic \
               ON i.table_schema = ic.table_schema \
              AND i.table_name = ic.table_name \
              AND i.index_name = ic.index_name \
             WHERE UPPER(i.table_schema) = UPPER({schema_lit}) \
               AND UPPER(i.table_name) = UPPER({table_lit}) \
             ORDER BY i.index_name, ic.ordinal_position"
        );
        if let Ok(rows) = self.query_simple_rows(&h2_v2_sql).await {
            let mut out: Vec<IndexInfo> = Vec::new();
            for r in rows {
                let Some(idx_name) = r.first().cloned().flatten() else {
                    continue;
                };
                let Some(col_name) = r.get(3).cloned().flatten() else {
                    continue;
                };
                if let Some(existing) = out.iter_mut().find(|i| i.name == idx_name) {
                    existing.columns.push(col_name);
                } else {
                    let idx_type = r
                        .get(1)
                        .and_then(|v| v.as_deref())
                        .unwrap_or("INDEX")
                        .to_ascii_uppercase();
                    let col_unique = r
                        .get(2)
                        .and_then(|v| v.as_deref())
                        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "t" | "true" | "1" | "yes"));
                    let pk_backing = idx_type.contains("PRIMARY")
                        || idx_name.to_ascii_uppercase().starts_with("PRIMARY");
                    let unique = pk_backing || idx_type.contains("UNIQUE") || col_unique;
                    out.push(IndexInfo {
                        name: idx_name,
                        unique,
                        columns: vec![col_name],
                        index_type: Some("BTREE".into()),
                        primary_key_backing: pk_backing,
                    });
                }
            }
            return Ok(out);
        }

        // Fallback for H2 1.4 legacy `information_schema.indexes` layout.
        let legacy_sql = format!(
            "SELECT index_name, non_unique, column_name \
             FROM information_schema.indexes \
             WHERE UPPER(table_schema) = UPPER({schema_lit}) \
               AND UPPER(table_name) = UPPER({table_lit}) \
             ORDER BY index_name, ordinal_position"
        );
        let rows = self.query_simple_rows(&legacy_sql).await.unwrap_or_default();

        let mut out: Vec<IndexInfo> = Vec::new();
        for r in rows {
            let Some(idx_name) = r.first().cloned().flatten() else {
                continue;
            };
            let Some(col_name) = r.get(2).cloned().flatten() else {
                continue;
            };
            if let Some(existing) = out.iter_mut().find(|i| i.name == idx_name) {
                existing.columns.push(col_name);
            } else {
                let non_unique = r
                    .get(1)
                    .and_then(|v| v.as_deref())
                    .map(|s| !matches!(s.to_ascii_lowercase().as_str(), "f" | "false" | "0" | "no"))
                    .unwrap_or(true);
                let pk_backing = idx_name.to_ascii_uppercase().starts_with("PRIMARY");
                out.push(IndexInfo {
                    name: idx_name,
                    unique: !non_unique,
                    columns: vec![col_name],
                    index_type: Some("BTREE".into()),
                    primary_key_backing: pk_backing,
                });
            }
        }
        Ok(out)
    }

    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> RpcResult<Vec<ForeignKeyInfo>> {
        let schema = match namespace {
            Some(ns) => ns.to_string(),
            None => self
                .current_namespace()
                .await?
                .unwrap_or_else(|| "PUBLIC".into()),
        };
        let schema_lit = quote_sql_literal(&schema)?;
        let table_lit = quote_sql_literal(table)?;
        let sql = format!(
            "SELECT rc.constraint_name, kcu.column_name, pk_kcu.table_schema, pk_kcu.table_name, pk_kcu.column_name \
             FROM information_schema.referential_constraints rc \
             JOIN information_schema.key_column_usage kcu \
               ON rc.constraint_schema = kcu.constraint_schema \
              AND rc.constraint_name = kcu.constraint_name \
             JOIN information_schema.key_column_usage pk_kcu \
               ON rc.unique_constraint_schema = pk_kcu.constraint_schema \
              AND rc.unique_constraint_name = pk_kcu.constraint_name \
              AND COALESCE(kcu.position_in_unique_constraint, kcu.ordinal_position) = pk_kcu.ordinal_position \
             WHERE UPPER(kcu.table_schema) = UPPER({schema_lit}) \
               AND UPPER(kcu.table_name) = UPPER({table_lit}) \
             ORDER BY rc.constraint_name, kcu.ordinal_position"
        );
        let rows = self.query_simple_rows(&sql).await.unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some(ForeignKeyInfo {
                    name: r.first().cloned().flatten(),
                    column: r.get(1).cloned().flatten()?,
                    referenced_schema: r.get(2).cloned().flatten(),
                    referenced_table: r.get(3).cloned().flatten()?,
                    referenced_column: r.get(4).cloned().flatten()?,
                })
            })
            .collect())
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        object_type: Option<&str>,
    ) -> RpcResult<Option<String>> {
        let normalized_type = object_type
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_uppercase)
            .unwrap_or_else(|| "TABLE".to_string());

        if normalized_type == "VIEW" || normalized_type == "MATERIALIZED_VIEW" {
            let schema = match namespace {
                Some(ns) => ns.to_string(),
                None => self
                    .current_namespace()
                    .await?
                    .unwrap_or_else(|| "PUBLIC".into()),
            };
            let schema_lit = quote_sql_literal(&schema)?;
            let obj_lit = quote_sql_literal(object_name)?;
            let sql = format!(
                "SELECT view_definition FROM information_schema.views WHERE UPPER(table_schema) = UPPER({schema_lit}) AND UPPER(table_name) = UPPER({obj_lit})"
            );
            let rows = self.query_simple_rows(&sql).await?;
            let Some(def) = rows
                .into_iter()
                .next()
                .and_then(|r| r.into_iter().next().flatten())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                return Ok(None);
            };
            if def.to_ascii_uppercase().starts_with("CREATE ") {
                return Ok(Some(def));
            }
            return Ok(Some(format!(
                "CREATE VIEW {}.{} AS\n{def}",
                quote_double_ident(&schema),
                quote_double_ident(object_name)
            )));
        }

        if normalized_type != "TABLE" && normalized_type != "BASE TABLE" {
            return Ok(None);
        }

        let cols = self.inspect_columns(namespace, object_name).await?;
        if cols.is_empty() {
            return Ok(None);
        }
        let mut ddl = String::from("CREATE TABLE ");
        if let Some(ns) = namespace.filter(|s| !s.is_empty()) {
            ddl.push_str(&quote_double_ident(ns));
            ddl.push('.');
        }
        ddl.push_str(&quote_double_ident(object_name));
        ddl.push_str(" (\n");
        let mut pks = Vec::new();
        for (i, c) in cols.iter().enumerate() {
            if c.primary_key {
                pks.push(quote_double_ident(&c.name));
            }
            ddl.push_str(&format!("    {} {}", quote_double_ident(&c.name), c.type_name));
            if let Some(size) = c.column_size
                && size > 0
                && c.type_name.to_ascii_uppercase().contains("CHAR")
            {
                ddl.push_str(&format!("({size})"));
            }
            if !c.nullable {
                ddl.push_str(" NOT NULL");
            }
            if i + 1 < cols.len() || !pks.is_empty() {
                ddl.push(',');
            }
            ddl.push('\n');
        }
        if !pks.is_empty() {
            ddl.push_str(&format!("    PRIMARY KEY ({})\n", pks.join(", ")));
        }
        ddl.push_str(");");
        Ok(Some(ddl))
    }

    async fn invoke_routine(
        &self,
        req: &RoutineInvokeParams,
        cancel: CancellationToken,
    ) -> RpcResult<RoutineInvokeResult> {
        let locale = i18n::current_locale();
        let started = Instant::now();
        let qualified =
            format_qualified_routine_name(req.schema_name.as_deref(), &req.name, locale)?;
        let mut binds = Vec::new();
        let mut placeholders = Vec::new();
        for p in &req.params {
            if p.mode.eq_ignore_ascii_case("RETURN") {
                continue;
            }
            if p.mode.eq_ignore_ascii_case("OUT") {
                placeholders.push("NULL".to_string());
            } else {
                binds.push(p.value.clone());
                placeholders.push(format!("${}", binds.len()));
            }
        }
        let args = placeholders.join(", ");
        let sql = if req.kind.eq_ignore_ascii_case("FUNCTION") {
            format!("SELECT {qualified}({args}) AS return_value")
        } else {
            format!("CALL {qualified}({args})")
        };
        let q = self
            .execute_query(&sql, &binds, req.max_rows, req.timeout_secs, cancel)
            .await?;
        let return_value = if req.kind.eq_ignore_ascii_case("FUNCTION") {
            q.rows.first().and_then(|r| r.first()).cloned()
        } else {
            None
        };
        let result_sets = if q.columns.is_empty() {
            vec![]
        } else {
            vec![ResultSetPayload {
                name: None,
                columns: q.columns,
                rows: q.rows,
                affected_rows: q.affected_rows,
                has_more: q.has_more,
                warnings: q.warnings.clone(),
            }]
        };
        Ok(RoutineInvokeResult {
            elapsed_ms: started.elapsed().as_millis() as u64,
            return_value,
            out_params: vec![],
            result_sets,
            output_lines: q.warnings.clone(),
            warnings: q.warnings,
            affected_rows: q.affected_rows,
        })
    }

    async fn inspect_routine_parameters(
        &self,
        _kind: Option<&str>,
        schema_name: Option<&str>,
        name: &str,
        specific_name: Option<&str>,
    ) -> RpcResult<Vec<RoutineParameterInfo>> {
        let schema = match schema_name {
            Some(ns) => ns.to_string(),
            None => self
                .current_namespace()
                .await?
                .unwrap_or_else(|| "PUBLIC".into()),
        };
        let schema_lit = quote_sql_literal(&schema)?;
        let name_lit = quote_sql_literal(name)?;
        let sql = format!(
            "SELECT p.parameter_name, p.parameter_mode, p.data_type, p.ordinal_position, p.specific_name \
             FROM information_schema.parameters p \
             JOIN information_schema.routines r \
               ON p.specific_schema = r.specific_schema AND p.specific_name = r.specific_name \
             WHERE UPPER(r.routine_schema) = UPPER({schema_lit}) \
               AND UPPER(r.routine_name) = UPPER({name_lit}) \
             ORDER BY p.ordinal_position"
        );
        let rows = self.query_simple_rows(&sql).await.unwrap_or_default();

        let mut out = Vec::new();
        for r in rows {
            let spec = r.get(4).cloned().flatten();
            if let Some(filter) = specific_name
                && !spec
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(filter))
            {
                continue;
            }
            let ordinal = r
                .get(3)
                .and_then(|v| v.as_deref())
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            let mode = r
                .get(1)
                .and_then(|v| v.as_deref())
                .unwrap_or("IN")
                .to_ascii_uppercase();
            out.push(RoutineParameterInfo {
                name: r
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| format!("param_{ordinal}")),
                mode,
                type_name: r
                    .get(2)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| "VARCHAR".into()),
                jdbc_type: 12,
                ordinal_position: ordinal,
                nullable: true,
                precision: None,
                scale: None,
                specific_name: spec,
                remarks: None,
            });
        }
        Ok(out)
    }
}

#[cfg(feature = "h2")]
fn format_pg_error(err: &tokio_postgres::Error) -> String {
    if let Some(db_err) = err.as_db_error() {
        let mut msg = db_err.message().to_string();
        if let Some(detail) = db_err.detail()
            && !detail.is_empty()
        {
            msg.push_str(" (");
            msg.push_str(detail);
            msg.push(')');
        }
        return msg;
    }
    err.to_string()
}

fn requested_tls_mode(params: &HashMap<String, String>) -> Option<String> {
    for (k, v) in params {
        if k.eq_ignore_ascii_case("sslmode") {
            let mode = v.trim().to_ascii_lowercase();
            if matches!(mode.as_str(), "require" | "verify-ca" | "verify-full") {
                return Some(format!("sslmode={mode}"));
            }
        } else if k.eq_ignore_ascii_case("ssl") {
            let val = v.trim().to_ascii_lowercase();
            if matches!(val.as_str(), "true" | "1" | "yes" | "on") {
                return Some(format!("ssl={val}"));
            }
        }
    }
    None
}

/// Universal SQL `NULL` parameter accepted for every PostgreSQL / H2 PG-wire column type.
#[cfg(feature = "h2")]
#[derive(Debug)]
struct PgNull;

#[cfg(feature = "h2")]
impl ToSql for PgNull {
    fn to_sql(
        &self,
        _ty: &Type,
        _out: &mut bytes::BytesMut,
    ) -> Result<IsNull, Box<dyn StdError + Sync + Send>> {
        Ok(IsNull::Yes)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

/// Fallback text-encoded parameter for types where `tokio-postgres` expects matching wire types
/// (e.g. `UNKNOWN` or H2 PG-wire text-formatted parameters).
#[cfg(feature = "h2")]
#[derive(Debug)]
struct PgAnyText(String);

#[cfg(feature = "h2")]
impl ToSql for PgAnyText {
    fn to_sql(
        &self,
        _ty: &Type,
        out: &mut bytes::BytesMut,
    ) -> Result<IsNull, Box<dyn StdError + Sync + Send>> {
        out.extend_from_slice(self.0.as_bytes());
        Ok(IsNull::No)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    fn encode_format(&self, _ty: &Type) -> tokio_postgres::types::Format {
        tokio_postgres::types::Format::Text
    }

    to_sql_checked!();
}

#[cfg(feature = "h2")]
enum OwnedPgParam {
    Null(PgNull),
    Bool(bool),
    Int2(i16),
    Int4(i32),
    Int8(i64),
    Float4(f32),
    Float8(f64),
    Text(String),
    AnyText(PgAnyText),
}

#[cfg(feature = "h2")]
struct OwnedPgParams(Vec<OwnedPgParam>);

#[cfg(feature = "h2")]
impl OwnedPgParams {
    fn from_cells(cells: &[CellValue], target_types: &[Type]) -> RpcResult<Self> {
        let mut items = Vec::with_capacity(cells.len());
        for (idx, cell) in cells.iter().enumerate() {
            let target = target_types.get(idx);
            let adapted = match cell {
                CellValue::Null => OwnedPgParam::Null(PgNull),
                CellValue::Bool(b) => match target {
                    Some(ty) if *ty == Type::INT2 => OwnedPgParam::Int2(i16::from(*b)),
                    Some(ty) if *ty == Type::INT4 => OwnedPgParam::Int4(i32::from(*b)),
                    Some(ty) if *ty == Type::INT8 => OwnedPgParam::Int8(i64::from(*b)),
                    Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                        OwnedPgParam::Text(if *b { "true" } else { "false" }.to_string())
                    }
                    Some(ty) if *ty == Type::BOOL => OwnedPgParam::Bool(*b),
                    Some(_) => OwnedPgParam::AnyText(PgAnyText(if *b { "true" } else { "false" }.to_string())),
                    None => OwnedPgParam::Bool(*b),
                },
                CellValue::Int(n) => match target {
                    Some(ty) if *ty == Type::INT2 => OwnedPgParam::Int2(
                        i16::try_from(*n).map_err(|_| RpcError::bad_request(format!("parameter #{} out of INT2 range: {n}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::INT4 => OwnedPgParam::Int4(
                        i32::try_from(*n).map_err(|_| RpcError::bad_request(format!("parameter #{} out of INT4 range: {n}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::INT8 => OwnedPgParam::Int8(*n),
                    Some(ty) if *ty == Type::FLOAT4 => OwnedPgParam::Float4(*n as f32),
                    Some(ty) if *ty == Type::FLOAT8 => OwnedPgParam::Float8(*n as f64),
                    Some(ty) if *ty == Type::BOOL => OwnedPgParam::Bool(*n != 0),
                    Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                        OwnedPgParam::Text(n.to_string())
                    }
                    Some(_) => OwnedPgParam::AnyText(PgAnyText(n.to_string())),
                    None => OwnedPgParam::Int8(*n),
                },
                CellValue::Float(f) => match target {
                    Some(ty) if *ty == Type::FLOAT4 => OwnedPgParam::Float4(*f as f32),
                    Some(ty) if *ty == Type::FLOAT8 => OwnedPgParam::Float8(*f),
                    Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                        OwnedPgParam::Text(f.to_string())
                    }
                    Some(_) => OwnedPgParam::AnyText(PgAnyText(f.to_string())),
                    None => OwnedPgParam::Float8(*f),
                },
                CellValue::String(s) => match target {
                    Some(ty) if *ty == Type::INT2 => OwnedPgParam::Int2(
                        s.trim().parse::<i16>().map_err(|e| RpcError::bad_request(format!("parameter #{}: {e}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::INT4 => OwnedPgParam::Int4(
                        s.trim().parse::<i32>().map_err(|e| RpcError::bad_request(format!("parameter #{}: {e}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::INT8 => OwnedPgParam::Int8(
                        s.trim().parse::<i64>().map_err(|e| RpcError::bad_request(format!("parameter #{}: {e}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::FLOAT4 => OwnedPgParam::Float4(
                        s.trim().parse::<f32>().map_err(|e| RpcError::bad_request(format!("parameter #{}: {e}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::FLOAT8 => OwnedPgParam::Float8(
                        s.trim().parse::<f64>().map_err(|e| RpcError::bad_request(format!("parameter #{}: {e}", idx + 1)))?,
                    ),
                    Some(ty) if *ty == Type::BOOL => {
                        let b = match s.trim().to_ascii_lowercase().as_str() {
                            "true" | "t" | "1" => true,
                            "false" | "f" | "0" => false,
                            _ => return Err(RpcError::bad_request(format!("parameter #{}: invalid boolean {s:?}", idx + 1))),
                        };
                        OwnedPgParam::Bool(b)
                    }
                    Some(ty) if matches!(*ty, Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME) => {
                        OwnedPgParam::Text(s.clone())
                    }
                    Some(_) => OwnedPgParam::AnyText(PgAnyText(s.clone())),
                    None => OwnedPgParam::Text(s.clone()),
                },
            };
            items.push(adapted);
        }
        Ok(Self(items))
    }

    fn as_refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.0
            .iter()
            .map(|p| match p {
                OwnedPgParam::Null(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Bool(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Int2(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Int4(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Int8(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Float4(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Float8(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Text(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::AnyText(v) => v as &(dyn ToSql + Sync),
            })
            .collect()
    }
}

#[cfg(feature = "h2")]
fn build_pg_columns(cols: &[tokio_postgres::Column]) -> Vec<ResultColumn> {
    let mut seen = HashMap::<String, usize>::new();
    cols.iter()
        .map(|col| {
            let label = col.name().to_string();
            let count = seen.entry(label.clone()).and_modify(|c| *c += 1).or_insert(1);
            let key = if *count == 1 {
                label.clone()
            } else {
                format!("{label}_{count}")
            };
            ResultColumn {
                key,
                label: label.clone(),
                type_name: Some(col.type_().name().to_string()),
                nullable: true,
                source_table: None,
                source_column: Some(label),
                editable: false,
            }
        })
        .collect()
}

/// Detect whether the connected PG-wire server uses 64-bit integer microseconds (`integer_datetimes=on`,
/// standard PostgreSQL) or IEEE-754 float64 seconds (`integer_datetimes=off`, H2 `PgServerThread`).
#[cfg(feature = "h2")]
async fn probe_integer_datetimes(client: &Client) -> bool {
    struct RawBytesProbe(Vec<u8>);
    impl<'a> FromSql<'a> for RawBytesProbe {
        fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
            Ok(Self(raw.to_vec()))
        }
        fn accepts(_ty: &Type) -> bool {
            true
        }
    }

    if let Ok(Some(row)) = client
        .query_opt("SELECT CAST('2000-01-01 00:00:01' AS TIMESTAMP)", &[])
        .await
        && let Ok(probe) = row.try_get::<_, RawBytesProbe>(0)
        && probe.0.len() == 8
    {
        let raw: [u8; 8] = probe.0.try_into().unwrap();
        if raw == 1_000_000i64.to_be_bytes() {
            return true;
        }
        if raw == 1.0f64.to_be_bytes() {
            return false;
        }
    }
    // H2 PgServer defaults to float64 seconds (`INTEGER_DATE_TYPES = false`).
    false
}

/// Detect whether the connected PG-wire server supports binary output format for `VARCHAR`
/// columns (standard PostgreSQL returns `true`; H2 `PgServerThread` rejects binary format for
/// non-numeric/non-temporal/non-bytea types and returns `false`).
#[cfg(feature = "h2")]
async fn probe_binary_text_output(client: &Client) -> bool {
    client
        .query_opt("SELECT CAST('a' AS VARCHAR)", &[])
        .await
        .is_ok()
}

/// Exact set of PostgreSQL OIDs supported by H2 `PgServerThread.writeDataColumn` in binary mode.
#[cfg(feature = "h2")]
pub(crate) fn type_supports_h2_binary_output(ty: &Type) -> bool {
    matches!(
        *ty,
        Type::BOOL
            | Type::BYTEA
            | Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::DATE
            | Type::TIME
            | Type::TIMETZ
            | Type::TIMESTAMP
            | Type::TIMESTAMPTZ
            | Type::NUMERIC
    )
}

/// Raw wire bytes extractor accepting every PostgreSQL / H2 PG-wire type so non-null values
/// never silently turn into `CellValue::Null`.
#[cfg(feature = "h2")]
struct RawPgBytes(Option<Vec<u8>>);

#[cfg(feature = "h2")]
impl<'a> FromSql<'a> for RawPgBytes {
    fn from_sql(_ty: &Type, raw: &'a [u8]) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(Some(raw.to_vec())))
    }

    fn from_sql_null(_ty: &Type) -> Result<Self, Box<dyn StdError + Sync + Send>> {
        Ok(Self(None))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

#[cfg(feature = "h2")]
fn decode_pg_row(row: &Row, integer_datetimes: bool, locale: Locale) -> RpcResult<Vec<CellValue>> {
    let mut out = Vec::with_capacity(row.len());
    for (idx, col) in row.columns().iter().enumerate() {
        let raw = row
            .try_get::<_, RawPgBytes>(idx)
            .map_err(|e| RpcError::sql_error(i18n::h2_cell_decode_failed(locale, col.name(), &e)))?;
        let cell = match raw.0 {
            None => CellValue::Null,
            Some(bytes) => decode_pg_wire_cell(col.type_(), &bytes, integer_datetimes)
                .map_err(|e| RpcError::sql_error(i18n::h2_cell_decode_failed(locale, col.name(), &e)))?,
        };
        out.push(cell);
    }
    Ok(out)
}

#[cfg(feature = "h2")]
fn decode_simple_pg_row(row: &tokio_postgres::SimpleQueryRow, col_types: &[Type]) -> Vec<CellValue> {
    let mut out = Vec::with_capacity(row.len());
    for idx in 0..row.len() {
        let Some(text) = row.get(idx) else {
            out.push(CellValue::Null);
            continue;
        };
        let cell = match col_types.get(idx) {
            Some(ty) if *ty == Type::BOOL => match text.trim().to_ascii_lowercase().as_str() {
                "t" | "true" | "1" => CellValue::Bool(true),
                "f" | "false" | "0" => CellValue::Bool(false),
                _ => CellValue::String(text.to_string()),
            },
            Some(ty) if matches!(*ty, Type::INT2 | Type::INT4 | Type::INT8 | Type::OID) => text
                .trim()
                .parse::<i64>()
                .map(CellValue::Int)
                .unwrap_or_else(|_| CellValue::String(text.to_string())),
            Some(ty) if matches!(*ty, Type::FLOAT4 | Type::FLOAT8) => text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(CellValue::Float)
                .unwrap_or_else(| | CellValue::String(text.to_string())),
            Some(ty) if *ty == Type::BYTEA => decode_pg_text_bytea(text)
                .map(|bytes| CellValue::String(format_hex_0x(&bytes)))
                .unwrap_or_else(|| CellValue::String(text.to_string())),
            _ => CellValue::String(text.to_string()),
        };
        out.push(cell);
    }
    out
}

#[cfg(feature = "h2")]
pub(crate) fn decode_pg_wire_cell(
    ty: &Type,
    raw: &[u8],
    integer_datetimes: bool,
) -> Result<CellValue, Box<dyn StdError + Sync + Send>> {
    match *ty {
        Type::BOOL => {
            if raw.len() == 1 {
                Ok(CellValue::Bool(raw[0] != 0))
            } else if let Ok(s) = std::str::from_utf8(raw) {
                match s.trim().to_ascii_lowercase().as_str() {
                    "t" | "true" | "1" => Ok(CellValue::Bool(true)),
                    "f" | "false" | "0" => Ok(CellValue::Bool(false)),
                    _ => Err(format!("invalid boolean wire value: {s:?}").into()),
                }
            } else {
                Err("invalid boolean wire length".into())
            }
        }
        Type::INT2 => {
            if raw.len() == 2 {
                Ok(CellValue::Int(i64::from(i16::from_be_bytes([raw[0], raw[1]]))))
            } else {
                parse_text_int(raw)
            }
        }
        Type::INT4 => {
            if raw.len() == 4 {
                Ok(CellValue::Int(i64::from(i32::from_be_bytes(
                    raw.try_into().unwrap(),
                ))))
            } else {
                parse_text_int(raw)
            }
        }
        Type::INT8 => {
            if raw.len() == 8 {
                Ok(CellValue::Int(i64::from_be_bytes(raw.try_into().unwrap())))
            } else {
                parse_text_int(raw)
            }
        }
        Type::OID => {
            if raw.len() == 4 {
                Ok(CellValue::Int(i64::from(u32::from_be_bytes(
                    raw.try_into().unwrap(),
                ))))
            } else {
                parse_text_int(raw)
            }
        }
        Type::FLOAT4 => {
            let v = if raw.len() == 4 {
                f64::from(f32::from_be_bytes(raw.try_into().unwrap()))
            } else {
                std::str::from_utf8(raw)?.trim().parse::<f64>()?
            };
            Ok(if v.is_finite() {
                CellValue::Float(v)
            } else {
                CellValue::String(v.to_string())
            })
        }
        Type::FLOAT8 => {
            let v = if raw.len() == 8 {
                f64::from_be_bytes(raw.try_into().unwrap())
            } else {
                std::str::from_utf8(raw)?.trim().parse::<f64>()?
            };
            Ok(if v.is_finite() {
                CellValue::Float(v)
            } else {
                CellValue::String(v.to_string())
            })
        }
        Type::NUMERIC => Ok(CellValue::String(decode_pg_numeric(raw)?)),
        Type::DATE => Ok(CellValue::String(decode_pg_date(raw)?)),
        Type::TIME => Ok(CellValue::String(decode_pg_time(raw, integer_datetimes)?)),
        Type::TIMETZ => Ok(CellValue::String(decode_pg_timetz(raw, integer_datetimes)?)),
        Type::TIMESTAMP => Ok(CellValue::String(decode_pg_timestamp(
            raw,
            false,
            integer_datetimes,
        )?)),
        Type::TIMESTAMPTZ => Ok(CellValue::String(decode_pg_timestamp(
            raw,
            true,
            integer_datetimes,
        )?)),
        Type::UUID => {
            if raw.len() == 16 {
                Ok(CellValue::String(Uuid::from_slice(raw)?.to_string()))
            } else {
                Ok(CellValue::String(std::str::from_utf8(raw)?.to_string()))
            }
        }
        Type::BYTEA => Ok(CellValue::String(format_hex_0x(raw))),
        Type::JSON => Ok(CellValue::String(std::str::from_utf8(raw)?.to_string())),
        Type::JSONB => {
            let json_bytes = if raw.first() == Some(&1) { &raw[1..] } else { raw };
            Ok(CellValue::String(std::str::from_utf8(json_bytes)?.to_string()))
        }
        Type::INTERVAL => Ok(CellValue::String(decode_pg_interval(raw)?)),
        _ if matches!(ty.kind(), Kind::Array(_)) => {
            if let Kind::Array(elem_ty) = ty.kind() {
                Ok(CellValue::String(decode_pg_array(
                    elem_ty,
                    raw,
                    integer_datetimes,
                )?))
            } else {
                unreachable!()
            }
        }
        _ => {
            if let Ok(s) = std::str::from_utf8(raw)
                && !s
                    .bytes()
                    .any(|b| b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r'))
            {
                Ok(CellValue::String(s.to_string()))
            } else {
                Ok(CellValue::String(format_hex_0x(raw)))
            }
        }
    }
}

#[cfg(feature = "h2")]
fn parse_text_int(raw: &[u8]) -> Result<CellValue, Box<dyn StdError + Sync + Send>> {
    let s = std::str::from_utf8(raw)?;
    Ok(CellValue::Int(s.trim().parse::<i64>()?))
}

#[cfg(feature = "h2")]
fn format_hex_0x(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("0x");
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Decode PostgreSQL text-encoded `BYTEA` in either hex (`\xdeadbeef`) or legacy escape
/// (`\336\255\276\357`, `\\`, printable ASCII) format as emitted by H2 PG Server.
#[cfg(feature = "h2")]
fn decode_pg_text_bytea(text: &str) -> Option<Vec<u8>> {
    if let Some(hex) = text.strip_prefix("\\x") {
        if !hex.len().is_multiple_of(2) {
            return None;
        }
        let mut out = Vec::with_capacity(hex.len() / 2);
        let bytes = hex.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let chunk = std::str::from_utf8(&bytes[i..i + 2]).ok()?;
            out.push(u8::from_str_radix(chunk, 16).ok()?);
            i += 2;
        }
        return Some(out);
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            if i + 3 < bytes.len()
                && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b))
            {
                let oct = std::str::from_utf8(&bytes[i + 1..i + 4]).ok()?;
                out.push(u8::from_str_radix(oct, 8).ok()?);
                i += 4;
                continue;
            }
            return None;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(out)
}

#[cfg(feature = "h2")]
fn decode_pg_numeric(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() >= 8 {
        let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
        let weight = i16::from_be_bytes([raw[2], raw[3]]) as i32;
        let sign = u16::from_be_bytes([raw[4], raw[5]]);
        let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;
        if raw.len() == 8 + ndigits * 2
            && matches!(sign, 0x0000 | 0x4000 | 0xC000 | 0xD000 | 0xF000)
        {
            match sign {
                0xC000 => return Ok("NaN".into()),
                0xD000 => return Ok("Infinity".into()),
                0xF000 => return Ok("-Infinity".into()),
                _ => {}
            }
            let mut digits = Vec::with_capacity(ndigits);
            for i in 0..ndigits {
                let off = 8 + i * 2;
                digits.push(u16::from_be_bytes([raw[off], raw[off + 1]]));
            }
            let mut out = String::new();
            if sign == 0x4000 {
                out.push('-');
            }
            if weight < 0 || ndigits == 0 {
                out.push('0');
            } else {
                for idx in 0..=(weight as usize) {
                    let d = digits.get(idx).copied().unwrap_or(0);
                    if idx == 0 {
                        out.push_str(&d.to_string());
                    } else {
                        out.push_str(&format!("{d:04}"));
                    }
                }
            }
            if dscale > 0 {
                out.push('.');
                let groups = dscale.div_ceil(4);
                let mut frac = String::with_capacity(groups * 4);
                for g in 0..groups {
                    let k = weight + 1 + g as i32;
                    let d = if k < 0 || (k as usize) >= ndigits {
                        0u16
                    } else {
                        digits[k as usize]
                    };
                    frac.push_str(&format!("{d:04}"));
                }
                out.push_str(&frac[..dscale]);
            }
            return Ok(out);
        }
    }
    // Fallback for text-encoded NUMERIC payloads
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn civil_from_unix_days(unix_days: i64) -> (i64, u32, u32) {
    let z = unix_days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(feature = "h2")]
fn format_date_from_pg_days(pg_days: i32) -> String {
    if pg_days == i32::MAX {
        return "infinity".to_string();
    }
    if pg_days == i32::MIN {
        return "-infinity".to_string();
    }
    let (year, month, day) = civil_from_unix_days(i64::from(pg_days) + PG_EPOCH_UNIX_DAYS);
    if year < 0 {
        format!("-{:04}-{month:02}-{day:02}", -year)
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    }
}

#[cfg(feature = "h2")]
fn format_time_from_usecs(day_usecs: u64) -> String {
    let total_secs = day_usecs / (USEC_PER_SEC as u64);
    let rem_usecs = day_usecs % (USEC_PER_SEC as u64);
    let hh = total_secs / 3600;
    let mm = (total_secs % 3600) / 60;
    let ss = total_secs % 60;
    if rem_usecs == 0 {
        format!("{hh:02}:{mm:02}:{ss:02}")
    } else {
        let frac = format!("{rem_usecs:06}");
        let trimmed = frac.trim_end_matches('0');
        format!("{hh:02}:{mm:02}:{ss:02}.{trimmed}")
    }
}

#[cfg(feature = "h2")]
fn decode_pg_date(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() == 4 {
        let days = i32::from_be_bytes(raw.try_into().unwrap());
        return Ok(format_date_from_pg_days(days));
    }
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn decode_pg_time(
    raw: &[u8],
    integer_datetimes: bool,
) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() == 8 {
        let usecs = if integer_datetimes {
            i64::from_be_bytes(raw.try_into().unwrap())
        } else {
            let secs = f64::from_be_bytes(raw.try_into().unwrap());
            if !secs.is_finite() || secs < 0.0 {
                return Err(format!("invalid float PostgreSQL TIME seconds: {secs}").into());
            }
            (secs * (USEC_PER_SEC as f64)).round() as i64
        };
        if usecs < 0 {
            return Err(format!("negative PostgreSQL TIME microseconds: {usecs}").into());
        }
        return Ok(format_time_from_usecs(usecs as u64));
    }
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn decode_pg_timetz(
    raw: &[u8],
    integer_datetimes: bool,
) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() == 12 {
        let usecs = if integer_datetimes {
            i64::from_be_bytes(raw[0..8].try_into().unwrap())
        } else {
            let secs = f64::from_be_bytes(raw[0..8].try_into().unwrap());
            if !secs.is_finite() {
                return Err(format!("invalid float PostgreSQL TIMETZ seconds: {secs}").into());
            }
            (secs * (USEC_PER_SEC as f64)).round() as i64
        };
        let pg_tz_west_secs = i32::from_be_bytes(raw[8..12].try_into().unwrap());
        let day_usecs = usecs.rem_euclid(USEC_PER_DAY) as u64;
        let time_str = format_time_from_usecs(day_usecs);
        let iso_east_secs = -i64::from(pg_tz_west_secs);
        let sign = if iso_east_secs < 0 { '-' } else { '+' };
        let abs = iso_east_secs.unsigned_abs();
        let hh = abs / 3600;
        let mm = (abs % 3600) / 60;
        let ss = abs % 60;
        return Ok(if ss == 0 {
            format!("{time_str}{sign}{hh:02}:{mm:02}")
        } else {
            format!("{time_str}{sign}{hh:02}:{mm:02}:{ss:02}")
        });
    }
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn decode_pg_timestamp(
    raw: &[u8],
    is_utc: bool,
    integer_datetimes: bool,
) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() == 8 {
        let usecs = if integer_datetimes {
            let v = i64::from_be_bytes(raw.try_into().unwrap());
            if v == i64::MAX {
                return Ok("infinity".to_string());
            }
            if v == i64::MIN {
                return Ok("-infinity".to_string());
            }
            v
        } else {
            let secs = f64::from_be_bytes(raw.try_into().unwrap());
            if secs.is_infinite() {
                return Ok(if secs.is_sign_positive() {
                    "infinity".to_string()
                } else {
                    "-infinity".to_string()
                });
            }
            if !secs.is_finite() {
                return Err(format!("invalid float PostgreSQL TIMESTAMP seconds: {secs}").into());
            }
            (secs * (USEC_PER_SEC as f64)).round() as i64
        };
        let pg_days = usecs.div_euclid(USEC_PER_DAY);
        let day_usecs = usecs.rem_euclid(USEC_PER_DAY) as u64;
        let (year, month, day) = civil_from_unix_days(pg_days + PG_EPOCH_UNIX_DAYS);
        let date_str = if year < 0 {
            format!("-{:04}-{month:02}-{day:02}", -year)
        } else {
            format!("{year:04}-{month:02}-{day:02}")
        };
        let time_str = format_time_from_usecs(day_usecs);
        return Ok(if is_utc {
            format!("{date_str}T{time_str}Z")
        } else {
            format!("{date_str} {time_str}")
        });
    }
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn decode_pg_interval(raw: &[u8]) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() == 16 {
        let micros = i64::from_be_bytes(raw[0..8].try_into().unwrap());
        let days = i32::from_be_bytes(raw[8..12].try_into().unwrap());
        let months = i32::from_be_bytes(raw[12..16].try_into().unwrap());
        let mut parts = Vec::new();
        let years = months / 12;
        let rem_months = months % 12;
        if years != 0 {
            parts.push(format!("{years} {}", if years.abs() == 1 { "year" } else { "years" }));
        }
        if rem_months != 0 {
            parts.push(format!(
                "{rem_months} {}",
                if rem_months.abs() == 1 { "mon" } else { "mons" }
            ));
        }
        if days != 0 {
            parts.push(format!("{days} {}", if days.abs() == 1 { "day" } else { "days" }));
        }
        if micros != 0 || parts.is_empty() {
            let sign = if micros < 0 { "-" } else { "" };
            let abs = micros.unsigned_abs();
            let total_secs = abs / 1_000_000;
            let rem_us = abs % 1_000_000;
            let hh = total_secs / 3600;
            let mm = (total_secs % 3600) / 60;
            let ss = total_secs % 60;
            if rem_us > 0 {
                parts.push(format!("{sign}{hh:02}:{mm:02}:{ss:02}.{rem_us:06}"));
            } else {
                parts.push(format!("{sign}{hh:02}:{mm:02}:{ss:02}"));
            }
        }
        return Ok(parts.join(" "));
    }
    Ok(std::str::from_utf8(raw)?.trim().to_string())
}

#[cfg(feature = "h2")]
fn decode_pg_array(
    elem_ty: &Type,
    raw: &[u8],
    integer_datetimes: bool,
) -> Result<String, Box<dyn StdError + Sync + Send>> {
    if raw.len() < 12 {
        return Ok(std::str::from_utf8(raw)?.trim().to_string());
    }
    let ndim = i32::from_be_bytes(raw[0..4].try_into().unwrap());
    if !(0..=64).contains(&ndim) {
        return Ok(std::str::from_utf8(raw)?.trim().to_string());
    }
    let mut pos = 12usize;
    let mut total_elems: usize = if ndim == 0 { 0 } else { 1 };
    for _ in 0..ndim {
        if pos + 8 > raw.len() {
            return Err("truncated PostgreSQL array dimensions".into());
        }
        let dim = i32::from_be_bytes(raw[pos..pos + 4].try_into().unwrap());
        if dim < 0 {
            return Err("negative PostgreSQL array dimension".into());
        }
        total_elems = total_elems
            .checked_mul(dim as usize)
            .ok_or("PostgreSQL array element count overflow")?;
        pos += 8;
    }
    let mut items = Vec::with_capacity(total_elems.min(1024));
    for _ in 0..total_elems {
        if pos + 4 > raw.len() {
            return Err("truncated PostgreSQL array element length".into());
        }
        let len = i32::from_be_bytes(raw[pos..pos + 4].try_into().unwrap());
        pos += 4;
        if len < 0 {
            items.push("NULL".to_string());
            continue;
        }
        let ulen = len as usize;
        if pos + ulen > raw.len() {
            return Err("truncated PostgreSQL array element bytes".into());
        }
        let slice = &raw[pos..pos + ulen];
        pos += ulen;
        let val = decode_pg_wire_cell(elem_ty, slice, integer_datetimes)?;
        items.push(val.as_text().unwrap_or_else(|| "NULL".to_string()));
    }
    Ok(format!("{{{}}}", items.join(",")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "h2")]
    #[test]
    fn decodes_pg_numeric_date_time_timestamp_uuid_and_bytea() {
        // NUMERIC: -12345.67 => ndigits=3, weight=1, sign=0x4000, dscale=2, digits=[1, 2345, 6700]
        let mut num_raw = Vec::new();
        num_raw.extend_from_slice(&3u16.to_be_bytes());
        num_raw.extend_from_slice(&1i16.to_be_bytes());
        num_raw.extend_from_slice(&0x4000u16.to_be_bytes());
        num_raw.extend_from_slice(&2u16.to_be_bytes());
        num_raw.extend_from_slice(&1u16.to_be_bytes());
        num_raw.extend_from_slice(&2345u16.to_be_bytes());
        num_raw.extend_from_slice(&6700u16.to_be_bytes());
        assert_eq!(
            decode_pg_wire_cell(&Type::NUMERIC, &num_raw, true).unwrap(),
            CellValue::String("-12345.67".into())
        );

        // NUMERIC text fallback (e.g. text-format server response)
        assert_eq!(
            decode_pg_wire_cell(&Type::NUMERIC, b"99.95", true).unwrap(),
            CellValue::String("99.95".into())
        );

        // DATE: PG epoch (0 -> 2000-01-01), leap day (59 -> 2000-02-29), pre-2000 (-1 -> 1999-12-31)
        assert_eq!(
            decode_pg_wire_cell(&Type::DATE, &0i32.to_be_bytes(), true).unwrap(),
            CellValue::String("2000-01-01".into())
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::DATE, &59i32.to_be_bytes(), true).unwrap(),
            CellValue::String("2000-02-29".into())
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::DATE, &(-1i32).to_be_bytes(), true).unwrap(),
            CellValue::String("1999-12-31".into())
        );

        // TIME & TIMETZ (both integer microseconds and H2 float64 seconds)
        let t_usecs: i64 = (14 * 3600 + 30 * 60 + 5) * USEC_PER_SEC + 123_000;
        assert_eq!(
            decode_pg_wire_cell(&Type::TIME, &t_usecs.to_be_bytes(), true).unwrap(),
            CellValue::String("14:30:05.123".into())
        );
        let t_secs_f64: f64 = 14.0 * 3600.0 + 30.0 * 60.0 + 5.123;
        assert_eq!(
            decode_pg_wire_cell(&Type::TIME, &t_secs_f64.to_be_bytes(), false).unwrap(),
            CellValue::String("14:30:05.123".into())
        );

        let mut timetz_raw = Vec::new();
        timetz_raw.extend_from_slice(&((8 * 3600) * USEC_PER_SEC).to_be_bytes());
        timetz_raw.extend_from_slice(&(-8 * 3600i32).to_be_bytes()); // west of UTC = -28800 => +08:00
        assert_eq!(
            decode_pg_wire_cell(&Type::TIMETZ, &timetz_raw, true).unwrap(),
            CellValue::String("08:00:00+08:00".into())
        );

        // TIMESTAMP (integer_datetimes=true AND H2 float64 integer_datetimes=false) & TIMESTAMPTZ
        let pre_2000: i64 = -USEC_PER_SEC; // 1999-12-31 23:59:59
        assert_eq!(
            decode_pg_wire_cell(&Type::TIMESTAMP, &pre_2000.to_be_bytes(), true).unwrap(),
            CellValue::String("1999-12-31 23:59:59".into())
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::TIMESTAMP, &(-0.5f64).to_be_bytes(), false).unwrap(),
            CellValue::String("1999-12-31 23:59:59.5".into())
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::TIMESTAMPTZ, &0i64.to_be_bytes(), true).unwrap(),
            CellValue::String("2000-01-01T00:00:00Z".into())
        );

        // UUID & BYTEA & JSONB
        let u = Uuid::parse_str("550e8400-e29b-41d4-a716-446655440000").unwrap();
        assert_eq!(
            decode_pg_wire_cell(&Type::UUID, u.as_bytes(), true).unwrap(),
            CellValue::String("550e8400-e29b-41d4-a716-446655440000".into())
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::BYTEA, &[0xDE, 0xAD, 0xBE, 0xEF], true).unwrap(),
            CellValue::String("0xdeadbeef".into())
        );
        assert_eq!(
            decode_pg_text_bytea(r"\336\255\276\357").as_deref(),
            Some(&[0xDE, 0xAD, 0xBE, 0xEF][..])
        );
        assert_eq!(
            decode_pg_text_bytea(r"\xdeadbeef").as_deref(),
            Some(&[0xDE, 0xAD, 0xBE, 0xEF][..])
        );
        assert_eq!(
            decode_pg_wire_cell(&Type::JSONB, b"\x01{\"a\":1}", true).unwrap(),
            CellValue::String("{\"a\":1}".into())
        );
    }

    #[test]
    fn detects_tls_requirement_parameters() {
        let mut p = HashMap::new();
        p.insert("sslmode".into(), "require".into());
        assert_eq!(requested_tls_mode(&p).as_deref(), Some("sslmode=require"));

        let mut p2 = HashMap::new();
        p2.insert("sslmode".into(), "disable".into());
        assert_eq!(requested_tls_mode(&p2), None);

        let mut p3 = HashMap::new();
        p3.insert("ssl".into(), "true".into());
        assert_eq!(requested_tls_mode(&p3).as_deref(), Some("ssl=true"));
    }

    #[cfg(feature = "h2")]
    #[test]
    fn h2_binary_output_allowlist_matches_pg_server_thread_support() {
        for supported in [
            Type::BOOL,
            Type::BYTEA,
            Type::INT2,
            Type::INT4,
            Type::INT8,
            Type::FLOAT4,
            Type::FLOAT8,
            Type::DATE,
            Type::TIME,
            Type::TIMETZ,
            Type::TIMESTAMP,
            Type::TIMESTAMPTZ,
            Type::NUMERIC,
        ] {
            assert!(
                type_supports_h2_binary_output(&supported),
                "expected binary support for {supported}"
            );
        }
        for text_only in [
            Type::VARCHAR,
            Type::TEXT,
            Type::BPCHAR,
            Type::UUID,
            Type::JSON,
            Type::JSONB,
            Type::NAME,
            Type::UNKNOWN,
        ] {
            assert!(
                !type_supports_h2_binary_output(&text_only),
                "expected simple-text pre-routing for {text_only}"
            );
        }
    }
}
