use super::{
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, RawObjectSummary, RawQueryResult,
    parse_endpoint, sanitize_jdbc_url_for_display,
};
use crate::i18n::drivers::{
    DriverMsg, format_mysql_connect_failed, format_mysql_exec_failed,
    format_mysql_parse_url_failed, format_mysql_tls_connect_failed, format_sql_timeout,
};
use async_trait::async_trait;
use mysql_async::consts::{ColumnFlags, ColumnType};
use mysql_async::prelude::Queryable;
use mysql_async::{Column, Conn, OptsBuilder, Params, Row, SslOpts, Value as MysqlValue};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ExtraResultSet, ForeignKeyInfo, IndexInfo,
    ResultColumn, ZqlError, ZqlResult,
};

const MAX_EXTRA_RESULT_SETS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MySqlSslPreference {
    Disabled,
    Preferred,
    Required,
    VerifyCa,
    VerifyIdentity,
}

pub(crate) fn parse_mysql_ssl_preference(params: &HashMap<String, String>) -> MySqlSslPreference {
    let get_ci = |keys: &[&str]| -> Option<String> {
        for (k, v) in params {
            if keys.iter().any(|target| k.eq_ignore_ascii_case(target)) {
                return Some(v.trim().to_ascii_lowercase());
            }
        }
        None
    };

    let skip_verify = get_ci(&["verifyservercertificate", "verify_server_certificate"])
        .is_some_and(|v| matches!(v.as_str(), "false" | "0" | "no"))
        || get_ci(&["allowinvalidcertificates", "allow_invalid_certificates"])
            .is_some_and(|v| matches!(v.as_str(), "true" | "1" | "yes"));

    if let Some(mode) = get_ci(&["sslmode", "ssl-mode", "ssl_mode"]) {
        return match mode.as_str() {
            "disabled" | "none" | "false" | "0" | "off" => MySqlSslPreference::Disabled,
            "preferred" | "prefer" => MySqlSslPreference::Preferred,
            "required" | "require" | "trust" => MySqlSslPreference::Required,
            "verify_ca" | "verify-ca" => MySqlSslPreference::VerifyCa,
            "verify_identity" | "verify-identity" | "verify_full" | "verify-full" => {
                if skip_verify {
                    MySqlSslPreference::Required
                } else {
                    MySqlSslPreference::VerifyIdentity
                }
            }
            _ => MySqlSslPreference::Preferred,
        };
    }

    if let Some(use_ssl) = get_ci(&["usessl", "use_ssl", "ssl"]) {
        return match use_ssl.as_str() {
            "false" | "0" | "no" | "off" | "disabled" => MySqlSslPreference::Disabled,
            "true" | "1" | "yes" | "on" | "required" => {
                if skip_verify {
                    MySqlSslPreference::Required
                } else {
                    MySqlSslPreference::VerifyIdentity
                }
            }
            "preferred" | "prefer" => MySqlSslPreference::Preferred,
            _ => MySqlSslPreference::Disabled,
        };
    }

    MySqlSslPreference::Disabled
}

fn build_mysql_ssl_opts(pref: MySqlSslPreference) -> Option<SslOpts> {
    match pref {
        MySqlSslPreference::Disabled => None,
        MySqlSslPreference::Preferred | MySqlSslPreference::Required => Some(
            SslOpts::default()
                .with_danger_accept_invalid_certs(true)
                .with_danger_skip_domain_validation(true),
        ),
        MySqlSslPreference::VerifyCa => {
            Some(SslOpts::default().with_danger_skip_domain_validation(true))
        }
        MySqlSslPreference::VerifyIdentity => Some(SslOpts::default()),
    }
}

fn should_skip_show_warnings(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    upper.starts_with("SHOW WARNINGS") || upper.starts_with("SHOW ERRORS")
}

async fn collect_mysql_warnings(conn: &mut Conn, sql: &str) -> Vec<String> {
    if should_skip_show_warnings(sql) || conn.get_warnings() == 0 {
        return Vec::new();
    }
    let fut = conn.query::<(String, u16, String), _>("SHOW WARNINGS");
    match tokio::time::timeout(std::time::Duration::from_secs(2), fut).await {
        Ok(Ok(rows)) => rows
            .into_iter()
            .map(|(level, code, msg)| format!("[{level} {code}] {msg}"))
            .collect(),
        _ => Vec::new(),
    }
}

pub struct MySqlSession {
    conn: Mutex<Conn>,
    kill_opts: OptsBuilder,
    connection_id: u32,
    db_type: DbType,
    broken: AtomicBool,
    last_warnings: StdMutex<Vec<String>>,
}

