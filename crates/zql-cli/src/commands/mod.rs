pub mod api;
pub mod auth;
pub mod conn;
pub mod export;
pub mod meta;
pub mod sql;
pub mod status;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{IsTerminal, Read};
use std::path::PathBuf;
use zql_core::i18n::Locale;

use crate::client::{ApiClient, RequestOptions};
use crate::errors::{CliError, CliResult};
use crate::i18n::{self, CliMsg};
use crate::types::{ConnectionDto, OutputFormat};

#[derive(Clone)]
pub struct CommandContext {
    pub client: ApiClient,
    pub format: OutputFormat,
    pub quiet: bool,
    pub profiles_path: PathBuf,
    pub env: HashMap<String, String>,
}

impl CommandContext {
    pub fn locale(&self) -> Locale {
        self.client.locale
    }
}

/// Resolve connection reference when both positional `<conn>` and `--connection` are supported.
pub fn resolve_conn_arg(positional: Option<&str>, flag: Option<&str>) -> CliResult<String> {
    match (positional, flag) {
        (Some(_), Some(_)) => Err(CliError::usage(
            "CONFLICTING_CONNECTION",
            CliMsg::ConflictingConnection.text(),
        )),
        (Some(c), None) | (None, Some(c)) => {
            let trimmed = c.trim();
            if trimmed.is_empty() {
                return Err(CliError::usage(
                    "MISSING_CONNECTION",
                    CliMsg::EmptyConnectionRef.text(),
                ));
            }
            Ok(trimmed.to_string())
        }
        (None, None) => Err(CliError::usage(
            "MISSING_CONNECTION",
            CliMsg::MissingConnectionArg.text(),
        )),
    }
}

/// Resolve `(conn, target)` for commands supporting both `<conn> <target>` and `--connection <conn> <target>`.
pub fn resolve_conn_and_target(
    first: &str,
    second: Option<&str>,
    flag: Option<&str>,
    target_label: &str,
) -> CliResult<(String, String)> {
    if let Some(conn) = flag {
        if second.is_some() {
            return Err(CliError::usage(
                "CONFLICTING_CONNECTION",
                i18n::format_conflicting_conn_with_target(target_label),
            ));
        }
        return Ok((conn.trim().to_string(), first.to_string()));
    }
    match second {
        Some(target) => Ok((first.trim().to_string(), target.to_string())),
        None => Err(CliError::usage(
            "MISSING_ARGUMENT",
            i18n::format_missing_conn_and_target(target_label),
        )),
    }
}

/// Look up a connection by numeric ID, exact name, or `name:<name>` prefix.
pub async fn resolve_connection(client: &ApiClient, conn_ref: &str) -> CliResult<ConnectionDto> {
    let locale = client.locale;
    let trimmed = conn_ref.trim();
    if trimmed.is_empty() {
        return Err(CliError::usage(
            "MISSING_CONNECTION",
            CliMsg::SpecifyConnectionRef.get(locale),
        ));
    }

    let explicit_name = trimmed.strip_prefix("name:");
    if explicit_name.is_none()
        && trimmed.chars().all(|c| c.is_ascii_digit())
        && let Ok(id) = trimmed.parse::<i64>()
    {
        return match client
            .request_json::<ConnectionDto>(
                &format!("/api/connections/{id}"),
                &RequestOptions::get(),
            )
            .await
        {
            Ok(conn) => Ok(conn),
            Err(err)
                if matches!(
                    err.code.as_str(),
                    "CONNECTION_NOT_FOUND" | "NOT_FOUND" | "HTTP_404"
                ) =>
            {
                Err(CliError::execution(
                    "CONNECTION_NOT_FOUND",
                    i18n::format_connection_not_found(trimmed, locale),
                ))
            }
            Err(err) => Err(err),
        };
    }

    let connections: Vec<ConnectionDto> = client
        .request_json("/api/connections", &RequestOptions::get())
        .await?;

    let target_name = explicit_name.unwrap_or(trimmed);
    let matches: Vec<ConnectionDto> = connections
        .into_iter()
        .filter(|c| c.name == target_name)
        .collect();

    match matches.len() {
        1 => Ok(matches.into_iter().next().unwrap()),
        0 => Err(CliError::execution(
            "CONNECTION_NOT_FOUND",
            i18n::format_connection_not_found(trimmed, locale),
        )),
        _ => {
            let list = matches
                .iter()
                .map(|c| format!("  #{} {} ({}, {})", c.id, c.name, c.db_type, c.environment))
                .collect::<Vec<_>>()
                .join("\n");
            Err(CliError::usage(
                "AMBIGUOUS_CONNECTION",
                i18n::format_ambiguous_connection(trimmed, &list, locale),
            ))
        }
    }
}

