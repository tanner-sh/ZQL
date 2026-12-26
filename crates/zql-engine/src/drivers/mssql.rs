use super::{
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, RawObjectSummary, RawQueryResult,
    parse_endpoint, sanitize_jdbc_url_for_display,
};
use crate::i18n::drivers::{
    DriverMsg, format_mssql_exec_failed, format_mssql_parse_url_failed, format_mssql_tcp_failed,
    format_mssql_tds_handshake_failed, format_sql_timeout,
};
use async_trait::async_trait;
use futures::TryStreamExt;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tiberius::{
    AuthMethod, Client, ColumnData, Config, EncryptionLevel, FromSql, Query, QueryItem,
};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ExtraResultSet, ForeignKeyInfo, IndexInfo,
    ResultColumn, ZqlError, ZqlResult,
};

const MAX_EXTRA_RESULT_SETS: usize = 20;

#[derive(Clone)]
struct MsSqlKillTarget {
    host: String,
    port: u16,
    database: String,
    username: String,
    password: String,
    trust_cert: bool,
    encrypt_disabled: bool,
}

impl MsSqlKillTarget {
    fn to_config(&self) -> Config {
        let mut config = Config::new();
        config.host(&self.host);
        config.port(self.port);
        if !self.database.is_empty() {
            config.database(&self.database);
        }
        config.authentication(AuthMethod::sql_server(&self.username, &self.password));
        if self.trust_cert {
            config.trust_cert();
        }
        if self.encrypt_disabled {
            config.encryption(EncryptionLevel::NotSupported);
        }
        config
    }
}

pub struct MsSqlSession {
    client: Mutex<Client<Compat<TcpStream>>>,
    kill_target: MsSqlKillTarget,
    spid: Option<i32>,
    broken: AtomicBool,
}

pub(crate) fn parse_mssql_tls_flags(params: &HashMap<String, String>) -> (bool, bool) {
    let get_ci = |target: &str| -> Option<&str> {
        params
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(target))
            .map(|(_, v)| v.trim())
    };
    let trust_cert = get_ci("trustServerCertificate")
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
    let encrypt_disabled = get_ci("encrypt").is_some_and(|v| {
        v.eq_ignore_ascii_case("false") || v == "0" || v.eq_ignore_ascii_case("no")
    });
    (trust_cert, encrypt_disabled)
}