impl MySqlSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_mysql_parse_url_failed(
                &sanitize_jdbc_url_for_display(&params.jdbc_url),
            ))
        })?;
        let ssl_pref = parse_mysql_ssl_preference(&ep.params);
        let mut base_builder = OptsBuilder::default()
            .ip_or_hostname(ep.host)
            .tcp_port(ep.port)
            .user(if params.username.is_empty() {
                None
            } else {
                Some(params.username.clone())
            })
            .pass(if params.password.is_empty() {
                None
            } else {
                Some(params.password.clone())
            });
        if !ep.database.is_empty() {
            base_builder = base_builder.db_name(Some(ep.database));
        }

        let timeout = std::time::Duration::from_secs(params.connect_timeout_secs.max(1));
        let (conn, kill_opts) = if let Some(ssl_opts) = build_mysql_ssl_opts(ssl_pref) {
            let tls_builder = base_builder.clone().ssl_opts(ssl_opts);
            match tokio::time::timeout(timeout, Conn::new(tls_builder.clone())).await {
                Ok(Ok(c)) => (c, tls_builder),
                Ok(Err(tls_err)) if ssl_pref == MySqlSslPreference::Preferred => {
                    tracing::debug!(error = %tls_err, "MySQL sslMode=PREFERRED TLS handshake failed; falling back to plaintext");
                    let plain = tokio::time::timeout(timeout, Conn::new(base_builder.clone()))
                        .await
                        .map_err(|_| {
                            ZqlError::new(
                                504,
                                ErrorCode::ConnectionTestFailed,
                                DriverMsg::MySqlConnectTimeout.text(),
                            )
                        })?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::ConnectionTestFailed,
                                format_mysql_connect_failed(e),
                            )
                        })?;
                    (plain, base_builder)
                }
                Ok(Err(e)) => {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_mysql_tls_connect_failed(e),
                    ));
                }
                Err(_) => {
                    return Err(ZqlError::new(
                        504,
                        ErrorCode::ConnectionTestFailed,
                        DriverMsg::MySqlTlsConnectTimeout.text(),
                    ));
                }
            }
        } else {
            let c = tokio::time::timeout(timeout, Conn::new(base_builder.clone()))
                .await
                .map_err(|_| {
                    ZqlError::new(
                        504,
                        ErrorCode::ConnectionTestFailed,
                        DriverMsg::MySqlConnectTimeout.text(),
                    )
                })?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_mysql_connect_failed(e),
                    )
                })?;
            (c, base_builder)
        };

        let connection_id = conn.id();
        Ok(Self {
            conn: Mutex::new(conn),
            kill_opts,
            connection_id,
            db_type: params.db_type,
            broken: AtomicBool::new(false),
            last_warnings: StdMutex::new(Vec::new()),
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
    ZqlError::bad_request(format_mysql_exec_failed(e))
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

fn to_mysql_params_typed(params: &[DbParam]) -> Params {
    if params.is_empty() {
        return Params::Empty;
    }
    let vals: Vec<MysqlValue> = params
        .iter()
        .map(|v| match v {
            DbParam::Cell(CellValue::Null) => MysqlValue::NULL,
            DbParam::Cell(CellValue::Bool(b)) => MysqlValue::Int(if *b { 1 } else { 0 }),
            DbParam::Cell(CellValue::Int(n)) => MysqlValue::Int(*n),
            DbParam::Cell(CellValue::Float(f)) => MysqlValue::Double(*f),
            DbParam::Cell(CellValue::String(s)) => MysqlValue::Bytes(s.as_bytes().to_vec()),
            DbParam::Bytes(b) => MysqlValue::Bytes(b.clone()),
        })
        .collect();
    Params::Positional(vals)
}

fn is_mysql_binary_column(
    col_type: Option<ColumnType>,
    charset: Option<u16>,
    flags: Option<ColumnFlags>,
) -> bool {
    let is_binary_charset = charset == Some(63);
    let flags = flags.unwrap_or_else(ColumnFlags::empty);
    match col_type {
        Some(ColumnType::MYSQL_TYPE_GEOMETRY) => true,
        Some(
            ColumnType::MYSQL_TYPE_TINY_BLOB
            | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
            | ColumnType::MYSQL_TYPE_LONG_BLOB
            | ColumnType::MYSQL_TYPE_BLOB
            | ColumnType::MYSQL_TYPE_VARCHAR
            | ColumnType::MYSQL_TYPE_VAR_STRING,
        ) => is_binary_charset,
        Some(ColumnType::MYSQL_TYPE_STRING) => {
            is_binary_charset
                && !flags.contains(ColumnFlags::ENUM_FLAG)
                && !flags.contains(ColumnFlags::SET_FLAG)
        }
        _ => false,
    }
}

fn format_mysql_fractional_us(us: u32, decimals: Option<u8>) -> String {
    match decimals {
        Some(d @ 1..=6) => {
            let full = format!("{us:06}");
            format!(".{}", &full[..(d as usize)])
        }
        _ if us > 0 => format!(".{us:06}"),
        _ => String::new(),
    }
}

fn from_mysql_bytes_typed_flag(
    bytes: Vec<u8>,
    col_type: Option<ColumnType>,
    col_len: Option<u32>,
    charset: Option<u16>,
    flags: Option<ColumnFlags>,
) -> (CellValue, bool) {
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
                    return (CellValue::Int(n), false);
                }
                return (CellValue::from(trimmed), false);
            }
        }
        Some(ColumnType::MYSQL_TYPE_FLOAT | ColumnType::MYSQL_TYPE_DOUBLE) => {
            if let Ok(s) = std::str::from_utf8(&bytes) {
                let trimmed = s.trim();
                if let Ok(f) = trimmed.parse::<f64>()
                    && f.is_finite()
                {
                    return (CellValue::Float(f), false);
                }
                return (CellValue::from(trimmed), false);
            }
        }
        Some(ColumnType::MYSQL_TYPE_BIT) => {
            if bytes.len() == 1 && col_len == Some(1) {
                return (CellValue::Bool(bytes[0] != 0), false);
            }
            if !bytes.is_empty() && bytes.len() <= 8 {
                let mut acc = 0u64;
                for &b in &bytes {
                    acc = (acc << 8) | u64::from(b);
                }
                return (
                    i64::try_from(acc)
                        .map(CellValue::Int)
                        .unwrap_or_else(|_| CellValue::from(acc.to_string())),
                    false,
                );
            }
        }
        _ => {}
    }

    // Never turn BLOB / BINARY / VARBINARY (charset 63) into plain text even when bytes happen to be UTF-8 (P1-12)
    if is_mysql_binary_column(col_type, charset, flags) {
        return (
            CellValue::from(super::encode_hex_prefixed("0x", &bytes)),
            true,
        );
    }

    match String::from_utf8(bytes) {
        Ok(s) => (CellValue::from(s), false),
        Err(err) => {
            let raw = err.into_bytes();
            (
                CellValue::from(super::encode_hex_prefixed("0x", &raw)),
                true,
            )
        }
    }
}