/// Read SQL text from `-c/--sql`, `-f/--file`, or piped stdin.
pub fn read_sql_input(
    sql: Option<&str>,
    file: Option<&str>,
    allow_stdin: bool,
) -> CliResult<String> {
    if sql.is_some() && file.is_some() {
        return Err(CliError::usage(
            "CONFLICTING_SQL_INPUT",
            CliMsg::ConflictingSqlInput.text(),
        ));
    }
    if let Some(inline) = sql {
        let trimmed = inline.trim();
        if trimmed.is_empty() {
            return Err(CliError::usage("EMPTY_SQL", CliMsg::EmptySql.text()));
        }
        return Ok(trimmed.to_string());
    }
    if let Some(path) = file {
        let content = fs::read_to_string(path).map_err(|err| {
            CliError::usage(
                "FILE_READ_FAILED",
                i18n::format_sql_file_read_failed(path, err),
            )
        })?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(CliError::usage(
                "EMPTY_SQL",
                i18n::format_sql_file_empty(path),
            ));
        }
        return Ok(trimmed.to_string());
    }
    if allow_stdin && !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|err| {
            CliError::usage(
                "STDIN_READ_FAILED",
                i18n::format_stdin_sql_read_failed(err),
            )
        })?;
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    Err(CliError::usage(
        "MISSING_SQL",
        CliMsg::MissingSqlInput.text(),
    ))
}

/// Parse repeatable `--param key=val` flags into an ordered map.
pub fn parse_sql_params(raw_params: &[String]) -> CliResult<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for pair in raw_params {
        let Some(eq) = pair.find('=') else {
            return Err(CliError::usage(
                "INVALID_PARAM",
                i18n::format_invalid_param_pair(pair),
            ));
        };
        let key = pair[..eq].trim();
        let val = &pair[eq + 1..];
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(CliError::usage(
                "INVALID_PARAM",
                i18n::format_invalid_param_name(key),
            ));
        }
        map.insert(key.to_string(), val.to_string());
    }
    Ok(map)
}

/// Convert parsed `--param key=val` pairs into a structured JSON object matching `zql_core::CellValue`
/// so `/api/sql/query` and `/api/sql/execute` bind parameters via native database prepared statements.
pub fn params_to_json_map(
    params: &BTreeMap<String, String>,
) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::with_capacity(params.len());
    for (k, v) in params {
        map.insert(k.clone(), parse_param_json_value(v));
    }
    map
}

fn parse_param_json_value(raw: &str) -> serde_json::Value {
    if raw.eq_ignore_ascii_case("null") {
        return serde_json::Value::Null;
    }
    if raw.eq_ignore_ascii_case("true") {
        return serde_json::Value::Bool(true);
    }
    if raw.eq_ignore_ascii_case("false") {
        return serde_json::Value::Bool(false);
    }
    if is_plain_sql_number(raw) {
        if let Ok(i) = raw.parse::<i64>() {
            return serde_json::Value::Number(i.into());
        }
        if let Ok(f) = raw.parse::<f64>()
            && f.is_finite()
            && let Some(num) = serde_json::Number::from_f64(f)
        {
            return serde_json::Value::Number(num);
        }
    }
    serde_json::Value::String(raw.to_string())
}

/// Bind `:param` named placeholders outside SQL string literals, quoted identifiers, dollar-quotes,
/// and comments, escaping backslashes and single quotes safely against SQL injection.
pub fn bind_sql_params(sql: &str, params: &BTreeMap<String, String>) -> String {
    bind_sql_params_for_db(sql, params, None)
}