impl MsSqlSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_mssql_parse_url_failed(
                &sanitize_jdbc_url_for_display(&params.jdbc_url),
            ))
        })?;
        let (trust_cert, encrypt_disabled) = parse_mssql_tls_flags(&ep.params);
        let kill_target = MsSqlKillTarget {
            host: ep.host,
            port: ep.port,
            database: ep.database,
            username: params.username.clone(),
            password: params.password.clone(),
            trust_cert,
            encrypt_disabled,
        };
        let config = kill_target.to_config();
        let connect_timeout = std::time::Duration::from_secs(params.connect_timeout_secs.max(1));

        let tcp = tokio::time::timeout(connect_timeout, TcpStream::connect(config.get_addr()))
            .await
            .map_err(|_| {
                ZqlError::new(
                    504,
                    ErrorCode::ConnectionTestFailed,
                    DriverMsg::MsSqlConnectTimeout.text(),
                )
            })?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::ConnectionTestFailed,
                    format_mssql_tcp_failed(e),
                )
            })?;
        tcp.set_nodelay(true).ok();

        let mut client =
            tokio::time::timeout(connect_timeout, Client::connect(config, tcp.compat_write()))
                .await
                .map_err(|_| {
                    ZqlError::new(
                        504,
                        ErrorCode::ConnectionTestFailed,
                        DriverMsg::MsSqlHandshakeTimeout.text(),
                    )
                })?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_mssql_tds_handshake_failed(e),
                    )
                })?;

        let spid_fut = async {
            let stream = client
                .simple_query("SELECT CAST(@@SPID AS INT)")
                .await
                .ok()?;
            stream
                .into_row()
                .await
                .ok()
                .flatten()
                .and_then(|r| r.get::<i32, usize>(0))
                .filter(|&id| id > 0)
        };
        let spid = tokio::time::timeout(std::time::Duration::from_secs(5), spid_fut)
            .await
            .ok()
            .flatten();

        Ok(Self {
            client: Mutex::new(client),
            kill_target,
            spid,
            broken: AtomicBool::new(false),
        })
    }

    fn spawn_server_kill(&self) {
        let Some(spid) = self.spid.filter(|&id| id > 0) else {
            return;
        };
        let target = self.kill_target.clone();
        tokio::spawn(async move {
            let kill_fut = async {
                let config = target.to_config();
                let tcp = TcpStream::connect(config.get_addr()).await.ok()?;
                let _ = tcp.set_nodelay(true);
                let mut killer = Client::connect(config, tcp.compat_write()).await.ok()?;
                let sql = format!("KILL {spid}");
                let _ = killer.simple_query(&sql).await;
                Some(())
            };
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), kill_fut).await;
        });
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
            while let Some(c) = sql[i..].chars().next() {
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
            while let Some(c) = sql[i..].chars().next() {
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
            while let Some(c) = sql[i..].chars().next() {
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
            while let Some(c) = sql[i..].chars().next() {
                out.push(c);
                i += c.len_utf8();
                if c == '\n' {
                    break;
                }
            }
            continue;
        }
        // Nested T-SQL block comment /* ... */
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str("/*");
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    out.push_str("/*");
                    i += 2;
                    depth += 1;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    out.push_str("*/");
                    i += 2;
                    depth -= 1;
                } else if let Some(c) = sql[i..].chars().next() {
                    out.push(c);
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            continue;
        }
        if ch == b'?' {
            idx += 1;
            out.push_str(&format!("@P{idx}"));
            i += 1;
            continue;
        }
        if let Some(c) = sql[i..].chars().next() {
            out.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn mssql_err(e: tiberius::error::Error) -> ZqlError {
    ZqlError::bad_request(format_mssql_exec_failed(e))
}

/// Detect T-SQL DDL statements that SQL Server requires to be the first statement of a batch
/// (e.g., `CREATE [OR ALTER] VIEW/PROCEDURE/FUNCTION/TRIGGER`, `ALTER VIEW/...`, `CREATE SCHEMA`).
/// Executing these via `tiberius::Query::execute` (`sp_executesql` RPC) fails with syntax error 156;
/// sending them via `simple_query` (`TDS SQLBatch`) succeeds cleanly.
fn is_mssql_batch_first_ddl(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut words: Vec<String> = Vec::with_capacity(4);

    while i < len && words.len() < 4 {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    i += 2;
                    depth += 1;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    i += 2;
                    depth -= 1;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            words.push(sql[start..i].to_ascii_uppercase());
            continue;
        }
        break;
    }

    let is_prog_obj = |w: &str| matches!(w, "VIEW" | "PROCEDURE" | "PROC" | "FUNCTION" | "TRIGGER");
    match words.as_slice() {
        [w0, w1, ..] if w0 == "CREATE" && (is_prog_obj(w1) || w1 == "SCHEMA") => true,
        [w0, w1, ..] if w0 == "ALTER" && is_prog_obj(w1) => true,
        [w0, w1, w2, w3, ..]
            if w0 == "CREATE" && w1 == "OR" && w2 == "ALTER" && is_prog_obj(w3) =>
        {
            true
        }
        _ => false,
    }
}

/// Format SQL Server `sys.columns` metadata into full DDL type strings plus `column_size`
/// and `decimal_digits` so object details and synthesized logical backups remain lossless.
fn format_mssql_column_type(
    base_type: &str,
    max_length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
    is_user_defined: bool,
) -> (String, Option<i32>, Option<i32>) {
    if is_user_defined {
        return (base_type.to_string(), None, None);
    }
    let lower = base_type.to_ascii_lowercase();
    match lower.as_str() {
        "nvarchar" | "nchar" => match max_length {
            Some(-1) => (format!("{base_type}(max)"), Some(-1), None),
            Some(ml) if ml > 0 => {
                let chars = (ml / 2).max(1) as i32;
                (format!("{base_type}({chars})"), Some(chars), None)
            }
            _ => (base_type.to_string(), None, None),
        },
        "varchar" | "char" | "varbinary" | "binary" => match max_length {
            Some(-1) => (format!("{base_type}(max)"), Some(-1), None),
            Some(ml) if ml > 0 => {
                let len = ml as i32;
                (format!("{base_type}({len})"), Some(len), None)
            }
            _ => (base_type.to_string(), None, None),
        },
        "decimal" | "numeric" => match precision.filter(|&p| p > 0) {
            Some(p) => {
                let p_i32 = p as i32;
                let s_i32 = scale.unwrap_or(0).max(0) as i32;
                (
                    format!("{base_type}({p_i32},{s_i32})"),
                    Some(p_i32),
                    Some(s_i32),
                )
            }
            None => (base_type.to_string(), None, None),
        },
        "datetime2" | "datetimeoffset" | "time" => match scale.filter(|&s| (0..=7).contains(&s)) {
            Some(s) => {
                let s_i32 = s as i32;
                (format!("{base_type}({s_i32})"), None, Some(s_i32))
            }
            None => (base_type.to_string(), None, None),
        },
        "float" => match precision.filter(|&p| p > 0) {
            Some(p) if p != 53 => (format!("{base_type}({p})"), Some(p as i32), None),
            Some(p) => (base_type.to_string(), Some(p as i32), None),
            None => (base_type.to_string(), None, None),
        },
        _ => (base_type.to_string(), None, None),
    }
}

fn cell_as_i64(cell: Option<&CellValue>) -> Option<i64> {
    match cell {
        Some(CellValue::Int(n)) => Some(*n),
        Some(CellValue::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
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
        ColumnData::String(Some(s)) => CellValue::from(s.as_ref()),
        ColumnData::Numeric(Some(n)) => CellValue::from(n.to_string()),
        ColumnData::Guid(Some(g)) => CellValue::from(g.to_string()),
        ColumnData::Xml(Some(x)) => CellValue::from(x.to_string()),
        ColumnData::Binary(Some(b)) => CellValue::from(super::encode_hex_prefixed("0x", b)),
        ColumnData::Date(Some(d)) => {
            let owned = ColumnData::Date(Some(*d));
            chrono::NaiveDate::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.format("%Y-%m-%d").to_string()))
                .unwrap_or_else(|| CellValue::from(format!("{d:?}")))
        }
        ColumnData::Time(Some(t)) => {
            let owned = ColumnData::Time(Some(*t));
            chrono::NaiveTime::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.to_string()))
                .unwrap_or_else(|| CellValue::from(format!("{t:?}")))
        }
        ColumnData::DateTime(Some(dt)) => {
            let owned = ColumnData::DateTime(Some(*dt));
            chrono::NaiveDateTime::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.to_string()))
                .unwrap_or_else(|| CellValue::from(format!("{dt:?}")))
        }
        ColumnData::SmallDateTime(Some(sdt)) => {
            let owned = ColumnData::SmallDateTime(Some(*sdt));
            chrono::NaiveDateTime::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.to_string()))
                .unwrap_or_else(|| CellValue::from(format!("{sdt:?}")))
        }
        ColumnData::DateTime2(Some(dt2)) => {
            let owned = ColumnData::DateTime2(Some(*dt2));
            chrono::NaiveDateTime::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.to_string()))
                .unwrap_or_else(|| CellValue::from(format!("{dt2:?}")))
        }
        ColumnData::DateTimeOffset(Some(dto)) => {
            let owned = ColumnData::DateTimeOffset(Some(*dto));
            chrono::DateTime::<chrono::FixedOffset>::from_sql(&owned)
                .ok()
                .flatten()
                .map(|v| CellValue::from(v.to_rfc3339()))
                .unwrap_or_else(|| CellValue::from(format!("{dto:?}")))
        }
        ColumnData::Bit(None)
        | ColumnData::U8(None)
        | ColumnData::I16(None)
        | ColumnData::I32(None)
        | ColumnData::I64(None)
        | ColumnData::F32(None)
        | ColumnData::F64(None)
        | ColumnData::String(None)
        | ColumnData::Numeric(None)
        | ColumnData::Guid(None)
        | ColumnData::Xml(None)
        | ColumnData::Binary(None)
        | ColumnData::Date(None)
        | ColumnData::Time(None)
        | ColumnData::DateTime(None)
        | ColumnData::SmallDateTime(None)
        | ColumnData::DateTime2(None)
        | ColumnData::DateTimeOffset(None) => CellValue::Null,
    }
}

