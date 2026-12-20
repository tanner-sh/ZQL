use super::{
    parse_endpoint, ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ZqlError, ZqlResult,
    ResultColumn,
};
use mysql_async::consts::ColumnType;
use mysql_async::prelude::Queryable;
use mysql_async::{Column, Conn, OptsBuilder, Params, Row, Value as MysqlValue};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub struct MySqlSession {
    conn: Mutex<Conn>,
    kill_opts: OptsBuilder,
    connection_id: u32,
    db_type: DbType,
    broken: AtomicBool,
}

impl MySqlSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format!("无法解析 MySQL 连接地址：{}", params.jdbc_url))
        })?;
        let mut builder = OptsBuilder::default()
            .ip_or_hostname(ep.host)
            .tcp_port(ep.port)
            .user(if params.username.is_empty() { None } else { Some(params.username.clone()) })
            .pass(if params.password.is_empty() { None } else { Some(params.password.clone()) });
        if !ep.database.is_empty() {
            builder = builder.db_name(Some(ep.database));
        }
        let kill_opts = builder.clone();
        let conn = tokio::time::timeout(
            std::time::Duration::from_secs(params.connect_timeout_secs.max(1)),
            Conn::new(builder),
        )
        .await
        .map_err(|_| ZqlError::new(504, ErrorCode::ConnectionTestFailed, "MySQL 连接超时。"))?
        .map_err(|e| ZqlError::new(502, ErrorCode::ConnectionTestFailed, format!("MySQL 连接失败：{e}")))?;

        let connection_id = conn.id();
        Ok(Self {
            conn: Mutex::new(conn),
            kill_opts,
            connection_id,
            db_type: params.db_type,
            broken: AtomicBool::new(false),
        })
    }

    fn spawn_server_kill_query(&self) {
        if self.connection_id == 0 {
            return;
        }
        let opts = self.kill_opts.clone();
        let conn_id = self.connection_id;
        tokio::spawn(async move {
            let kill_fut = async {
                let mut killer = Conn::new(opts).await?;
                let sql = format!("KILL QUERY {conn_id}");
                let _ = killer.query_drop(sql).await;
                let _ = killer.disconnect().await;
                Ok::<(), mysql_async::Error>(())
            };
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), kill_fut).await;
        });
    }
}

fn mysql_err(e: mysql_async::Error) -> ZqlError {
    ZqlError::bad_request(format!("MySQL 执行失败：{e}"))
}

fn to_mysql_params(params: &[CellValue]) -> Params {
    if params.is_empty() {
        return Params::Empty;
    }
    let vals: Vec<MysqlValue> = params
        .iter()
        .map(|v| match v {
            CellValue::Null => MysqlValue::NULL,
            CellValue::Bool(b) => MysqlValue::Int(if *b { 1 } else { 0 }),
            CellValue::Int(n) => MysqlValue::Int(*n),
            CellValue::Float(f) => MysqlValue::Double(*f),
            CellValue::String(s) => MysqlValue::Bytes(s.as_bytes().to_vec()),
        })
        .collect();
    Params::Positional(vals)
}

