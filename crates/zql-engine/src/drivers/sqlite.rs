use super::{
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, QueryBatch, QueryBatchSummary,
    RawObjectSummary, RawQueryResult,
};
use crate::i18n::drivers::{
    DriverMsg, format_sql_timeout, format_sqlite_exec_failed, format_sqlite_open_failed,
    format_sqlite_spawn_worker_failed,
};
use async_trait::async_trait;
use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use zql_core::i18n::{Locale, current_locale, with_locale};
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ResultColumn, ZqlError,
    ZqlResult,
};

enum SqliteCmd {
    Ping(oneshot::Sender<ZqlResult<()>>),
    ServerInfo(oneshot::Sender<ZqlResult<DatabaseServerInfo>>),
    Query {
        sql: String,
        params: Vec<DbParam>,
        max_rows: usize,
        reply: oneshot::Sender<ZqlResult<RawQueryResult>>,
    },
    DescribeColumns {
        sql: String,
        reply: oneshot::Sender<ZqlResult<Vec<ResultColumn>>>,
    },
    QueryBatches {
        sql: String,
        params: Vec<DbParam>,
        max_rows: usize,
        batch_size: usize,
        cancel: CancellationToken,
        tx: tokio::sync::mpsc::Sender<QueryBatch>,
        reply: oneshot::Sender<ZqlResult<QueryBatchSummary>>,
    },
    Update {
        sql: String,
        params: Vec<DbParam>,
        reply: oneshot::Sender<ZqlResult<i64>>,
    },
    ExecRaw {
        sql: String,
        reply: oneshot::Sender<ZqlResult<()>>,
    },
    ListNamespaces(oneshot::Sender<ZqlResult<Vec<String>>>),
    ListObjects(
        Option<String>,
        oneshot::Sender<ZqlResult<Vec<RawObjectSummary>>>,
    ),
    InspectColumns(
        Option<String>,
        String,
        oneshot::Sender<ZqlResult<Vec<ColumnInfo>>>,
    ),
    InspectIndexes(
        Option<String>,
        String,
        oneshot::Sender<ZqlResult<Vec<IndexInfo>>>,
    ),
    InspectForeignKeys(
        Option<String>,
        String,
        oneshot::Sender<ZqlResult<Vec<ForeignKeyInfo>>>,
    ),
    InspectSchemaColumnsAndFks(
        Option<String>,
        oneshot::Sender<ZqlResult<super::SchemaColumnsAndFks>>,
    ),
    InspectDdl(
        Option<String>,
        String,
        oneshot::Sender<ZqlResult<Option<String>>>,
    ),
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

fn to_sqlite_params(params: &[DbParam]) -> Vec<SqliteValue> {
    params
        .iter()
        .map(|v| match v {
            DbParam::Cell(CellValue::Null) => SqliteValue::Null,
            DbParam::Cell(CellValue::Bool(b)) => SqliteValue::Integer(if *b { 1 } else { 0 }),
            DbParam::Cell(CellValue::Int(n)) => SqliteValue::Integer(*n),
            DbParam::Cell(CellValue::Float(f)) => SqliteValue::Real(*f),
            DbParam::Cell(CellValue::String(s)) => SqliteValue::Text(s.to_string()),
            DbParam::Bytes(bytes) => SqliteValue::Blob(bytes.clone()),
        })
        .collect()
}

fn from_value_ref(v: ValueRef<'_>) -> (CellValue, bool) {
    match v {
        ValueRef::Null => (CellValue::Null, false),
        ValueRef::Integer(n) => (CellValue::Int(n), false),
        ValueRef::Real(f) => (CellValue::Float(f), false),
        ValueRef::Text(bytes) => (
            CellValue::from(String::from_utf8_lossy(bytes).into_owned()),
            false,
        ),
        ValueRef::Blob(bytes) => (
            CellValue::from(super::encode_hex_prefixed("0x", bytes)),
            true,
        ),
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
        SqliteCmd::DescribeColumns { sql, reply } => {
            let res = conn
                .prepare(&sql)
                .map(|stmt| build_sqlite_columns(&stmt))
                .map_err(map_sqlite_error);
            let _ = reply.send(res);
        }
        SqliteCmd::QueryBatches {
            sql,
            params,
            max_rows,
            batch_size,
            cancel,
            tx,
            reply,
        } => {
            let res = run_query_batches(conn, &sql, &params, max_rows, batch_size, &cancel, tx);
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
                let mut stmt = conn
                    .prepare("PRAGMA database_list")
                    .map_err(map_sqlite_error)?;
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
            let res = inspect_sqlite_table_columns(conn, ns.as_deref(), &table);
            let _ = reply.send(res);
        }
        SqliteCmd::InspectIndexes(ns, table, reply) => {
            let res = (|| {
                let sql = sqlite_pragma_sql(ns.as_deref(), "index_list", &table);
                let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
                let list: Vec<(String, bool, String, bool)> = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(1)?,
                            r.get::<_, i32>(2)? != 0,
                            r.get::<_, String>(3).unwrap_or_default(),
                            r.get::<_, i32>(4).unwrap_or(0) != 0,
                        ))
                    })
                    .map_err(map_sqlite_error)?
                    .collect::<Result<_, _>>()
                    .map_err(map_sqlite_error)?;

                // Batch-read explicit CREATE [UNIQUE] INDEX statements for this table from sqlite_master
                // so expression indexes and partial-index WHERE predicates survive inspection (#05).
                let master = match ns.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(sc) => format!("\"{}\".sqlite_master", sc.replace('"', "\"\"")),
                    None => "sqlite_master".to_string(),
                };
                let ddl_query = format!(
                    "SELECT name, sql FROM {master} \
                     WHERE type = 'index' AND lower(tbl_name) = lower(?1) AND sql IS NOT NULL"
                );
                let mut ddl_stmt = conn.prepare(&ddl_query).map_err(map_sqlite_error)?;
                let ddl_map: HashMap<String, String> = ddl_stmt
                    .query_map([table.as_str()], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(map_sqlite_error)?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(map_sqlite_error)?
                    .into_iter()
                    .map(|(n, s)| {
                        (
                            n.to_ascii_lowercase(),
                            s.trim().trim_end_matches(';').trim().to_string(),
                        )
                    })
                    .collect();

                let mut out = Vec::new();
                for (name, unique, origin, partial) in list {
                    let info_sql = sqlite_pragma_sql(ns.as_deref(), "index_info", &name);
                    let mut is = conn.prepare(&info_sql).map_err(map_sqlite_error)?;
                    let info_rows: Vec<(i32, Option<String>)> = is
                        .query_map([], |r| {
                            Ok((r.get::<_, i32>(1)?, r.get::<_, Option<String>>(2)?))
                        })
                        .map_err(map_sqlite_error)?
                        .collect::<Result<_, _>>()
                        .map_err(map_sqlite_error)?;
                    let mut has_expressions = false;
                    let mut cols = Vec::with_capacity(info_rows.len());
                    for (cid, col_name) in info_rows {
                        if cid == -2 {
                            has_expressions = true;
                        }
                        if let Some(c) = col_name {
                            cols.push(c);
                        }
                    }
                    let definition_sql = ddl_map.get(&name.to_ascii_lowercase()).cloned();
                    let filter_condition = if partial {
                        definition_sql.as_deref().and_then(|s| {
                            zql_dialects::extract_index_where_predicate(s, DbType::Sqlite)
                        })
                    } else {
                        None
                    };
                    out.push(IndexInfo {
                        name,
                        unique,
                        columns: cols,
                        index_type: Some("BTREE".into()),
                        primary_key_backing: origin == "pk",
                        filter_condition,
                        has_expressions,
                        definition_sql,
                    });
                }
                Ok(out)
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectForeignKeys(ns, table, reply) => {
            let res = inspect_sqlite_table_fks(conn, ns.as_deref(), &table);
            let _ = reply.send(res);
        }
        SqliteCmd::InspectSchemaColumnsAndFks(ns, reply) => {
            let res = (|| -> ZqlResult<super::SchemaColumnsAndFks> {
                let catalog_sql = match ns.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(sc) => format!(
                        "SELECT name FROM \"{}\".sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
                        sc.replace('"', "\"\"")
                    ),
                    None => "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name".to_string(),
                };
                let mut stmt = conn.prepare(&catalog_sql).map_err(map_sqlite_error)?;
                let table_names: Vec<String> = stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .map_err(map_sqlite_error)?
                    .collect::<Result<_, _>>()
                    .map_err(map_sqlite_error)?;
                let mut cols_by_table = HashMap::with_capacity(table_names.len());
                let mut fks_by_table = HashMap::with_capacity(table_names.len());
                for table in table_names {
                    let cols = inspect_sqlite_table_columns(conn, ns.as_deref(), &table)?;
                    let fks = inspect_sqlite_table_fks(conn, ns.as_deref(), &table)?;
                    cols_by_table.insert(table.clone(), cols);
                    if !fks.is_empty() {
                        fks_by_table.insert(table, fks);
                    }
                }
                Ok((cols_by_table, fks_by_table))
            })();
            let _ = reply.send(res);
        }
        SqliteCmd::InspectDdl(ns, object_name, reply) => {
            let res = inspect_sqlite_ddl(conn, ns.as_deref(), &object_name);
            let _ = reply.send(res);
        }
    }
}

