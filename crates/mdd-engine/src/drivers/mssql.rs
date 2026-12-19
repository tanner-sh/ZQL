use super::{
    parse_endpoint, ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use mdd_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, MddError, MddResult,
    ResultColumn,
};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, Query};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;

pub struct MsSqlSession {
    client: Mutex<Client<Compat<TcpStream>>>,
    broken: AtomicBool,
}

impl MsSqlSession {
    pub async fn connect(params: &ConnectParams) -> MddResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            MddError::bad_request(format!("无法解析 SQL Server 连接地址：{}", params.jdbc_url))
        })?;
        let mut config = Config::new();
        config.host(&ep.host);
        config.port(ep.port);
        if !ep.database.is_empty() {
            config.database(&ep.database);
        }
        config.authentication(AuthMethod::sql_server(&params.username, &params.password));
        let trust_cert = ep
            .params
            .get("trustServerCertificate")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        if trust_cert {
            config.trust_cert();
        }
        if ep
            .params
            .get("encrypt")
            .is_some_and(|v| v.eq_ignore_ascii_case("false"))
        {
            config.encryption(EncryptionLevel::NotSupported);
        }

        let tcp = tokio::time::timeout(
            std::time::Duration::from_secs(params.connect_timeout_secs.max(1)),
            TcpStream::connect(config.get_addr()),
        )
        .await
        .map_err(|_| MddError::new(504, ErrorCode::ConnectionTestFailed, "SQL Server 连接超时。"))?
        .map_err(|e| MddError::new(502, ErrorCode::ConnectionTestFailed, format!("SQL Server TCP 连接失败：{e}")))?;
        tcp.set_nodelay(true).ok();

        let client = Client::connect(config, tcp.compat_write())
            .await
            .map_err(|e| MddError::new(502, ErrorCode::ConnectionTestFailed, format!("SQL Server TDS 握手失败：{e}")))?;

        Ok(Self {
            client: Mutex::new(client),
            broken: AtomicBool::new(false),
        })
    }
}