/// Fast-path SQL Server object listing query: skips `sys.extended_properties` join and
/// executes without a 5,000-row cap (`max_rows = 0`) so large schemas are never silently truncated.
pub(crate) const MSSQL_LIST_OBJECTS_SQL: &str = "SELECT s.name, o.name, CASE o.type WHEN 'V' THEN 'VIEW' ELSE 'TABLE' END \
     FROM sys.objects o \
     JOIN sys.schemas s ON s.schema_id = o.schema_id \
     WHERE o.type IN ('U','V') AND s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY o.type, o.name";

/// On-demand batch table/view remarks query for SQL Server (`MS_Description`).
pub(crate) const MSSQL_LIST_OBJECT_REMARKS_SQL: &str = "SELECT o.name, CAST(ep.value AS NVARCHAR(4000)) \
     FROM sys.objects o \
     JOIN sys.schemas s ON s.schema_id = o.schema_id \
     JOIN sys.extended_properties ep \
       ON ep.major_id = o.object_id AND ep.minor_id = 0 AND ep.class = 1 AND ep.name = N'MS_Description' \
     WHERE o.type IN ('U','V') AND s.name = COALESCE(@P1, SCHEMA_NAME()) AND ep.value IS NOT NULL";

fn format_tds_type(ty: tiberius::ColumnType) -> Option<String> {
    use tiberius::ColumnType;
    let name = match ty {
        ColumnType::Null => return None,
        ColumnType::Bit | ColumnType::Bitn => "bit",
        ColumnType::Int1 => "tinyint",
        ColumnType::Int2 => "smallint",
        ColumnType::Int4 | ColumnType::Intn => "int",
        ColumnType::Int8 => "bigint",
        ColumnType::Float4 => "real",
        ColumnType::Float8 | ColumnType::Floatn => "float",
        ColumnType::Money => "money",
        ColumnType::Money4 => "smallmoney",
        ColumnType::Decimaln => "decimal",
        ColumnType::Numericn => "numeric",
        ColumnType::Guid => "uniqueidentifier",
        ColumnType::Datetime4 => "smalldatetime",
        ColumnType::Datetime | ColumnType::Datetimen => "datetime",
        ColumnType::Datetime2 => "datetime2",
        ColumnType::DatetimeOffsetn => "datetimeoffset",
        ColumnType::Daten => "date",
        ColumnType::Timen => "time",
        ColumnType::BigVarBin => "varbinary",
        ColumnType::BigBinary => "binary",
        ColumnType::BigVarChar => "varchar",
        ColumnType::BigChar => "char",
        ColumnType::NVarchar => "nvarchar",
        ColumnType::NChar => "nchar",
        ColumnType::Xml => "xml",
        ColumnType::Udt => "udt",
        ColumnType::Text => "text",
        ColumnType::Image => "image",
        ColumnType::NText => "ntext",
        ColumnType::SSVariant => "sql_variant",
    };
    Some(name.to_string())
}