fn inspect_sqlite_ddl(
    conn: &Connection,
    ns: Option<&str>,
    object_name: &str,
) -> ZqlResult<Option<String>> {
    let master = match ns.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sc) => format!("\"{}\".sqlite_master", sc.replace('"', "\"\"")),
        None => "sqlite_master".to_string(),
    };
    let obj_sql = format!(
        "SELECT type, name, sql FROM {master} \
         WHERE type IN ('table', 'view') AND lower(name) = lower(?1) AND sql IS NOT NULL \
         ORDER BY CASE type WHEN 'table' THEN 0 ELSE 1 END \
         LIMIT 1"
    );
    let found: Option<(String, String, String)> =
        match conn.query_row(&obj_sql, [object_name], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) {
            Ok(row) => Some(row),
            Err(rusqlite::Error::QueryReturnedNoRows) => None,
            Err(err) => return Err(map_sqlite_error(err)),
        };
    let Some((obj_type, actual_name, raw_ddl)) = found else {
        return Ok(None);
    };
    if !obj_type.eq_ignore_ascii_case("table") {
        return Ok(Some(raw_ddl));
    }

    // 附加该表的独立索引 DDL（含唯一/复合/部分/表达式索引）；
    // `sql IS NOT NULL` 自动排除表约束自带的 `sqlite_autoindex_*`，避免恢复时重复建索引。
    let idx_query = format!(
        "SELECT sql FROM {master} \
         WHERE type = 'index' AND lower(tbl_name) = lower(?1) AND sql IS NOT NULL \
         ORDER BY rowid"
    );
    let mut stmt = conn.prepare(&idx_query).map_err(map_sqlite_error)?;
    let idx_rows = stmt
        .query_map([actual_name.as_str()], |r| r.get::<_, String>(0))
        .map_err(map_sqlite_error)?;
    let mut indexes = Vec::new();
    for item in idx_rows {
        let s = item.map_err(map_sqlite_error)?;
        let trimmed = s.trim().trim_end_matches(';');
        if !trimmed.is_empty() {
            indexes.push(trimmed.to_string());
        }
    }
    if indexes.is_empty() {
        return Ok(Some(raw_ddl));
    }

    let mut ddl = raw_ddl.trim_end().trim_end_matches(';').to_string();
    ddl.push(';');
    for idx_sql in indexes {
        ddl.push('\n');
        ddl.push_str(&idx_sql);
        ddl.push(';');
    }
    Ok(Some(ddl))
}

