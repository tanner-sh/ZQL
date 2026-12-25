use crate::i18n::drivers::{
    DriverMsg, format_clickhouse_http_failed, format_clickhouse_http_status,
    format_clickhouse_missing_param, format_clickhouse_parse_json_failed,
    format_clickhouse_parse_url_failed, format_clickhouse_read_failed,
    format_clickhouse_read_timeout, format_clickhouse_sql_timeout, format_init_http_client_failed,
};
use super::{
    parse_endpoint, ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ZqlError, ZqlResult,
    ResultColumn,
};
use serde::Deserialize;
use std::sync::{Mutex, OnceLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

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
                let v = serde_json::Value::deserialize(serde::de::value::SeqAccessDeserializer::new(seq))?;
                Ok(ChCell(CellValue::from(v.to_string())))
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let v = serde_json::Value::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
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

impl ClickHouseSession {
    pub async fn connect(params: &ConnectParams) -> ZqlResult<Self> {
        let ep = parse_endpoint(params.db_type, &params.jdbc_url).ok_or_else(|| {
            ZqlError::bad_request(format_clickhouse_parse_url_failed(&params.jdbc_url))
        })?;
        let proto = if ep.scheme == "https" || ep.port == 8443 { "https" } else { "http" };
        let base_url = format!("{proto}://{}:{}", ep.host, ep.port);
        let http = cached_clickhouse_http_client(false)?;

        let db = if ep.database.is_empty() { "default".into() } else { ep.database };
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
        self.database.lock().map(|g| g.clone()).unwrap_or_else(|_| "default".into())
    }

    fn build_request(&self, query_id: Option<&str>, sql: String, timeout_secs: u64) -> reqwest::RequestBuilder {
        let db = self.current_db();
        let url = match query_id {
            Some(qid) => format!("{}/?query_id={qid}", self.base_url.trim_end_matches('/')),
            None => self.base_url.clone(),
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
        let kill_sql = format!("KILL QUERY WHERE query_id = '{}'", escape_clickhouse_string(&query_id));
        let req = self.build_request(None, kill_sql, 3);
        tokio::spawn(async move {
            let _ = req.send().await;
        });
    }

    async fn post_sql_bytes(
        &self,
        sql: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<Vec<u8>> {
        let query_id = format!("zql_{}", Uuid::new_v4().simple());
        let req = self.build_request(Some(&query_id), sql.to_string(), timeout_secs);
        let resp = tokio::select! {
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
        let body = tokio::select! {
            res = resp.bytes() => res.map_err(|e| {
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
        if !status.is_success() {
            let text = String::from_utf8_lossy(&body);
            return Err(ZqlError::bad_request(format_clickhouse_http_status(status, &text)));
        }
        Ok(body.to_vec())
    }

    async fn post_sql(&self, sql: &str, timeout_secs: u64, cancel: CancellationToken) -> ZqlResult<String> {
        let bytes = self.post_sql_bytes(sql, timeout_secs, cancel).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Safely bind positional `?` placeholders for ClickHouse HTTP queries outside literals/comments.
pub fn inline_clickhouse_params(sql: &str, params: &[CellValue]) -> ZqlResult<String> {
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
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                out.push(c);
                i += c.len_utf8();
                if c == '\\' && i < len {
                    let next = sql[i..].chars().next().unwrap();
                    out.push(next);
                    i += next.len_utf8();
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
            while i < len {
                let c = sql[i..].chars().next().unwrap();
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
            let Some(val) = params.get(p_idx) else {
                return Err(ZqlError::bad_request(format_clickhouse_missing_param(
                    p_idx + 1,
                    params.len(),
                )));
            };
            p_idx += 1;
            out.push_str(&format_clickhouse_literal(val));
            i += 1;
            continue;
        }
        let c = sql[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    Ok(out)
}

fn escape_clickhouse_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

fn format_clickhouse_literal(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".into(),
        CellValue::Bool(b) => if *b { "true" } else { "false" }.into(),
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(f) => {
            if f.is_finite() {
                f.to_string()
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
            while i < len {
                let c = sql[i..].chars().next().unwrap();
                i += c.len_utf8();
                if c == '\\' && i < len {
                    let next = sql[i..].chars().next().unwrap();
                    i += next.len_utf8();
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
            while i < len {
                let c = sql[i..].chars().next().unwrap();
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
        // Block comment /* ... */
        if ch == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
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
        if paren_depth == 0
            && (ch.is_ascii_alphabetic() || ch == b'_')
        {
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
        let c = sql[i..].chars().next().unwrap();
        i += c.len_utf8();
    }
    false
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
    format!(
        "SELECT name, comment FROM system.tables WHERE database = '{db}' AND comment <> ''"
    )
}

#[async_trait]
impl DbSession for ClickHouseSession {
    async fn ping(&self) -> ZqlResult<()> {
        self.post_sql("SELECT 1", 10, CancellationToken::new()).await?;
        Ok(())
    }

    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
        let ver = self.post_sql("SELECT version()", 10, CancellationToken::new()).await?;
        Ok(DatabaseServerInfo {
            db_type: DbType::ClickHouse,
            product_name: "ClickHouse".into(),
            product_version: ver.trim().to_string(),
            driver_name: "reqwest HTTP (JSONCompact)".into(),
            current_namespace: Some(self.current_db()),
            current_user: if self.username.is_empty() { None } else { Some(self.username.clone()) },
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
        let bound = inline_clickhouse_params(sql, params)?;
        let trimmed = bound.trim().trim_end_matches(';');
        let wrapped = if has_top_level_format_clause(trimmed) {
            trimmed.to_string()
        } else {
            format!("{trimmed} FORMAT JSONCompact")
        };
        let body = self.post_sql_bytes(&wrapped, timeout_secs, cancel).await?;
        let parsed: ChJsonCompact = serde_json::from_slice(&body)
            .map_err(|e| ZqlError::bad_request(format_clickhouse_parse_json_failed(e)))?;
        let columns: Vec<ResultColumn> = parsed
            .meta
            .into_iter()
            .map(|m| ResultColumn {
                key: m.name.clone(),
                label: m.name,
                type_name: Some(m.col_type),
                nullable: true,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            })
            .collect();
        let has_more = max_rows > 0 && parsed.data.len() > max_rows;
        let limit = if max_rows > 0 { parsed.data.len().min(max_rows) } else { parsed.data.len() };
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
        })
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let bound = inline_clickhouse_params(sql, params)?;
        self.post_sql(&bound, timeout_secs, cancel).await?;
        Ok(0)
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        Err(ZqlError::bad_request(
            DriverMsg::ClickHouseManualTxUnsupported.text(),
        ))
    }
    async fn commit_transaction(&self) -> ZqlResult<()> { Ok(()) }
    async fn rollback_transaction(&self) -> ZqlResult<()> { Ok(()) }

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
        let res = self.execute_query("SELECT name FROM system.databases ORDER BY name", &[], 500, 15, CancellationToken::new()).await?;
        Ok(res.rows.into_iter().filter_map(|r| r.into_iter().next().map(|v| v.as_display_string())).collect())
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

    async fn inspect_columns(&self, namespace: Option<&str>, table: &str) -> ZqlResult<Vec<ColumnInfo>> {
        let db = escape_clickhouse_string(namespace.unwrap_or(&self.current_db()));
        let tbl = escape_clickhouse_string(table);
        let sql = format!(
            "SELECT name, type, default_expression, is_in_primary_key, comment \
             FROM system.columns WHERE database = '{db}' AND table = '{tbl}' ORDER BY position"
        );
        let res = self.execute_query(&sql, &[], 1000, 30, CancellationToken::new()).await?;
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
                    default_value: r.get(2).map(|v| v.as_display_string()).filter(|s| !s.is_empty()),
                    primary_key: matches!(r.get(3), Some(CellValue::Int(1))),
                    auto_increment: false,
                    remarks: r.get(4).map(|v| v.as_display_string()).filter(|s| !s.is_empty()),
                    extra: None,
                })
            })
            .collect())
    }

    async fn inspect_indexes(&self, _ns: Option<&str>, _table: &str) -> ZqlResult<Vec<IndexInfo>> { Ok(vec![]) }
    async fn inspect_foreign_keys(&self, _ns: Option<&str>, _table: &str) -> ZqlResult<Vec<ForeignKeyInfo>> { Ok(vec![]) }

    async fn inspect_ddl(&self, namespace: Option<&str>, object_name: &str) -> ZqlResult<Option<String>> {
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
    }

    #[test]
    fn clickhouse_format_detection_ignores_literals_and_comments_and_escapes_backslashes() {
        assert!(!has_top_level_format_clause("SELECT 'FORMAT JSON' AS msg"));
        assert!(!has_top_level_format_clause("SELECT 1 -- FORMAT CSV"));
        assert!(!has_top_level_format_clause("SELECT /* FORMAT TSV */ 1"));
        assert!(!has_top_level_format_clause("SELECT format('{}', 1)"));
        assert!(has_top_level_format_clause("SELECT 1 FORMAT JSONCompact"));
        assert!(has_top_level_format_clause("SELECT 'FORMAT X' FROM t FORMAT TabSeparated"));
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

        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let cap = captured_bg.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    cap.lock().await.push(req.clone());
                    if req.contains("SELECT sleep(10)") {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                            .await;
                    } else {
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
        };
        let sess = ClickHouseSession::connect(&params).await.unwrap();

        let cancel = CancellationToken::new();
        let cancel_bg = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            cancel_bg.cancel();
        });
        let err = sess
            .execute_query("SELECT sleep(10)", &[], 10, 10, cancel)
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::SqlCancelled);

        // Give the background KILL QUERY request a brief window to arrive
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        server.abort();

        let reqs = captured.lock().await;
        let slow_req = reqs.iter().find(|r| r.contains("SELECT sleep(10)")).unwrap();
        assert!(slow_req.contains("query_id=zql_"), "missing query_id param: {slow_req}");
        assert!(
            slow_req.to_ascii_lowercase().contains("x-clickhouse-query-id: zql_"),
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
}
