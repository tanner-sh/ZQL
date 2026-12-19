use super::{
    parse_endpoint, ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use mdd_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, MddError, MddResult,
    ResultColumn,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{AsyncMessage, Client, Config, NoTls, Row};
use tokio_util::sync::CancellationToken;

pub struct PostgresSession {
    client: Client,
    notices: Arc<Mutex<Vec<String>>>,
    db_type: DbType,
}

impl PostgresSession {
    pub async fn connect(params: &ConnectParams) -> MddResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            MddError::bad_request(format!("无法解析 PostgreSQL 连接地址：{}", params.jdbc_url))
        })?;
        let mut cfg = Config::new();
        cfg.host(&ep.host);
        cfg.port(ep.port);
        if !ep.database.is_empty() {
            cfg.dbname(&ep.database);
        }
        if !params.username.is_empty() {
            cfg.user(&params.username);
        }
        if !params.password.is_empty() {
            cfg.password(&params.password);
        }
        cfg.connect_timeout(std::time::Duration::from_secs(params.connect_timeout_secs.max(1)));

        let ssl_mode = ep
            .params
            .get("sslmode")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "prefer".into());

        let notices: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let notices_bg = notices.clone();

        let client = if ssl_mode == "require" || ssl_mode == "verify-ca" || ssl_mode == "verify-full" {
            let mut root_store = rustls::RootCertStore::empty();
            root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| MddError::internal(format!("初始化 TLS 配置失败：{e}")))?
                .with_root_certificates(root_store)
                .with_no_client_auth();
            let tls = tokio_postgres_rustls::MakeRustlsConnect::new(tls_cfg);
            let (client, mut conn) = cfg.connect(tls).await.map_err(|e| {
                MddError::new(502, ErrorCode::ConnectionTestFailed, format!("PostgreSQL TLS 连接失败：{e}"))
            })?;
            tokio::spawn(async move {
                while let Some(msg) = futures::future::poll_fn(|cx| conn.poll_message(cx)).await {
                    if let Ok(AsyncMessage::Notice(n)) = msg
                        && let Ok(mut guard) = notices_bg.lock() {
                            guard.push(n.message().to_string());
                        }
                }
            });
            client
        } else {
            let (client, mut conn) = cfg.connect(NoTls).await.map_err(|e| {
                MddError::new(502, ErrorCode::ConnectionTestFailed, format!("PostgreSQL 连接失败：{e}"))
            })?;
            tokio::spawn(async move {
                while let Some(msg) = futures::future::poll_fn(|cx| conn.poll_message(cx)).await {
                    if let Ok(AsyncMessage::Notice(n)) = msg
                        && let Ok(mut guard) = notices_bg.lock() {
                            guard.push(n.message().to_string());
                        }
                }
            });
            client
        };

        Ok(Self {
            client,
            notices,
            db_type: params.db_type,
        })
    }

    fn drain_notices(&self) -> Vec<String> {
        self.notices
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }
}

fn pg_err(err: tokio_postgres::Error) -> MddError {
    if let Some(db_err) = err.as_db_error() {
        if db_err.code().code() == "57014" {
            return MddError::new(408, ErrorCode::SqlTimeout, format!("PostgreSQL 语句已取消或超时：{}", db_err.message()));
        }
        return MddError::bad_request(format!("PostgreSQL 错误 [{}]：{}", db_err.code().code(), db_err.message()));
    }
    MddError::bad_request(format!("PostgreSQL 执行失败：{err}"))
}