fn inspect_sqlite_table_columns(
    conn: &Connection,
    ns: Option<&str>,
    table: &str,
) -> ZqlResult<Vec<ColumnInfo>> {
    // 使用 `table_xinfo` 识别虚拟/存储生成列（`hidden = 2/3`），同时跳过内部隐藏列（`hidden = 1`），
    // 确保元数据列定义与 `SELECT` 结果投影严格对齐。
    let sql = sqlite_pragma_sql(ns, "table_xinfo", table);
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([], |r| {
            let name: String = r.get(1)?;
            let type_name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let notnull: i32 = r.get(3)?;
            let dflt: Option<String> = r.get(4)?;
            let pk: i32 = r.get(5)?;
            let hidden: i32 = r.get(6)?;
            if hidden == 1 {
                return Ok(None);
            }
            let extra = match hidden {
                2 => Some("VIRTUAL GENERATED".to_string()),
                3 => Some("STORED GENERATED".to_string()),
                _ => None,
            };
            Ok(Some(ColumnInfo {
                name,
                type_name,
                column_size: None,
                decimal_digits: None,
                nullable: notnull == 0 && pk == 0,
                default_value: dflt,
                primary_key: pk > 0,
                auto_increment: false,
                remarks: None,
                extra,
                generated_expression: None,
            }))
        })
        .map_err(map_sqlite_error)?;
    let mut out = Vec::new();
    let mut has_generated = false;
    for item in rows {
        if let Some(col) = item.map_err(map_sqlite_error)? {
            if col.extra.is_some() {
                has_generated = true;
            }
            out.push(col);
        }
    }
    // Extract exact `GENERATED ALWAYS AS (<expr>)` definitions from sqlite_master only when
    // generated columns are present (zero extra query overhead for ordinary tables) (#07).
    if has_generated {
        let master = match ns.map(str::trim).filter(|s| !s.is_empty()) {
            Some(sc) => format!("\"{}\".sqlite_master", sc.replace('"', "\"\"")),
            None => "sqlite_master".to_string(),
        };
        let ddl_sql = format!(
            "SELECT sql FROM {master} \
             WHERE type = 'table' AND lower(name) = lower(?1) AND sql IS NOT NULL LIMIT 1"
        );
        if let Ok(raw_ddl) = conn.query_row(&ddl_sql, [table], |r| r.get::<_, String>(0)) {
            let exprs = zql_dialects::extract_sqlite_generated_column_expressions(&raw_ddl);
            for col in &mut out {
                if col.extra.is_some() {
                    col.generated_expression = exprs.get(&col.name.to_ascii_lowercase()).cloned();
                }
            }
        }
    }
    Ok(out)
}

