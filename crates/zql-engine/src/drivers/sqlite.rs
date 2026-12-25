use crate::i18n::drivers::{
    DriverMsg, format_sql_timeout, format_sqlite_exec_failed, format_sqlite_open_failed,
    format_sqlite_spawn_worker_failed,
};
use super::{ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult};
use async_trait::async_trait;
use zql_core::i18n::{Locale, current_locale, with_locale};
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ZqlError, ZqlResult,
    ResultColumn,
};
use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

enum SqliteCmd {
    Ping(oneshot::Sender<ZqlResult<()>>),
    ServerInfo(oneshot::Sender<ZqlResult<DatabaseServerInfo>>),
    Query {
        sql: String,
        params: Vec<CellValue>,
        max_rows: usize,
        reply: oneshot::Sender<ZqlResult<RawQueryResult>>,
    },
    Update {
        sql: String,
        params: Vec<CellValue>,
        reply: oneshot::Sender<ZqlResult<i64>>,
    },
    ExecRaw {
        sql: String,
        reply: oneshot::Sender<ZqlResult<()>>,
    },
    ListNamespaces(oneshot::Sender<ZqlResult<Vec<String>>>),
    ListObjects(Option<String>, oneshot::Sender<ZqlResult<Vec<RawObjectSummary>>>),
    InspectColumns(Option<String>, String, oneshot::Sender<ZqlResult<Vec<ColumnInfo>>>),
    InspectIndexes(Option<String>, String, oneshot::Sender<ZqlResult<Vec<IndexInfo>>>),
    InspectForeignKeys(Option<String>, String, oneshot::Sender<ZqlResult<Vec<ForeignKeyInfo>>>),
    InspectDdl(Option<String>, String, oneshot::Sender<ZqlResult<Option<String>>>),
}

struct ScopedSqliteCmd {
    locale: Locale,
    cmd: SqliteCmd,
}

/// Live SQLite session running on a dedicated OS thread with `InterruptHandle` cancellation support.
pub struct SqliteSession {
    tx: std_mpsc::Sender<ScopedSqliteCmd>,
    interrupt: InterruptHandle,
    broken: AtomicBool,
}

impl SqliteSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let path = resolve_sqlite_path(&params.jdbc_url);
        let readonly = params.readonly;
        let connect_locale = current_locale();
        let (init_tx, init_rx) =
            oneshot::channel::<ZqlResult<(std_mpsc::Sender<ScopedSqliteCmd>, InterruptHandle)>>();

        std::thread::Builder::new()
            .name("zql-sqlite-session".into())
            .spawn(move || {
                let conn_res = if path == ":memory:" {
                    Connection::open_in_memory()
                } else if readonly {
                    Connection::open_with_flags(
                        &path,
                        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                } else {
                    Connection::open(&path)
                };
                let conn = match conn_res {
                    Ok(c) => {
                        let init_pragmas = if readonly {
                            "PRAGMA query_only = ON; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 10000;"
                        } else {
                            "PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 10000;"
                        };
                        let _ = c.execute_batch(init_pragmas);
                        c
                    }
                    Err(e) => {
                        let msg = with_locale(connect_locale, || {
                            format_sqlite_open_failed(&path, e)
                        });
                        let _ = init_tx.send(Err(ZqlError::new(
                            502,
                            ErrorCode::ConnectionTestFailed,
                            msg,
                        )));
                        return;
                    }
                };
                let interrupt = conn.get_interrupt_handle();
                let (cmd_tx, cmd_rx) = std_mpsc::channel::<ScopedSqliteCmd>();
                if init_tx.send(Ok((cmd_tx, interrupt))).is_err() {
                    return;
                }
                while let Ok(scoped) = cmd_rx.recv() {
                    with_locale(scoped.locale, || handle_cmd(&conn, scoped.cmd));
                }
            })
            .map_err(|e| ZqlError::internal(format_sqlite_spawn_worker_failed(e)))?;

        let (tx, interrupt) = init_rx
            .await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteWorkerExited.text()))??;
        Ok(Self {
            tx,
            interrupt,
            broken: AtomicBool::new(false),
        })
    }

    fn send_cmd(&self, cmd: SqliteCmd) -> ZqlResult<()> {
        self.tx
            .send(ScopedSqliteCmd {
                locale: current_locale(),
                cmd,
            })
            .map_err(|_| {
                self.broken.store(true, Ordering::Release);
                ZqlError::new(
                    502,
                    ErrorCode::ConnectionOperationFailed,
                    DriverMsg::SqliteSessionClosed.text(),
                )
            })
    }
}