enum PgBind {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

fn to_pg_binds(params: &[CellValue]) -> Vec<PgBind> {
    params
        .iter()
        .map(|v| match v {
            CellValue::Null => PgBind::Null,
            CellValue::Bool(b) => PgBind::Bool(*b),
            CellValue::Int(n) => PgBind::Int(*n),
            CellValue::Float(f) => PgBind::Float(*f),
            CellValue::String(s) => PgBind::Text(s.clone()),
        })
        .collect()
}

fn as_sql_refs(binds: &[PgBind]) -> Vec<&(dyn ToSql + Sync)> {
    binds
        .iter()
        .map(|b| match b {
            PgBind::Null => &None::<String> as &(dyn ToSql + Sync),
            PgBind::Bool(v) => v as &(dyn ToSql + Sync),
            PgBind::Int(v) => v as &(dyn ToSql + Sync),
            PgBind::Float(v) => v as &(dyn ToSql + Sync),
            PgBind::Text(v) => v as &(dyn ToSql + Sync),
        })
        .collect()
}

fn extract_pg_cell(row: &Row, idx: usize, ty: &Type) -> CellValue {
    match *ty {
        Type::BOOL => row.try_get::<_, Option<bool>>(idx).ok().flatten().map(CellValue::Bool).unwrap_or(CellValue::Null),
        Type::INT2 => row.try_get::<_, Option<i16>>(idx).ok().flatten().map(|v| CellValue::Int(v as i64)).unwrap_or(CellValue::Null),
        Type::INT4 => row.try_get::<_, Option<i32>>(idx).ok().flatten().map(|v| CellValue::Int(v as i64)).unwrap_or(CellValue::Null),
        Type::INT8 => row.try_get::<_, Option<i64>>(idx).ok().flatten().map(CellValue::Int).unwrap_or(CellValue::Null),
        Type::FLOAT4 => row.try_get::<_, Option<f32>>(idx).ok().flatten().map(|v| CellValue::Float(v as f64)).unwrap_or(CellValue::Null),
        Type::FLOAT8 => row.try_get::<_, Option<f64>>(idx).ok().flatten().map(CellValue::Float).unwrap_or(CellValue::Null),
        Type::JSON | Type::JSONB => row
            .try_get::<_, Option<serde_json::Value>>(idx)
            .ok()
            .flatten()
            .map(|v| CellValue::String(v.to_string()))
            .unwrap_or(CellValue::Null),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(idx)
            .ok()
            .flatten()
            .map(|bytes| {
                let mut hex = String::with_capacity(2 + bytes.len() * 2);
                hex.push_str("\\x");
                for b in bytes {
                    hex.push_str(&format!("{b:02x}"));
                }
                CellValue::String(hex)
            })
            .unwrap_or(CellValue::Null),
        _ => row
            .try_get::<_, Option<String>>(idx)
            .ok()
            .flatten()
            .map(CellValue::String)
            .unwrap_or(CellValue::Null),
    }
}

#[async_trait]
impl DbSession for PostgresSession {
    async fn ping(&self) -> MddResult<()> {
        self.client.simple_query("SELECT 1").await.map_err(pg_err)?;
        Ok(())
    }

    async fn server_info(&self) -> MddResult<DatabaseServerInfo> {
        let row = self
            .client
            .query_one("SELECT version(), current_schema(), current_user", &[])
            .await
            .map_err(pg_err)?;
        Ok(DatabaseServerInfo {
            db_type: self.db_type,
            product_name: "PostgreSQL".into(),
            product_version: row.get::<_, String>(0),
            driver_name: "tokio-postgres (rustls)".into(),
            current_namespace: row.get::<_, Option<String>>(1),
            current_user: row.get::<_, Option<String>>(2),
        })
    }

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> MddResult<RawQueryResult> {
        let _ = self.drain_notices();
        let cancel_tok = self.client.cancel_token();
        let binds = to_pg_binds(params);
        let refs = as_sql_refs(&binds);

        let fut = self.client.query(sql, &refs);
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));