#[cfg(test)]
fn from_mysql_bytes_typed(
    bytes: Vec<u8>,
    col_type: Option<ColumnType>,
    col_len: Option<u32>,
    charset: Option<u16>,
    flags: Option<ColumnFlags>,
) -> CellValue {
    from_mysql_bytes_typed_flag(bytes, col_type, col_len, charset, flags).0
}

fn from_mysql_value_with_meta_flag(
    val: MysqlValue,
    col_type: Option<ColumnType>,
    col_len: Option<u32>,
    charset: Option<u16>,
    flags: Option<ColumnFlags>,
    decimals: Option<u8>,
) -> (CellValue, bool) {
    match val {
        MysqlValue::NULL => (CellValue::Null, false),
        MysqlValue::Int(n) => (CellValue::Int(n), false),
        MysqlValue::UInt(u) => {
            if let Ok(n) = i64::try_from(u) {
                (CellValue::Int(n), false)
            } else {
                (CellValue::from(u.to_string()), false)
            }
        }
        MysqlValue::Float(f) => (CellValue::Float(f as f64), false),
        MysqlValue::Double(d) => (CellValue::Float(d), false),
        MysqlValue::Bytes(b) => from_mysql_bytes_typed_flag(b, col_type, col_len, charset, flags),
        MysqlValue::Date(y, m, d, h, mi, s, us) => {
            let is_pure_date = matches!(
                col_type,
                Some(ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE)
            );
            let is_datetime_or_ts = matches!(
                col_type,
                Some(
                    ColumnType::MYSQL_TYPE_DATETIME
                        | ColumnType::MYSQL_TYPE_DATETIME2
                        | ColumnType::MYSQL_TYPE_TIMESTAMP
                        | ColumnType::MYSQL_TYPE_TIMESTAMP2
                )
            );
            let cell =
                if is_pure_date || (!is_datetime_or_ts && h == 0 && mi == 0 && s == 0 && us == 0) {
                    CellValue::from(format!("{y:04}-{m:02}-{d:02}"))
                } else {
                    let frac = format_mysql_fractional_us(us, decimals);
                    CellValue::from(format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02}{frac}"))
                };
            (cell, false)
        }
        MysqlValue::Time(neg, d, h, m, s, us) => {
            let sign = if neg { "-" } else { "" };
            let total_h = d.saturating_mul(24).saturating_add(u32::from(h));
            let frac = format_mysql_fractional_us(us, decimals);
            (
                CellValue::from(format!("{sign}{total_h:02}:{m:02}:{s:02}{frac}")),
                false,
            )
        }
    }
}

#[cfg(test)]
fn from_mysql_value_with_meta(
    val: MysqlValue,
    col_type: Option<ColumnType>,
    col_len: Option<u32>,
    charset: Option<u16>,
    flags: Option<ColumnFlags>,
    decimals: Option<u8>,
) -> CellValue {
    from_mysql_value_with_meta_flag(val, col_type, col_len, charset, flags, decimals).0
}

fn from_mysql_value_flag(val: MysqlValue, col: Option<&Column>) -> (CellValue, bool) {
    from_mysql_value_with_meta_flag(
        val,
        col.map(Column::column_type),
        col.map(Column::column_length),
        col.map(Column::character_set),
        col.map(Column::flags),
        col.map(Column::decimals),
    )
}