fn build_tds_columns(tds_cols: &[tiberius::Column]) -> Vec<ResultColumn> {
    let mut cols = Vec::with_capacity(tds_cols.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    for col in tds_cols {
        let label = col.name().to_string();
        let entry = seen.entry(label.clone()).or_insert(0);
        *entry += 1;
        let key = if *entry == 1 {
            label.clone()
        } else {
            format!("{label}_{}", *entry)
        };
        cols.push(ResultColumn {
            key,
            label,
            type_name: format_tds_type(col.column_type()),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
    }
    cols
}

#[async_trait]
impl DbSession for MsSqlSession {
    async fn ping(&self) -> ZqlResult<()> {
        let mut client = self.client.lock().await;
        let fut = async {
            client
                .simple_query("SELECT 1")
                .await?
                .into_results()
                .await?;
            Ok::<(), tiberius::error::Error>(())
        };
        match tokio::time::timeout(std::time::Duration::from_secs(10), fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.broken.store(true, Ordering::Release);
                Err(mssql_err(e))
            }
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(10),
                ))
            }
        }
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let mut client = self.client.lock().await;
        let fut = async {
            client
                .simple_query("SELECT @@VERSION, SCHEMA_NAME(), SUSER_SNAME()")
                .await?
                .into_row()
                .await
        };
        let row = match tokio::time::timeout(std::time::Duration::from_secs(10), fut).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => return Err(mssql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                return Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(10),
                ));
            }
        };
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
        let translated = if params.is_empty() {
            sql.to_string()
        } else {
            translate_question_marks_to_mssql(sql)
        };
        let mut client = self.client.lock().await;
        let fut = async {
            let mut stream = if params.is_empty() {
                client.simple_query(&translated).await?
            } else {
                let mut q = Query::new(&translated);
                for p in params {
                    match p {
                        DbParam::Cell(CellValue::Null) => q.bind(None::<&str>),
                        DbParam::Cell(CellValue::Bool(b)) => q.bind(*b),
                        DbParam::Cell(CellValue::Int(n)) => q.bind(*n),
                        DbParam::Cell(CellValue::Float(f)) => q.bind(*f),
                        DbParam::Cell(CellValue::String(s)) => q.bind(&**s),
                        DbParam::Bytes(b) => q.bind(b.as_slice()),
                    }
                }
                q.query(&mut *client).await?
            };
            let mut order: Vec<usize> = Vec::new();
            let mut sets_cols: HashMap<usize, Vec<ResultColumn>> = HashMap::new();
            let mut sets_rows: HashMap<usize, zql_core::CellRows> = HashMap::new();
            let mut sets_bin: HashMap<usize, Option<Vec<u8>>> = HashMap::new();
            let mut sets_more: HashMap<usize, bool> = HashMap::new();

            while let Some(item) = stream.try_next().await? {
                match item {
                    QueryItem::Metadata(meta) => {
                        if !meta.columns().is_empty() {
                            let ridx = meta.result_index();
                            if !sets_cols.contains_key(&ridx)
                                && order.len() <= MAX_EXTRA_RESULT_SETS
                            {
                                order.push(ridx);
                                let col_len = meta.columns().len();
                                sets_cols.insert(ridx, build_tds_columns(meta.columns()));
                                sets_rows.entry(ridx).or_insert_with(|| {
                                    zql_core::CellRows::with_capacity(
                                        if max_rows > 0 { max_rows.min(4096) } else { 0 },
                                        col_len,
                                    )
                                });
                            }
                        }
                    }
                    QueryItem::Row(row) => {
                        let ridx = row.result_index();
                        if let std::collections::hash_map::Entry::Vacant(e) = sets_cols.entry(ridx)
                        {
                            if order.len() > MAX_EXTRA_RESULT_SETS {
                                continue;
                            }
                            order.push(ridx);
                            e.insert(build_tds_columns(row.columns()));
                        }
                        let bucket = sets_rows.entry(ridx).or_default();
                        if max_rows > 0 && bucket.len() >= max_rows {
                            sets_more.insert(ridx, true);
                        } else {
                            let row_idx = bucket.len();
                            let col_count =
                                sets_cols.get(&ridx).map_or(row.columns().len(), Vec::len);
                            let bin_entry =
                                sets_bin.entry(ridx).or_insert_with(|| Some(Vec::new()));
                            bucket.push_row_with(|out| {
                                for (c_idx, c) in row.into_iter().enumerate() {
                                    if matches!(c, ColumnData::Binary(Some(_))) {
                                        zql_core::binary_cell_bit_set(
                                            bin_entry, col_count, row_idx, c_idx,
                                        );
                                    }
                                    out.push(from_tds_col(&c));
                                }
                            });
                        }
                    }
                }
            }
            let mut collected: Vec<(Vec<ResultColumn>, zql_core::CellRows, Option<Vec<u8>>, bool)> =
                Vec::with_capacity(order.len());
            for ridx in order {
                let cols = sets_cols.remove(&ridx).unwrap_or_default();
                let rows = sets_rows.remove(&ridx).unwrap_or_default();
                let bin = sets_bin.remove(&ridx).flatten();
                let has_more = sets_more.remove(&ridx).unwrap_or(false);
                collected.push((cols, rows, bin, has_more));
            }
            Ok::<_, tiberius::error::Error>(collected)
        };
        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let mut collected = tokio::select! {
            res = fut => res.map_err(mssql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };

        let (columns, rows, binary_cells, has_more) = if collected.is_empty() {
            (Vec::new(), zql_core::CellRows::new(), None, false)
        } else {
            collected.remove(0)
        };
        let extra_result_sets: Vec<ExtraResultSet> = collected
            .into_iter()
            .enumerate()
            .map(|(idx, (cols, erows, _bin, e_more))| ExtraResultSet {
                name: Some(format!("ResultSet #{}", idx + 2)),
                columns: cols,
                rows: erows,
                affected_rows: 0,
                has_more: e_more,
            })
            .collect();
        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings: vec![],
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
        let translated = if params.is_empty() {
            sql.to_string()
        } else {
            translate_question_marks_to_mssql(sql)
        };
        let step = batch_size.max(1);
        let mut client = self.client.lock().await;

        let fut = async {
            let mut stream = if params.is_empty() {
                client.simple_query(&translated).await?
            } else {
                let mut q = Query::new(&translated);
                for p in params {
                    match p {
                        CellValue::Null => q.bind(None::<&str>),
                        CellValue::Bool(b) => q.bind(*b),
                        CellValue::Int(n) => q.bind(*n),
                        CellValue::Float(f) => q.bind(*f),
                        CellValue::String(s) => q.bind(&**s),
                    }
                }
                q.query(&mut *client).await?
            };
            let mut primary_ridx: Option<usize> = None;
            let mut columns: Option<Arc<Vec<ResultColumn>>> = None;
            let mut batch: Vec<Vec<CellValue>> = Vec::with_capacity(step.min(4096));
            let mut batch_binary: Option<Vec<u8>> = Some(Vec::new());
            let mut total_rows = 0u64;
            let mut has_more = false;
            let mut aborted_early = false;

            while let Some(item) = stream.try_next().await? {
                match item {
                    QueryItem::Metadata(meta) => {
                        if !meta.columns().is_empty() && primary_ridx.is_none() {
                            primary_ridx = Some(meta.result_index());
                            columns = Some(Arc::new(build_tds_columns(meta.columns())));
                        }
                    }
                    QueryItem::Row(row) => {
                        let ridx = row.result_index();
                        if primary_ridx.is_none() {
                            primary_ridx = Some(ridx);
                            columns = Some(Arc::new(build_tds_columns(row.columns())));
                        }
                        if primary_ridx != Some(ridx) || has_more {
                            continue;
                        }
                        if max_rows > 0 && total_rows >= max_rows as u64 {
                            has_more = true;
                            continue;
                        }
                        let batch_row_idx = batch.len();
                        let col_count = columns.as_ref().map_or(row.columns().len(), |c| c.len());
                        let vals: Vec<CellValue> = row
                            .into_iter()
                            .enumerate()
                            .map(|(c_idx, c)| {
                                if matches!(c, ColumnData::Binary(Some(_))) {
                                    zql_core::binary_cell_bit_set(
                                        &mut batch_binary,
                                        col_count,
                                        batch_row_idx,
                                        c_idx,
                                    );
                                }
                                from_tds_col(&c)
                            })
                            .collect();
                        batch.push(vals);
                        total_rows += 1;

                        if batch.len() >= step {
                            let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
                            let out =
                                std::mem::replace(&mut batch, Vec::with_capacity(step.min(4096)));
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
                                aborted_early = true;
                                break;
                            }
                        }
                    }
                }
            }

            if !batch.is_empty() && !aborted_early {
                let cols_arc = columns.clone().unwrap_or_else(|| Arc::new(Vec::new()));
                let _ = tx
                    .send(super::QueryBatch {
                        columns: cols_arc,
                        rows: batch,
                        binary_cells: batch_binary.take(),
                    })
                    .await;
            }
            Ok::<_, tiberius::error::Error>((
                columns.map(|c| (*c).clone()).unwrap_or_default(),
                total_rows,
                has_more,
                aborted_early,
            ))
        };

        let timeout = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs.max(1)));
        let (cols_out, total_rows, has_more, aborted_early) = tokio::select! {
            res = fut => res.map_err(mssql_err)?,
            _ = cancel.cancelled() => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                return Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)));
            }
        };
        if aborted_early {
            // TDS stream may still have unread tokens on wire: mark session broken so pool drops it cleanly.
            self.broken.store(true, Ordering::Release);
            self.spawn_server_kill();
        }
        Ok(super::QueryBatchSummary {
            columns: cols_out,
            total_rows,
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
        let translated = if params.is_empty() {
            sql.to_string()
        } else {
            translate_question_marks_to_mssql(sql)
        };
        let mut client = self.client.lock().await;
        let use_simple_batch = params.is_empty() && is_mssql_batch_first_ddl(&translated);
        let fut = async {
            if use_simple_batch {
                client
                    .simple_query(&translated)
                    .await?
                    .into_results()
                    .await?;
                return Ok::<i64, tiberius::error::Error>(0);
            }
            let mut q = Query::new(&translated);
            for p in params {
                match p {
                    DbParam::Cell(CellValue::Null) => q.bind(None::<&str>),
                    DbParam::Cell(CellValue::Bool(b)) => q.bind(*b),
                    DbParam::Cell(CellValue::Int(n)) => q.bind(*n),
                    DbParam::Cell(CellValue::Float(f)) => q.bind(*f),
                    DbParam::Cell(CellValue::String(s)) => q.bind(&**s),
                    DbParam::Bytes(b) => q.bind(b.as_slice()),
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
                self.spawn_server_kill();
                Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()))
            }
            _ = timeout => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                Err(ZqlError::new(408, ErrorCode::SqlTimeout, format_sql_timeout(timeout_secs)))
            }
        }
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        self.execute_session_batch("BEGIN TRANSACTION").await
    }
    async fn commit_transaction(&self) -> ZqlResult<()> {
        let mut client = self.client.lock().await;
        let fut = async {
            client
                .simple_query("COMMIT TRANSACTION")
                .await?
                .into_results()
                .await?;
            Ok::<(), tiberius::error::Error>(())
        };
        match tokio::time::timeout(std::time::Duration::from_secs(30), fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(mssql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(30),
                ))
            }
        }
    }
    async fn rollback_transaction(&self) -> ZqlResult<()> {
        self.execute_session_batch("ROLLBACK TRANSACTION").await
    }
    async fn execute_session_batch(&self, sql: &str) -> ZqlResult<()> {
        let mut client = self.client.lock().await;
        let fut = async {
            client.simple_query(sql).await?.into_results().await?;
            Ok::<(), tiberius::error::Error>(())
        };
        match tokio::time::timeout(std::time::Duration::from_secs(15), fut).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(mssql_err(e)),
            Err(_) => {
                self.broken.store(true, Ordering::Release);
                self.spawn_server_kill();
                Err(ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format_sql_timeout(15),
                ))
            }
        }
    }
    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        let res = self
            .execute_query("SELECT SCHEMA_NAME()", &[], 1, 15, CancellationToken::new())
            .await?;
        Ok(res
            .rows
            .first()
            .and_then(|r| r.first())
            .map(|v| v.as_display_string()))
    }
    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        if self.current_namespace().await?.as_deref() == Some(namespace) {
            return Ok(());
        }
        Err(ZqlError::bad_request(
            DriverMsg::MsSqlSwitchSchemaUnsupported.text(),
        ))
    }
    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let res = self
            .execute_query(
                "SELECT name FROM sys.schemas WHERE principal_id < 16384 ORDER BY name",
                &[],
                500,
                15,
                CancellationToken::new(),
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| r.into_iter().next().map(|v| v.as_display_string()))
            .collect())
    }
    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                MSSQL_LIST_OBJECTS_SQL,
                &[ns_param],
                0,
                60,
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

    async fn list_object_remarks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<std::collections::HashMap<String, String>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                MSSQL_LIST_OBJECT_REMARKS_SQL,
                &[ns_param],
                0,
                60,
                CancellationToken::new(),
            )
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                let name = r.first()?.as_display_string();
                let desc = r
                    .get(1)
                    .filter(|v| !v.is_null())
                    .map(|v| v.as_display_string())
                    .filter(|s| !s.is_empty())?;
                Some((name, desc))
            })
            .collect())
    }
    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
        let tbl_param = CellValue::from(table);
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
                    .filter_map(|row| {
                        row.into_iter()
                            .next()
                            .map(|v| v.as_display_string().to_lowercase())
                    })
                    .collect()
            })
            .unwrap_or_default();

        let res = self
            .execute_query(
                "SELECT c.name, ty.name, c.max_length, c.precision, c.scale, ty.is_user_defined, \
                 c.is_nullable, c.is_identity, dc.definition, CAST(ep.value AS NVARCHAR(4000)) \
                 FROM sys.columns c \
                 JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
                 JOIN sys.objects o ON o.object_id = c.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 LEFT JOIN sys.default_constraints dc ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
                 LEFT JOIN sys.extended_properties ep \
                   ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.class = 1 AND ep.name = N'MS_Description' \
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
                let base_type = r.get(1)?.as_display_string();
                let max_length = cell_as_i64(r.get(2));
                let precision = cell_as_i64(r.get(3));
                let scale = cell_as_i64(r.get(4));
                let is_user_defined =
                    matches!(r.get(5), Some(CellValue::Bool(true) | CellValue::Int(1)));
                let (type_name, column_size, decimal_digits) = format_mssql_column_type(
                    &base_type,
                    max_length,
                    precision,
                    scale,
                    is_user_defined,
                );
                Some(ColumnInfo {
                    name,
                    type_name,
                    column_size,
                    decimal_digits,
                    nullable: matches!(r.get(6), Some(CellValue::Bool(true) | CellValue::Int(1))),
                    default_value: r
                        .get(8)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    primary_key: is_pk,
                    auto_increment: matches!(
                        r.get(7),
                        Some(CellValue::Bool(true) | CellValue::Int(1))
                    ),
                    remarks: r
                        .get(9)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.is_empty()),
                    extra: None,
                    generated_expression: None,
                })
            })
            .collect())
    }
    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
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
                &[ns_param, CellValue::from(table)],
                1000,
                30,
                CancellationToken::new(),
            )
            .await?;
        let mut order = Vec::new();
        let mut map: HashMap<String, IndexInfo> = HashMap::new();
        for r in res.rows {
            let Some(name) = r
                .first()
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
            else {
                continue;
            };
            let unique = matches!(r.get(1), Some(CellValue::Bool(true) | CellValue::Int(1)));
            let is_pk = matches!(r.get(2), Some(CellValue::Bool(true) | CellValue::Int(1)));
            let ty = r
                .get(3)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string());
            let Some(col) = r
                .get(4)
                .filter(|v| !v.is_null())
                .map(|v| v.as_display_string())
            else {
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
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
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
                &[ns_param, CellValue::from(table)],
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
                    name: r
                        .first()
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    column: r.get(1)?.as_display_string(),
                    referenced_schema: r
                        .get(2)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    referenced_table: r.get(3)?.as_display_string(),
                    referenced_column: r.get(4)?.as_display_string(),
                })
            })
            .collect())
    }
    async fn inspect_schema_columns_and_fks(
        &self,
        namespace: Option<&str>,
    ) -> ZqlResult<Option<super::SchemaColumnsAndFks>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
        let pk_res = self
            .execute_query(
                "SELECT tc.TABLE_NAME, kcu.COLUMN_NAME \
                 FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc \
                 JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu \
                   ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME \
                  AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA \
                  AND tc.TABLE_NAME = kcu.TABLE_NAME \
                 WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY' \
                   AND tc.TABLE_SCHEMA = COALESCE(@P1, SCHEMA_NAME())",
                std::slice::from_ref(&ns_param),
                0,
                30,
                CancellationToken::new(),
            )
            .await
            .ok();
        let mut pk_set: HashSet<(String, String)> = HashSet::new();
        if let Some(res) = pk_res {
            for row in res.rows {
                if let (Some(t), Some(c)) = (row.first(), row.get(1)) {
                    pk_set.insert((
                        t.as_display_string().to_lowercase(),
                        c.as_display_string().to_lowercase(),
                    ));
                }
            }
        }

        let col_res = self
            .execute_query(
                "SELECT o.name, c.name, ty.name, c.max_length, c.precision, c.scale, ty.is_user_defined, \
                 c.is_nullable, c.is_identity, dc.definition, CAST(ep.value AS NVARCHAR(4000)) \
                 FROM sys.columns c \
                 JOIN sys.types ty ON ty.user_type_id = c.user_type_id \
                 JOIN sys.tables o ON o.object_id = c.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 LEFT JOIN sys.default_constraints dc ON dc.parent_object_id = c.object_id AND dc.parent_column_id = c.column_id \
                 LEFT JOIN sys.extended_properties ep \
                   ON ep.major_id = c.object_id AND ep.minor_id = c.column_id AND ep.class = 1 AND ep.name = N'MS_Description' \
                 WHERE s.name = COALESCE(@P1, SCHEMA_NAME()) ORDER BY o.name, c.column_id",
                std::slice::from_ref(&ns_param),
                0,
                30,
                CancellationToken::new(),
            )
            .await?;

        let mut cols_by_table: HashMap<String, Vec<ColumnInfo>> = HashMap::new();
        for r in col_res.rows {
            let Some(table_name) = r.first().map(|v| v.as_display_string()) else {
                continue;
            };
            let Some(name) = r.get(1).map(|v| v.as_display_string()) else {
                continue;
            };
            let Some(base_type) = r.get(2).map(|v| v.as_display_string()) else {
                continue;
            };
            let max_length = cell_as_i64(r.get(3));
            let precision = cell_as_i64(r.get(4));
            let scale = cell_as_i64(r.get(5));
            let is_user_defined =
                matches!(r.get(6), Some(CellValue::Bool(true) | CellValue::Int(1)));
            let (type_name, column_size, decimal_digits) =
                format_mssql_column_type(&base_type, max_length, precision, scale, is_user_defined);
            let is_pk = pk_set.contains(&(table_name.to_lowercase(), name.to_lowercase()));
            cols_by_table
                .entry(table_name)
                .or_default()
                .push(ColumnInfo {
                    name,
                    type_name,
                    column_size,
                    decimal_digits,
                    nullable: matches!(r.get(7), Some(CellValue::Bool(true) | CellValue::Int(1))),
                    default_value: r
                        .get(9)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    primary_key: is_pk,
                    auto_increment: matches!(
                        r.get(8),
                        Some(CellValue::Bool(true) | CellValue::Int(1))
                    ),
                    remarks: r
                        .get(10)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.is_empty()),
                    extra: None,
                    generated_expression: None,
                });
        }

        let fk_res = self
            .execute_query(
                "SELECT pt.name, fk.name, pc.name, rs.name, rt.name, rc.name \
                 FROM sys.foreign_keys fk \
                 JOIN sys.foreign_key_columns fkc ON fkc.constraint_object_id = fk.object_id \
                 JOIN sys.tables pt ON pt.object_id = fkc.parent_object_id \
                 JOIN sys.schemas ps ON ps.schema_id = pt.schema_id \
                 JOIN sys.columns pc ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
                 JOIN sys.tables rt ON rt.object_id = fkc.referenced_object_id \
                 JOIN sys.schemas rs ON rs.schema_id = rt.schema_id \
                 JOIN sys.columns rc ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
                 WHERE ps.name = COALESCE(@P1, SCHEMA_NAME()) \
                 ORDER BY pt.name, fk.name, fkc.constraint_column_id",
                &[ns_param],
                0,
                30,
                CancellationToken::new(),
            )
            .await?;

        let mut fks_by_table: HashMap<String, Vec<ForeignKeyInfo>> = HashMap::new();
        for r in fk_res.rows {
            let Some(table_name) = r.first().map(|v| v.as_display_string()) else {
                continue;
            };
            let (Some(col), Some(ref_tbl), Some(ref_col)) = (r.get(2), r.get(4), r.get(5)) else {
                continue;
            };
            fks_by_table
                .entry(table_name)
                .or_default()
                .push(ForeignKeyInfo {
                    name: r
                        .get(1)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    column: col.as_display_string(),
                    referenced_schema: r
                        .get(3)
                        .filter(|v| !v.is_null())
                        .map(|v| v.as_display_string()),
                    referenced_table: ref_tbl.as_display_string(),
                    referenced_column: ref_col.as_display_string(),
                });
        }

        Ok(Some((cols_by_table, fks_by_table)))
    }
    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>> {
        let ns_param = namespace.map(CellValue::from).unwrap_or(CellValue::Null);
        let res = self
            .execute_query(
                "SELECT m.definition \
                 FROM sys.sql_modules m \
                 JOIN sys.objects o ON o.object_id = m.object_id \
                 JOIN sys.schemas s ON s.schema_id = o.schema_id \
                 WHERE o.type IN ('V', 'P', 'FN', 'IF', 'TF', 'TR') \
                   AND s.name = COALESCE(@P1, SCHEMA_NAME()) \
                   AND o.name = @P2",
                &[ns_param, CellValue::from(object_name)],
                1,
                15,
                CancellationToken::new(),
            )
            .await?;
        let def = res
            .rows
            .first()
            .and_then(|r| r.first())
            .filter(|v| !v.is_null())
            .map(|v| v.as_display_string().trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(def)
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

    #[test]
    fn decodes_all_mssql_temporal_and_numeric_column_data_variants() {
        use tiberius::numeric::Numeric;
        use tiberius::time::{Date, DateTime, DateTime2, DateTimeOffset, SmallDateTime, Time};

        assert_eq!(
            from_tds_col(&ColumnData::Date(Some(Date::new(739_251)))),
            CellValue::String("2025-01-01".into())
        );
        assert_eq!(
            from_tds_col(&ColumnData::Time(Some(Time::new(36_610_000_000, 7)))),
            CellValue::String("01:01:01".into())
        );
        // DateTime: 2000-01-01 00:00:00 (36524 days since 1900-01-01, 0/300 sec)
        let dt_val = from_tds_col(&ColumnData::DateTime(Some(DateTime::new(36_524, 0))));
        assert_eq!(dt_val, CellValue::String("2000-01-01 00:00:00".into()));

        // SmallDateTime: 1900-01-02 01:30:00 (1 day, 90 mins)
        let sdt_val = from_tds_col(&ColumnData::SmallDateTime(Some(SmallDateTime::new(1, 90))));
        assert_eq!(sdt_val, CellValue::String("1900-01-02 01:30:00".into()));

        // DateTime2
        let dt2_val = from_tds_col(&ColumnData::DateTime2(Some(DateTime2::new(
            Date::new(739_251),
            Time::new(432_000_000_000, 7),
        ))));
        assert_eq!(dt2_val, CellValue::String("2025-01-01 12:00:00".into()));

        // DateTimeOffset (+08:00 = +480 mins)
        let dto_val = from_tds_col(&ColumnData::DateTimeOffset(Some(DateTimeOffset::new(
            DateTime2::new(Date::new(739_251), Time::new(0, 7)),
            480,
        ))));
        match dto_val {
            CellValue::String(s) => {
                assert!(s.contains("2025-01-01") && s.contains("+08:00"), "got {s}")
            }
            other => panic!("expected String for DateTimeOffset, got {other:?}"),
        }

        // Numeric
        let num_val = from_tds_col(&ColumnData::Numeric(Some(Numeric::new_with_scale(
            12345, 2,
        ))));
        assert_eq!(num_val, CellValue::String("123.45".into()));

        // Explicit None returns Null
        assert_eq!(from_tds_col(&ColumnData::Date(None)), CellValue::Null);
        assert_eq!(from_tds_col(&ColumnData::DateTime2(None)), CellValue::Null);
    }

    #[test]
    fn f01_detects_mssql_batch_first_ddl_with_leading_comments() {
        assert!(is_mssql_batch_first_ddl(
            "CREATE VIEW dbo.v_test AS SELECT 1"
        ));
        assert!(is_mssql_batch_first_ddl(
            "/* comment */\n-- header\nCREATE OR ALTER PROCEDURE dbo.p_test AS BEGIN SELECT 1 END"
        ));
        assert!(is_mssql_batch_first_ddl(
            "CREATE FUNCTION dbo.fn_add(@a INT) RETURNS INT AS BEGIN RETURN @a + 1 END"
        ));
        assert!(is_mssql_batch_first_ddl(
            "ALTER TRIGGER dbo.tr_u ON dbo.users AFTER INSERT AS BEGIN SELECT 1 END"
        ));
        assert!(is_mssql_batch_first_ddl("CREATE SCHEMA reporting"));
        assert!(!is_mssql_batch_first_ddl("CREATE TABLE dbo.t (id INT)"));
        assert!(!is_mssql_batch_first_ddl("INSERT INTO dbo.t VALUES (1)"));
        assert!(!is_mssql_batch_first_ddl(
            "UPDATE dbo.t SET x = 1 WHERE id = 1"
        ));
    }

    #[test]
    fn f02_formats_mssql_column_type_with_length_precision_and_scale() {
        assert_eq!(
            format_mssql_column_type("nvarchar", Some(200), Some(0), Some(0), false),
            ("nvarchar(100)".into(), Some(100), None)
        );
        assert_eq!(
            format_mssql_column_type("nvarchar", Some(-1), Some(0), Some(0), false),
            ("nvarchar(max)".into(), Some(-1), None)
        );
        assert_eq!(
            format_mssql_column_type("varchar", Some(64), Some(0), Some(0), false),
            ("varchar(64)".into(), Some(64), None)
        );
        assert_eq!(
            format_mssql_column_type("varbinary", Some(-1), Some(0), Some(0), false),
            ("varbinary(max)".into(), Some(-1), None)
        );
        assert_eq!(
            format_mssql_column_type("decimal", Some(9), Some(10), Some(2), false),
            ("decimal(10,2)".into(), Some(10), Some(2))
        );
        assert_eq!(
            format_mssql_column_type("datetime2", Some(8), Some(27), Some(3), false),
            ("datetime2(3)".into(), None, Some(3))
        );
        assert_eq!(
            format_mssql_column_type("int", Some(4), Some(10), Some(0), false),
            ("int".into(), None, None)
        );
        assert_eq!(
            format_mssql_column_type("my_udt", Some(100), Some(0), Some(0), true),
            ("my_udt".into(), None, None)
        );
    }

    #[test]
    fn mssql_list_objects_fast_path_skips_extended_properties_and_has_no_top_cap() {
        assert!(!MSSQL_LIST_OBJECTS_SQL.contains("extended_properties"));
        assert!(!MSSQL_LIST_OBJECTS_SQL.to_ascii_uppercase().contains("TOP "));
        assert!(MSSQL_LIST_OBJECTS_SQL.contains("sys.objects"));
        assert!(MSSQL_LIST_OBJECT_REMARKS_SQL.contains("sys.extended_properties"));
    }

    #[test]
    fn mssql_tls_flags_are_case_insensitive_and_nested_comments_do_not_break_translation() {
        let mut p = HashMap::new();
        p.insert("TrustServerCertificate".into(), "TRUE".into());
        p.insert("Encrypt".into(), "False".into());
        assert_eq!(parse_mssql_tls_flags(&p), (true, true));

        let mut p2 = HashMap::new();
        p2.insert("TRUSTSERVERCERTIFICATE".into(), "1".into());
        p2.insert("ENCRYPT".into(), "true".into());
        assert_eq!(parse_mssql_tls_flags(&p2), (true, false));

        assert_eq!(
            translate_question_marks_to_mssql("SELECT /* outer /* ? */ ? */ ? FROM [col?name]"),
            "SELECT /* outer /* ? */ ? */ @P1 FROM [col?name]"
        );
        assert!(is_mssql_batch_first_ddl(
            "/* a /* b */ c */ CREATE VIEW dbo.v AS SELECT 1"
        ));
    }
}
