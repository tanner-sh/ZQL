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

use crate::client::{ApiClient, RequestOptions};
use crate::errors::{CliError, CliResult};
use crate::types::{ConnectionDto, OutputFormat};

#[derive(Clone)]
pub struct CommandContext {
    pub client: ApiClient,
    pub format: OutputFormat,
    pub quiet: bool,
    pub profiles_path: PathBuf,
    pub env: HashMap<String, String>,
}

/// Resolve connection reference when both positional `<conn>` and `--connection` are supported.
pub fn resolve_conn_arg(positional: Option<&str>, flag: Option<&str>) -> CliResult<String> {
    match (positional, flag) {
        (Some(_), Some(_)) => Err(CliError::usage(
            "CONFLICTING_CONNECTION",
            "Specify either positional <conn> or --connection <conn>, not both.",
        )),
        (Some(c), None) | (None, Some(c)) => {
            let trimmed = c.trim();
            if trimmed.is_empty() {
                return Err(CliError::usage(
                    "MISSING_CONNECTION",
                    "Connection name or ID cannot be empty.",
                ));
            }
            Ok(trimmed.to_string())
        }
        (None, None) => Err(CliError::usage(
            "MISSING_CONNECTION",
            "Missing connection name or ID (pass <conn> or --connection <conn>).",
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
                format!(
                    "Do not pass positional <conn> when --connection is specified (expected only <{target_label}>)."
                ),
            ));
        }
        return Ok((conn.trim().to_string(), first.to_string()));
    }
    match second {
        Some(target) => Ok((first.trim().to_string(), target.to_string())),
        None => Err(CliError::usage(
            "MISSING_ARGUMENT",
            format!("Expected <conn> <{target_label}> (or --connection <conn> <{target_label}>)."),
        )),
    }
}

/// Look up a connection by numeric ID, exact name, or `name:<name>` prefix.
pub async fn resolve_connection(client: &ApiClient, conn_ref: &str) -> CliResult<ConnectionDto> {
    let trimmed = conn_ref.trim();
    if trimmed.is_empty() {
        return Err(CliError::usage(
            "MISSING_CONNECTION",
            "Specify a connection name or numeric ID.",
        ));
    }

    let explicit_name = trimmed.strip_prefix("name:");
    let connections: Vec<ConnectionDto> = client
        .request_json("/api/connections", &RequestOptions::get())
        .await?;

    let matches: Vec<ConnectionDto> = if let Some(name) = explicit_name {
        connections.into_iter().filter(|c| c.name == name).collect()
    } else if let Ok(id) = trimmed.parse::<i64>()
        && trimmed.chars().all(|c| c.is_ascii_digit())
    {
        connections.into_iter().filter(|c| c.id == id).collect()
    } else {
        connections
            .into_iter()
            .filter(|c| c.name == trimmed)
            .collect()
    };

    match matches.len() {
        1 => Ok(matches.into_iter().next().unwrap()),
        0 => Err(CliError::execution(
            "CONNECTION_NOT_FOUND",
            format!("Connection '{trimmed}' not found. Run `zql conn ls` to inspect available connections."),
        )),
        _ => {
            let list = matches
                .iter()
                .map(|c| format!("  #{} {} ({}, {})", c.id, c.name, c.db_type, c.environment))
                .collect::<Vec<_>>()
                .join("\n");
            Err(CliError::usage(
                "AMBIGUOUS_CONNECTION",
                format!("Multiple connections match '{trimmed}'; specify a numeric ID instead:\n{list}"),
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
            "Cannot specify both -c/--sql and -f/--file.",
        ));
    }
    if let Some(inline) = sql {
        let trimmed = inline.trim();
        if trimmed.is_empty() {
            return Err(CliError::usage("EMPTY_SQL", "SQL statement cannot be empty."));
        }
        return Ok(trimmed.to_string());
    }
    if let Some(path) = file {
        let content = fs::read_to_string(path).map_err(|err| {
            CliError::usage(
                "FILE_READ_FAILED",
                format!("Failed to read SQL file '{path}': {err}"),
            )
        })?;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(CliError::usage(
                "EMPTY_SQL",
                format!("SQL file is empty: '{path}'."),
            ));
        }
        return Ok(trimmed.to_string());
    }
    if allow_stdin && !std::io::stdin().is_terminal() {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|err| {
            CliError::usage(
                "STDIN_READ_FAILED",
                format!("Failed to read SQL from stdin: {err}"),
            )
        })?;
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    Err(CliError::usage(
        "MISSING_SQL",
        "Provide SQL via -c/--sql <SQL>, -f/--file <FILE>, or piped stdin.",
    ))
}

/// Parse repeatable `--param key=val` flags into an ordered map.
pub fn parse_sql_params(raw_params: &[String]) -> CliResult<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for pair in raw_params {
        let Some(eq) = pair.find('=') else {
            return Err(CliError::usage(
                "INVALID_PARAM",
                format!("Parameter must be formatted as key=value: '{pair}'."),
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
                format!("Invalid parameter name '{key}' (allowed: A-Za-z0-9_)."),
            ));
        }
        map.insert(key.to_string(), val.to_string());
    }
    Ok(map)
}

/// Bind `:param` named placeholders outside SQL string literals, quoted identifiers, and comments.
/// PostgreSQL `::type` casts are preserved untouched.
pub fn bind_sql_params(sql: &str, params: &BTreeMap<String, String>) -> String {
    if params.is_empty() {
        return sql.to_string();
    }

    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(sql.len() + 32);
    let mut i = 0;

    while i < len {
        let ch = bytes[i];
        // Single-quoted string literal
        if ch == b'\'' {
            out.push('\'');
            i += 1;
            while i < len {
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
        // Double-quoted identifier
        if ch == b'"' {
            out.push('"');
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    out.push('"');
                    i += 1;
                    if i < len && bytes[i] == b'"' {
                        out.push('"');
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
        // PostgreSQL :: cast
        if ch == b':' && i + 1 < len && bytes[i + 1] == b':' {
            out.push_str("::");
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
                out.push_str(&format_sql_param_literal(val));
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

fn format_sql_param_literal(raw: &str) -> String {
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
    format!("'{}'", raw.replace('\'', "''"))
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