pub(crate) fn format_mysql_wire_type(
    col_type: ColumnType,
    flags: ColumnFlags,
    charset: u16,
    col_len: u32,
) -> Option<String> {
    let is_unsigned = flags.contains(ColumnFlags::UNSIGNED_FLAG);
    let is_binary_charset = charset == 63;
    let base = match col_type {
        ColumnType::MYSQL_TYPE_NULL => return None,
        ColumnType::MYSQL_TYPE_TINY => {
            if col_len == 1 && !is_unsigned {
                return Some("tinyint(1)".into());
            }
            "tinyint"
        }
        ColumnType::MYSQL_TYPE_SHORT => "smallint",
        ColumnType::MYSQL_TYPE_INT24 => "mediumint",
        ColumnType::MYSQL_TYPE_LONG => "int",
        ColumnType::MYSQL_TYPE_LONGLONG => "bigint",
        ColumnType::MYSQL_TYPE_FLOAT => "float",
        ColumnType::MYSQL_TYPE_DOUBLE => "double",
        ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => "decimal",
        ColumnType::MYSQL_TYPE_TIMESTAMP | ColumnType::MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => "date",
        ColumnType::MYSQL_TYPE_TIME | ColumnType::MYSQL_TYPE_TIME2 => "time",
        ColumnType::MYSQL_TYPE_DATETIME | ColumnType::MYSQL_TYPE_DATETIME2 => "datetime",
        ColumnType::MYSQL_TYPE_YEAR => "year",
        ColumnType::MYSQL_TYPE_BIT => "bit",
        ColumnType::MYSQL_TYPE_JSON => "json",
        ColumnType::MYSQL_TYPE_ENUM => "enum",
        ColumnType::MYSQL_TYPE_SET => "set",
        ColumnType::MYSQL_TYPE_GEOMETRY => "geometry",
        ColumnType::MYSQL_TYPE_VECTOR => "vector",
        ColumnType::MYSQL_TYPE_TINY_BLOB => {
            if is_binary_charset {
                "tinyblob"
            } else {
                "tinytext"
            }
        }
        ColumnType::MYSQL_TYPE_MEDIUM_BLOB => {
            if is_binary_charset {
                "mediumblob"
            } else {
                "mediumtext"
            }
        }
        ColumnType::MYSQL_TYPE_LONG_BLOB => {
            if is_binary_charset {
                "longblob"
            } else {
                "longtext"
            }
        }
        ColumnType::MYSQL_TYPE_BLOB => {
            if is_binary_charset {
                "blob"
            } else {
                "text"
            }
        }
        ColumnType::MYSQL_TYPE_VARCHAR | ColumnType::MYSQL_TYPE_VAR_STRING => {
            if is_binary_charset {
                "varbinary"
            } else {
                "varchar"
            }
        }
        ColumnType::MYSQL_TYPE_STRING => {
            if flags.contains(ColumnFlags::ENUM_FLAG) {
                "enum"
            } else if flags.contains(ColumnFlags::SET_FLAG) {
                "set"
            } else if is_binary_charset {
                "binary"
            } else {
                "char"
            }
        }
        ColumnType::MYSQL_TYPE_TYPED_ARRAY | ColumnType::MYSQL_TYPE_UNKNOWN => return None,
    };
    let supports_unsigned = matches!(
        col_type,
        ColumnType::MYSQL_TYPE_TINY
            | ColumnType::MYSQL_TYPE_SHORT
            | ColumnType::MYSQL_TYPE_INT24
            | ColumnType::MYSQL_TYPE_LONG
            | ColumnType::MYSQL_TYPE_LONGLONG
            | ColumnType::MYSQL_TYPE_FLOAT
            | ColumnType::MYSQL_TYPE_DOUBLE
            | ColumnType::MYSQL_TYPE_DECIMAL
            | ColumnType::MYSQL_TYPE_NEWDECIMAL
    );
    if is_unsigned && supports_unsigned {
        Some(format!("{base} unsigned"))
    } else {
        Some(base.into())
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
        let flags = col.flags();
        let org_table = col.org_table_str();
        let org_col = col.org_name_str();
        columns.push(ResultColumn {
            key,
            label,
            type_name: format_mysql_wire_type(
                col.column_type(),
                flags,
                col.character_set(),
                col.column_length(),
            ),
            nullable: !flags.contains(ColumnFlags::NOT_NULL_FLAG),
            source_table: (!org_table.is_empty()).then(|| org_table.into_owned()),
            source_column: (!org_col.is_empty()).then(|| org_col.into_owned()),
            editable: false,
            remarks: None,
        });
    }
    columns
}

/// Lightweight MySQL / MariaDB / OceanBase-MySQL object listing SQL:
/// avoids selecting `TABLE_COMMENT` / dynamic statistics columns so MySQL can stay on its
/// fast metadata path without opening table definitions or InnoDB stats for large schemas.
pub(crate) const MYSQL_LIST_OBJECTS_SQL: &str = "SELECT TABLE_SCHEMA, TABLE_NAME, CASE TABLE_TYPE WHEN 'VIEW' THEN 'VIEW' ELSE 'TABLE' END \
     FROM information_schema.TABLES WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) ORDER BY TABLE_TYPE, TABLE_NAME";

/// On-demand batch table/view remarks query for MySQL-compatible dialects.
pub(crate) const MYSQL_LIST_OBJECT_REMARKS_SQL: &str = "SELECT TABLE_NAME, TABLE_COMMENT \
     FROM information_schema.TABLES \
     WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_COMMENT IS NOT NULL AND TABLE_COMMENT <> ''";

async fn stream_mysql_query_result<P: mysql_async::prelude::Protocol>(
    mut result: mysql_async::QueryResult<'_, '_, P>,
    max_rows: usize,
    step: usize,
    tx: &tokio::sync::mpsc::Sender<super::QueryBatch>,
) -> Result<(Vec<ResultColumn>, u64, bool), mysql_async::Error> {
    let col_defs: Vec<Column> = result.columns_ref().to_vec();
    let mut columns: Option<Arc<Vec<ResultColumn>>> =
        (!col_defs.is_empty()).then(|| Arc::new(build_mysql_columns(&col_defs)));
    let mut batch: Vec<Vec<CellValue>> = Vec::with_capacity(step.min(4096));
    let mut batch_binary: Option<Vec<u8>> = Some(Vec::new());
    let mut total_rows = 0u64;
    let mut has_more = false;

    while let Some(row) = result.next().await? {
        if columns.is_none() {
            columns = Some(Arc::new(build_mysql_columns(row.columns_ref())));
        }
        if max_rows > 0 && total_rows >= max_rows as u64 {
            has_more = true;
            break;
        }
        let batch_row_idx = batch.len();
        let col_count = columns.as_ref().map_or(col_defs.len(), |c| c.len());
        batch.push(decode_mysql_row(
            row,
            &col_defs,
            batch_row_idx,
            col_count,
            &mut batch_binary,
        ));
        total_rows += 1;

        if batch.len() >= step {
            let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
            let out = std::mem::replace(&mut batch, Vec::with_capacity(step.min(4096)));
            let out_bin = batch_binary.replace(Vec::new());
            if tx
                .send(super::QueryBatch {
                    columns: cols_arc,
                    rows: out,
                    binary_cells: out_bin,
                })
                .await
                .is_err()
            {
                break;
            }
        }
    }

    if !batch.is_empty() {
        let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
        let _ = tx
            .send(super::QueryBatch {
                columns: cols_arc,
                rows: batch,
                binary_cells: batch_binary.take(),
            })
            .await;
    }
    // Drain any remaining wire frames cleanly so the pooled connection stays reusable.
    let _ = result.drop_result().await;
    Ok((
        columns.map(|c| (*c).clone()).unwrap_or_default(),
        total_rows,
        has_more,
    ))
}