fn resolve_sqlite_path(jdbc_url: &str) -> String {
    let trimmed = jdbc_url.trim();
    let stripped = trimmed
        .strip_prefix("jdbc:sqlite:")
        .or_else(|| trimmed.strip_prefix("sqlite://"))
        .or_else(|| trimmed.strip_prefix("sqlite:"))
        .unwrap_or(trimmed);
    let path = stripped.split('?').next().unwrap_or(stripped).trim();
    if path.is_empty() || path.eq_ignore_ascii_case(":memory:") {
        ":memory:".into()
    } else {
        path.to_string()
    }
}

fn to_sqlite_params(params: &[CellValue]) -> Vec<SqliteValue> {
    params
        .iter()
        .map(|v| match v {
            CellValue::Null => SqliteValue::Null,
            CellValue::Bool(b) => SqliteValue::Integer(if *b { 1 } else { 0 }),
            CellValue::Int(n) => SqliteValue::Integer(*n),
            CellValue::Float(f) => SqliteValue::Real(*f),
            CellValue::String(s) => SqliteValue::Text(s.clone()),
        })
        .collect()
}

fn from_value_ref(v: ValueRef<'_>) -> CellValue {
    match v {
        ValueRef::Null => CellValue::Null,
        ValueRef::Integer(n) => CellValue::Int(n),
        ValueRef::Real(f) => CellValue::Float(f),
        ValueRef::Text(bytes) => CellValue::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut hex = String::with_capacity(2 + bytes.len() * 2);
            hex.push_str("0x");
            for b in bytes {
                hex.push_str(&format!("{b:02x}"));
            }
            CellValue::String(hex)
        }
    }
}

fn map_sqlite_error(err: rusqlite::Error) -> ZqlError {
    if let rusqlite::Error::SqliteFailure(ref f, _) = err
        && f.code == rusqlite::ErrorCode::OperationInterrupted
    {
        return ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text());
    }
    ZqlError::bad_request(format_sqlite_exec_failed(err))
}

pub(crate) fn sqlite_pragma_sql(namespace: Option<&str>, pragma: &str, target: &str) -> String {
    let escaped_target = target.replace('"', "\"\"");
    match namespace.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sc) => format!(
            "PRAGMA \"{}\".{pragma}(\"{escaped_target}\")",
            sc.replace('"', "\"\"")
        ),
        None => format!("PRAGMA {pragma}(\"{escaped_target}\")"),
    }
}

