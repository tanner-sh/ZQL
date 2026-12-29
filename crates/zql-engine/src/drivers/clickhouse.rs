use super::{
    ConnectParams, DatabaseServerInfo, DbParam, DbSession, RawObjectSummary, RawQueryResult,
    clickhouse_endpoint_uses_tls, parse_endpoint, sanitize_jdbc_url_for_display,
};
use crate::i18n::drivers::{
    DriverMsg, format_clickhouse_http_failed, format_clickhouse_http_status,
    format_clickhouse_missing_param, format_clickhouse_parse_json_failed,
    format_clickhouse_parse_url_failed, format_clickhouse_read_failed,
    format_clickhouse_read_timeout, format_clickhouse_response_too_large,
    format_clickhouse_sql_timeout, format_init_http_client_failed,
};
use async_trait::async_trait;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ResultColumn, ZqlError,
    ZqlResult,
};

const MAX_CLICKHOUSE_RESPONSE_MIB: usize = 128;
const MAX_CLICKHOUSE_RESPONSE_BYTES: usize = MAX_CLICKHOUSE_RESPONSE_MIB * 1024 * 1024;

static CLICKHOUSE_HTTP_VERIFIED: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
static CLICKHOUSE_HTTP_INSECURE: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn cached_clickhouse_http_client(danger_accept_invalid_certs: bool) -> ZqlResult<reqwest::Client> {
    let slot = if danger_accept_invalid_certs {
        &CLICKHOUSE_HTTP_INSECURE
    } else {
        &CLICKHOUSE_HTTP_VERIFIED
    };
    let built = slot.get_or_init(|| {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut builder = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(15))
            .pool_idle_timeout(std::time::Duration::from_secs(90));
        if danger_accept_invalid_certs {
            builder = builder.danger_accept_invalid_certs(true);
        }
        builder.build().map_err(|e| e.to_string())
    });
    match built {
        Ok(client) => Ok(client.clone()),
        Err(msg) => Err(ZqlError::internal(format_init_http_client_failed(msg))),
    }
}

pub struct ClickHouseSession {
    http: reqwest::Client,
    base_url: String,
    username: String,
    password: String,
    database: Mutex<String>,
}

#[derive(Deserialize)]
struct ChJsonCompact {
    meta: Vec<ChMeta>,
    data: Vec<Vec<ChCell>>,
}

/// Direct-deserialized ClickHouse JSONCompact cell avoiding intermediate `serde_json::Value` DOM trees.
struct ChCell(CellValue);

impl<'de> Deserialize<'de> for ChCell {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ChCellVisitor;
        impl<'de> serde::de::Visitor<'de> for ChCellVisitor {
            type Value = ChCell;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a ClickHouse JSONCompact cell value")
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::Null))
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::Null))
            }

            fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::Bool(v)))
            }

            fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::Int(v)))
            }

            fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                if let Ok(i) = i64::try_from(v) {
                    Ok(ChCell(CellValue::Int(i)))
                } else {
                    Ok(ChCell(CellValue::from(v.to_string())))
                }
            }

            fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::Float(v)))
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::from(v)))
            }

            fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
                Ok(ChCell(CellValue::from(v)))
            }

            fn visit_seq<A>(self, seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let v = serde_json::Value::deserialize(
                    serde::de::value::SeqAccessDeserializer::new(seq),
                )?;
                Ok(ChCell(CellValue::from(v.to_string())))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let v = serde_json::Value::deserialize(
                    serde::de::value::MapAccessDeserializer::new(map),
                )?;
                Ok(ChCell(CellValue::from(v.to_string())))
            }
        }
        deserializer.deserialize_any(ChCellVisitor)
    }
}

#[derive(Deserialize)]
struct ChMeta {
    name: String,
    #[serde(rename = "type")]
    col_type: String,
}

pub(crate) fn format_clickhouse_base_url(ep: &crate::drivers::ParsedEndpoint) -> String {
    let proto = if clickhouse_endpoint_uses_tls(ep) {
        "https"
    } else {
        "http"
    };
    let host = if ep.host.contains(':') && !ep.host.starts_with('[') {
        format!("[{}]", ep.host)
    } else {
        ep.host.clone()
    };
    format!("{proto}://{host}:{}", ep.port)
}