fn decode_mysql_row(
    row: Row,
    col_defs: &[Column],
    row_idx: usize,
    col_count: usize,
    binary_cells: &mut Option<Vec<u8>>,
) -> Vec<CellValue> {
    let row_cols = row.columns();
    let vals: Vec<MysqlValue> = row.unwrap();
    vals.into_iter()
        .enumerate()
        .map(|(idx, v)| {
            let (cell, is_bin) =
                from_mysql_value_flag(v, row_cols.get(idx).or_else(|| col_defs.get(idx)));
            if is_bin {
                zql_core::binary_cell_bit_set(binary_cells, col_count, row_idx, idx);
            }
            cell
        })
        .collect()
}

#[async_trait]
impl DbSession for MySqlSession {
    async fn ping(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        match tokio::time::timeout(std::time::Duration::from_secs(10), conn.ping()).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.broken.store(true, Ordering::Release);
                Err(mysql_err(e))
            }
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(10),
                ))
            }
        }
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let mut conn = self.conn.lock().await;
        let row: Option<(String, Option<String>, Option<String>)> = match tokio::time::timeout(
            std::time::Duration::from_secs(10),
            conn.query_first("SELECT VERSION(), DATABASE(), CURRENT_USER()"),
        )
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return Err(mysql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                return Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(10),
                ));
            }
        };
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
        let mut conn = self.conn.lock().await;
        if let Ok(mut guard) = self.last_warnings.lock() {
            guard.clear();
        }
        let mp = to_mysql_params_typed(params);
        type DecodedSet = (
            Vec<ResultColumn>,
            zql_core::CellRows,
            Option<Vec<u8>>,
            i64,
            bool,
        );

        // Stream and decode each `Row` directly into contiguous `CellRows` without retaining raw
        // `Vec<Row>` or per-row `Vec<CellValue>`, stopping once `max_rows + 1` is seen.
        let fut = async {
            let mut sets: Vec<DecodedSet> = Vec::new();
            if matches!(mp, Params::Empty) {
                let mut result = conn.query_iter(sql).await?;
                loop {
                    let col_defs: Vec<Column> = result.columns_ref().to_vec();
                    let mut columns: Option<Vec<ResultColumn>> =
                        (!col_defs.is_empty()).then(|| build_mysql_columns(&col_defs));
                    let mut decoded_rows = zql_core::CellRows::with_capacity(
                        if max_rows > 0 { max_rows.min(4096) } else { 0 },
                        col_defs.len(),
                    );
                    let mut binary_cells: Option<Vec<u8>> = Some(Vec::new());
                    let mut has_more = false;
                    result
                        .for_each(|row: Row| {
                            if columns.is_none() {
                                columns = Some(build_mysql_columns(row.columns_ref()));
                            }
                            if max_rows > 0 && decoded_rows.len() >= max_rows {
                                has_more = true;
                                return;
                            }
                            let row_idx = decoded_rows.len();
                            let col_count = columns.as_ref().map_or(col_defs.len(), Vec::len);
                            decoded_rows.push_row_with(|out| {
                                let raw_vals = row.unwrap();
                                for (idx, val) in raw_vals.into_iter().enumerate() {
                                    let (cell, is_bin) =
                                        from_mysql_value_flag(val, col_defs.get(idx));
                                    if is_bin {
                                        zql_core::binary_cell_bit_set(
                                            &mut binary_cells,
                                            col_count,
                                            row_idx,
                                            idx,
                                        );
                                    }
                                    out.push(cell);
                                }
                            });
                        })
                        .await?;
                    let affected = result.affected_rows() as i64;
                    let cols = columns.unwrap_or_default();
                    if !cols.is_empty() || !decoded_rows.is_empty() || sets.is_empty() {
                        sets.push((cols, decoded_rows, binary_cells, affected, has_more));
                    }
                    if result.is_empty() || sets.len() > MAX_EXTRA_RESULT_SETS {
                        let _ = result.drop_result().await;
                        break;
                    }
                }
            } else {
                let mut result = conn.exec_iter(sql, mp).await?;
                loop {
                    let col_defs: Vec<Column> = result.columns_ref().to_vec();
                    let mut columns: Option<Vec<ResultColumn>> =
                        (!col_defs.is_empty()).then(|| build_mysql_columns(&col_defs));
                    let mut decoded_rows = zql_core::CellRows::with_capacity(
                        if max_rows > 0 { max_rows.min(4096) } else { 0 },
                        col_defs.len(),
                    );
                    let mut binary_cells: Option<Vec<u8>> = Some(Vec::new());
                    let mut has_more = false;
                    result
                        .for_each(|row: Row| {
                            if columns.is_none() {
                                columns = Some(build_mysql_columns(row.columns_ref()));
                            }
                            if max_rows > 0 && decoded_rows.len() >= max_rows {
                                has_more = true;
                                return;
                            }
                            let row_idx = decoded_rows.len();
                            let col_count = columns.as_ref().map_or(col_defs.len(), Vec::len);
                            decoded_rows.push_row_with(|out| {
                                let raw_vals = row.unwrap();
                                for (idx, val) in raw_vals.into_iter().enumerate() {
                                    let (cell, is_bin) =
                                        from_mysql_value_flag(val, col_defs.get(idx));
                                    if is_bin {
                                        zql_core::binary_cell_bit_set(
                                            &mut binary_cells,
                                            col_count,
                                            row_idx,
                                            idx,
                                        );
                                    }
                                    out.push(cell);
                                }
                            });
                        })
                        .await?;
                    let affected = result.affected_rows() as i64;
                    let cols = columns.unwrap_or_default();
                    if !cols.is_empty() || !decoded_rows.is_empty() || sets.is_empty() {
                        sets.push((cols, decoded_rows, binary_cells, affected, has_more));
                    }
                    if result.is_empty() || sets.len() > MAX_EXTRA_RESULT_SETS {
                        let _ = result.drop_result().await;
                        break;
                    }
                }
            }
            Ok::<_, mysql_async::Error>(sets)
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let mut sets = tokio::select! {
            res = fut => res.map_err(mysql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let warnings = collect_mysql_warnings(&mut conn, sql).await;
        drop(conn);

        let (columns, rows, binary_cells, primary_affected, has_more) = if sets.is_empty() {
            (Vec::new(), zql_core::CellRows::new(), None, 0, false)
        } else {
            sets.remove(0)
        };

        let mut extra_result_sets = Vec::new();
        for (idx, (cols, decoded_rows, _bin, eaff, e_more)) in sets.into_iter().enumerate() {
            if cols.is_empty() && decoded_rows.is_empty() {
                continue;
            }
            extra_result_sets.push(ExtraResultSet {
                name: Some(format!("ResultSet #{}", idx + 2)),
                columns: cols,
                rows: decoded_rows,
                affected_rows: eaff,
                has_more: e_more,
            });
        }

        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: primary_affected,
            has_more,
            warnings,
            extra_result_sets,
            binary_cells,
        })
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
        tx: tokio::sync::mpsc::Sender<super::QueryBatch>,
    ) -> ZqlResult<super::QueryBatchSummary> {
        let mut conn = self.conn.lock().await;
        if let Ok(mut guard) = self.last_warnings.lock() {
            guard.clear();
        }
        let mp = to_mysql_params(params);
        let step = batch_size.max(1);

        let fut = async {
            if matches!(mp, Params::Empty) {
                let result = conn.query_iter(sql).await?;
                stream_mysql_query_result(result, max_rows, step, &tx).await
            } else {
                let result = conn.exec_iter(sql, mp).await?;
                stream_mysql_query_result(result, max_rows, step, &tx).await
            }
        };

        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let (cols_out, total_rows, has_more) = tokio::select! {
            res = fut => res.map_err(mysql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };
        let warnings = collect_mysql_warnings(&mut conn, sql).await;
        drop(conn);

        Ok(super::QueryBatchSummary {
            columns: cols_out,
            total_rows,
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
        let mut conn = self.conn.lock().await;
        if let Ok(mut guard) = self.last_warnings.lock() {
            guard.clear();
        }
        let mp = to_mysql_params_typed(params);
        let fut = async {
            if matches!(mp, Params::Empty) {
                conn.query_drop(sql).await?;
            } else {
                conn.exec_drop(sql, mp).await?;
            }
            Ok::<i64, mysql_async::Error>(conn.affected_rows() as i64)
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let affected = tokio::select! {
            res = fut => res.map_err(mysql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill_query();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };
        let warnings = collect_mysql_warnings(&mut conn, sql).await;
        if !warnings.is_empty()
            && let Ok(mut guard) = self.last_warnings.lock()
        {
            guard.extend(warnings);
        }
        Ok(affected)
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
        let mut conn = self.conn.lock().await;
        match tokio::time::timeout(
            std::time::Duration::from_secs(15),
            conn.query_drop("START TRANSACTION"),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(mysql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(15),
                ))
            }
        }
    }

    async fn commit_transaction(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        match tokio::time::timeout(
            std::time::Duration::from_secs(30),
            conn.query_drop("COMMIT"),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(mysql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(30),
                ))
            }
        }
    }

    async fn rollback_transaction(&self) -> ZqlResult<()> {
        let mut conn = self.conn.lock().await;
        match tokio::time::timeout(
            std::time::Duration::from_secs(15),
            conn.query_drop("ROLLBACK"),
        )
        .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.broken.store(true, Ordering::Release);
                Err(mysql_err(e))
            }
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(15),
                ))
            }
        }
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        let mut conn = self.conn.lock().await;
        let db: Option<Option<String>> = conn
            .query_first("SELECT DATABASE()")
            .await
            .map_err(mysql_err)?;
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
        let rows: Vec<(String, String, String)> = conn
            .exec(MYSQL_LIST_OBJECTS_SQL, (namespace,))
            .await
            .map_err(mysql_err)?;
        Ok(rows
            .into_iter()
            .map(|(s, n, t)| RawObjectSummary {
                schema_name: Some(s),
                name: n,
                object_type: t,
                remarks: None,
            })
            .collect())
    }

    async fn list_object_remarks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<std::collections::HashMap<String, String>> {
        let mut conn = self.conn.lock().await;
        let rows: Vec<(String, Option<String>)> = conn
            .exec(MYSQL_LIST_OBJECT_REMARKS_SQL, (namespace,))
            .await
            .map_err(mysql_err)?;
        Ok(rows
            .into_iter()
            .filter_map(|(name, comment)| comment.filter(|c| !c.is_empty()).map(|c| (name, c)))
            .collect())
    }

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>> {
        let mut conn = self.conn.lock().await;
        type MySqlColRowGen = (
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            Option<String>,
            Option<String>,
        );
        let with_gen: Result<Vec<MySqlColRowGen>, mysql_async::Error> = conn
            .exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY, EXTRA, COLUMN_COMMENT, GENERATION_EXPRESSION \
                 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND TABLE_NAME = ? \
                 ORDER BY ORDINAL_POSITION",
                (namespace, table),
            )
            .await;
        match with_gen {
            Ok(rows) => Ok(rows
                .into_iter()
                .map(
                    |(name, ty, nullable, dflt, key, extra, comment, gen_expr)| ColumnInfo {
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
                        generated_expression: gen_expr.filter(|e| !e.trim().is_empty()),
                    },
                )
                .collect()),
            Err(_) => {
                let rows: Vec<(
                    String,
                    String,
                    String,
                    Option<String>,
                    String,
                    String,
                    Option<String>,
                )> = conn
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
                    .map(
                        |(name, ty, nullable, dflt, key, extra, comment)| ColumnInfo {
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
                            generated_expression: None,
                        },
                    )
                    .collect())
            }
        }
    }

    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>> {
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
                        filter_condition: None,
                        has_expressions: false,
                        definition_sql: None,
                    },
                );
            }
        }
        Ok(order.into_iter().filter_map(|k| map.remove(&k)).collect())
    }

    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>> {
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

    async fn inspect_schema_columns_and_fks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<Option<super::SchemaColumnsAndFks>> {
        let mut conn = self.conn.lock().await;
        let col_rows: Vec<(
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
            Option<String>,
        )> = conn
            .exec(
                "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, COLUMN_KEY, EXTRA, COLUMN_COMMENT \
                 FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) \
                 ORDER BY TABLE_NAME, ORDINAL_POSITION",
                (namespace,),
            )
            .await
            .map_err(mysql_err)?;

        let mut cols_by_table: HashMap<String, Vec<ColumnInfo>> = HashMap::new();
        for (table_name, name, ty, nullable, dflt, key, extra, comment) in col_rows {
            cols_by_table
                .entry(table_name)
                .or_default()
                .push(ColumnInfo {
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
                    generated_expression: None,
                });
        }

        let fk_rows: Vec<(String, String, String, String, String, String)> = conn
            .exec(
                "SELECT TABLE_NAME, CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA, REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME \
                 FROM information_schema.KEY_COLUMN_USAGE \
                 WHERE TABLE_SCHEMA = COALESCE(?, DATABASE()) AND REFERENCED_TABLE_NAME IS NOT NULL \
                 ORDER BY TABLE_NAME, CONSTRAINT_NAME, ORDINAL_POSITION",
                (namespace,),
            )
            .await
            .map_err(mysql_err)?;

        let mut fks_by_table: HashMap<String, Vec<ForeignKeyInfo>> = HashMap::new();
        for (table_name, n, col, rs, rt, rc) in fk_rows {
            fks_by_table
                .entry(table_name)
                .or_default()
                .push(ForeignKeyInfo {
                    name: Some(n),
                    column: col,
                    referenced_schema: Some(rs),
                    referenced_table: rt,
                    referenced_column: rc,
                });
        }

        Ok(Some((cols_by_table, fks_by_table)))
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>> {
        let mut conn = self.conn.lock().await;
        let q = match namespace.filter(|s| !s.is_empty()) {
            Some(ns) => format!(
                "SHOW CREATE TABLE `{}`.`{}`",
                ns.replace('`', "``"),
                object_name.replace('`', "``")
            ),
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
            from_mysql_bytes_typed(
                b"42".to_vec(),
                Some(ColumnType::MYSQL_TYPE_LONG),
                None,
                Some(63),
                None
            ),
            CellValue::Int(42)
        );
        assert_eq!(
            from_mysql_bytes_typed(
                b"-9000000000".to_vec(),
                Some(ColumnType::MYSQL_TYPE_LONGLONG),
                None,
                Some(63),
                None
            ),
            CellValue::Int(-9_000_000_000)
        );
        assert_eq!(
            from_mysql_bytes_typed(
                b"3.5".to_vec(),
                Some(ColumnType::MYSQL_TYPE_DOUBLE),
                None,
                Some(63),
                None
            ),
            CellValue::Float(3.5)
        );
        assert_eq!(
            from_mysql_bytes_typed(
                vec![1u8],
                Some(ColumnType::MYSQL_TYPE_BIT),
                Some(1),
                Some(63),
                None
            ),
            CellValue::Bool(true)
        );
        assert_eq!(
            from_mysql_bytes_typed(
                vec![0u8],
                Some(ColumnType::MYSQL_TYPE_BIT),
                Some(1),
                Some(63),
                None
            ),
            CellValue::Bool(false)
        );
        assert_eq!(
            from_mysql_bytes_typed(
                b"123.45".to_vec(),
                Some(ColumnType::MYSQL_TYPE_NEWDECIMAL),
                None,
                Some(63),
                None
            ),
            CellValue::String("123.45".into())
        );
    }

    #[test]
    fn mysql_binary_protocol_preserves_microseconds_midnight_datetime_and_binary_charset() {
        // DATETIME(6) with microseconds
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Date(2026, 3, 15, 14, 5, 9, 123_456),
                Some(ColumnType::MYSQL_TYPE_DATETIME),
                None,
                None,
                None,
                Some(6),
            ),
            CellValue::String("2026-03-15 14:05:09.123456".into())
        );
        // DATETIME(3) at midnight must NOT be truncated to date-only
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Date(2026, 3, 15, 0, 0, 0, 0),
                Some(ColumnType::MYSQL_TYPE_DATETIME),
                None,
                None,
                None,
                Some(3),
            ),
            CellValue::String("2026-03-15 00:00:00.000".into())
        );
        // DATETIME(0) at midnight keeps 00:00:00
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Date(2026, 3, 15, 0, 0, 0, 0),
                Some(ColumnType::MYSQL_TYPE_TIMESTAMP),
                None,
                None,
                None,
                Some(0),
            ),
            CellValue::String("2026-03-15 00:00:00".into())
        );
        // Pure DATE column formats as YYYY-MM-DD
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Date(2026, 3, 15, 0, 0, 0, 0),
                Some(ColumnType::MYSQL_TYPE_DATE),
                None,
                None,
                None,
                Some(0),
            ),
            CellValue::String("2026-03-15".into())
        );
        // TIME with microseconds
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Time(true, 1, 2, 3, 4, 560_000),
                Some(ColumnType::MYSQL_TYPE_TIME),
                None,
                None,
                None,
                Some(3),
            ),
            CellValue::String("-26:03:04.560".into())
        );
        assert_eq!(
            from_mysql_value_with_meta(
                MysqlValue::Time(false, 0, 1, 2, 3, 45),
                Some(ColumnType::MYSQL_TYPE_TIME),
                None,
                None,
                None,
                None,
            ),
            CellValue::String("01:02:03.000045".into())
        );
        // BLOB / VARBINARY (charset 63) containing valid UTF-8 bytes must still emit 0x hex (P1-12)
        assert_eq!(
            from_mysql_bytes_typed(
                b"hello".to_vec(),
                Some(ColumnType::MYSQL_TYPE_BLOB),
                None,
                Some(63),
                Some(ColumnFlags::BLOB_FLAG | ColumnFlags::BINARY_FLAG),
            ),
            CellValue::String("0x68656c6c6f".into())
        );
        assert_eq!(
            from_mysql_bytes_typed(
                b"abc".to_vec(),
                Some(ColumnType::MYSQL_TYPE_VAR_STRING),
                None,
                Some(63),
                Some(ColumnFlags::BINARY_FLAG),
            ),
            CellValue::String("0x616263".into())
        );
        // TEXT (charset 45 utf8mb4) and JSON (charset 63) remain text
        assert_eq!(
            from_mysql_bytes_typed(
                b"hello".to_vec(),
                Some(ColumnType::MYSQL_TYPE_BLOB),
                None,
                Some(45),
                Some(ColumnFlags::BLOB_FLAG),
            ),
            CellValue::String("hello".into())
        );
        assert_eq!(
            from_mysql_bytes_typed(
                br#"{"a":1}"#.to_vec(),
                Some(ColumnType::MYSQL_TYPE_JSON),
                None,
                Some(63),
                Some(ColumnFlags::BINARY_FLAG),
            ),
            CellValue::String(r#"{"a":1}"#.into())
        );
    }

    #[test]
    fn parses_mysql_ssl_modes_and_skips_recursive_show_warnings() {
        let mut p = HashMap::new();
        assert_eq!(parse_mysql_ssl_preference(&p), MySqlSslPreference::Disabled);

        p.insert("sslMode".into(), "REQUIRED".into());
        assert_eq!(parse_mysql_ssl_preference(&p), MySqlSslPreference::Required);

        p.insert("sslMode".into(), "VERIFY_CA".into());
        assert_eq!(parse_mysql_ssl_preference(&p), MySqlSslPreference::VerifyCa);

        p.insert("sslMode".into(), "VERIFY_IDENTITY".into());
        assert_eq!(
            parse_mysql_ssl_preference(&p),
            MySqlSslPreference::VerifyIdentity
        );

        p.insert("sslMode".into(), "PREFERRED".into());
        assert_eq!(
            parse_mysql_ssl_preference(&p),
            MySqlSslPreference::Preferred
        );

        p.insert("sslMode".into(), "DISABLED".into());
        assert_eq!(parse_mysql_ssl_preference(&p), MySqlSslPreference::Disabled);

        let mut legacy = HashMap::new();
        legacy.insert("useSSL".into(), "true".into());
        assert_eq!(
            parse_mysql_ssl_preference(&legacy),
            MySqlSslPreference::VerifyIdentity
        );
        legacy.insert("verifyServerCertificate".into(), "false".into());
        assert_eq!(
            parse_mysql_ssl_preference(&legacy),
            MySqlSslPreference::Required
        );

        assert!(should_skip_show_warnings("  show warnings;"));
        assert!(should_skip_show_warnings("SHOW ERRORS"));
        assert!(!should_skip_show_warnings("SELECT 1"));
    }

    #[test]
    fn formats_mysql_wire_column_types_instead_of_debug_enum_prefix() {
        assert_eq!(
            format_mysql_wire_type(
                ColumnType::MYSQL_TYPE_VAR_STRING,
                ColumnFlags::empty(),
                45,
                255
            )
            .as_deref(),
            Some("varchar")
        );
        assert_eq!(
            format_mysql_wire_type(
                ColumnType::MYSQL_TYPE_LONGLONG,
                ColumnFlags::UNSIGNED_FLAG,
                63,
                20
            )
            .as_deref(),
            Some("bigint unsigned")
        );
        assert_eq!(
            format_mysql_wire_type(ColumnType::MYSQL_TYPE_TINY, ColumnFlags::empty(), 63, 1)
                .as_deref(),
            Some("tinyint(1)")
        );
        assert_eq!(
            format_mysql_wire_type(
                ColumnType::MYSQL_TYPE_BLOB,
                ColumnFlags::BLOB_FLAG,
                45,
                65535
            )
            .as_deref(),
            Some("text")
        );
        assert_eq!(
            format_mysql_wire_type(
                ColumnType::MYSQL_TYPE_BLOB,
                ColumnFlags::BLOB_FLAG,
                63,
                65535
            )
            .as_deref(),
            Some("blob")
        );
        assert_eq!(
            format_mysql_wire_type(
                ColumnType::MYSQL_TYPE_STRING,
                ColumnFlags::ENUM_FLAG,
                45,
                16
            )
            .as_deref(),
            Some("enum")
        );
    }

    #[test]
    fn mysql_list_objects_fast_path_omits_table_comment_and_stats() {
        assert!(!MYSQL_LIST_OBJECTS_SQL.contains("TABLE_COMMENT"));
        assert!(!MYSQL_LIST_OBJECTS_SQL.contains("TABLE_ROWS"));
        assert!(MYSQL_LIST_OBJECTS_SQL.contains("TABLE_NAME"));
        assert!(MYSQL_LIST_OBJECTS_SQL.contains("TABLE_TYPE"));
        assert!(MYSQL_LIST_OBJECT_REMARKS_SQL.contains("TABLE_COMMENT"));
    }
}