fn from_mysql_bytes_typed(
    bytes: Vec<u8>,
    col_type: Option<ColumnType>,
    col_len: Option<u32>,
) -> CellValue {
    match col_type {
        Some(
            ColumnType::MYSQL_TYPE_TINY
            | ColumnType::MYSQL_TYPE_SHORT
            | ColumnType::MYSQL_TYPE_INT24
            | ColumnType::MYSQL_TYPE_LONG
            | ColumnType::MYSQL_TYPE_LONGLONG
            | ColumnType::MYSQL_TYPE_YEAR,
        ) => {
            if let Ok(s) = std::str::from_utf8(&bytes) {
                let trimmed = s.trim();
                if let Ok(n) = trimmed.parse::<i64>() {
                    return CellValue::Int(n);
                }
                return CellValue::String(trimmed.to_string());
            }
        }
        Some(ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE) => {
            if let Ok(s) = std::str::from_utf8(&bytes) {
                let trimmed = s.trim();
                if let Ok(f) = trimmed.parse::<f64>()
                    && f.is_finite()
                {
                    return CellValue::Float(f);
                }
                return CellValue::String(trimmed.to_string());
            }
        }
        Some(ColumnType::MYSQL_TYPE_BIT) => {
            if bytes.len() == 1 && col_len == Some(1) {
                return CellValue::Bool(bytes[0] != 0);
            }
            if !bytes.is_empty() && bytes.len() <= 8 {
                let mut acc = 0u64;
                for &b in &bytes {
                    acc = (acc << 8) | u64::from(b);
                }
                return i64::try_from(acc)
                    .map(CellValue::Int)
                    .unwrap_or_else(|_| CellValue::String(acc.to_string()));
            }
        }
        _ => {}
    }

    match String::from_utf8(bytes) {
        Ok(s) => CellValue::String(s),
        Err(err) => {
            let raw = err.into_bytes();
            let mut hex = String::with_capacity(2 + raw.len() * 2);
            hex.push_str("0x");
            for byte in raw {
                hex.push_str(&format!("{byte:02x}"));
            }
            CellValue::String(hex)
        }
    }
}

fn from_mysql_value(val: MysqlValue, col: Option<&Column>) -> CellValue {
    match val {
        MysqlValue::NULL => CellValue::Null,
        MysqlValue::Int(n) => CellValue::Int(n),
        MysqlValue::UInt(u) => {
            if let Ok(n) = i64::try_from(u) {
                CellValue::Int(n)
            } else {
                CellValue::String(u.to_string())
            }
        }
        MysqlValue::Float(f) => CellValue::Float(f as f64),
        MysqlValue::Double(d) => CellValue::Float(d),
        MysqlValue::Bytes(b) => from_mysql_bytes_typed(
            b,
            col.map(Column::column_type),
            col.map(Column::column_length),
        ),
        MysqlValue::Date(y, m, d, h, mi, s, us) => {
            if h == 0 && mi == 0 && s == 0 && us == 0 {
                CellValue::String(format!("{y:04}-{m:02}-{d:02}"))
            } else {
                CellValue::String(format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}"))
            }
        }
        MysqlValue::Time(neg, d, h, m, s, _us) => {
            let sign = if neg { "-" } else { "" };
            let total_h = d * 24 + u32::from(h);
            CellValue::String(format!("{sign}{total_h:02}:{m:02}:{s:02}"))
        }
    }
}

