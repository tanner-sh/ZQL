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
use crate::url::{H2Endpoint, parse_h2_url_for};
use async_trait::async_trait;
use serde_json::{Value, json};
#[cfg(feature = "h2")]
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
#[cfg(feature = "h2")]
use std::time::Instant;
use tokio::net::TcpStream;
#[cfg(feature = "h2")]
use tokio_postgres::types::{ToSql, Type};
#[cfg(feature = "h2")]
use tokio_postgres::{CancelToken, Client, NoTls, Row};
#[cfg(feature = "h2")]
use tokio_util::sync::CancellationToken;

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
            "multiResultSet": cfg!(feature = "h2"),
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
                ..
            } => {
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
                let addr = format!("{host}:{port}");
                let tcp_note = match tokio::time::timeout(
                    Duration::from_secs(req.connect_timeout_secs.clamp(1, 5)),
                    TcpStream::connect(&addr),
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
                        "suggestedPgUrl": format!("jdbc:postgresql://{host}:5435/{path}"),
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
        if !req.password.is_empty() {
            cfg.password(&req.password);
        }
        cfg.connect_timeout(Duration::from_secs(req.connect_timeout_secs.max(1)));

        let (client, connection) = cfg.connect(NoTls).await.map_err(|e| {
            RpcError::bad_gateway(i18n::h2_pg_connect_failed(locale, host, port, &e))
        })?;

        let cancel_token = client.cancel_token();
        tokio::spawn(async move {
            let _ = connection.await;
        });

        let sess = Self {
            client: Arc::new(client),
            cancel_token,
            username: req.username.clone(),
            default_schema: req.default_schema.clone(),
        };

        if let Some(ns) = req.default_schema.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let _ = sess.activate_namespace(ns).await;
        }
        Ok(sess)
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
            res = fut => res.map_err(|e| RpcError::sql_error(e.to_string())),
            _ = cancel.cancelled() => {
                let _ = self.cancel_token.cancel_query(NoTls).await;
                Err(RpcError::cancelled(i18n::sql_cancelled(locale)))
            }
            _ = tokio::time::sleep(timeout) => {
                let _ = self.cancel_token.cancel_query(NoTls).await;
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
            .map_err(|e| RpcError::bad_gateway(i18n::h2_pg_ping_failed(locale, &e)))?;
        Ok(())
    }

    async fn server_info(&self) -> RpcResult<DatabaseServerInfo> {
        let ver = self
            .client
            .query_opt("SELECT version()", &[])
            .await
            .ok()
            .flatten()
            .and_then(|r| r.try_get::<_, String>(0).ok())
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
        let rewritten = rewrite_qmark_to_pg(sql);
        let owned = OwnedPgParams::from_cells(params);
        let refs = owned.as_refs();
        let stmt = self
            .run_cancellable(timeout_secs, cancel.clone(), self.client.prepare(&rewritten))
            .await?;

        let columns = build_pg_columns(stmt.columns());
        let raw_rows = self
            .run_cancellable(timeout_secs, cancel, self.client.query(&stmt, &refs))
            .await?;

        let has_more = max_rows > 0 && raw_rows.len() > max_rows;
        let limit = if max_rows > 0 {
            raw_rows.len().min(max_rows)
        } else {
            raw_rows.len()
        };
        let mut rows = Vec::with_capacity(limit);
        for row in raw_rows.iter().take(limit) {
            rows.push(decode_pg_row(row));
        }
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
        let rewritten = rewrite_qmark_to_pg(sql);
        let owned = OwnedPgParams::from_cells(params);
        let refs = owned.as_refs();
        let affected = self
            .run_cancellable(timeout_secs, cancel, self.client.execute(&rewritten, &refs))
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
            .map_err(|e| RpcError::sql_error(e.to_string()))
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
        let row = self
            .client
            .query_opt("SELECT current_schema()", &[])
            .await
            .map_err(|e| RpcError::sql_error(e.to_string()))?;
        Ok(row.and_then(|r| r.try_get::<_, Option<String>>(0).ok().flatten()))
    }

    async fn activate_namespace(&self, namespace: &str) -> RpcResult<()> {
        let esc = namespace.replace('"', "\"\"");
        if self
            .client
            .batch_execute(&format!("SET SCHEMA \"{esc}\""))
            .await
            .is_err()
        {
            self.client
                .batch_execute(&format!("SET search_path TO \"{esc}\""))
                .await
                .map_err(|e| RpcError::sql_error(e.to_string()))?;
        }
        Ok(())
    }

    async fn list_namespaces(&self) -> RpcResult<Vec<String>> {
        let rows = self
            .client
            .query(
                "SELECT schema_name FROM information_schema.schemata ORDER BY schema_name",
                &[],
            )
            .await
            .map_err(|e| RpcError::sql_error(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| r.try_get::<_, String>(0).ok())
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
        let rows = self
            .client
            .query(
                "SELECT table_schema, table_name, table_type FROM information_schema.tables WHERE UPPER(table_schema) = UPPER($1) ORDER BY table_name",
                &[&schema],
            )
            .await
            .map_err(|e| RpcError::sql_error(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let raw_type = r
                    .try_get::<_, String>(2)
                    .unwrap_or_else(|_| "TABLE".into())
                    .to_ascii_uppercase();
                let obj_type = if raw_type.contains("VIEW") {
                    "VIEW"
                } else {
                    "TABLE"
                };
                Some(RawObjectSummary {
                    schema_name: r.try_get::<_, String>(0).ok(),
                    name: r.try_get::<_, String>(1).ok()?,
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
        let pk_rows = self
            .client
            .query(
                "SELECT kcu.column_name FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema WHERE tc.constraint_type = 'PRIMARY KEY' AND UPPER(tc.table_schema) = UPPER($1) AND UPPER(tc.table_name) = UPPER($2)",
                &[&schema, &table],
            )
            .await
            .unwrap_or_default();
        let pks: HashSet<String> = pk_rows
            .into_iter()
            .filter_map(|r| r.try_get::<_, String>(0).ok())
            .collect();

        let rows = self
            .client
            .query(
                "SELECT column_name, data_type, character_maximum_length, numeric_scale, is_nullable, column_default FROM information_schema.columns WHERE UPPER(table_schema) = UPPER($1) AND UPPER(table_name) = UPPER($2) ORDER BY ordinal_position",
                &[&schema, &table],
            )
            .await
            .map_err(|e| RpcError::sql_error(e.to_string()))?;

        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let name = r.try_get::<_, String>(0).ok()?;
                let primary_key = pks.contains(&name);
                let default_value = r.try_get::<_, Option<String>>(5).ok().flatten();
                let auto_increment = default_value
                    .as_deref()
                    .is_some_and(|d| d.to_ascii_lowercase().contains("nextval"));
                Some(ColumnInfo {
                    name,
                    type_name: r
                        .try_get::<_, String>(1)
                        .unwrap_or_else(|_| "VARCHAR".into()),
                    column_size: r.try_get::<_, Option<i32>>(2).ok().flatten(),
                    decimal_digits: r.try_get::<_, Option<i32>>(3).ok().flatten(),
                    nullable: r
                        .try_get::<_, String>(4)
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
        let rows = self
            .client
            .query(
                "SELECT index_name, non_unique, column_name FROM information_schema.indexes WHERE UPPER(table_schema) = UPPER($1) AND UPPER(table_name) = UPPER($2) ORDER BY index_name, ordinal_position",
                &[&schema, &table],
            )
            .await
            .unwrap_or_default();

        let mut out: Vec<IndexInfo> = Vec::new();
        for r in rows {
            let Ok(idx_name) = r.try_get::<_, String>(0) else {
                continue;
            };
            let Ok(col_name) = r.try_get::<_, String>(2) else {
                continue;
            };
            if let Some(existing) = out.iter_mut().find(|i| i.name == idx_name) {
                existing.columns.push(col_name);
            } else {
                let non_unique = r.try_get::<_, bool>(1).unwrap_or(true);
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
        let rows = self
            .client
            .query(
                "SELECT tc.constraint_name, kcu.column_name, ccu.table_schema, ccu.table_name, ccu.column_name FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema JOIN information_schema.constraint_column_usage ccu ON ccu.constraint_name = tc.constraint_name WHERE tc.constraint_type = 'FOREIGN KEY' AND UPPER(tc.table_schema) = UPPER($1) AND UPPER(tc.table_name) = UPPER($2) ORDER BY tc.constraint_name, kcu.ordinal_position",
                &[&schema, &table],
            )
            .await
            .unwrap_or_default();
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some(ForeignKeyInfo {
                    name: r.try_get::<_, String>(0).ok(),
                    column: r.try_get::<_, String>(1).ok()?,
                    referenced_schema: r.try_get::<_, String>(2).ok(),
                    referenced_table: r.try_get::<_, String>(3).ok()?,
                    referenced_column: r.try_get::<_, String>(4).ok()?,
                })
            })
            .collect())
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        _object_type: Option<&str>,
    ) -> RpcResult<Option<String>> {
        let cols = self.inspect_columns(namespace, object_name).await?;
        if cols.is_empty() {
            return Ok(None);
        }
        let mut ddl = String::from("CREATE TABLE ");
        if let Some(ns) = namespace.filter(|s| !s.is_empty()) {
            ddl.push('"');
            ddl.push_str(&ns.replace('"', "\"\""));
            ddl.push_str("\".");
        }
        ddl.push('"');
        ddl.push_str(&object_name.replace('"', "\"\""));
        ddl.push_str("\" (\n");
        let mut pks = Vec::new();
        for (i, c) in cols.iter().enumerate() {
            if c.primary_key {
                pks.push(format!("\"{}\"", c.name.replace('"', "\"\"")));
            }
            ddl.push_str(&format!("    \"{}\" {}", c.name.replace('"', "\"\""), c.type_name));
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
        let started = Instant::now();
        let qualified = match req.schema_name.as_deref() {
            Some(s) if !s.is_empty() => format!("\"{}\".{}", s.replace('"', "\"\""), req.name),
            _ => req.name.clone(),
        };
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
        let rows = self
            .client
            .query(
                "SELECT p.parameter_name, p.parameter_mode, p.data_type, p.ordinal_position, p.specific_name FROM information_schema.parameters p JOIN information_schema.routines r ON p.specific_schema = r.specific_schema AND p.specific_name = r.specific_name WHERE UPPER(r.routine_schema) = UPPER($1) AND UPPER(r.routine_name) = UPPER($2) ORDER BY p.ordinal_position",
                &[&schema, &name],
            )
            .await
            .unwrap_or_default();

        let mut out = Vec::new();
        for r in rows {
            let spec = r.try_get::<_, Option<String>>(4).ok().flatten();
            if let Some(filter) = specific_name
                && !spec
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(filter))
            {
                continue;
            }
            let ordinal = r.try_get::<_, i32>(3).unwrap_or(0);
            let mode = r
                .try_get::<_, String>(1)
                .unwrap_or_else(|_| "IN".into())
                .to_ascii_uppercase();
            out.push(RoutineParameterInfo {
                name: r
                    .try_get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| format!("param_{ordinal}")),
                mode,
                type_name: r
                    .try_get::<_, String>(2)
                    .unwrap_or_else(|_| "VARCHAR".into()),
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
fn rewrite_qmark_to_pg(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len() + 16);
    let mut in_single = false;
    let mut idx = 1usize;
    for ch in sql.chars() {
        if ch == '\'' {
            in_single = !in_single;
            out.push(ch);
        } else if ch == '?' && !in_single {
            out.push('$');
            out.push_str(&idx.to_string());
            idx += 1;
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(feature = "h2")]
enum OwnedPgParam {
    Null(Option<String>),
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

#[cfg(feature = "h2")]
struct OwnedPgParams(Vec<OwnedPgParam>);

#[cfg(feature = "h2")]
impl OwnedPgParams {
    fn from_cells(cells: &[CellValue]) -> Self {
        let items = cells
            .iter()
            .map(|c| match c {
                CellValue::Null => OwnedPgParam::Null(None),
                CellValue::Bool(b) => OwnedPgParam::Bool(*b),
                CellValue::Int(n) => OwnedPgParam::Int(*n),
                CellValue::Float(f) => OwnedPgParam::Float(*f),
                CellValue::String(s) => OwnedPgParam::Text(s.clone()),
            })
            .collect();
        Self(items)
    }

    fn as_refs(&self) -> Vec<&(dyn ToSql + Sync)> {
        self.0
            .iter()
            .map(|p| match p {
                OwnedPgParam::Null(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Bool(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Int(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Float(v) => v as &(dyn ToSql + Sync),
                OwnedPgParam::Text(v) => v as &(dyn ToSql + Sync),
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

#[cfg(feature = "h2")]
fn decode_pg_row(row: &Row) -> Vec<CellValue> {
    let mut out = Vec::with_capacity(row.len());
    for (idx, col) in row.columns().iter().enumerate() {
        let val = match *col.type_() {
            Type::BOOL => match row.try_get::<_, Option<bool>>(idx) {
                Ok(Some(b)) => CellValue::Bool(b),
                _ => CellValue::Null,
            },
            Type::INT2 => match row.try_get::<_, Option<i16>>(idx) {
                Ok(Some(v)) => CellValue::Int(i64::from(v)),
                _ => CellValue::Null,
            },
            Type::INT4 => match row.try_get::<_, Option<i32>>(idx) {
                Ok(Some(v)) => CellValue::Int(i64::from(v)),
                _ => CellValue::Null,
            },
            Type::INT8 => match row.try_get::<_, Option<i64>>(idx) {
                Ok(Some(v)) => CellValue::Int(v),
                _ => CellValue::Null,
            },
            Type::FLOAT4 => match row.try_get::<_, Option<f32>>(idx) {
                Ok(Some(v)) => CellValue::Float(f64::from(v)),
                _ => CellValue::Null,
            },
            Type::FLOAT8 => match row.try_get::<_, Option<f64>>(idx) {
                Ok(Some(v)) => CellValue::Float(v),
                _ => CellValue::Null,
            },
            _ => match row.try_get::<_, Option<String>>(idx) {
                Ok(Some(s)) => CellValue::String(s),
                _ => CellValue::Null,
            },
        };
        out.push(val);
    }
    out
}