fn inspect_sqlite_table_fks(
    conn: &Connection,
    ns: Option<&str>,
    table: &str,
) -> ZqlResult<Vec<ForeignKeyInfo>> {
    let ref_schema = ns
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main")
        .to_string();
    let sql = sqlite_pragma_sql(ns, "foreign_key_list", table);
    let mut stmt = conn.prepare(&sql).map_err(map_sqlite_error)?;
    let rows = stmt
        .query_map([], |r| {
            let id: i64 = r.get(0)?;
            let ref_table: String = r.get(2)?;
            let from_col: String = r.get(3)?;
            let to_col: String = r
                .get::<_, Option<String>>(4)?
                .unwrap_or_else(|| "id".into());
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
}

fn build_sqlite_columns(stmt: &rusqlite::Statement<'_>) -> Vec<ResultColumn> {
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
    columns
}

fn run_query(
    conn: &Connection,
    sql: &str,
    params: &[DbParam],
    max_rows: usize,
) -> ZqlResult<RawQueryResult> {
    let mut stmt = conn.prepare(sql).map_err(map_sqlite_error)?;
    let col_count = stmt.column_count();
    let columns = build_sqlite_columns(&stmt);

    let bound = to_sqlite_params(params);
    if col_count == 0 {
        let affected = stmt
            .execute(rusqlite::params_from_iter(bound.iter()))
            .map_err(map_sqlite_error)?;
        return Ok(RawQueryResult {
            columns: vec![],
            rows: zql_core::CellRows::new(),
            affected_rows: affected as i64,
            has_more: false,
            warnings: vec![],
            extra_result_sets: vec![],
            binary_cells: None,
        });
    }

    let mut rows_cursor = stmt
        .query(rusqlite::params_from_iter(bound.iter()))
        .map_err(map_sqlite_error)?;
    let mut rows = zql_core::CellRows::with_capacity(
        if max_rows > 0 { max_rows.min(4096) } else { 0 },
        col_count,
    );
    let mut binary_cells: Option<Vec<u8>> = Some(Vec::new());
    let mut has_more = false;
    while let Some(row) = rows_cursor.next().map_err(map_sqlite_error)? {
        if max_rows > 0 && rows.len() >= max_rows {
            has_more = true;
            break;
        }
        let row_idx = rows.len();
        rows.try_push_row_with(|out| -> ZqlResult<()> {
            for idx in 0..col_count {
                let v = row.get_ref(idx).map_err(map_sqlite_error)?;
                let (cell, is_bin) = from_value_ref(v);
                if is_bin {
                    zql_core::binary_cell_bit_set(&mut binary_cells, col_count, row_idx, idx);
                }
                out.push(cell);
            }
            Ok(())
        })?;
    }

    Ok(RawQueryResult {
        columns,
        rows,
        affected_rows: 0,
        has_more,
        warnings: vec![],
        extra_result_sets: vec![],
        binary_cells,
    })
}

fn run_query_batches(
    conn: &Connection,
    sql: &str,
    params: &[DbParam],
    max_rows: usize,
    batch_size: usize,
    cancel: &CancellationToken,
    tx: tokio::sync::mpsc::Sender<QueryBatch>,
) -> ZqlResult<QueryBatchSummary> {
    let mut stmt = conn.prepare(sql).map_err(map_sqlite_error)?;
    let col_count = stmt.column_count();
    let columns = build_sqlite_columns(&stmt);
    let bound = to_sqlite_params(params);
    if col_count == 0 {
        stmt.execute(rusqlite::params_from_iter(bound.iter()))
            .map_err(map_sqlite_error)?;
        return Ok(QueryBatchSummary {
            columns,
            total_rows: 0,
            has_more: false,
            warnings: vec![],
        });
    }

    let cols_arc = Arc::new(columns.clone());
    let step = batch_size.max(1);
    let mut rows_cursor = stmt
        .query(rusqlite::params_from_iter(bound.iter()))
        .map_err(map_sqlite_error)?;
    let mut batch: Vec<Vec<CellValue>> = Vec::with_capacity(step.min(4096));
    let mut batch_binary: Option<Vec<u8>> = Some(Vec::new());
    let mut total_rows = 0u64;
    let mut has_more = false;

    while let Some(row) = rows_cursor.next().map_err(map_sqlite_error)? {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        if max_rows > 0 && total_rows >= max_rows as u64 {
            has_more = true;
            break;
        }
        let batch_row_idx = batch.len();
        let mut r = Vec::with_capacity(col_count);
        for idx in 0..col_count {
            let v = row.get_ref(idx).map_err(map_sqlite_error)?;
            let (cell, is_bin) = from_value_ref(v);
            if is_bin {
                zql_core::binary_cell_bit_set(&mut batch_binary, col_count, batch_row_idx, idx);
            }
            r.push(cell);
        }
        batch.push(r);
        total_rows += 1;

        if batch.len() >= step {
            let out = std::mem::replace(&mut batch, Vec::with_capacity(step.min(4096)));
            let out_bin = batch_binary.replace(Vec::new());
            if tx
                .blocking_send(QueryBatch {
                    columns: cols_arc.clone(),
                    rows: out,
                    binary_cells: out_bin,
                })
                .is_err()
            {
                break;
            }
        }
    }

    if !batch.is_empty() && !cancel.is_cancelled() {
        let _ = tx.blocking_send(QueryBatch {
            columns: cols_arc,
            rows: batch,
            binary_cells: batch_binary.take(),
        });
    }

    Ok(QueryBatchSummary {
        columns,
        total_rows,
        has_more,
        warnings: vec![],
    })
}

fn run_update(conn: &Connection, sql: &str, params: &[DbParam]) -> ZqlResult<i64> {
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
        let typed: Vec<DbParam> = params.iter().cloned().map(DbParam::Cell).collect();
        self.execute_query_typed(sql, &typed, max_rows, timeout_secs, cancel)
            .await
    }

    async fn execute_query_typed(
        &self,
        sql: &str,
        params: &[DbParam],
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

    async fn describe_query_columns(
        &self,
        sql: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<Vec<ResultColumn>> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::DescribeColumns {
            sql: sql.to_string(),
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

    fn supports_streaming_batches(&self) -> bool {
        true
    }

    async fn query_batches(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        batch_size: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
        tx: tokio::sync::mpsc::Sender<QueryBatch>,
    ) -> ZqlResult<QueryBatchSummary> {
        if cancel.is_cancelled() {
            return Err(ZqlError::new(
                409,
                ErrorCode::SqlCancelled,
                DriverMsg::SqlCancelled.text(),
            ));
        }
        let (reply_tx, reply_rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::QueryBatches {
            sql: sql.to_string(),
            params: params.iter().cloned().map(DbParam::Cell).collect(),
            max_rows,
            batch_size: batch_size.max(1),
            cancel: cancel.clone(),
            tx,
            reply: reply_tx,
        })?;

        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        tokio::select! {
            res = reply_rx => res.map_err(|_| {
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
        let typed: Vec<DbParam> = params.iter().cloned().map(DbParam::Cell).collect();
        self.execute_update_typed(sql, &typed, timeout_secs, cancel)
            .await
    }

    async fn execute_update_typed(
        &self,
        sql: &str,
        params: &[DbParam],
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
        self.send_cmd(SqliteCmd::ExecRaw {
            sql: "BEGIN TRANSACTION".into(),
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteTxChannelClosed.text()))?
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ExecRaw {
            sql: "COMMIT".into(),
            reply: tx,
        })?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteTxChannelClosed.text()))?
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::ExecRaw {
            sql: "ROLLBACK".into(),
            reply: tx,
        })?;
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
        self.send_cmd(SqliteCmd::InspectColumns(
            ns.map(Into::into),
            table.to_string(),
            tx,
        ))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_indexes(&self, ns: Option<&str>, table: &str) -> ZqlResult<Vec<IndexInfo>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectIndexes(
            ns.map(Into::into),
            table.to_string(),
            tx,
        ))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_foreign_keys(
        &self,
        ns: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectForeignKeys(
            ns.map(Into::into),
            table.to_string(),
            tx,
        ))?;
        rx.await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))?
    }

    async fn inspect_schema_columns_and_fks(
        &self,
        ns: Option<&str>,
    ) -> ZqlResult<Option<super::SchemaColumnsAndFks>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectSchemaColumnsAndFks(
            ns.map(Into::into),
            tx,
        ))?;
        let batch = rx
            .await
            .map_err(|_| ZqlError::internal(DriverMsg::SqliteChannelClosed.text()))??;
        Ok(Some(batch))
    }

    async fn inspect_ddl(&self, ns: Option<&str>, object_name: &str) -> ZqlResult<Option<String>> {
        let (tx, rx) = oneshot::channel();
        self.send_cmd(SqliteCmd::InspectDdl(
            ns.map(Into::into),
            object_name.to_string(),
            tx,
        ))?;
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
        assert!(
            aux_objs
                .iter()
                .any(|o| o.name == "shared_tbl" && o.object_type == "TABLE")
        );
        assert!(
            aux_objs
                .iter()
                .any(|o| o.name == "v_aux_shared" && o.object_type == "VIEW")
        );

        // Column inspection distinguishes `main.shared_tbl` vs `aux.shared_tbl`
        let main_cols = sess
            .inspect_columns(Some("main"), "shared_tbl")
            .await
            .unwrap();
        let main_col_names: Vec<&str> = main_cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(main_col_names, vec!["main_id", "main_label"]);

        let aux_cols = sess
            .inspect_columns(Some("aux"), "shared_tbl")
            .await
            .unwrap();
        let aux_col_names: Vec<&str> = aux_cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(aux_col_names, vec!["aux_id", "parent_id", "aux_code"]);
        assert!(aux_cols[0].primary_key);

        // Index, foreign key, and DDL inspection honor attached schema too
        let aux_indexes = sess
            .inspect_indexes(Some("aux"), "shared_tbl")
            .await
            .unwrap();
        assert!(
            aux_indexes
                .iter()
                .any(|idx| idx.name == "idx_shared_code" && idx.columns == vec!["aux_code"])
        );

        let aux_fks = sess
            .inspect_foreign_keys(Some("aux"), "shared_tbl")
            .await
            .unwrap();
        assert_eq!(aux_fks.len(), 1);
        assert_eq!(aux_fks[0].referenced_schema.as_deref(), Some("aux"));
        assert_eq!(aux_fks[0].referenced_table, "parent_ref");
        assert_eq!(aux_fks[0].column, "parent_id");

        let aux_ddl = sess
            .inspect_ddl(Some("aux"), "shared_tbl")
            .await
            .unwrap()
            .unwrap();
        assert!(aux_ddl.contains("aux_code"));
        assert!(!aux_ddl.contains("main_label"));
    }

    #[tokio::test]
    async fn query_batches_streams_multiple_batches_honors_max_rows_and_cancellation() {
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
        assert!(sess.supports_streaming_batches());
        sess.execute_update(
            "CREATE TABLE stream_items (id INTEGER PRIMARY KEY, label TEXT NOT NULL)",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        for i in 1..=50i64 {
            sess.execute_update(
                "INSERT INTO stream_items (id, label) VALUES (?, ?)",
                &[CellValue::Int(i), CellValue::from(format!("row-{i}"))],
                5,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        }

        // 1. Unlimited streaming (`max_rows = 0`, `batch_size = 7`) -> 7*7 + 1 = 8 batches
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let prod = sess.query_batches(
            "SELECT id, label FROM stream_items ORDER BY id",
            &[],
            0,
            7,
            10,
            CancellationToken::new(),
            tx,
        );
        let cons = async {
            let mut batch_sizes = Vec::new();
            let mut ids = Vec::new();
            while let Some(batch) = rx.recv().await {
                assert_eq!(batch.columns.len(), 2);
                batch_sizes.push(batch.rows.len());
                for row in batch.rows {
                    if let CellValue::Int(id) = row[0] {
                        ids.push(id);
                    }
                }
            }
            (batch_sizes, ids)
        };
        let (summary_res, (batch_sizes, ids)) = tokio::join!(prod, cons);
        let summary = summary_res.unwrap();
        assert_eq!(summary.total_rows, 50);
        assert!(!summary.has_more);
        assert_eq!(batch_sizes, vec![7, 7, 7, 7, 7, 7, 7, 1]);
        assert_eq!(ids, (1..=50).collect::<Vec<_>>());

        // 2. Bounded `max_rows = 20` sets `has_more = true` and stops after 20 rows
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        let prod = sess.query_batches(
            "SELECT id FROM stream_items ORDER BY id",
            &[],
            20,
            8,
            10,
            CancellationToken::new(),
            tx,
        );
        let cons = async {
            let mut count = 0usize;
            while let Some(batch) = rx.recv().await {
                count += batch.rows.len();
            }
            count
        };
        let (summary_res, count) = tokio::join!(prod, cons);
        let summary = summary_res.unwrap();
        assert_eq!(count, 20);
        assert_eq!(summary.total_rows, 20);
        assert!(summary.has_more);

        // 3. Early receiver drop stops cleanly without hanging or breaking session
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let prod = sess.query_batches(
            "SELECT id FROM stream_items ORDER BY id",
            &[],
            0,
            5,
            10,
            CancellationToken::new(),
            tx,
        );
        let cons = async {
            let first = rx.recv().await.unwrap();
            assert_eq!(first.rows.len(), 5);
            drop(rx);
        };
        let (summary_res, ()) = tokio::join!(prod, cons);
        summary_res.unwrap();
        assert!(!sess.is_broken());

        // 4. Pre-cancelled token returns 409 SqlCancelled immediately
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let err = sess
            .query_batches("SELECT id FROM stream_items", &[], 0, 5, 10, cancelled, tx)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SqlCancelled);
    }

    #[tokio::test]
    async fn sqlite_readonly_connection_enforces_read_only_open_and_query_only() {
        let path = std::env::temp_dir().join(format!("zql-ro-{}.db", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE items (id INTEGER PRIMARY KEY); INSERT INTO items VALUES (1);",
            )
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
        assert_eq!(
            res.rows,
            zql_core::CellRows::from(vec![vec![CellValue::Int(1)]])
        );

        // Even direct driver-level writes & write PRAGMAs must fail on a read-only SQLite session
        assert!(
            sess.execute_update(
                "INSERT INTO items VALUES (2)",
                &[],
                5,
                CancellationToken::new()
            )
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

    #[tokio::test]
    async fn sqlite_inspect_ddl_includes_standalone_indexes_without_duplicating_autoindexes() {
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
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT UNIQUE, code TEXT, active INT)",
            "CREATE UNIQUE INDEX users_by_code ON users(code)",
            "CREATE INDEX users_active_lower ON users(lower(code), active) WHERE active = 1",
            "CREATE VIEW v_users AS SELECT id, code FROM users",
        ] {
            sess.execute_update(stmt, &[], 5, CancellationToken::new())
                .await
                .unwrap();
        }

        let ddl = sess
            .inspect_ddl(Some("main"), "users")
            .await
            .unwrap()
            .unwrap();
        assert!(ddl.contains("CREATE TABLE users"), "ddl:\n{ddl}");
        assert!(
            ddl.contains("CREATE UNIQUE INDEX users_by_code ON users(code);"),
            "ddl:\n{ddl}"
        );
        assert!(
            ddl.contains(
                "CREATE INDEX users_active_lower ON users(lower(code), active) WHERE active = 1;"
            ),
            "ddl:\n{ddl}"
        );
        assert!(!ddl.contains("sqlite_autoindex"), "ddl:\n{ddl}");

        // View DDL still resolves cleanly without emitting index queries
        let view_ddl = sess
            .inspect_ddl(Some("main"), "v_users")
            .await
            .unwrap()
            .unwrap();
        assert!(view_ddl.contains("CREATE VIEW v_users"));

        // Replaying returned DDL on a fresh database recreates table & enforces standalone unique index
        let fresh = Connection::open_in_memory().unwrap();
        fresh.execute_batch(&ddl).unwrap();
        fresh
            .execute(
                "INSERT INTO users (id, email, code, active) VALUES (1, 'a@x', 'C1', 1)",
                [],
            )
            .unwrap();
        assert!(
            fresh
                .execute(
                    "INSERT INTO users (id, email, code, active) VALUES (2, 'b@x', 'C1', 1)",
                    []
                )
                .is_err(),
            "replayed DDL must preserve standalone unique constraint on code"
        );
    }

    #[tokio::test]
    async fn sqlite_inspect_columns_uses_table_xinfo_for_virtual_and_stored_generated_columns() {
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
        sess.execute_update(
            "CREATE TABLE items (\
                calc_v INT GENERATED ALWAYS AS (val + 10) VIRTUAL, \
                id INTEGER PRIMARY KEY, \
                calc_s INT GENERATED ALWAYS AS (val * 2) STORED, \
                val INT NOT NULL\
            )",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();

        let cols = sess.inspect_columns(Some("main"), "items").await.unwrap();
        let names: Vec<&str> = cols.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["calc_v", "id", "calc_s", "val"]);
        assert_eq!(cols[0].extra.as_deref(), Some("VIRTUAL GENERATED"));
        assert_eq!(cols[0].generated_expression.as_deref(), Some("val + 10"));
        assert_eq!(cols[1].extra, None);
        assert_eq!(cols[1].generated_expression, None);
        assert!(cols[1].primary_key);
        assert_eq!(cols[2].extra.as_deref(), Some("STORED GENERATED"));
        assert_eq!(cols[2].generated_expression.as_deref(), Some("val * 2"));
        assert_eq!(cols[3].extra, None);
        assert_eq!(cols[3].generated_expression, None);
    }

    #[tokio::test]
    async fn sqlite_inspect_indexes_captures_partial_expression_and_definition_sql() {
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
        sess.execute_update(
            "CREATE TABLE accounts (id INTEGER PRIMARY KEY, email TEXT, code TEXT, active INTEGER)",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        sess.execute_update(
            "CREATE UNIQUE INDEX idx_email_active ON accounts (email) WHERE active = 1",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        sess.execute_update(
            "CREATE INDEX idx_lower_code ON accounts (lower(code)) WHERE id > 0",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();

        let idxs = sess
            .inspect_indexes(Some("main"), "accounts")
            .await
            .unwrap();
        let partial = idxs
            .iter()
            .find(|i| i.name == "idx_email_active")
            .expect("partial index present");
        assert!(partial.unique);
        assert!(!partial.has_expressions);
        assert_eq!(partial.filter_condition.as_deref(), Some("active = 1"));
        assert!(
            partial
                .definition_sql
                .as_deref()
                .is_some_and(|s| s.contains("WHERE active = 1"))
        );

        let expr = idxs
            .iter()
            .find(|i| i.name == "idx_lower_code")
            .expect("expression index present");
        assert!(!expr.unique);
        assert!(expr.has_expressions);
        assert_eq!(expr.filter_condition.as_deref(), Some("id > 0"));
        assert!(
            expr.definition_sql
                .as_deref()
                .is_some_and(|s| s.contains("lower(code)"))
        );
    }

    #[tokio::test]
    async fn sqlite_describe_query_columns_and_binary_cells_tracking() {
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
        sess.execute_update(
            "CREATE TABLE items (a INTEGER, b INTEGER, payload BLOB)",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        sess.execute_update(
            "INSERT INTO items VALUES (1, 2, '0xABCD'), (3, 4, X'ABCD')",
            &[],
            5,
            CancellationToken::new(),
        )
        .await
        .unwrap();

        // #08: describe_query_columns inspects original labels without executing rows (works with LIMIT & duplicate aliases)
        let cols = sess
            .describe_query_columns(
                "SELECT a AS id, b AS id FROM items LIMIT 1",
                5,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(cols.len(), 2);
        assert_eq!(cols[0].label, "id");
        assert_eq!(cols[1].label, "id");

        // #20/#22: binary_cells distinguishes true BLOB X'ABCD' from TEXT '0xABCD' & DbParam::Bytes binds natively
        let raw = sess
            .execute_query(
                "SELECT a, payload FROM items ORDER BY a",
                &[],
                10,
                5,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(raw.rows[0][1], CellValue::from("0xABCD"));
        assert_eq!(raw.rows[1][1], CellValue::from("0xabcd"));
        assert!(!raw.is_binary_cell(0, 1));
        assert!(raw.is_binary_cell(1, 1));

        let by_blob = sess
            .execute_query_typed(
                "SELECT a FROM items WHERE payload = ?",
                &[DbParam::Bytes(vec![0xAB, 0xCD])],
                10,
                5,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(by_blob.rows.into_vec_rows(), vec![vec![CellValue::Int(3)]]);

        let by_text = sess
            .execute_query_typed(
                "SELECT a FROM items WHERE payload = ?",
                &[DbParam::Cell(CellValue::from("0xABCD"))],
                10,
                5,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(by_text.rows.into_vec_rows(), vec![vec![CellValue::Int(1)]]);
    }
}
