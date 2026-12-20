use super::{
    parse_endpoint, ConnectParams, DatabaseServerInfo, DbSession, RawObjectSummary, RawQueryResult,
};
use async_trait::async_trait;
use zql_core::{
    CellValue, ColumnInfo, DbType, ErrorCode, ForeignKeyInfo, IndexInfo, ZqlError, ZqlResult,
    ResultColumn,
};
use serde::Deserialize;
use std::sync::Mutex;
use tokio_util::sync::CancellationToken;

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
    data: Vec<Vec<serde_json::Value>>,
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
            ZqlError::bad_request(format!("无法解析 ClickHouse 地址：{}", params.jdbc_url))
        })?;
        let proto = if ep.scheme == "https" || ep.port == 8443 { "https" } else { "http" };
        let base_url = format!("{proto}://{}:{}", ep.host, ep.port);
        let http = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(params.connect_timeout_secs.max(1)))
            .build()
            .map_err(|e| ZqlError::internal(format!("初始化 HTTP 客户端失败：{e}")))?;

        let db = if ep.database.is_empty() { "default".into() } else { ep.database };
        let session = Self {
            http,
            base_url,
            username: params.username.clone(),
            password: params.password.clone(),
            database: Mutex::new(db),
        };
        session.ping().await?;
        Ok(session)
    }

    fn current_db(&self) -> String {
        self.database.lock().map(|g| g.clone()).unwrap_or_else(|_| "default".into())
    }

    async fn post_sql(&self, sql: &str, timeout_secs: u64, cancel: CancellationToken) -> ZqlResult<String> {
        let db = self.current_db();
        let mut req = self
            .http
            .post(&self.base_url)
            .header("X-ClickHouse-Database", db.as_str())
            .timeout(std::time::Duration::from_secs(timeout_secs.max(1)))
            .body(sql.to_string());
        if !self.username.is_empty() {
            req = req.header("X-ClickHouse-User", &self.username);
        }
        if !self.password.is_empty() {
            req = req.header("X-ClickHouse-Key", &self.password);
        }
        let resp = tokio::select! {
            res = req.send() => res.map_err(|e| {
                if e.is_timeout() {
                    ZqlError::new(
                        408,
                        ErrorCode::SqlTimeout,
                        format!("ClickHouse SQL 执行超时（超过 {timeout_secs} 秒）。"),
                    )
                } else {
                    ZqlError::new(502, ErrorCode::ConnectionTestFailed, format!("ClickHouse HTTP 请求失败：{e}"))
                }
            })?,
            _ = cancel.cancelled() => return Err(ZqlError::new(409, ErrorCode::SqlCancelled, "SQL 执行已被取消。")),
        };
        let status = resp.status();
        let body = resp.text().await.map_err(|e| {
            if e.is_timeout() {
                ZqlError::new(
                    408,
                    ErrorCode::SqlTimeout,
                    format!("ClickHouse 响应读取超时（超过 {timeout_secs} 秒）。"),
                )
            } else {
                ZqlError::new(502, ErrorCode::ConnectionTestFailed, format!("读取 ClickHouse 响应失败：{e}"))
            }
        })?;
        if !status.is_success() {
            return Err(ZqlError::bad_request(format!("ClickHouse 返回 HTTP {status}：{body}")));
        }
        Ok(body)
    }
}

fn json_to_cell(v: serde_json::Value) -> CellValue {
    match v {
        serde_json::Value::Null => CellValue::Null,
        serde_json::Value::Bool(b) => CellValue::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                CellValue::Int(i)
            } else if let Some(f) = n.as_f64() {
                CellValue::Float(f)
            } else {
                CellValue::String(n.to_string())
            }
        }
        serde_json::Value::String(s) => CellValue::String(s),
        other => CellValue::String(other.to_string()),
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
                return Err(ZqlError::bad_request(format!(
                    "ClickHouse 参数数量不足：需要第 {} 个参数，仅提供 {} 个。",
                    p_idx + 1,
                    params.len()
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
        let body = self.post_sql(&wrapped, timeout_secs, cancel).await?;
        let parsed: ChJsonCompact = serde_json::from_str(&body)
            .map_err(|e| ZqlError::bad_request(format!("解析 ClickHouse JSONCompact 响应失败：{e}")))?;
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
            })
            .collect();
        let has_more = max_rows > 0 && parsed.data.len() > max_rows;
        let limit = if max_rows > 0 { parsed.data.len().min(max_rows) } else { parsed.data.len() };
        let rows: Vec<Vec<CellValue>> = parsed
            .data
            .into_iter()
            .take(limit)
            .map(|r| r.into_iter().map(json_to_cell).collect())
            .collect();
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
        let bound = inline_clickhouse_params(sql, params)?;
        self.post_sql(&bound, timeout_secs, cancel).await?;
        Ok(0)
    }

    async fn begin_transaction(&self) -> ZqlResult<()> {
        Err(ZqlError::bad_request("ClickHouse HTTP 协议暂不支持跨语句手动事务。"))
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
        let db = escape_clickhouse_string(namespace.unwrap_or(&self.current_db()));
        let sql = format!(
            "SELECT database, name, IF(engine='View','VIEW',IF(engine='MaterializedView','MATERIALIZED_VIEW','TABLE')), comment \
             FROM system.tables WHERE database = '{db}' ORDER BY name"
        );
        let res = self.execute_query(&sql, &[], 5000, 30, CancellationToken::new()).await?;
        Ok(res
            .rows
            .into_iter()
            .filter_map(|r| {
                Some(RawObjectSummary {
                    schema_name: Some(r.first()?.as_display_string()),
                    name: r.get(1)?.as_display_string(),
                    object_type: r.get(2)?.as_display_string(),
                    remarks: r.get(3).map(|v| v.as_display_string()).filter(|s| !s.is_empty()),
                })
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
}