fn handle_cmd(conn: &Connection, cmd: SqliteCmd) {
    match cmd {
        SqliteCmd::Ping(reply) => {
            let res = conn
                .query_row("SELECT 1", [], |_| Ok(()))
                .map_err(map_sqlite_error);
            let _ = reply.send(res);
        }
        SqliteCmd::ServerInfo(reply) => {
            let ver: String = conn
                .query_row("SELECT sqlite_version()", [], |r| r.get(0))
                .unwrap_or_else(|_| "unknown".into());
            let _ = reply.send(Ok(DatabaseServerInfo {
                db_type: DbType::Sqlite,
                product_name: "SQLite".into(),
                product_version: ver,
                driver_name: "rusqlite (bundled)".into(),
                current_namespace: Some("main".into()),
                current_user: None,
            }));
        }
        SqliteCmd::Query {
            sql,
            params,
            max_rows,
            reply,
        } => {
            let res = run_query(conn, &sql, &params, max_rows);
            let _ = reply.send(res);
        }
        SqliteCmd::Update { sql, params, reply } => {
            let res = run_update(conn, &sql, &params);
            let _ = reply.send(res);
        }
        SqliteCmd::ExecRaw { sql, reply } => {
            let res = conn.execute_batch(&sql).map_err(map_sqlite_error);
            let _ = reply.send(res);
        }
        SqliteCmd::ListNamespaces(reply) => {
            let res = (|| {
                let mut stmt = conn.prepare("PRAGMA database_list").map_err(map_sqlite_error)?;
                let rows = stmt
                    .query_map([], |r| r.get::<_, String>(1))
                    .map_err(map_sqlite_error)?;
                let mut out = Vec::new();
                for name in rows {
                    out.push(name.map_err(map_sqlite_error)?);
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::ListObjects(ns, reply) => {
            let schema = ns
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("main")
                .to_string();
            let res = (|| {
                let sql = format!(
                    "SELECT name, type FROM \"{}\".sqlite_master \
                     WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY type, name",
                    schema.replace('"', "\"\"")
                );
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
                let rows = stmt
                    .query_map([], |r| {
                        let name: String = r.get(0)?;
                        let kind: String = r.get(1)?;
                        Ok(RawObjectSummary {
                            schema_name: Some(schema.clone()),
                            name,
                            object_type: kind.to_ascii_uppercase(),
                            remarks: None,
                        })
                    })
                    .map_err(map_sqlite_error)?;
                let mut out = Vec::new();
                for item in rows {
                    out.push(item.map_err(map_sqlite_error)?);
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectColumns(ns, table, reply) => {
            let res = (|| {
                let sql = sqlite_pragma_sql(ns.as_deref(), "table_info", &table);
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
                let rows = stmt
                    .query_map([], |r| {
                        let name: String = r.get(1)?;
                        let type_name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
                        let notnull: i32 = r.get(3)?;
                        let dflt: Option<String> = r.get(4)?;
                        let pk: i32 = r.get(5)?;
                        Ok(ColumnInfo {
                            name,
                            type_name,
                            column_size: None,
                            decimal_digits: None,
                            nullable: notnull == 0 && pk == 0,
                            default_value: dflt,
                            primary_key: pk > 0,
                            auto_increment: false,
                            remarks: None,
                            extra: None,
                        })
                    })
                    .map_err(map_sqlite_error)?;
                let mut out = Vec::new();
                for item in rows {
                    out.push(item.map_err(map_sqlite_error)?);
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectIndexes(ns, table, reply) => {
            let res = (|| {
                let sql = sqlite_pragma_sql(ns.as_deref(), "index_list", &table);
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
                let list: Vec<(String, bool, String)> = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(1)?,
                            r.get::<_, i32>(2)? != 0,
                            r.get::<_, String>(3).unwrap_or_default(),
                        ))
                    })
                    .map_err(map_sqlite_error)?
                    .collect::<Result<_, _>>()
                    .map_err(map_sqlite_error)?;

                let mut out = Vec::new();
                for (name, unique, origin) in list {
                    let info_sql = sqlite_pragma_sql(ns.as_deref(), "index_info", &name);
                    let mut is = conn.prepare(&info_sql).map_err(map_sqlite_error)?;
                    let cols: Vec<String> = is
                        .query_map([], |r| r.get::<_, Option<String>>(2))
                        .map_err(map_sqlite_error)?
                        .filter_map(|r| r.ok().flatten())
                        .collect();
                    out.push(IndexInfo {
                        name,
                        unique,
                        columns: cols,
                        index_type: Some("BTREE".into()),
                        primary_key_backing: origin == "pk",
                    });
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectForeignKeys(ns, table, reply) => {
            let ref_schema = ns
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("main")
                .to_string();
            let res = (|| {
                let sql = sqlite_pragma_sql(ns.as_deref(), "foreign_key_list", &table);
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
                let rows = stmt
                    .query_map([], |r| {
                        let id: i64 = r.get(0)?;
                        let ref_table: String = r.get(2)?;
                        let from_col: String = r.get(3)?;
                        let to_col: String = r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "id".into());
                        Ok(ForeignKeyInfo {
                            name: Some(format!("fk_{table}_{id}")),
                            column: from_col,
                            referenced_schema: Some(ref_schema.clone()),
                            referenced_table: ref_table,
                            referenced_column: to_col,
                        })
                    })
                    .map_err(map_sqlite_error)?;
                let mut out = Vec::new();
                for item in rows {
                    out.push(item.map_err(map_sqlite_error)?);
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectDdl(ns, object_name, reply) => {
            let sql = match ns.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(sc) => format!(
                    "SELECT sql FROM \"{}\".sqlite_master WHERE lower(name) = lower(?1) LIMIT 1",
                    sc.replace('"', "\"\"")
                ),
                None => "SELECT sql FROM sqlite_master WHERE lower(name) = lower(?1) LIMIT 1".to_string(),
            };
            let res = conn
                .query_row(&sql, [object_name], |r| r.get::<_, Option<String>>(0))
                .map_err(map_sqlite_error)
                .or(Ok(None));
            let _ = reply.send(res);
        }
    }
}

fn run_query(
    conn: &Connection,
    sql: &str,
    params: &[CellValue],
    max_rows: usize,
) -> ZqlResult<RawQueryResult> {
    let mut stmt = conn.prepare(sql).map_err(map_sqlite_error)?;
    let col_count = stmt.column_count();
    let mut seen_keys: HashMap<String, usize> = HashMap::new();
    let mut columns = Vec::with_capacity(col_count);
    for idx in 0..col_count {
        let label = stmt.column_name(idx).unwrap_or("col").to_string();
        let entry = seen_keys.entry(label.clone()).or_insert(0);
        *entry += 1;
        let key = if *entry == 1 {
            label.clone()
        } else {
            format!("{label}_{}", *entry)
        };
        columns.push(ResultColumn {
            key,
            label,
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
    }

    let bound = to_sqlite_params(params);
    if col_count == 0 {
        let affected = stmt
            .execute(rusqlite::params_from_iter(bound.iter()))
            .map_err(map_sqlite_error)?;
        return Ok(RawQueryResult {
            columns: vec![],
            rows: vec![],
            affected_rows: affected as i64,
            has_more: false,
            warnings: vec![],
            extra_result_sets: vec![],
        });
    }

    let mut rows_cursor = stmt
        .query(rusqlite::params_from_iter(bound.iter()))
        .map_err(map_sqlite_error)?;
    let mut rows = Vec::new();
    let mut has_more = false;
    while let Some(row) = rows_cursor.next().map_err(map_sqlite_error)? {
        if max_rows > 0 && rows.len() >= max_rows {
            has_more = true;
            break;
        }
        let mut r = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let v = row.get_ref(idx).map_err(map_sqlite_error)?;
            r.push(from_value_ref(v));
        }
        rows.push(r);
    }

    Ok(RawQueryResult {
        columns,
        rows,
        affected_rows: 0,
        has_more,
        warnings: vec![],
        extra_result_sets: vec![],
    })
}

fn run_update(conn: &Connection, sql: &str, params: &[CellValue]) -> ZqlResult<i64> {
    let bound = to_sqlite_params(params);
    let affected = conn
        .execute(sql, rusqlite::params_from_iter(bound.iter()))
        .map_err(map_sqlite_error)?;
    Ok(affected as i64)
}

#[async_trait]
impl DbSession for SqliteSession {
    async fn ping(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::Ping(tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqlitePingChannelClosed.text()))?
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ServerInfo(tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::Query {
            sql: sql.to_string(),
            params: params.to_vec(),
            max_rows,
            reply: tx,
        })?;

        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        tokio::select! {
            res = rx => res.map_err(|_| {
                self.broken.store(true, Ordering::Release);
                ZqlError::internal(DriverMsg::SqliteQueryChannelClosed.text())
            })?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.interrupt.interrupt();
                Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()))
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.interrupt.interrupt();
                Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)))
            }
        }
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::Update {
            sql: sql.to_string(),
            params: params.to_vec(),
            reply: tx,
        })?;
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        tokio::select! {
            res = rx => res.map_err(|_| {
                self.broken.store(true, Ordering::Release);
                ZqlError::internal(DriverMsg::SqliteUpdateChannelClosed.text())
            })?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.interrupt.interrupt();
                Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()))
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.interrupt.interrupt();
                Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)))
            }
        }
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ExecRaw { sql: "BEGIN TRANSACTION".into(), reply: tx })?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteTxChannelClosed.text()))?
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ExecRaw { sql: "COMMIT".into(), reply: tx })?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteTxChannelClosed.text()))?
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ExecRaw { sql: "ROLLBACK".into(), reply: tx })?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteTxChannelClosed.text()))?
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        Ok(Some("main".into()))
    }

    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        if namespace.eq_ignore_ascii_case("main") {
            return Ok(());
        }
        Err(ZqlError::bad_request(
            DriverMsg::SqliteSwitchNamespaceUnsupported.text(),
        ))
    }

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ListNamespaces(tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ListObjects(namespace.map(Into::into), tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_columns(&self, ns: Option<&str>, table: &str) -> ZqlResult<Vec<ColumnInfo>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectColumns(ns.map(Into::into), table.to_string(), tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_indexes(&self, ns: Option<&str>, table: &str) -> ZqlResult<Vec<IndexInfo>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectIndexes(ns.map(Into::into), table.to_string(), tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_foreign_keys(&self, ns: Option<&str>, table: &str) -> ZqlResult<Vec<ForeignKeyInfo>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectForeignKeys(ns.map(Into::into), table.to_string(), tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_ddl(&self, ns: Option<&str>, object_name: &str) -> ZqlResult<Option<String>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectDdl(ns.map(Into::into), object_name.to_string(), tx))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use zql_core::DriverMode;
    use zql_core::i18n::{Locale, contains_cjk, with_locale};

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

    #[tokio::test]
    async fn sqlite_worker_thread_propagates_scoped_locale() {
        let params = ConnectParams {
            db_type: DbType::Sqlite,
            jdbc_url: "jdbc:sqlite::memory:".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::Native,
            drivers_dir: None,
            readonly: false,
        };
        let sess = SqliteSession::connect(&params).await.unwrap();
        for &loc in Locale::ALL {
            let err = run_in_locale(
                loc,
                sess.execute_query(
                    "SELECT * FROM nonexistent_table_i18n",
                    &[],
                    10,
                    5,
                    CancellationToken::new(),
                ),
            )
            .await
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::BadRequest);
            match loc {
                Locale::ZhCn => assert!(err.message.starts_with("SQLite 执行失败：")),
                Locale::ZhTw => assert!(err.message.starts_with("SQLite 執行失敗：")),
                Locale::En => {
                    assert!(err.message.starts_with("SQLite execution failed:"));
                    assert!(!contains_cjk(&err.message));
                }
            }
        }
    }

    #[test]
    fn sqlite_pragma_sql_quotes_optional_attached_schema() {
        assert_eq!(
            sqlite_pragma_sql(None, "table_info", "orders"),
            "PRAGMA table_info(\"orders\")"
        );
        assert_eq!(
            sqlite_pragma_sql(Some("  "), "table_info", "orders"),
            "PRAGMA table_info(\"orders\")"
        );
        assert_eq!(
            sqlite_pragma_sql(Some("aux"), "table_info", "orders"),
            "PRAGMA \"aux\".table_info(\"orders\")"
        );
        assert_eq!(
            sqlite_pragma_sql(Some("a\"b"), "index_list", "t\"1"),
            "PRAGMA \"a\"\"b\".index_list(\"t\"\"1\")"
        );
    }

    #[tokio::test]
    async fn sqlite_inspect_metadata_supports_attached_schemas() {
        let params = ConnectParams {
            db_type: DbType::Sqlite,
            jdbc_url: "jdbc:sqlite::memory:".into(),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::Native,
            drivers_dir: None,
            readonly: false,
        };
        let sess = SqliteSession::connect(&params).await.unwrap();
        for stmt in [
            "CREATE TABLE main.shared_tbl (main_id INTEGER PRIMARY KEY, main_label TEXT NOT NULL)",
            "ATTACH DATABASE ':memory:' AS aux",
            "CREATE TABLE aux.parent_ref (pid INTEGER PRIMARY KEY)",
            "CREATE TABLE aux.shared_tbl (\
                aux_id INTEGER PRIMARY KEY, \
                parent_id INTEGER REFERENCES parent_ref(pid), \
                aux_code TEXT NOT NULL\
            )",
            "CREATE INDEX aux.idx_shared_code ON shared_tbl(aux_code)",
            "CREATE VIEW aux.v_aux_shared AS SELECT aux_id, aux_code FROM aux.shared_tbl",
        ] {
            sess.execute_update(stmt, &[], 5, CancellationToken::new())
                .await
                .unwrap();
        }

        let namespaces = sess.list_namespaces().await.unwrap();
        assert!(namespaces.iter().any(|n| n == "main"));
        assert!(namespaces.iter().any(|n| n == "aux"));

        let aux_objs = sess.list_objects(Some("aux")).await.unwrap();
        assert!(aux_objs.iter().any(|o| o.name == "shared_tbl" && o.object_type == "TABLE"));
        assert!(aux_objs.iter().any(|o| o.name == "v_aux_shared" && o.object_type == "VIEW"));

        // Column inspection distinguishes `main.shared_tbl` vs `aux.shared_tbl`
        let main_cols = sess.inspect_columns(Some("main"), "shared_tbl").await.unwrap();
        let main_col_names: Vec<&str> = main_cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(main_col_names, vec!["main_id", "main_label"]);

        let aux_cols = sess.inspect_columns(Some("aux"), "shared_tbl").await.unwrap();
        let aux_col_names: Vec<&str> = aux_cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(aux_col_names, vec!["aux_id", "parent_id", "aux_code"]);
        assert!(aux_cols[0].primary_key);

        // Index, foreign key, and DDL inspection honor attached schema too
        let aux_indexes = sess.inspect_indexes(Some("aux"), "shared_tbl").await.unwrap();
        assert!(
            aux_indexes
                .iter()
                .any(|idx| idx.name == "idx_shared_code" && idx.columns == vec!["aux_code"])
        );

        let aux_fks = sess.inspect_foreign_keys(Some("aux"), "shared_tbl").await.unwrap();
        assert_eq!(aux_fks.len(), 1);
        assert_eq!(aux_fks[0].referenced_schema.as_deref(), Some("aux"));
        assert_eq!(aux_fks[0].referenced_table, "parent_ref");
        assert_eq!(aux_fks[0].column, "parent_id");

        let aux_ddl = sess.inspect_ddl(Some("aux"), "shared_tbl").await.unwrap().unwrap();
        assert!(aux_ddl.contains("aux_code"));
        assert!(!aux_ddl.contains("main_label"));
    }

    #[tokio::test]
    async fn sqlite_readonly_connection_enforces_read_only_open_and_query_only() {
        let path = std::env::temp_dir().join(format!("zql-ro-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1);")
                .unwrap();
        }

        let params = ConnectParams {
            db_type: DbType::Sqlite,
            jdbc_url: format!("jdbc:sqlite:{}", path.display()),
            username: String::new(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: DriverMode::Native,
            drivers_dir: None,
            readonly: true,
        };
        let sess = SqliteSession::connect(&params).await.unwrap();
        let res = sess
            .execute_query("SELECT id FROM items", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(res.rows, vec![vec![CellValue::Int(1)]]);

        // Even direct driver-level writes & write PRAGMAs must fail on a read-only SQLite session
        assert!(
            sess.execute_update("INSERT INTO items VALUES (2)", &[], 5, CancellationToken::new())
                .await
                .is_err()
        );
        assert!(
            sess.execute_update("PRAGMA user_version = 42", &[], 5, CancellationToken::new())
                .await
                .is_err()
        );

        drop(sess);
        let _ = std::fs::remove_file(path);
    }
}