impl ClickHouseSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_clickhouse_parse_url_failed(
                &sanitize_jdbc_url_for_display(&params.jdbc_url),
            ))
        })?;
        let base_url = format_clickhouse_base_url(&ep);
        let http = cached_clickhouse_http_client(false)?;

        let db = if ep.database.is_empty() {
            "default".into()
        } else {
            ep.database
        };
        let session = Self {
            http,
            base_url,
            username: params.username.clone(),
            password: params.password.clone(),
            database: Mutex::new(db),
        };
        let connect_timeout = params.connect_timeout_secs.max(1);
        session
            .post_sql("SELECT 1", connect_timeout, CancellationToken::new())
            .await?;
        Ok(session)
    }

    fn current_db(&self) -> String {
        self.database
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "default".into())
    }

    fn build_request(
        &self,
        query_id: Option<&str>,
        max_result_rows: Option<usize>,
        sql: String,
        timeout_secs: u64,
    ) -> reqwest::RequestBuilder {
        let db = self.current_db();
        let mut query_params: Vec<String> = Vec::new();
        if let Some(qid) = query_id {
            query_params.push(format!("query_id={qid}"));
        }
        if let Some(limit) = max_result_rows
            && limit > 0
        {
            query_params.push(format!("max_result_rows={limit}"));
            query_params.push("result_overflow_mode=break".into());
        }
        let url = if query_params.is_empty() {
            self.base_url.clone()
        } else {
            format!(
                "{}/?{}",
                self.base_url.trim_end_matches('/'),
                query_params.join("&")
            )
        };
        let mut req = self
            .http
            .post(&url)
            .header("X-ClickHouse-Database", db.as_str())
            .timeout(std::time::Duration::from_secs(timeout_secs.max(1)))
            .body(sql);
        if let Some(qid) = query_id {
            req = req.header("X-ClickHouse-Query-Id", qid);
        }
        if !self.username.is_empty() {
            req = req.header("X-ClickHouse-User", &self.username);
        }
        if !self.password.is_empty() {
            req = req.header("X-ClickHouse-Key", &self.password);
        }
        req
    }

    fn spawn_kill_query(&self, query_id: String) {
        let kill_sql = format!(
            "KILL QUERY WHERE query_id = '{}'",
            escape_clickhouse_string(&query_id)
        );
        let req = self.build_request(None, None, kill_sql, 3);
        tokio::spawn(async move {
            let _ = req.send().await;
        });
    }

    async fn post_sql_bytes_with_limit(
        &self,
        sql: &str,
        max_result_rows: Option<usize>,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<Vec<u8>> {
        let query_id = format!("zql_{}", Uuid::new_v4().simple());
        let req = self.build_request(
            Some(&query_id),
            max_result_rows,
            sql.to_string(),
            timeout_secs,
        );
        let mut resp = tokio::select! {
            res = req.send() => res.map_err(|e| {
                if e.is_timeout() {
                    self.spawn_kill_query(query_id.clone());
                    ZqlError::new(
                        408,
                        ErrorCode::SqlTimeout,
                        format_clickhouse_sql_timeout(timeout_secs),
                    )
                } else {
                    ZqlError::new(
                        502,
                        ErrorCode::ConnectionTestFailed,
                        format_clickhouse_http_failed(e),
                    )
                }
            })?,
            _ = cancel.cancelled() => {
                self.spawn_kill_query(query_id);
                return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
            }
        };
        let status = resp.status();
        // Stream response chunks with a strict byte ceiling so unbounded queries cannot OOM (P2-6)
        let mut buf: Vec<u8> = Vec::new();
        loop {
            let chunk_res = tokio::select! {
                res = resp.chunk() => res.map_err(|e| {
                    if e.is_timeout() {
                        self.spawn_kill_query(query_id.clone());
                        ZqlError::new(
                            408,
                            ErrorCode::SqlTimeout,
                            format_clickhouse_read_timeout(timeout_secs),
                        )
                    } else {
                        ZqlError::new(
                            502,
                            ErrorCode::ConnectionTestFailed,
                            format_clickhouse_read_failed(e),
                        )
                    }
                })?,
                _ = cancel.cancelled() => {
                    self.spawn_kill_query(query_id);
                    return Err(ZqlError::new(409, ErrorCode::SqlCancelled, DriverMsg::SqlCancelled.text()));
                }
            };
            let Some(chunk) = chunk_res else {
                break;
            };
            if buf.len().saturating_add(chunk.len()) > MAX_CLICKHOUSE_RESPONSE_BYTES {
                self.spawn_kill_query(query_id);
                return Err(ZqlError::bad_request(format_clickhouse_response_too_large(
                    MAX_CLICKHOUSE_RESPONSE_MIB,
                )));
            }
            buf.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            let text = String::from_utf8_lossy(&buf);
            return Err(ZqlError::bad_request(format_clickhouse_http_status(
                status, &text,
            )));
        }
        Ok(buf)
    }

    async fn post_sql(
        &self,
        sql: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<String> {
        let bytes = self
            .post_sql_bytes_with_limit(sql, None, timeout_secs, cancel)
            .await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Safely bind positional `?` placeholders for ClickHouse HTTP queries outside literals/comments.
pub fn inline_clickhouse_params(sql: &str, params: &[CellValue]) -> ZqlResult<String> {
    let typed: Vec<DbParam> = params.iter().cloned().map(DbParam::Cell).collect();
    inline_clickhouse_params_typed(sql, &typed)
}

fn inline_clickhouse_params_typed(sql: &str, params: &[DbParam]) -> ZqlResult<String> {
    if params.is_empty() || !sql.contains('?') {
        return Ok(sql.to_string());
    }
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(sql.len() + params.len() * 8);
    let mut i = 0;
    let mut p_idx = 0usize;

    while i < len {
        let ch = bytes[i];
        // Single-quoted string literal (supports \' and '')
        if ch == b'\'' {
            out.push('\'');
            i += 1;
            while let Some(c) = sql[i..].chars().next() {
                out.push(c);
                i += c.len_utf8();
                if c == '\\' {
                    if let Some(next) = sql[i..].chars().next() {
                        out.push(next);
                        i += next.len_utf8();
                    }
                } else if c == '\'' {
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
        // Double-quoted or backtick-quoted identifier
        if ch == b'"' || ch == b'`' {
            let quote = ch;
            out.push(quote as char);
            i += 1;
            while let Some(c) = sql[i..].chars().next() {
                out.push(c);
                i += c.len_utf8();
                if c as u32 == quote as u32 {
                    if i < len && bytes[i] == quote {
                        out.push(quote as char);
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
        // Nested block comment /* ... */ (ClickHouse supports nested block comments)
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
            let Some(val) = params.get(p_idx) else {
                return Err(ZqlError::bad_request(format_clickhouse_missing_param(
                    p_idx + 1,
                    params.len(),
                )));
            };
            p_idx += 1;
            out.push_str(&format_clickhouse_param_literal(val));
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
    Ok(out)
}

fn escape_clickhouse_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn format_clickhouse_param_literal(val: &DbParam) -> String {
    match val {
        DbParam::Cell(c) => format_clickhouse_literal(c),
        DbParam::Bytes(b) => format!("unhex('{}')", zql_core::sql_export::encode_hex_upper(b)),
    }
}

fn format_clickhouse_literal(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => if *b { "true" } else { "false" }.into(),
        CellValue::Int(n) => {
            if *n < 0 {
                format!("({n})")
            } else {
                n.to_string()
            }
        }
        CellValue::Float(f) => {
            if f.is_finite() {
                if *f < 0.0 || f.is_sign_negative() {
                    format!("({f})")
                } else {
                    f.to_string()
                }
            } else {
                "NULL".into()
            }
        }
        CellValue::String(s) => format!("'{}'", escape_clickhouse_string(s)),
    }
}

/// Detect whether `sql` already specifies a top-level `FORMAT <name>` clause,
/// ignoring occurrences inside string literals, quoted identifiers, comments, or parentheses.
pub(crate) fn has_top_level_format_clause(sql: &str) -> bool {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut paren_depth = 0usize;

    while i < len {
        let ch = bytes[i];
        // Single-quoted string literal ('...')
        if ch == b'\'' {
            i += 1;
            while let Some(c) = sql[i..].chars().next() {
                i += c.len_utf8();
                if c == '\\' {
                    if let Some(next) = sql[i..].chars().next() {
                        i += next.len_utf8();
                    }
                } else if c == '\'' {
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        // Double-quoted or backtick identifier
        if ch == b'"' || ch == b'`' {
            let q = ch;
            i += 1;
            while let Some(c) = sql[i..].chars().next() {
                i += c.len_utf8();
                if c as u32 == q as u32 {
                    if i < len && bytes[i] == q {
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
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Nested block comment /* ... */
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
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
                    i += sql[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        if ch == b'(' {
            paren_depth += 1;
            i += 1;
            continue;
        }
        if ch == b')' {
            paren_depth = paren_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if paren_depth == 0 && (ch.is_ascii_alphabetic() || ch == b'_') {
            let start = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &sql[start..i];
            if word.eq_ignore_ascii_case("FORMAT") {
                let mut j = i;
                while j < len && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j > i && j < len && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                    return true;
                }
            }
            continue;
        }
        i += sql[i..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Strip trailing top-level semicolons and ensure trailing `--` line comments end with a newline
/// before appending `FORMAT JSONCompact` (mirrors Wave 1 `prepare_appendable_sql`, P2-6).
pub(crate) fn prepare_clickhouse_appendable_sql(sql: &str) -> String {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut trailing_semis: Vec<usize> = Vec::new();
    let mut ends_with_line_comment = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                ends_with_line_comment = false;
            }
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if i == len {
                ends_with_line_comment = true;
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
                    i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            ends_with_line_comment = false;
            continue;
        }

        ends_with_line_comment = false;
        if b == b';' && paren_depth == 0 {
            trailing_semis.push(i);
            i += 1;
            continue;
        }
        trailing_semis.clear();

        if b == b'\'' {
            i += 1;
            while let Some(c) = trimmed[i..].chars().next() {
                i += c.len_utf8();
                if c == '\\' {
                    if let Some(next) = trimmed[i..].chars().next() {
                        i += next.len_utf8();
                    }
                } else if c == '\'' {
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        if b == b'"' || b == b'`' {
            let q = b;
            i += 1;
            while let Some(c) = trimmed[i..].chars().next() {
                i += c.len_utf8();
                if c as u32 == q as u32 {
                    if i < len && bytes[i] == q {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            continue;
        }
        if b == b'(' {
            paren_depth += 1;
            i += 1;
            continue;
        }
        if b == b')' {
            paren_depth = paren_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        i += trimmed[i..].chars().next().map_or(1, char::len_utf8);
    }

    if !trailing_semis.is_empty() {
        let mut buf = String::with_capacity(trimmed.len());
        let mut cursor = 0usize;
        for pos in trailing_semis {
            buf.push_str(&trimmed[cursor..pos]);
            cursor = pos + 1;
        }
        buf.push_str(&trimmed[cursor..]);
        return prepare_clickhouse_appendable_sql(buf.trim_end());
    }

    let mut out = trimmed.to_string();
    if ends_with_line_comment && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub(crate) fn wrap_clickhouse_json_compact(sql: &str) -> String {
    let clean = prepare_clickhouse_appendable_sql(sql);
    if has_top_level_format_clause(&clean) {
        clean
    } else if clean.ends_with('\n') {
        format!("{clean}FORMAT JSONCompact")
    } else {
        format!("{clean}\nFORMAT JSONCompact")
    }
}

fn build_clickhouse_columns(meta: Vec<ChMeta>) -> Vec<ResultColumn> {
    let mut columns = Vec::with_capacity(meta.len());
    let mut seen: HashMap<String, usize> = HashMap::new();
    for m in meta {
        let label = m.name;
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
            type_name: Some(m.col_type),
            nullable: true,
            source_table: None,
            source_column: None,
            editable: false,
            remarks: None,
        });
    }
    columns
}

pub(crate) fn build_clickhouse_list_objects_sql(database: &str) -> String {
    let db = escape_clickhouse_string(database);
    format!(
        "SELECT database, name, IF(engine='View','VIEW',IF(engine='MaterializedView','MATERIALIZED_VIEW','TABLE')) \
         FROM system.tables WHERE database = '{db}' ORDER BY name"
    )
}

pub(crate) fn build_clickhouse_list_object_remarks_sql(database: &str) -> String {
    let db = escape_clickhouse_string(database);
    format!("SELECT name, comment FROM system.tables WHERE database = '{db}' AND comment <> ''")
}

#[async_trait]
impl DbSession for ClickHouseSession {
    async fn ping(&self) -> ZqlResult<()> {
        self.post_sql("SELECT 1", 10, CancellationToken::new())
            .await?;
        Ok(())
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let ver = self
            .post_sql("SELECT version()", 10, CancellationToken::new())
            .await?;
        Ok(DatabaseServerInfo {
            db_type: DbType::ClickHouse,
            product_name: "ClickHouse".into(),
            product_version: ver.trim().to_string(),
            driver_name: "reqwest HTTP (JSONCompact)".into(),
            current_namespace: Some(self.current_db()),
            current_user: if self.username.is_empty() {
                None
            } else {
                Some(self.username.clone())
            },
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
        let bound = inline_clickhouse_params_typed(sql, params)?;
        let wrapped = wrap_clickhouse_json_compact(&bound);
        let server_row_cap = (max_rows > 0).then(|| max_rows.saturating_add(1));
        let body = self
            .post_sql_bytes_with_limit(&wrapped, server_row_cap, timeout_secs, cancel)
            .await?;
        let parsed: ChJsonCompact = serde_json::from_slice(&body)
            .map_err(|e| ZqlError::bad_request(format_clickhouse_parse_json_failed(e)))?;
        let columns = build_clickhouse_columns(parsed.meta);
        let has_more = max_rows > 0 && parsed.data.len() > max_rows;
        let limit = if max_rows > 0 {
            parsed.data.len().min(max_rows)
        } else {
            parsed.data.len()
        };
        let mut rows = zql_core::CellRows::with_capacity(limit, columns.len());
        for r in parsed.data.into_iter().take(limit) {
            rows.push_row(r.into_iter().map(|c| c.0));
        }
        Ok(RawQueryResult {
            columns,
            rows,
            affected_rows: 0,
            has_more,
            warnings: vec![],
            extra_result_sets: vec![],
            binary_cells: None,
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
        let bound = inline_clickhouse_params_typed(sql, params)?;
        self.post_sql(&bound, timeout_secs, cancel).await?;
        Ok(0)
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        Err(ZqlError::bad_request(
            DriverMsg::ClickHouseManualTxUnsupported.text(),
        ))
    }
    async fn commit_transaction(&self) -> ZqlResult<()> {
        Ok(())
    }
    async fn rollback_transaction(&self) -> ZqlResult<()> {
        Ok(())
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>> {
        Ok(Some(self.current_db()))
    }
    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()> {
        if let Ok(mut g) = self.database.lock() {
            *g = namespace.to_string();
        }
        Ok(())
    }

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
        let res = self
            .execute_query(
                "SELECT name FROM system.databases ORDER BY name",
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
        let sql = build_clickhouse_list_objects_sql(namespace.unwrap_or(&self.current_db()));
        let res = self
            .execute_query(&sql, &[], 0, 60, CancellationToken::new())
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
        let sql = build_clickhouse_list_object_remarks_sql(namespace.unwrap_or(&self.current_db()));
        let res = self
            .execute_query(&sql, &[], 0, 60, CancellationToken::new())
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                let name = r.first()?.as_display_string();
                let comment = r.get(1)?.as_display_string();
                (!comment.is_empty()).then_some((name, comment))
            })
            .collect())
    }

    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>> {
        let db = escape_clickhouse_string(namespace.unwrap_or(&self.current_db()));
        let tbl = escape_clickhouse_string(table);
        let sql = format!(
            "SELECT name, type, default_expression, is_in_primary_key, comment \
             FROM system.columns WHERE database = '{db}' AND table = '{tbl}' ORDER BY position"
        );
        let res = self
            .execute_query(&sql, &[], 1000, 30, CancellationToken::new())
            .await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                let ty = r.get(1)?.as_display_string();
                let nullable = ty.starts_with("Nullable(");
                Some(ColumnInfo {
                    name: r.first()?.as_display_string(),
                    type_name: ty,
                    column_size: None,
                    decimal_digits: None,
                    nullable,
                    default_value: r
                        .get(2)
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.is_empty()),
                    primary_key: matches!(r.get(3), Some(CellValue::Int(1))),
                    auto_increment: false,
                    remarks: r
                        .get(4)
                        .map(|v| v.as_display_string())
                        .filter(|s| !s.is_empty()),
                    extra: None,
                    generated_expression: None,
                })
            })
            .collect())
    }

    async fn inspect_indexes(&self, _ns: Option<&str>, _table: &str) -> ZqlResult<Vec<IndexInfo>> {
        Ok(vec![])
    }
    async fn inspect_foreign_keys(
        &self,
        _ns: Option<&str>,
        _table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>> {
        Ok(vec![])
    }

    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>> {
        let db = namespace.unwrap_or(&self.current_db()).replace('`', "``");
        let tbl = object_name.replace('`', "``");
        let body = self
            .post_sql(
                &format!("SHOW CREATE TABLE `{db}`.`{tbl}` FORMAT TabSeparatedRaw"),
                15,
                CancellationToken::new(),
            )
            .await?;
        Ok(Some(body.trim().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inlines_clickhouse_params_safely_and_skips_literals() {
        let sql = "SELECT '?', `col?` FROM events WHERE id = ? AND note = ? AND active = ? AND deleted_at IS ?";
        let out = inline_clickhouse_params(
            sql,
            &[
                CellValue::Int(7),
                CellValue::String("O'Reilly\\lab".into()),
                CellValue::Bool(true),
                CellValue::Null,
            ],
        )
        .unwrap();
        assert_eq!(
            out,
            "SELECT '?', `col?` FROM events WHERE id = 7 AND note = 'O\\'Reilly\\\\lab' AND active = true AND deleted_at IS NULL"
        );
        // Negative numbers must be parenthesized so `-?` never forms a `--` line comment
        let neg_out = inline_clickhouse_params(
            "SELECT -? AS a, -? AS b WHERE tenant_id = 42",
            &[CellValue::Int(-1), CellValue::Float(-2.5)],
        )
        .unwrap();
        assert_eq!(
            neg_out,
            "SELECT -(-1) AS a, -(-2.5) AS b WHERE tenant_id = 42"
        );
    }

    #[test]
    fn clickhouse_base_url_wraps_ipv6_hosts_in_brackets() {
        let ep_v6 =
            parse_endpoint(DbType::ClickHouse, "jdbc:clickhouse://[::1]:8123/default").unwrap();
        assert_eq!(format_clickhouse_base_url(&ep_v6), "http://[::1]:8123");

        let ep_v6_tls = parse_endpoint(
            DbType::ClickHouse,
            "jdbc:clickhouse:https://[2001:db8::1]/analytics",
        )
        .unwrap();
        assert_eq!(
            format_clickhouse_base_url(&ep_v6_tls),
            "https://[2001:db8::1]:8443"
        );

        let ep_v4 = parse_endpoint(
            DbType::ClickHouse,
            "jdbc:clickhouse://127.0.0.1:8123/default",
        )
        .unwrap();
        assert_eq!(format_clickhouse_base_url(&ep_v4), "http://127.0.0.1:8123");
    }

    #[test]
    fn clickhouse_format_detection_ignores_literals_and_comments_and_escapes_backslashes() {
        assert!(!has_top_level_format_clause("SELECT 'FORMAT JSON' AS msg"));
        assert!(!has_top_level_format_clause("SELECT 1 -- FORMAT CSV"));
        assert!(!has_top_level_format_clause("SELECT /* FORMAT TSV */ 1"));
        assert!(!has_top_level_format_clause("SELECT format('{}', 1)"));
        assert!(has_top_level_format_clause("SELECT 1 FORMAT JSONCompact"));
        assert!(has_top_level_format_clause(
            "SELECT 'FORMAT X' FROM t FORMAT TabSeparated"
        ));
        assert_eq!(
            escape_clickhouse_string("a\\' OR 1=1 -- "),
            "a\\\\\\' OR 1=1 -- "
        );
    }

    #[tokio::test]
    async fn clickhouse_assigns_query_id_and_sends_kill_query_on_cancel() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let captured = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
        let captured_bg = captured.clone();
        let slow_seen = std::sync::Arc::new(tokio::sync::Notify::new());
        let slow_seen_bg = slow_seen.clone();
        let kill_seen = std::sync::Arc::new(tokio::sync::Notify::new());
        let kill_seen_bg = kill_seen.clone();

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let cap = captured_bg.clone();
                let slow_notify = slow_seen_bg.clone();
                let kill_notify = kill_seen_bg.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::with_capacity(1024);
                    let mut tmp = [0u8; 1024];
                    let mut expected_total: Option<usize> = None;
                    while let Ok(n) = socket.read(&mut tmp).await {
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if expected_total.is_none()
                            && let Some(hdr_end) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            let body_start = hdr_end + 4;
                            let hdr = String::from_utf8_lossy(&raw[..hdr_end]);
                            let content_len = hdr
                                .lines()
                                .find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("content-length")
                                        .then(|| v.trim().parse::<usize>().ok())
                                        .flatten()
                                })
                                .unwrap_or(0);
                            expected_total = Some(body_start + content_len);
                        }
                        if let Some(total) = expected_total
                            && raw.len() >= total
                        {
                            break;
                        }
                    }
                    let req = String::from_utf8_lossy(&raw).to_string();
                    cap.lock().await.push(req.clone());
                    if req.contains("SELECT sleep(10)") {
                        slow_notify.notify_one();
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                            .await;
                    } else {
                        if req.contains("KILL QUERY WHERE query_id = 'zql_") {
                            kill_notify.notify_one();
                        }
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n1\n")
                            .await;
                    }
                });
            }
        });

        let params = ConnectParams {
            db_type: DbType::ClickHouse,
            jdbc_url: format!("jdbc:clickhouse://127.0.0.1:{port}/default"),
            username: "default".into(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 5,
            driver_mode: zql_core::DriverMode::Native,
            drivers_dir: None,
            readonly: false,
        };
        let sess = ClickHouseSession::connect(&params).await.unwrap();

        let cancel = CancellationToken::new();
        let cancel_bg = cancel.clone();
        tokio::spawn(async move {
            slow_seen.notified().await;
            cancel_bg.cancel();
        });
        let err = sess
            .execute_query("SELECT sleep(10)", &[], 10, 10, cancel)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SqlCancelled);

        // Wait deterministically for the background KILL QUERY request to arrive
        tokio::time::timeout(std::time::Duration::from_secs(2), kill_seen.notified())
            .await
            .expect("KILL QUERY should arrive promptly after cancel");
        server.abort();

        let reqs = captured.lock().await;
        let slow_req = reqs
            .iter()
            .find(|r| r.contains("SELECT sleep(10)"))
            .unwrap();
        assert!(
            slow_req.contains("query_id=zql_"),
            "missing query_id param: {slow_req}"
        );
        assert!(
            slow_req
                .to_ascii_lowercase()
                .contains("x-clickhouse-query-id: zql_"),
            "missing query_id header: {slow_req}"
        );
        let kill_req = reqs
            .iter()
            .find(|r| r.contains("KILL QUERY WHERE query_id = 'zql_"))
            .expect("expected KILL QUERY request on cancel");
        assert!(kill_req.contains("KILL QUERY WHERE query_id = 'zql_"));
    }

    #[test]
    fn clickhouse_list_objects_fast_path_has_no_limit_and_omits_comment() {
        let sql = build_clickhouse_list_objects_sql("analytics");
        assert!(sql.contains("FROM system.tables WHERE database = 'analytics'"));
        assert!(!sql.to_ascii_uppercase().contains("LIMIT "));
        assert!(!sql.contains("comment"));
        assert!(build_clickhouse_list_object_remarks_sql("analytics").contains("comment"));
    }

    #[test]
    fn clickhouse_wraps_format_safely_with_trailing_line_comments_and_deduplicates_columns() {
        let wrapped = wrap_clickhouse_json_compact("SELECT 1 -- trailing comment");
        assert_eq!(wrapped, "SELECT 1 -- trailing comment\nFORMAT JSONCompact");

        let wrapped_semi = wrap_clickhouse_json_compact("SELECT 1; -- trailing");
        assert_eq!(wrapped_semi, "SELECT 1 -- trailing\nFORMAT JSONCompact");

        let already = wrap_clickhouse_json_compact("SELECT 1 FORMAT TabSeparated;");
        assert_eq!(already, "SELECT 1 FORMAT TabSeparated");

        let cols = build_clickhouse_columns(vec![
            ChMeta {
                name: "id".into(),
                col_type: "UInt64".into(),
            },
            ChMeta {
                name: "id".into(),
                col_type: "UInt64".into(),
            },
            ChMeta {
                name: "name".into(),
                col_type: "String".into(),
            },
            ChMeta {
                name: "id".into(),
                col_type: "String".into(),
            },
        ]);
        let keys: Vec<&str> = cols.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, vec!["id", "id_2", "name", "id_3"]);
    }
}