/// Dialect-aware client-side `:param` fallback binding for endpoints that do not accept structured `params`.
/// Escapes `\` -> `\\` and `'` -> `''` for MySQL/MariaDB/ClickHouse (or unknown dialect) to prevent
/// backslash quote-breakout SQL injection.
pub fn bind_sql_params_for_db(
    sql: &str,
    params: &BTreeMap<String, String>,
    db_type: Option<&str>,
) -> String {
    if params.is_empty() {
        return sql.to_string();
    }

    let escape_backslash = !matches!(
        db_type.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some(
            "postgresql"
                | "postgres"
                | "sqlite"
                | "sqlserver"
                | "mssql"
                | "oracle"
                | "oceanbase_oracle"
                | "dameng"
                | "h2"
        )
    );

    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0;

    while i < len {
        let ch = bytes[i];
        // Single-quoted string literal (handles '' and MySQL/ClickHouse \')
        if ch == b'\'' {
            out.push('\'');
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    out.push('\\');
                    i += 1;
                    let c = sql[i..].chars().next().unwrap();
                    out.push(c);
                    i += c.len_utf8();
                    continue;
                }
                if bytes[i] == b'\'' {
                    out.push('\'');
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        out.push('\'');
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    let s = &sql[i..];
                    let c = s.chars().next().unwrap();
                    out.push(c);
                    i += c.len_utf8();
                }
            }
            continue;
        }
        // Double-quoted or backtick identifier
        if ch == b'"' || ch == b'`' {
            let quote = ch;
            out.push(quote as char);
            i += 1;
            while i < len {
                if bytes[i] == quote {
                    out.push(quote as char);
                    i += 1;
                    if i < len && bytes[i] == quote {
                        out.push(quote as char);
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    let s = &sql[i..];
                    let c = s.chars().next().unwrap();
                    out.push(c);
                    i += c.len_utf8();
                }
            }
            continue;
        }
        // SQL Server bracket identifier `[...]`
        if ch == b'[' {
            out.push('[');
            i += 1;
            while i < len {
                if bytes[i] == b']' {
                    out.push(']');
                    i += 1;
                    if i < len && bytes[i] == b']' {
                        out.push(']');
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    let s = &sql[i..];
                    let c = s.chars().next().unwrap();
                    out.push(c);
                    i += c.len_utf8();
                }
            }
            continue;
        }
        // PostgreSQL dollar-quoted string `$tag$...$tag$`
        if ch == b'$'
            && let Some(tag_end) = match_dollar_tag(bytes, i)
        {
            let tag = &bytes[i..=tag_end];
            let start = i;
            i = tag_end + 1;
            let mut found_end = None;
            while i + tag.len() <= len {
                if &bytes[i..i + tag.len()] == tag {
                    found_end = Some(i + tag.len());
                    break;
                }
                i += 1;
            }
            i = found_end.unwrap_or(len);
            out.push_str(&sql[start..i]);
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
        // PostgreSQL :: cast or PL/SQL := assignment
        if ch == b':' && i + 1 < len && matches!(bytes[i + 1], b':' | b'=') {
            out.push(':');
            out.push(bytes[i + 1] as char);
            i += 2;
            continue;
        }
        // Named placeholder :name
        if ch == b':'
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_')
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            let start = i + 1;
            let mut end = start;
            while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let name = &sql[start..end];
            if let Some(val) = params.get(name) {
                out.push_str(&format_sql_param_literal(val, escape_backslash));
                i = end;
                continue;
            }
        }

        let c = sql[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }

    out
}

pub(crate) fn match_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'$') {
        return None;
    }
    let mut j = start + 1;
    while j < bytes.len() {
        let b = bytes[j];
        if b == b'$' {
            return Some(j);
        }
        if j == start + 1 && b.is_ascii_digit() {
            return None;
        }
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        if j - start > 32 {
            return None;
        }
        j += 1;
    }
    None
}

fn format_sql_param_literal(raw: &str, escape_backslash: bool) -> String {
    if raw.eq_ignore_ascii_case("null") {
        return "NULL".to_string();
    }
    if raw.eq_ignore_ascii_case("true") {
        return "TRUE".to_string();
    }
    if raw.eq_ignore_ascii_case("false") {
        return "FALSE".to_string();
    }
    if is_plain_sql_number(raw) {
        return raw.to_string();
    }
    let sanitized = raw.replace('\0', "");
    if escape_backslash {
        format!(
            "'{}'",
            sanitized.replace('\\', "\\\\").replace('\'', "''")
        )
    } else {
        format!("'{}'", sanitized.replace('\'', "''"))
    }
}

fn is_plain_sql_number(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    if let Some((int_part, frac_part)) = body.split_once('.') {
        if int_part.is_empty() || frac_part.is_empty() {
            return false;
        }
        if int_part.len() > 1 && int_part.starts_with('0') {
            return false;
        }
        int_part.bytes().all(|b| b.is_ascii_digit())
            && frac_part.bytes().all(|b| b.is_ascii_digit())
    } else {
        if body.len() > 1 && body.starts_with('0') {
            return false;
        }
        body.bytes().all(|b| b.is_ascii_digit())
    }
}