fn build_mysql_columns(cols: &[Column]) -> Vec<ResultColumn> {
    let mut columns = Vec::with_capacity(cols.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    for col in cols {
        let label = col.name_str().into_owned();
        let entry = seen.entry(label.clone()).or_insert(0);
        *entry += 1;
        let key = if *entry == 1 {
            label.clone()
        } else {
            format!("{label}_{}", *entry)
        };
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
    columns
}

#[async_trait]
impl DbSession for MySqlSession {
    async fn ping(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        conn.ping().await.map_err(mysql_err)
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let mut conn = self.conn.lock().await;
        let row: Option<(String, Option<String>, Option<String>)> = conn
            .query_first("SELECT VERSION(), DATABASE(), CURRENT_USER()")
            .await
            .map_err(mysql_err)?;
        let (ver, db, user) = row.unwrap_or(("unknown".into(), None, None));
        Ok(DatabaseServerInfo {
            db_type: self.db_type,
            product_name: self.db_type.label().into(),
            product_version: ver,
            driver_name: "mysql_async (rustls)".into(),
            current_namespace: db,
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
    ) -> ZqlResult<RawQueryResult> {
        let mut conn = self.conn.lock().await;
        let mp = to_mysql_params(params);
        let fut = async {
            if matches!(mp, Params::Empty) {
                let mut result = conn.query_iter(sql).await?;
                let col_defs: Vec<Column> = result.columns_ref().to_vec();
                let raw_rows: Vec<Row> = result.collect().await?;
                Ok::<_, mysql_async::Error>((col_defs, raw_rows))
            } else {
                let mut result = conn.exec_iter(sql, mp).await?;
                let col_defs: Vec<Column> = result.columns_ref().to_vec();
                let raw_rows: Vec<Row> = result.collect().await?;
                Ok::<_, mysql_async::Error>((col_defs, raw_rows))
            }
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let (col_defs, raw_rows) = tokio::select! {
            res = fut => res.map_err(mysql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")));
            }
        };

        let columns = if !col_defs.is_empty() {
            build_mysql_columns(&col_defs)
        } else if let Some(first) = raw_rows.first() {
            build_mysql_columns(first.columns_ref())
        } else {
            Vec::new()
        };

        let has_more = max_rows > 0 && raw_rows.len() > max_rows;
        let limit = if max_rows > 0 { raw_rows.len().min(max_rows) } else { raw_rows.len() };
        let mut rows = Vec::with_capacity(limit);
        for row in raw_rows.into_iter().take(limit) {
            let row_cols = row.columns();
            let vals: Vec<MysqlValue> = row.unwrap();
            let decoded: Vec<CellValue> = vals
                .into_iter()
                .enumerate()
                .map(|(idx, v)| from_mysql_value(v, row_cols.get(idx).or_else(|| col_defs.get(idx))))
                .collect();
            rows.push(decoded);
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
    ) -> ZqlResult<i64> {
        let mut conn = self.conn.lock().await;
        let mp = to_mysql_params(params);
        let fut = async {
            if matches!(mp, Params::Empty) {
                conn.query_drop(sql).await?;
            } else {
                conn.exec_drop(sql, mp).await?;
            }
            Ok::<i64, mysql_async::Error>(conn.affected_rows() as i64)
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        tokio::select! {
            res = fut => res.map_err(mysql_err),
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                Err(ZqlError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。"))
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                Err(ZqlError::new(408, ErrorCode::SqlTimeout, format!("SQL 执行超时（超过 {timeout_secs} 秒）。")))
            }
        }
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        conn.query_drop("START TRANSACTION").await.map_err(mysql_err)
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        conn.query_drop("COMMIT").await.map_err(mysql_err)
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        conn.query_drop("ROLLBACK").await.map_err(mysql_err)
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        let mut conn = self.conn.lock().await;
        let db: Option<Option<String>> = conn.query_first("SELECT DATABASE()").await.map_err(mysql_err)?;
        Ok(db.flatten())
    }

    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        let sql = format!("USE `{}`", namespace.replace('`', "``"));
        conn.query_drop(sql).await.map_err(mysql_err)
    }

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let mut conn = self.conn.lock().await;
        let dbs: Vec<String> = conn.query("SHOW DATABASES").await.map_err(mysql_err)?;
        Ok(dbs)
    }

    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let mut conn = self.conn.lock().await;
        let rows: Vec<(String, String, String, Option<String>)> = conn
            .exec(
                "SELECT TABLE_SCHEMA, TABLE_NAME, CASE TABLE_TYPE WHEN 'VIEW' THEN 'VIEW' ELSE 'TABLE' END, TABLE_COMMENT \
                 FROM information_schema.TABLES WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY TABLE_TYPE, TABLE_NAME",
                (namespace,),
            )
            .await
            .map_err(mysql_err)?;
        Ok(rows
            .into_iter()
            .map(|(s, n, t, r)| RawObjectSummary {
                schema_name: Some(s),
                name: n,
                object_type: t,
                remarks: r.filter(|x| !x.is_empty()),
            })
            .collect())
    }

    async fn inspect_columns(&self, namespace: Option<&str>, table: &str) -> ZqlResult<Vec<ColumnInfo>> {
        let mut conn = self.conn.lock().await;
        let rows: Vec<(String, String, String, Option<String>, String, String, Option<String>)> = conn
            .exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY, EXTRA, COLUMN_COMMENT \
                 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ? \
                 ORDER BY ORDINAL_POSITION",
                (namespace, table),
            )
            .await
            .map_err(mysql_err)?;
        Ok(rows
            .into_iter()
            .map(|(name, ty, nullable, dflt, key, extra, comment)| ColumnInfo {
                name,
                type_name: ty,
                column_size: None,
                decimal_digits: None,
                nullable: nullable.eq_ignore_ascii_case("YES"),
                default_value: dflt,
                primary_key: key.eq_ignore_ascii_case("PRI"),
                auto_increment: extra.to_ascii_lowercase().contains("auto_increment"),
                remarks: comment.filter(|c| !c.is_empty()),
                extra: if extra.is_empty() { None } else { Some(extra) },
            })
            .collect())
    }

    async fn inspect_indexes(&self, namespace: Option<&str>, table: &str) -> ZqlResult<Vec<IndexInfo>> {
        let mut conn = self.conn.lock().await;
        let rows: Vec<(String, i64, String, String)> = conn
            .exec(
                "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE FROM information_schema.STATISTICS \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ? ORDER BY INDEX_NAME, SEQ_IN_INDEX",
                (namespace, table),
            )
            .await
            .map_err(mysql_err)?;
        let mut order = Vec::new();
        let mut map: HashMap<String, IndexInfo> = HashMap::new();
        for (name, non_unique, col, ty) in rows {
            if let Some(existing) = map.get_mut(&name) {
                existing.columns.push(col);
            } else {
                order.push(name.clone());
                map.insert(
                    name.clone(),
                    IndexInfo {
                        primary_key_backing: name.eq_ignore_ascii_case("PRIMARY"),
                        name,
                        unique: non_unique == 0,
                        columns: vec![col],
                        index_type: Some(ty),
                    },
                );
            }
        }
        Ok(order.into_iter().filter_map(|k| map.remove(&k)).collect())
    }

    async fn inspect_foreign_keys(&self, namespace: Option<&str>, table: &str) -> ZqlResult<Vec<ForeignKeyInfo>> {
        let mut conn = self.conn.lock().await;
        let rows: Vec<(String, String, String, String, String)> = conn
            .exec(
                "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL",
                (namespace, table),
            )
            .await
            .map_err(mysql_err)?;
        Ok(rows
            .into_iter()
            .map(|(n, col, rs, rt, rc)| ForeignKeyInfo {
                name: Some(n),
                column: col,
                referenced_schema: Some(rs),
                referenced_table: rt,
                referenced_column: rc,
            })
            .collect())
    }

    async fn inspect_ddl(&self, namespace: Option<&str>, object_name: &str) -> ZqlResult<Option<String>> {
        let mut conn = self.conn.lock().await;
        let q = match namespace.filter(|s| !s.is_empty()) {
            Some(ns) => format!("SHOW CREATE TABLE `{}`.`{}`", ns.replace('`', "``"), object_name.replace('`', "``")),
            None => format!("SHOW CREATE TABLE `{}`", object_name.replace('`', "``")),
        };
        let row: Option<Row> = conn.query_first(q).await.map_err(mysql_err)?;
        Ok(row.and_then(|r| r.get::<String, usize>(1)))
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_protocol_restores_mysql_ints_floats_bits_and_keeps_decimals_exact() {
        assert_eq!(
            from_mysql_bytes_typed(b"42".to_vec(), Some(ColumnType::MYSQL_TYPE_LONG), None),
            CellValue::Int(42)
        );
        assert_eq!(
            from_mysql_bytes_typed(b"-9000000000".to_vec(), Some(ColumnType::MYSQL_TYPE_LONGLONG), None),
            CellValue::Int(-9_000_000_000)
        );
        assert_eq!(
            from_mysql_bytes_typed(b"3.5".to_vec(), Some(ColumnType::MYSQL_TYPE_DOUBLE), None),
            CellValue::Float(3.5)
        );
        assert_eq!(
            from_mysql_bytes_typed(vec![1u8], Some(ColumnType::MYSQL_TYPE_BIT), Some(1)),
            CellValue::Bool(true)
        );
        assert_eq!(
            from_mysql_bytes_typed(vec![0u8], Some(ColumnType::MYSQL_TYPE_BIT), Some(1)),
            CellValue::Bool(false)
        );
        assert_eq!(
            from_mysql_bytes_typed(b"123.45".to_vec(), Some(ColumnType::MYSQL_TYPE_NEWDECIMAL), None),
            CellValue::String("123.45".into())
        );
    }
}