/// Translate JDBC/SQLite-style `?` placeholders outside string literals, identifiers, and comments
/// into SQL Server `@P1`, `@P2`, ... positional parameters expected by `tiberius`.
pub fn translate_question_marks_to_mssql(sql: &str) -> String {
    if !sql.contains('?') {
        return sql.to_string();
    }
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(sql.len() + 16);
    let mut i = 0;
    let mut idx = 0usize;

    while i < len {
        let ch = bytes[i];
        // Single-quoted string literal ('...')
        if ch == b'\'' {
            out.push('\'');
            i += 1;
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\'' {
                    if i < len && bytes[i] == b'\'' {
                        out.push('\'');
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        // Double-quoted identifier ("...")
        if ch == b'"' {
            out.push('"');
            i += 1;
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '"' {
                    if i < len && bytes[i] == b'"' {
                        out.push('"');
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        // Bracketed T-SQL identifier ([...])
        if ch == b'[' {
            out.push('[');
            i += 1;
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == ']' {
                    if i < len && bytes[i] == b']' {
                        out.push(']');
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        // Line comment --
        if ch == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        // Block comment /* ... */
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str("/*");
            i += 2;
            while i < len {
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    out.push_str("*/");
                    i += 2;
                    break;
                }
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
            }
            continue;
        }
        if ch == b'?' {
            idx += 1;
            out.push_str(&format!("@P{idx}"));
            i += 1;
            continue;
        }
        let c = sql[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn mssql_err(e: tiberius::error::Error) -> MddError {
    MddError::bad_request(format!("SQL Server 执行失败：{e}"))
}

fn from_tds_col(data: &ColumnData<'_>) -> CellValue {
    match data {
        ColumnData::Bit(Some(b)) => CellValue::Bool(*b),
        ColumnData::U8(Some(n)) => CellValue::Int(i64::from(*n)),
        ColumnData::I16(Some(n)) => CellValue::Int(i64::from(*n)),
        ColumnData::I32(Some(n)) => CellValue::Int(i64::from(*n)),
        ColumnData::I64(Some(n)) => CellValue::Int(*n),
        ColumnData::F32(Some(f)) => CellValue::Float(f64::from(*f)),
        ColumnData::F64(Some(f)) => CellValue::Float(*f),
        ColumnData::String(Some(s)) => CellValue::String(s.to_string()),
        ColumnData::Numeric(Some(n)) => CellValue::String(n.to_string()),
        ColumnData::Guid(Some(g)) => CellValue::String(g.to_string()),
        ColumnData::Xml(Some(x)) => CellValue::String(x.to_string()),
        ColumnData::Binary(Some(b)) => {
            let mut hex = String::with_capacity(2 + b.len() * 2);
            hex.push_str("0x");
            for byte in b.iter() {
                hex.push_str(&format!("{byte:02x}"));
            }
            CellValue::String(hex)
        }
        _ => CellValue::Null,
    }
}

#[async_trait]
impl DbSession for MsSqlSession {
    async fn ping(&self) -> MddResult<()> {
        let mut client = self.client.lock().await;
        client.simple_query("SELECT 1").await.map_err(mssql_err)?.into_results().await.map_err(mssql_err)?;
        Ok(())
    }

    async fn server_info(&self) -> MddResult<DatabaseServerInfo> {
        let mut client = self.client.lock().await;
        let row = client
            .simple_query("SELECT @@VERSION, SCHEMA_NAME(), SUSER_SNAME()")
            .await
            .map_err(mssql_err)?
            .into_row()
            .await
            .map_err(mssql_err)?;
        let (ver, ns, user) = row
            .map(|r| {
                (
                    r.get::<&str, usize>(0).unwrap_or("unknown").to_string(),
                    r.get::<&str, usize>(1).map(Into::into),
                    r.get::<&str, usize>(2).map(Into::into),
                )
            })
            .unwrap_or(("unknown".into(), None, None));
        Ok(DatabaseServerInfo {
            db_type: DbType::SqlServer,
            product_name: "SQL Server".into(),
            product_version: ver,
            driver_name: "tiberius (rustls)".into(),
            current_namespace: ns,
            current_user: user,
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
        let translated = if params.is_empty() {
            sql.to_string()
        } else {
            translate_question_marks_to_mssql(sql)
        };
        let mut client = self.client.lock().await;
        let fut = async {
            let mut q = Query::new(&translated);
            for p in params {
                match p {
                    CellValue::Null => q.bind(None::<&str>),
                    CellValue::Bool(b) => q.bind(*b),
                    CellValue::Int(n) => q.bind(*n),
                    CellValue::Float(f) => q.bind(*f),
                    CellValue::String(s) => q.bind(s.as_str()),
                }
            }
            let stream = q.query(&mut *client).await?;
            stream.into_first_result().await
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let tds_rows = tokio::select! {
            res = fut => res.map_err(mssql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                return Err(MddError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                return Err(MddError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")));
            }
        };

        let mut columns = Vec::new();
        if let Some(first) = tds_rows.first() {
            let mut seen: HashMap<String, usize> = HashMap::new();
            for col in first.columns() {
                let label = col.name().to_string();
                let entry = seen.entry(label.clone()).or_insert(0);
                *entry += 1;
                let key = if *entry == 1 { label.clone() } else { format!("{label}_{}", *entry) };
                columns.push(ResultColumn {
                    key,
                    label,
                    type_name: Some(format!("{:?}", col.column_type())),
                    nullable: true,
                    source_table: None,
                    source_column: None,
                    editable: false,
                });
            }
        }
        let has_more = max_rows > 0 && tds_rows.len() > max_rows;
        let limit = if max_rows > 0 { tds_rows.len().min(max_rows) } else { tds_rows.len() };
        let mut rows = Vec::with_capacity(limit);
        for r in tds_rows.into_iter().take(limit) {
            let vals: Vec<CellValue> = r.into_iter().map(|c| from_tds_col(&c)).collect();
            rows.push(vals);
        }
        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings: vec![],
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> MddResult<i64> {
        let translated = if params.is_empty() {
            sql.to_string()
        } else {
            translate_question_marks_to_mssql(sql)
        };
        let mut client = self.client.lock().await;
        let fut = async {
            let mut q = Query::new(&translated);
            for p in params {
                match p {
                    CellValue::Null => q.bind(None::<&str>),
                    CellValue::Bool(b) => q.bind(*b),
                    CellValue::Int(n) => q.bind(*n),
                    CellValue::Float(f) => q.bind(*f),
                    CellValue::String(s) => q.bind(s.as_str()),
                }
            }
            let res = q.execute(&mut *client).await?;
            Ok::<i64, tiberius::error::Error>(res.total() as i64)
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        tokio::select! {
            res = fut => res.map_err(mssql_err),
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                Err(MddError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"))
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                Err(MddError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")))
            }
        }
    }

    async fn begin_transaction(&self) -> MddResult<()> {
        self.execute_update("BEGIN TRANSACTION", &[], 15, CancellationToken::new()).await?;
        Ok(())
    }
    async fn commit_transaction(&self) -> MddResult<()> {
        self.execute_update("COMMIT TRANSACTION", &[], 15, CancellationToken::new()).await?;
        Ok(())
    }
    async fn rollback_transaction(&self) -> MddResult<()> {
        self.execute_update("ROLLBACK TRANSACTION", &[], 15, CancellationToken::new()).await?;
        Ok(())
    }
    async fn current_namespace(&self) -> MddResult<Option<String>> {
        let res = self.execute_query("SELECT SCHEMA_NAME()", &[], 1, 15, CancellationToken::new()).await?;
        Ok(res.rows.first().and_then(|r| r.first()).map(|v| v.as_display_string()))
    }
    async fn activate_namespace(&self, _namespace: &str) -> MddResult<()> {
        Ok(())
    }
    async fn list_namespaces(&self) -> MddResult<Vec<String>> {
        let res = self
            .execute_query(
                "SELECT name FROM sys.schemas WHERE principal_id < 16384 ORDER BY name",
                &[],
                500,
                15,
                CancellationToken::new(),
            )
            .await?;
        Ok(res.rows.into_iter().filter_map(|r| r.into_iter().next().map(|v| v.as_display_string())).collect())
    }
    async fn list_objects(&self, namespace: Option<&str>) -> MddResult<Vec<RawObjectSummary>> {
        let ns_param = namespace.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                "SELECT s.name, o.name, CASE o.type WHEN 'V' THEN 'VIEW' ELSE 'TABLE' END \
                 FROM sys.objects o JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE o.type IN ('U','V') AND s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY o.type, o.name",
                &[ns_param],
                5000,
                30,
                CancellationToken::new(),
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                Some(RawObjectSummary {
                    schema_name: Some(r.first()?.as_display_string()),
                    name: r.get(1)?.as_display_string(),
                    object_type: r.get(2)?.as_display_string(),
                    remarks: None,
                })
            })
            .collect())
    }
    async fn inspect_columns(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<ColumnInfo>> {
        let ns_param = namespace.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null);
        let tbl_param = CellValue::String(table.to_string());
        let pk_res = self
            .execute_query(
                "SELECT kcu.COLUMN_NAME \
                 FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc \
                 JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu \
                   ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME \
                  AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA \
                  AND tc.TABLE_NAME = kcu.TABLE_NAME \
                 WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' \
                   AND tc.TABLE_SCHEMA = COALESCE(@P1, SCHEMA_NAME()) \
                   AND tc.TABLE_NAME = @P2",
                &[ns_param.clone(), tbl_param.clone()],
                500,
                30,
                CancellationToken::new(),
            )
            .await
            .ok();
        let pk_set: HashSet<String> = pk_res
            .map(|r| {
                r.rows
                    .into_iter()
                    .filter_map(|row| row.into_iter().next().map(|v| v.as_display_string().to_lowercase()))
                    .collect()
            })
            .unwrap_or_default();

        let res = self
            .execute_query(
                "SELECT c.name, ty.name, c.is_nullable, c.is_identity, dc.definition \
                 FROM sys.columns c \
                 JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
                 JOIN sys.objects o ON o.object_id = c.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 LEFT JOIN sys.default_constraints dc ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2 ORDER BY c.column_id",
                &[ns_param, tbl_param],
                1000,
                30,
                CancellationToken::new(),
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                let name = r.first()?.as_display_string();
                let is_pk = pk_set.contains(&name.to_lowercase());
                Some(ColumnInfo {
                    name,
                    type_name: r.get(1)?.as_display_string(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: matches!(r.get(2), Some(CellValue::Bool(true))),
                    default_value: r.get(4).filter(|v| !v.is_null()).map(|v| v.as_display_string()),
                    primary_key: is_pk,
                    auto_increment: matches!(r.get(3), Some(CellValue::Bool(true))),
                    remarks: None,
                    extra: None,
                })
            })
            .collect())
    }
    async fn inspect_indexes(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<IndexInfo>> {
        let ns_param = namespace.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                "SELECT i.name, i.is_unique, i.is_primary_key, i.type_desc, c.name \
                 FROM sys.indexes i \
                 JOIN sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id AND ic.is_included_column = 0 \
                 JOIN sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
                 JOIN sys.objects o ON o.object_id = i.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE i.name IS NOT NULL AND s.name = COALESCE(@P1, SCHEMA_NAME()) AND o.name = @P2 \
                 ORDER BY i.name, ic.key_ordinal",
                &[ns_param, CellValue::String(table.to_string())],
                1000,
                30,
                CancellationToken::new(),
            )
            .await?;
        let mut order = Vec::new();
        let mut map: HashMap<String, IndexInfo> = HashMap::new();
        for r in res.rows {
            let Some(name) = r.first().filter(|v| !v.is_null()).map(|v| v.as_display_string()) else {
                continue;
            };
            let unique = matches!(r.get(1), Some(CellValue::Bool(true) | CellValue::Int(1)));
            let is_pk = matches!(r.get(2), Some(CellValue::Bool(true) | CellValue::Int(1)));
            let ty = r.get(3).filter(|v| !v.is_null()).map(|v| v.as_display_string());
            let Some(col) = r.get(4).filter(|v| !v.is_null()).map(|v| v.as_display_string()) else {
                continue;
            };
            if let Some(existing) = map.get_mut(&name) {
                existing.columns.push(col);
            } else {
                order.push(name.clone());
                map.insert(
                    name.clone(),
                    IndexInfo {
                        name,
                        unique: unique || is_pk,
                        columns: vec![col],
                        index_type: ty,
                        primary_key_backing: is_pk,
                    },
                );
            }
        }
        Ok(order.into_iter().filter_map(|k| map.remove(&k)).collect())
    }
    async fn inspect_foreign_keys(&self, namespace: Option<&str>, table: &str) -> MddResult<Vec<ForeignKeyInfo>> {
        let ns_param = namespace.map(|s| CellValue::String(s.to_string())).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                "SELECT fk.name, pc.name, rs.name, rt.name, rc.name \
                 FROM sys.foreign_keys fk \
                 JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
                 JOIN sys.tables pt ON pt.object_id = fkc.parent_object_id \
                 JOIN sys.schemas ps ON ps.schema_id = pt.schema_id \
                 JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
                 JOIN sys.tables rt ON rt.object_id = fkc.referenced_object_id \
                 JOIN sys.schemas rs ON rs.schema_id = rt.schema_id \
                 JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
                 WHERE ps.name = COALESCE(@P1, SCHEMA_NAME()) AND pt.name = @P2 \
                 ORDER BY fk.name, fkc.constraint_column_id",
                &[ns_param, CellValue::String(table.to_string())],
                1000,
                30,
                CancellationToken::new(),
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                Some(ForeignKeyInfo {
                    name: r.first().filter(|v| !v.is_null()).map(|v| v.as_display_string()),
                    column: r.get(1)?.as_display_string(),
                    referenced_schema: r.get(2).filter(|v| !v.is_null()).map(|v| v.as_display_string()),
                    referenced_table: r.get(3)?.as_display_string(),
                    referenced_column: r.get(4)?.as_display_string(),
                })
            })
            .collect())
    }
    async fn inspect_ddl(&self, _namespace: Option<&str>, _object_name: &str) -> MddResult<Option<String>> {
        Ok(None)
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_question_marks_to_tiberius_params_ignoring_literals_and_comments() {
        let sql = "SELECT 'a?b', [col?name] FROM [dbo].[t] -- ? comment\n WHERE a = ? AND b = /* ? */ ? AND c = @P9";
        let out = translate_question_marks_to_mssql(sql);
        assert_eq!(
            out,
            "SELECT 'a?b', [col?name] FROM [dbo].[t] -- ? comment\n WHERE a = @P1 AND b = /* ? */ @P2 AND c = @P9"
        );
    }
}