        let pg_rows = tokio::select! {
            res = fut => res.map_err(pg_err)?,
            _ = cancel.cancelled() => {
                let _ = cancel_tok.cancel_query(NoTls).await;
                return Err(MddError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"));
            }
            _ = timeout => {
                let _ = cancel_tok.cancel_query(NoTls).await;
                return Err(MddError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")));
            }
        };

        let warnings = self.drain_notices();
        let mut columns = Vec::new();
        if let Some(first) = pg_rows.first() {
            let mut seen: HashMap<String, usize> = HashMap::new();
            for col in first.columns() {
                let label = col.name().to_string();
                let entry = seen.entry(label.clone()).or_insert(0);
                *entry += 1;
                let key = if *entry == 1 { label.clone() } else { format!("{label}_{}", *entry) };
                columns.push(ResultColumn {
                    key,
                    label,
                    type_name: Some(col.type_().name().to_string()),
                    nullable: true,
                    source_table: None,
                    source_column: None,
                    editable: false,
                });
            }
        }

        let has_more = max_rows > 0 && pg_rows.len() > max_rows;
        let limit = if max_rows > 0 { pg_rows.len().min(max_rows) } else { pg_rows.len() };
        let mut rows = Vec::with_capacity(limit);
        for row in pg_rows.iter().take(limit) {
            let mut vals = Vec::with_capacity(row.columns().len());
            for (idx, col) in row.columns().iter().enumerate() {
                vals.push(extract_pg_cell(row, idx, col.type_()));
            }
            rows.push(vals);
        }

        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings,
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> MddResult<i64> {
        let cancel_tok = self.client.cancel_token();
        let binds = to_pg_binds(params);
        let refs = as_sql_refs(&binds);
        let fut = self.client.execute(sql, &refs);
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let affected = tokio::select! {
            res = fut => res.map_err(pg_err)?,
            _ = cancel.cancelled() => {
                let _ = cancel_tok.cancel_query(NoTls).await;
                return Err(MddError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"));
            }
            _ = timeout => {
                let _ = cancel_tok.cancel_query(NoTls).await;
                return Err(MddError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")));
            }
        };
        Ok(affected as i64)
    }

    async fn begin_transaction(&self) -> MddResult<()> {
        self.client.batch_execute("BEGIN").await.map_err(pg_err)
    }

    async fn commit_transaction(&self) -> MddResult<()> {
        self.client.batch_execute("COMMIT").await.map_err(pg_err)
    }

    async fn rollback_transaction(&self) -> MddResult<()> {
        self.client.batch_execute("ROLLBACK").await.map_err(pg_err)
    }

    async fn current_namespace(&self) -> MddResult<Option<String>> {
        let row = self.client.query_one("SELECT current_schema()", &[]).await.map_err(pg_err)?;
        Ok(row.get(0))
    }

    async fn activate_namespace(&self, namespace: &str) -> MddResult<()> {
        let q = format!("SET search_path TO \"{}\"", namespace.replace('"', "\"\""));
        self.client.batch_execute(&q).await.map_err(pg_err)
    }

    async fn list_namespaces(&self) -> MddResult<Vec<String>> {
        let rows = self
            .client
            .query(
                "SELECT schema_name FROM information_schema.schemata \
                 WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' ORDER BY schema_name",
                &[],
            )
            .await
            .map_err(pg_err)?;
        Ok(rows.into_iter().map(|r| r.get(0)).collect())
    }

    async fn list_objects(&self, namespace: Option<&str>) -> MddResult<Vec<RawObjectSummary>> {
        let rows = self
            .client
            .query(
                "SELECT n.nspname, c.relname, \
                 CASE c.relkind WHEN 'r' THEN 'TABLE' WHEN 'p' THEN 'TABLE' WHEN 'v' THEN 'VIEW' WHEN 'm' THEN 'MATERIALIZED_VIEW' ELSE 'TABLE' END, \
                 obj_description(c.oid, 'pg_class') \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('r','p','v','m') AND n.nspname = COALESCE($1, current_schema()) \
                 ORDER BY c.relkind, c.relname",
                &[&namespace],
            )
            .await
            .map_err(pg_err)?;
        Ok(rows
            .into_iter()
            .map(|r| RawObjectSummary {
                schema_name: Some(r.get(0)),
                name: r.get(1),
                object_type: r.get(2),
                remarks: r.get(3),
            })
            .collect())
    }

    async fn inspect_columns(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<ColumnInfo>> {
        let rows = self
            .client
            .query(
                "SELECT a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                 pg_get_expr(ad.adbin, ad.adrelid), \
                 EXISTS(SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey)), \
                 col_description(c.oid, a.attnum) \
                 FROM pg_attribute a \
                 JOIN pg_class c ON c.oid = a.attrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 LEFT JOIN pg_attrdef ad ON ad.adrelid = a.attrelid AND ad.adnum = a.attnum \
                 WHERE n.nspname = COALESCE($1, current_schema()) AND c.relname = $2 \
                 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                &[&namespace, &table],
            )
            .await
            .map_err(pg_err)?;
        Ok(rows
            .into_iter()
            .map(|r| {
                let dflt: Option<String> = r.get(3);
                let auto_inc = dflt.as_deref().is_some_and(|d| d.starts_with("nextval("));
                ColumnInfo {
                    name: r.get(0),
                    type_name: r.get(1),
                    column_size: None,
                    decimal_digits: None,
                    nullable: r.get(2),
                    default_value: dflt,
                    primary_key: r.get(4),
                    auto_increment: auto_inc,
                    remarks: r.get(5),
                    extra: None,
                }
            })
            .collect())
    }

    async fn inspect_indexes(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<IndexInfo>> {
        let rows = self
            .client
            .query(
                "SELECT ic.relname, i.indisunique, i.indisprimary, \
                 ARRAY(SELECT a.attname FROM unnest(i.indkey) WITH ORDINALITY AS k(attnum, ord) \
                       JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum ORDER BY k.ord) \
                 FROM pg_index i \
                 JOIN pg_class t ON t.oid = i.indrelid \
                 JOIN pg_class ic ON ic.oid = i.indexrelid \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 WHERE n.nspname = COALESCE($1, current_schema()) AND t.relname = $2",
                &[&namespace, &table],
            )
            .await
            .map_err(pg_err)?;
        Ok(rows
            .into_iter()
            .map(|r| IndexInfo {
                name: r.get(0),
                unique: r.get(1),
                primary_key_backing: r.get(2),
                columns: r.get(3),
                index_type: Some("BTREE".into()),
            })
            .collect())
    }

    async fn inspect_foreign_keys(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<ForeignKeyInfo>> {
        let rows = self
            .client
            .query(
                "SELECT con.conname, a.attname, fn.nspname, ft.relname, fa.attname \
                 FROM pg_constraint con \
                 JOIN pg_class t ON t.oid = con.conrelid \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 JOIN pg_class ft ON ft.oid = con.confrelid \
                 JOIN pg_namespace fn ON fn.oid = ft.relnamespace \
                 JOIN unnest(con.conkey, con.confkey) AS cols(att, fatt) ON true \
                 JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = cols.att \
                 JOIN pg_attribute fa ON fa.attrelid = ft.oid AND fa.attnum = cols.fatt \
                 WHERE con.contype = 'f' AND n.nspname = COALESCE($1, current_schema()) AND t.relname = $2",
                &[&namespace, &table],
            )
            .await
            .map_err(pg_err)?;
        Ok(rows
            .into_iter()
            .map(|r| ForeignKeyInfo {
                name: Some(r.get(0)),
                column: r.get(1),
                referenced_schema: Some(r.get(2)),
                referenced_table: r.get(3),
                referenced_column: r.get(4),
            })
            .collect())
    }

    async fn inspect_ddl(&self, namespace: Option<&str>, object_name: &str) -> MddResult<Option<String>> {
        let row = self
            .client
            .query_opt(
                "SELECT pg_get_viewdef(c.oid, true) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind = 'v' AND n.nspname = COALESCE($1, current_schema()) AND c.relname = $2",
                &[&namespace, &object_name],
            )
            .await
            .map_err(pg_err)?;
        Ok(row.map(|r| format!("CREATE OR REPLACE VIEW \"{object_name}\" AS\n{};", r.get::<_, String>(0))))
    }
}
