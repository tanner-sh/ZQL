pub mod agent;
#[cfg(feature = "driver-clickhouse")]
pub mod clickhouse;
pub mod components;
#[cfg(feature = "driver-mssql")]
pub mod mssql;
#[cfg(feature = "driver-mysql")]
pub mod mysql;
#[cfg(feature = "driver-postgres")]
pub mod postgres;
pub mod registry;
pub mod sqlite;
pub(crate) mod summary;
pub mod unsupported;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use zql_core::{
    CellRows, CellValue, ColumnInfo, DbType, DriverComponentState, DriverMode, ExtraResultSet,
    ForeignKeyInfo, IndexInfo, ResultColumn, RoutineParameterMeta, RoutineParameterMode,
    SchemaObjectKind, ZqlError, ZqlResult,
};
use zql_dialects::SqlSplitter;

pub use zql_core::dto::engine::{DatabaseServerInfo, RawObjectSummary};

/// Typed query/update parameter supporting native binary byte binding alongside [`CellValue`].
#[derive(Clone, Debug, PartialEq)]
pub enum DbParam {
    Cell(CellValue),
    Bytes(Vec<u8>),
}

impl DbParam {
    /// Convert back to a display [`CellValue`] for fallback paths that only accept [`CellValue`].
    pub fn to_fallback_cell(&self) -> CellValue {
        match self {
            Self::Cell(c) => c.clone(),
            Self::Bytes(b) => CellValue::from(encode_hex_prefixed("0x", b)),
        }
    }
}

impl From<CellValue> for DbParam {
    #[inline]
    fn from(value: CellValue) -> Self {
        Self::Cell(value)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RawQueryResult {
    pub columns: Vec<ResultColumn>,
    pub rows: CellRows,
    pub affected_rows: i64,
    pub has_more: bool,
    pub warnings: Vec<String>,
    pub extra_result_sets: Vec<ExtraResultSet>,
    /// Optional row-major bitset marking cells whose underlying driver storage value is real
    /// binary/BLOB (distinguishing e.g. SQLite `X'ABCD'` from `TEXT '0xABCD'`).
    /// `Some(Vec::new())` means the driver inspected every cell and observed zero binary cells
    /// (zero heap allocation); `None` means binary tracking was unavailable/not performed.
    pub binary_cells: Option<Vec<u8>>,
}

impl RawQueryResult {
    #[inline]
    pub fn is_binary_cell(&self, row_idx: usize, col_idx: usize) -> bool {
        zql_core::binary_cell_bit_get(
            self.binary_cells.as_deref(),
            self.columns.len(),
            row_idx,
            col_idx,
        )
    }

    #[inline]
    pub fn set_binary_cell(&mut self, col_count: usize, row_idx: usize, col_idx: usize) {
        zql_core::binary_cell_bit_set(&mut self.binary_cells, col_count, row_idx, col_idx);
    }

    /// Remove `col_idx` from `columns`, `rows`, and `binary_cells` in lockstep.
    pub fn remove_column(&mut self, col_idx: usize) {
        let old_cols = self.columns.len();
        if col_idx >= old_cols {
            return;
        }
        let row_count = self.rows.len();
        self.columns.remove(col_idx);
        self.rows.remove_column(col_idx);
        zql_core::binary_cell_bits_remove_column(
            &mut self.binary_cells,
            row_count,
            old_cols,
            col_idx,
        );
    }

    /// Truncate `rows` and `binary_cells` to at most `max_rows`.
    pub fn truncate_rows(&mut self, max_rows: usize) {
        self.rows.truncate(max_rows);
        zql_core::binary_cell_bits_truncate_rows(
            &mut self.binary_cells,
            self.rows.len(),
            self.columns.len(),
        );
    }

    /// Reverse row order in both `rows` and `binary_cells`.
    pub fn reverse_rows(&mut self) {
        let row_count = self.rows.len();
        let col_count = self.columns.len();
        self.rows.reverse();
        zql_core::binary_cell_bits_reverse_rows(&mut self.binary_cells, row_count, col_count);
    }
}

/// Result of a sessionless `session.ping` capability probe against a Tier 2/3 external agent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentProbeInfo {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub supported_db_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<serde_json::Value>,
}

/// Parameter descriptor passed to an out-of-process agent's `session.invoke_routine`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AgentRoutineParam {
    pub name: String,
    pub mode: RoutineParameterMode,
    pub value: CellValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jdbc_type: Option<i32>,
}

/// Request payload for `DbSession::invoke_routine` (implemented by `AgentSession`).
#[derive(Clone, Debug)]
pub struct AgentRoutineInvokeParams {
    pub kind: SchemaObjectKind,
    pub schema_name: Option<String>,
    pub name: String,
    pub params: Vec<AgentRoutineParam>,
    pub max_rows: usize,
    pub timeout_secs: u64,
}

/// Structured response from `DbSession::invoke_routine` (`session.invoke_routine`).
#[derive(Clone, Debug, Default)]
pub struct AgentRoutineInvokeResult {
    pub elapsed_ms: u64,
    pub return_value: Option<CellValue>,
    pub out_params: Vec<(String, CellValue)>,
    pub result_sets: Vec<ExtraResultSet>,
    pub output_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub affected_rows: i64,
}

#[derive(Clone, Debug)]
pub struct ConnectParams {
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub password: String,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub connect_timeout_secs: u64,
    pub driver_mode: DriverMode,
    pub drivers_dir: Option<PathBuf>,
    pub readonly: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedEndpoint {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub params: HashMap<String, String>,
}

/// Redact inline credentials from a JDBC / native database URL before surfacing it in
/// error messages, diagnostics, logs, or UI displays (P2-14).
///
/// Handles:
/// - `scheme://user:pass@host[:port]/...` (authority only; preserves `@` in query/path)
/// - `jdbc:oracle:thin:user/pass@//host:1521/service` and `oracle:thin:user/pass@host:1521:sid`
/// - TNS descriptors containing `(PASSWORD=...)` / `(PWD=...)`
/// - Query parameters (`?password=...&pwd=...`) and semicolon parameters (`;password=...;pwd=...`)
pub fn sanitize_jdbc_url_for_display(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // 1. Redact TNS `(PASSWORD=...)` / `(PWD=...)` pairs anywhere in the URL
    let mut out = redact_tns_passwords(trimmed);

    // 2. Redact Oracle thin `oracle:thin:<user>/<pass>@...` inline credentials
    out = redact_oracle_thin_credentials(&out);

    // 3. Redact `scheme://user:pass@host` inside the authority segment only
    out = redact_authority_password(&out);

    // 4. Redact sensitive query (`?k=v&...`) and semicolon (`;k=v;...`) parameters
    redact_url_kv_params(&out)
}

fn is_sensitive_url_param_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "password"
            | "passwd"
            | "pwd"
            | "pass"
            | "secret"
            | "token"
            | "apikey"
            | "api_key"
            | "access_token"
            | "auth_token"
            | "private_key"
            | "passphrase"
            | "sslpassword"
            | "truststorepassword"
            | "keystorepassword"
            | "client_secret"
            | "sas_token"
    ) || lower.ends_with("password")
        || lower.ends_with("passwd")
        || lower.ends_with("secret")
        || lower.ends_with("passphrase")
}

fn redact_tns_passwords(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    while i < len {
        if bytes[i] == b'(' {
            let mut j = i + 1;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let key_start = j;
            while j < len && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let key = &input[key_start..j];
            let mut k = j;
            while k < len && bytes[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < len && bytes[k] == b'=' && is_sensitive_url_param_key(key) {
                let eq_pos = k;
                let mut v_end = eq_pos + 1;
                while v_end < len && bytes[v_end] != b')' {
                    v_end += 1;
                }
                out.push_str(&input[i..=eq_pos]);
                out.push_str("***");
                i = v_end;
                continue;
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Locate the `@` separating optional Oracle `user/pass` credentials from the host/TNS target,
/// ignoring any `@` inside `?query` / `#fragment` and allowing `@` inside the password itself.
fn find_oracle_target_at(after_driver: &str) -> Option<usize> {
    let pre_query = after_driver
        .split(['?', '#'])
        .next()
        .unwrap_or(after_driver);
    pre_query.rfind('@')
}

/// Match `oracle:<driver>:` (e.g. `oracle:thin:`, `oracle:oci:`, `oracle:oci8:`) at the start of
/// `stripped` (case-insensitive) and return the byte offset right after the second `:`.
fn oracle_driver_prefix_len(stripped: &str) -> Option<usize> {
    let bytes = stripped.as_bytes();
    if bytes.len() < 8 || !stripped[..7].eq_ignore_ascii_case("oracle:") {
        return None;
    }
    let mut i = 7usize;
    let drv_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
    {
        i += 1;
    }
    if i > drv_start && i < bytes.len() && bytes[i] == b':' {
        Some(i + 1)
    } else {
        None
    }
}

fn redact_oracle_thin_credentials(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let Some(pos) = lower.find("oracle:") else {
        return input.to_string();
    };
    let Some(rel_end) = oracle_driver_prefix_len(&input[pos..]) else {
        return input.to_string();
    };
    let cred_start = pos + rel_end;
    let rest = &input[cred_start..];
    // Inline form is `oracle:<drv>:user/pass@...`; `@` or `//` immediately after `:` has no inline creds
    if rest.starts_with('@') || rest.starts_with("//") {
        return input.to_string();
    }
    let Some(at_rel) = find_oracle_target_at(rest) else {
        return input.to_string();
    };
    let creds = &rest[..at_rel];
    let Some((user, _pass)) = creds.split_once('/') else {
        return input.to_string();
    };
    format!("{}{user}/***{}", &input[..cred_start], &rest[at_rel..])
}

fn redact_authority_password(input: &str) -> String {
    let Some(scheme_sep) = input.find("://") else {
        return input.to_string();
    };
    let auth_start = scheme_sep + 3;
    let after_scheme = &input[auth_start..];
    let auth_end_rel = after_scheme
        .find(['/', '?', '#', ';'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..auth_end_rel];
    let Some((userinfo, host_part)) = authority.rsplit_once('@') else {
        return input.to_string();
    };
    let Some((user, _pass)) = userinfo.split_once(':') else {
        return input.to_string();
    };
    format!(
        "{}{user}:***@{host_part}{}",
        &input[..auth_start],
        &after_scheme[auth_end_rel..]
    )
}

fn redact_kv_list(segment: &str, sep: char) -> String {
    if sep != ';' {
        let mut out = String::with_capacity(segment.len());
        for (idx, part) in segment.split(sep).enumerate() {
            if idx > 0 {
                out.push(sep);
            }
            if let Some((k, _v)) = part.split_once('=')
                && is_sensitive_url_param_key(k)
            {
                out.push_str(k);
                out.push_str("=***");
            } else {
                out.push_str(part);
            }
        }
        return out;
    }

    // Semicolon-delimited JDBC properties (SQL Server / H2) may wrap values containing `;`
    // inside `{...}` with `}}` escaping a literal `}`.
    let bytes = segment.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut first = true;
    while i < len {
        let start = i;
        let mut eq_pos: Option<usize> = None;
        while i < len {
            let b = bytes[i];
            if b == b';' {
                break;
            }
            if b == b'=' && eq_pos.is_none() {
                eq_pos = Some(i);
                i += 1;
                if i < len && bytes[i] == b'{' {
                    i += 1;
                    while i < len {
                        if bytes[i] == b'}' {
                            if i + 1 < len && bytes[i + 1] == b'}' {
                                i += 2;
                            } else {
                                i += 1;
                                break;
                            }
                        } else {
                            i += 1;
                        }
                    }
                }
                continue;
            }
            i += 1;
        }
        if !first {
            out.push(';');
        }
        first = false;
        let part = &segment[start..i];
        if let Some(eq) = eq_pos
            && is_sensitive_url_param_key(&segment[start..eq])
        {
            out.push_str(&segment[start..eq]);
            out.push_str("=***");
        } else {
            out.push_str(part);
        }
        if i < len && bytes[i] == b';' {
            i += 1;
            if i == len {
                out.push(';');
            }
        }
    }
    out
}

fn redact_url_kv_params(input: &str) -> String {
    // Split optional `#fragment`
    let (without_frag, frag) = match input.split_once('#') {
        Some((l, r)) => (l, Some(r)),
        None => (input, None),
    };
    // Split optional `?query`
    let (before_query, query) = match without_frag.split_once('?') {
        Some((l, r)) => (l, Some(r)),
        None => (without_frag, None),
    };

    // Redact `;k=v` parameters in `before_query` (SQL Server, H2, etc.)
    let sanitized_before = if let Some((head, semi_tail)) = before_query.split_once(';') {
        format!("{head};{}", redact_kv_list(semi_tail, ';'))
    } else {
        before_query.to_string()
    };

    let mut out = sanitized_before;
    if let Some(q) = query {
        out.push('?');
        // Redact both `&`-separated and `;`-separated parameters inside query strings
        for (idx, amp_part) in q.split('&').enumerate() {
            if idx > 0 {
                out.push('&');
            }
            if let Some((k, _v)) = amp_part.split_once('=')
                && is_sensitive_url_param_key(k)
            {
                out.push_str(k);
                out.push_str("=***");
            } else if amp_part.contains(';') {
                out.push_str(&redact_kv_list(amp_part, ';'));
            } else {
                out.push_str(amp_part);
            }
        }
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    out
}

pub(crate) fn clickhouse_endpoint_uses_tls(ep: &ParsedEndpoint) -> bool {
    let param_ssl = ep.params.iter().find(|(k, _)| {
        k.eq_ignore_ascii_case("ssl")
            || k.eq_ignore_ascii_case("secure")
            || k.eq_ignore_ascii_case("use_ssl")
    });
    if let Some((_, v)) = param_ssl {
        return matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        );
    }
    ep.scheme == "https" || ep.scheme.ends_with(":https") || ep.port == 8443
}

/// Parse common JDBC / native database URLs and rewrite `host:port` for SSH tunneling.
pub fn parse_endpoint(db_type: DbType, raw_url: &str) -> Option<ParsedEndpoint> {
    let url = raw_url.trim();
    if url.is_empty() {
        return None;
    }
    // Strip leading `jdbc:` (case-insensitive)
    let stripped = if url.len() >= 5 && url[..5].eq_ignore_ascii_case("jdbc:") {
        &url[5..]
    } else {
        url
    };

    // SQL Server format: `sqlserver://[user:pass@]host[:port];databaseName=db;...`
    if stripped.len() >= 12 && stripped[..12].eq_ignore_ascii_case("sqlserver://") {
        let rest = &stripped[12..];
        let mut parts = rest.split(';');
        let raw_authority = parts.next().unwrap_or("localhost");
        let host_port = raw_authority
            .rsplit_once('@')
            .map(|(_, hp)| hp)
            .unwrap_or(raw_authority);
        let (host, port) = split_host_port(host_port, 1433);
        let mut params = HashMap::new();
        let mut database = String::new();
        for kv in parts {
            if let Some((k, v)) = kv.split_once('=') {
                let kl = k.trim().to_ascii_lowercase();
                if kl == "databasename" || kl == "database" {
                    database = v.trim().to_string();
                } else {
                    params.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        return Some(ParsedEndpoint {
            scheme: "sqlserver".into(),
            host,
            port,
            database,
            params,
        });
    }

    // Oracle thin / oci format:
    // `oracle:<drv>:[user/pass]@//host[:port]/service[?k=v]` or `oracle:<drv>:[user/pass]@host:port:sid`
    if let Some(prefix_len) = oracle_driver_prefix_len(stripped) {
        let after_drv = &stripped[prefix_len..];
        let at_pos = find_oracle_target_at(after_drv)?;
        let after_at = &after_drv[at_pos + 1..];
        let trimmed_target = after_at.trim();
        // TNS descriptor `(DESCRIPTION=...)` cannot be parsed as a simple host:port
        if trimmed_target.starts_with('(') {
            return None;
        }
        let (target_no_query, query_part) = match trimmed_target.split_once('?') {
            Some((t, q)) => (t, Some(q)),
            None => (trimmed_target, None),
        };
        let mut params = HashMap::new();
        if let Some(q) = query_part {
            for pair in q.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    params.insert(k.to_string(), v.to_string());
                }
            }
        }
        let cleaned = target_no_query
            .strip_prefix("//")
            .unwrap_or(target_no_query);
        if let Some((host_port, svc)) = cleaned.split_once('/') {
            let (host, port) = split_host_port(host_port, 1521);
            return Some(ParsedEndpoint {
                scheme: "oracle".into(),
                host,
                port,
                database: svc.to_string(),
                params,
            });
        }
        // `host:port:sid` or `[ipv6]:port:sid`
        if cleaned.starts_with('[')
            && let Some(close) = cleaned.find(']')
        {
            let host = cleaned[1..close].to_string();
            let rest = cleaned[close + 1..].strip_prefix(':').unwrap_or("");
            let (p_str, sid) = rest.split_once(':').unwrap_or((rest, ""));
            return Some(ParsedEndpoint {
                scheme: "oracle".into(),
                host,
                port: p_str.parse().unwrap_or(1521),
                database: sid.to_string(),
                params,
            });
        }
        let mut segs = cleaned.splitn(3, ':');
        let h = segs.next().unwrap_or("localhost");
        let p = segs.next().unwrap_or("1521");
        let s = segs.next().unwrap_or("");
        return Some(ParsedEndpoint {
            scheme: "oracle".into(),
            host: h.to_string(),
            port: p.parse().unwrap_or(1521),
            database: s.to_string(),
            params,
        });
    }

    // Generic `scheme://[user:pass@]host[:port][/db][?k=v&...][#frag]`
    let (scheme, after_scheme) = stripped.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    let default_port = match db_type {
        DbType::PostgreSql => 5432,
        DbType::MySql | DbType::MariaDb => 3306,
        DbType::OceanBaseMySql | DbType::OceanBaseOracle => 2881,
        DbType::SqlServer => 1433,
        DbType::Oracle => 1521,
        DbType::Dameng => 5236,
        DbType::ClickHouse => {
            if scheme_lower == "https" || scheme_lower.ends_with(":https") {
                8443
            } else {
                8123
            }
        }
        DbType::H2 => 5435,
        DbType::Sqlite => 0,
    };

    // Strip optional `#fragment`
    let after_scheme = after_scheme.split('#').next().unwrap_or(after_scheme);
    // Isolate authority BEFORE searching for `@` so `@` in query params or paths is never misinterpreted (P1-13)
    let auth_end = after_scheme.find(['/', '?']).unwrap_or(after_scheme.len());
    let authority = &after_scheme[..auth_end];
    let tail = &after_scheme[auth_end..];

    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    let (host, port) = split_host_port(host_port, default_port);

    let (path_part, query_part) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (tail, None),
    };
    let database = path_part.strip_prefix('/').unwrap_or(path_part).to_string();

    let mut params = HashMap::new();
    if let Some(q) = query_part {
        for pair in q.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                params.insert(k.to_string(), v.to_string());
            }
        }
    }

    Some(ParsedEndpoint {
        scheme: scheme_lower,
        host,
        port,
        database,
        params,
    })
}

/// Structurally rewrite ONLY the authority `host[:port]` inside a JDBC/native URL to point at a
/// local SSH tunnel port (`127.0.0.1:<local_port>`), without mutating scheme names, userinfo,
/// IPv6 brackets, or query parameters containing `@` (P1-13).
pub fn rewrite_url_for_tunnel(db_type: DbType, raw_url: &str, local_port: u16) -> String {
    let trimmed = raw_url.trim();
    let Some(ep) = parse_endpoint(db_type, trimmed) else {
        return raw_url.to_string();
    };
    let replacement = format!("127.0.0.1:{local_port}");
    let (jdbc_prefix, stripped) =
        if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("jdbc:") {
            (&trimmed[..5], &trimmed[5..])
        } else {
            ("", trimmed)
        };

    // 1. SQL Server: `[jdbc:]sqlserver://[userinfo@]host[:port][;params...]`
    if stripped.len() >= 12 && stripped[..12].eq_ignore_ascii_case("sqlserver://") {
        let scheme_part = &stripped[..12];
        let rest = &stripped[12..];
        let (first_seg, semi_tail) = match rest.split_once(';') {
            Some((f, t)) => (f, Some(t)),
            None => (rest, None),
        };
        let userinfo_prefix = first_seg
            .rsplit_once('@')
            .map(|(u, _)| format!("{u}@"))
            .unwrap_or_default();
        return match semi_tail {
            Some(tail) => {
                format!("{jdbc_prefix}{scheme_part}{userinfo_prefix}{replacement};{tail}")
            }
            None => format!("{jdbc_prefix}{scheme_part}{userinfo_prefix}{replacement}"),
        };
    }

    // 2. Oracle thin / oci: `[jdbc:]oracle:<drv>:[user/pass]@[//]host[:port][/service|:sid][?query]`
    if let Some(prefix_len) = oracle_driver_prefix_len(stripped) {
        let after_drv = &stripped[prefix_len..];
        if let Some(at_pos) = find_oracle_target_at(after_drv) {
            let prefix_up_to_at = &stripped[..prefix_len + at_pos + 1];
            let target = &after_drv[at_pos + 1..];
            let (target_no_query, query_suffix) = match target.find('?') {
                Some(q) => (&target[..q], &target[q..]),
                None => (target, ""),
            };
            let (slash_prefix, cleaned) = match target_no_query.strip_prefix("//") {
                Some(c) => ("//", c),
                None => ("", target_no_query),
            };
            if let Some(svc_pos) = cleaned.find('/') {
                let svc_suffix = &cleaned[svc_pos..];
                return format!(
                    "{jdbc_prefix}{prefix_up_to_at}{slash_prefix}{replacement}{svc_suffix}{query_suffix}"
                );
            }
            // `host:port:sid` or `[ipv6]:port:sid`
            let sid_suffix = if cleaned.starts_with('[') {
                cleaned
                    .find(']')
                    .and_then(|close| cleaned[close + 1..].strip_prefix(':'))
                    .and_then(|rest| rest.find(':').map(|p| &rest[p..]))
                    .unwrap_or("")
            } else {
                let mut iter = cleaned.splitn(3, ':');
                let _h = iter.next();
                let _p = iter.next();
                match iter.next() {
                    Some(sid) if !sid.is_empty() => {
                        return format!(
                            "{jdbc_prefix}{prefix_up_to_at}{slash_prefix}{replacement}:{sid}{query_suffix}"
                        );
                    }
                    _ => "",
                }
            };
            return format!(
                "{jdbc_prefix}{prefix_up_to_at}{slash_prefix}{replacement}{sid_suffix}{query_suffix}"
            );
        }
    }

    // 3. Generic `[jdbc:]scheme://[userinfo@]host[:port][/path][?query][#frag]`
    if let Some(scheme_sep) = stripped.find("://") {
        let orig_scheme = &stripped[..scheme_sep];
        let after_scheme = &stripped[scheme_sep + 3..];
        let auth_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..auth_end];
        let tail = &after_scheme[auth_end..];
        let userinfo_prefix = authority
            .rsplit_once('@')
            .map(|(u, _)| format!("{u}@"))
            .unwrap_or_default();

        // Preserve ClickHouse TLS intent when port 8443 is rewritten to an ephemeral local port (P1-13)
        let effective_scheme: std::borrow::Cow<'_, str> =
            if db_type == DbType::ClickHouse && clickhouse_endpoint_uses_tls(&ep) {
                let lower = orig_scheme.to_ascii_lowercase();
                if lower == "https" || lower.ends_with(":https") {
                    std::borrow::Cow::Borrowed(orig_scheme)
                } else if lower == "http" {
                    std::borrow::Cow::Borrowed("https")
                } else if lower == "clickhouse:http" || lower == "clickhouse" {
                    std::borrow::Cow::Borrowed("clickhouse:https")
                } else {
                    std::borrow::Cow::Owned(format!("{orig_scheme}:https"))
                }
            } else {
                std::borrow::Cow::Borrowed(orig_scheme)
            };

        return format!("{jdbc_prefix}{effective_scheme}://{userinfo_prefix}{replacement}{tail}");
    }

    raw_url.to_string()
}

fn split_host_port(hp: &str, default_port: u16) -> (String, u16) {
    let trimmed = hp.trim();
    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some(close) = rest.find(']')
    {
        let host = rest[..close].to_string();
        let after = &rest[close + 1..];
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return (host, port);
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>()
    {
        return (h.to_string(), port);
    }
    (trimmed.trim_matches(['[', ']']).to_string(), default_port)
}

/// Batch payload streamed from [`DbSession::query_batches`].
#[derive(Clone, Debug)]
pub struct QueryBatch {
    pub columns: Arc<Vec<ResultColumn>>,
    pub rows: Vec<Vec<CellValue>>,
    /// Optional row-major bitset (width = `columns.len()`) marking real binary/BLOB cells in this batch.
    pub binary_cells: Option<Vec<u8>>,
}

impl QueryBatch {
    #[inline]
    pub fn is_binary_cell(&self, row_idx: usize, col_idx: usize) -> bool {
        zql_core::binary_cell_bit_get(
            self.binary_cells.as_deref(),
            self.columns.len(),
            row_idx,
            col_idx,
        )
    }

    #[inline]
    pub fn set_binary_cell(&mut self, row_idx: usize, col_idx: usize) {
        zql_core::binary_cell_bit_set(&mut self.binary_cells, self.columns.len(), row_idx, col_idx);
    }
}

/// Summary returned when [`DbSession::query_batches`] completes.
#[derive(Clone, Debug, Default)]
pub struct QueryBatchSummary {
    pub columns: Vec<ResultColumn>,
    pub total_rows: u64,
    pub has_more: bool,
    pub warnings: Vec<String>,
}

/// Live database session trait implemented by every driver.
pub type SchemaForeignKeys = HashMap<String, Vec<ForeignKeyInfo>>;

#[async_trait]
pub trait DbSession: Send + Sync {
    async fn ping(&self) -> ZqlResult<()>;
    async fn server_info(&self) -> ZqlResult<DatabaseServerInfo>;

    async fn execute_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult>;

    /// Returns `true` when [`Self::query_batches`] streams rows directly from a server/wire
    /// cursor in O(batch_size) RAM instead of falling back to full-result [`Self::execute_query`].
    fn supports_streaming_batches(&self) -> bool {
        false
    }

    /// Stream query rows in bounded batches through `tx` so logical backups, file exports,
    /// data transfers, and migrations run in O(batch_size) memory instead of materializing
    /// entire tables. `max_rows == 0` streams all rows; dropping `rx` stops iteration cleanly.
    #[allow(clippy::too_many_arguments)]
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
        let raw = self
            .execute_query(sql, params, max_rows, timeout_secs, cancel)
            .await?;
        let cols_arc = Arc::new(raw.columns.clone());
        let col_count = cols_arc.len();
        let raw_bits = raw.binary_cells;
        let total_rows = raw.rows.len() as u64;
        let step = batch_size.max(1);
        let mut iter = raw.rows.into_iter();
        let mut base_row = 0usize;
        loop {
            let chunk: Vec<Vec<CellValue>> = iter.by_ref().take(step).collect();
            if chunk.is_empty() {
                break;
            }
            let chunk_len = chunk.len();
            let mut batch_bits: Option<Vec<u8>> = raw_bits.as_ref().map(|_| Vec::new());
            if let Some(src_bits) = raw_bits.as_deref()
                && col_count > 0
            {
                for r in 0..chunk_len {
                    for c in 0..col_count {
                        if zql_core::binary_cell_bit_get(Some(src_bits), col_count, base_row + r, c)
                        {
                            zql_core::binary_cell_bit_set(&mut batch_bits, col_count, r, c);
                        }
                    }
                }
            }
            base_row += chunk_len;
            if tx
                .send(QueryBatch {
                    columns: cols_arc.clone(),
                    rows: chunk,
                    binary_cells: batch_bits,
                })
                .await
                .is_err()
            {
                break;
            }
        }
        Ok(QueryBatchSummary {
            columns: raw.columns,
            total_rows,
            has_more: raw.has_more,
            warnings: raw.warnings,
        })
    }

    /// Execute a parameterized query with explicit binary byte bindings ([`DbParam`]).
    async fn execute_query_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        let cells: Vec<CellValue> = params.iter().map(DbParam::to_fallback_cell).collect();
        self.execute_query(sql, &cells, max_rows, timeout_secs, cancel)
            .await
    }

    /// Execute a parameterized mutation with explicit binary byte bindings ([`DbParam`]).
    async fn execute_update_typed(
        &self,
        sql: &str,
        params: &[DbParam],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64> {
        let cells: Vec<CellValue> = params.iter().map(DbParam::to_fallback_cell).collect();
        self.execute_update(sql, &cells, timeout_secs, cancel).await
    }

    /// Describe the output columns of `sql` without wrapping it as a subquery (and without
    /// fetching rows when the driver supports statement preparation, e.g. SQLite/PostgreSQL).
    async fn describe_query_columns(
        &self,
        sql: &str,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<Vec<ResultColumn>> {
        let raw = self
            .execute_query(sql, &[], 1, timeout_secs, cancel)
            .await?;
        Ok(raw.columns)
    }

    /// Execute a query/procedure call that may return multiple result sets.
    /// Defaults to `execute_query` (which may also populate `extra_result_sets`).
    async fn execute_multi_query(
        &self,
        sql: &str,
        params: &[CellValue],
        max_rows: usize,
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<RawQueryResult> {
        self.execute_query(sql, params, max_rows, timeout_secs, cancel)
            .await
    }

    async fn execute_update(
        &self,
        sql: &str,
        params: &[CellValue],
        timeout_secs: u64,
        cancel: CancellationToken,
    ) -> ZqlResult<i64>;

    async fn begin_transaction(&self) -> ZqlResult<()>;
    async fn commit_transaction(&self) -> ZqlResult<()>;
    async fn rollback_transaction(&self) -> ZqlResult<()>;

    /// Execute a session-level batch command directly on the connection (e.g. SQL Server
    /// `SET SHOWPLAN_XML ON/OFF`, which must not be wrapped in `sp_executesql`).
    async fn execute_session_batch(&self, sql: &str) -> ZqlResult<()> {
        self.execute_update(sql, &[], 15, CancellationToken::new())
            .await?;
        Ok(())
    }

    /// Clear any pending buffered session warnings / notices before a new operation.
    async fn clear_session_warnings(&self) {}

    /// Drain buffered session warnings / notices collected from recent statements.
    async fn drain_session_warnings(&self) -> Vec<String> {
        Vec::new()
    }

    async fn current_namespace(&self) -> ZqlResult<Option<String>>;
    async fn activate_namespace(&self, namespace: &str) -> ZqlResult<()>;

    async fn list_namespaces(&self) -> ZqlResult<Vec<String>>;
    async fn list_objects(&self, namespace: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>>;
    /// Optional on-demand batch table/view remarks lookup keyed by object name.
    /// Keeps default `list_objects` fast on large schemas while allowing lazy comment hydration.
    async fn list_object_remarks(
        &self,
        _namespace: Option<&str>,
    ) -> ZqlResult<HashMap<String, String>> {
        Ok(HashMap::new())
    }
    async fn inspect_columns(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ColumnInfo>>;
    async fn inspect_indexes(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<IndexInfo>>;
    async fn inspect_foreign_keys(
        &self,
        namespace: Option<&str>,
        table: &str,
    ) -> ZqlResult<Vec<ForeignKeyInfo>>;

    /// Optional schema-wide batch lookup returning foreign keys grouped by table
    /// in a single catalog query so inbound foreign key lookups avoid N+1 per-table round-trips.
    async fn inspect_schema_foreign_keys(
        &self,
        _namespace: Option<&str>,
    ) -> ZqlResult<Option<SchemaForeignKeys>> {
        Ok(None)
    }
    async fn inspect_ddl(
        &self,
        namespace: Option<&str>,
        object_name: &str,
    ) -> ZqlResult<Option<String>>;

    /// Inspect DDL with an optional object type hint (`TABLE`, `VIEW`, `PROCEDURE`, `FUNCTION`, `TRIGGER`, `PACKAGE`).
    async fn inspect_ddl_with_type(
        &self,
        namespace: Option<&str>,
        object_name: &str,
        _object_type: Option<&str>,
    ) -> ZqlResult<Option<String>> {
        self.inspect_ddl(namespace, object_name).await
    }

    /// Introspect routine parameter metadata directly via driver/agent capabilities.
    /// Returns `Ok(None)` when the driver does not implement native parameter introspection
    /// and the caller should fall back to dialect dictionary SQL.
    async fn inspect_routine_parameters(
        &self,
        _kind: SchemaObjectKind,
        _namespace: Option<&str>,
        _name: &str,
        _specific_name: Option<&str>,
    ) -> ZqlResult<Option<Vec<RoutineParameterMeta>>> {
        Ok(None)
    }

    /// Invoke a stored procedure or function directly through a driver/agent RPC (e.g. JDBC `CallableStatement`
    /// with full `OUT`/`INOUT`/`RETURN`/`SYS_REFCURSOR`/`DBMS_OUTPUT` support).
    /// Returns `Ok(None)` when the caller should fall back to SQL-based invocation.
    async fn invoke_routine(
        &self,
        _req: &AgentRoutineInvokeParams,
        _cancel: CancellationToken,
    ) -> ZqlResult<Option<AgentRoutineInvokeResult>> {
        Ok(None)
    }

    /// Returns `true` if this session's wire protocol may be desynced (e.g., after cancel/timeout)
    /// and must be dropped rather than returned to the idle pool.
    fn is_broken(&self) -> bool {
        false
    }
}

/// Returns `true` when the connection speaks PostgreSQL wire protocol (`$1, $2, ...` placeholders),
/// covering both `DbType::PostgreSql` and `DbType::H2` configured with a PostgreSQL URL.
pub fn uses_postgres_wire_protocol(db_type: DbType, jdbc_url: &str) -> bool {
    if db_type == DbType::PostgreSql {
        return true;
    }
    if db_type == DbType::H2 {
        let lower = jdbc_url.trim().to_ascii_lowercase();
        return lower.starts_with("jdbc:postgresql:")
            || lower.starts_with("postgres://")
            || lower.starts_with("postgresql://");
    }
    false
}

pub(crate) fn uses_jdbc(
    db_type: DbType,
    url: &str,
    mode: DriverMode,
    root: &std::path::Path,
) -> bool {
    match mode {
        DriverMode::JdbcAgent => true,
        DriverMode::Native | DriverMode::ExternalAgent => false,
        DriverMode::Auto => {
            !registry::has_native_builtin(db_type, url)
                && ((db_type == DbType::H2 && !registry::is_h2_pg_agent_url(url))
                    || registry::find_external_agent_bin(db_type, root).is_none())
        }
    }
}

/// Shared serialization lock across online downloads and offline JRE imports so concurrent
/// operations never race on `<ZQL_HOME>/drivers/jre/`.
static COMPONENT_INSTALL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 管理页与首次连接共用同一安装流程。在锁内重新检查，避免并发覆盖共享 JRE。
pub(crate) async fn prepare_components(
    db_type: DbType,
    root: &std::path::Path,
    progress: Option<&tokio::sync::watch::Sender<String>>,
) -> ZqlResult<Vec<DriverComponentState>> {
    prepare_components_inner(db_type, root, progress, false).await
}

/// 独立安装或复用托管 Java 17 运行时，复用 `COMPONENT_INSTALL_LOCK` 与受控 HTTPS 下载源。
pub(crate) async fn install_managed_jre_locked(
    root: &std::path::Path,
    progress: Option<&tokio::sync::watch::Sender<String>>,
) -> ZqlResult<DriverComponentState> {
    use crate::i18n::drivers::{DriverMsg, format_create_download_client_failed};
    use zql_core::{DriverComponentKind, DriverComponentStatus, ErrorCode};
    let _guard = COMPONENT_INSTALL_LOCK.lock().await;
    if let Some(existing) = registry::find_java_bin(root) {
        return Ok(DriverComponentState {
            component_id: "managed-jre-17".into(),
            version: registry::probe_java_version(&existing),
            kind: DriverComponentKind::ManagedJre,
            status: DriverComponentStatus::Ready,
            path: Some(existing.display().to_string()),
            sha256: None,
            detail: Some(DriverMsg::InstalledPrivateJavaRuntime.text().into()),
        });
    }
    install_component_rustls_provider();
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_create_download_client_failed(err),
            )
        })?;
    let java = components::ensure_jre_with_progress(&client, root, progress).await?;
    Ok(DriverComponentState {
        component_id: "managed-jre-17".into(),
        version: registry::probe_java_version(&java),
        kind: DriverComponentKind::ManagedJre,
        status: DriverComponentStatus::Ready,
        path: Some(java.display().to_string()),
        sha256: None,
        detail: Some(DriverMsg::InstalledPrivateJavaRuntime.text().into()),
    })
}

pub(crate) async fn import_jre_archive_locked(
    source: PathBuf,
    root: PathBuf,
    expected_sha256: Option<String>,
    progress: Option<tokio::sync::watch::Sender<String>>,
    cancel: Option<CancellationToken>,
) -> ZqlResult<DriverComponentState> {
    let _guard = COMPONENT_INSTALL_LOCK.lock().await;
    let locale = zql_core::i18n::current_locale();
    tokio::task::spawn_blocking(move || {
        zql_core::i18n::with_locale(locale, || {
            components::import_jre_archive_with_progress(
                &source,
                &root,
                expected_sha256.as_deref(),
                progress.as_ref(),
                cancel.as_ref(),
            )
        })
    })
    .await
    .map_err(|err| ZqlError::internal(crate::i18n::drivers::format_install_java_failed(err)))?
}

pub(crate) async fn import_jre_directory_locked(
    source: PathBuf,
    root: PathBuf,
    progress: Option<tokio::sync::watch::Sender<String>>,
    cancel: Option<CancellationToken>,
) -> ZqlResult<DriverComponentState> {
    let _guard = COMPONENT_INSTALL_LOCK.lock().await;
    let locale = zql_core::i18n::current_locale();
    tokio::task::spawn_blocking(move || {
        zql_core::i18n::with_locale(locale, || {
            components::import_jre_directory_with_progress(
                &source,
                &root,
                progress.as_ref(),
                cancel.as_ref(),
            )
        })
    })
    .await
    .map_err(|err| ZqlError::internal(crate::i18n::drivers::format_install_java_failed(err)))?
}

async fn prepare_components_inner(
    db_type: DbType,
    root: &std::path::Path,
    progress: Option<&tokio::sync::watch::Sender<String>>,
    allow_companion_failure: bool,
) -> ZqlResult<Vec<DriverComponentState>> {
    use crate::i18n::drivers::{DriverMsg, format_create_download_client_failed};
    use zql_core::{DriverComponentKind, DriverComponentStatus, ErrorCode};
    let _guard = COMPONENT_INSTALL_LOCK.lock().await;
    if registry::find_jdbc_agent_jar(root).is_none() {
        return Err(ZqlError::new(
            424,
            ErrorCode::ArtifactFileMissing,
            DriverMsg::MissingBundledJdbcAgent.text(),
        ));
    }
    install_component_rustls_provider();
    let client = reqwest::Client::builder()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_create_download_client_failed(err),
            )
        })?;
    let mut states = Vec::new();
    if registry::find_java_bin(root).is_none() {
        let java = components::ensure_jre_with_progress(&client, root, progress).await?;
        states.push(DriverComponentState {
            component_id: "managed-jre-17".into(),
            version: registry::probe_java_version(&java),
            kind: DriverComponentKind::ManagedJre,
            status: DriverComponentStatus::Ready,
            path: Some(java.display().to_string()),
            sha256: None,
            detail: Some(DriverMsg::InstalledPrivateJavaRuntime.text().into()),
        });
    }
    let jdbc_states = components::prepare_jdbc_components_with_progress(
        &client,
        db_type,
        root,
        progress,
        allow_companion_failure,
    )
    .await?;
    states.extend(jdbc_states);
    Ok(states)
}

/// Factory creating a live `DbSession` for the given `ConnectParams` using ZQL's tiered driver routing.
pub async fn open_session(params: &ConnectParams) -> ZqlResult<Arc<dyn DbSession>> {
    if let Some(sql) = &params.init_sql {
        crate::execution_policy::validate_init_sql(sql, params.db_type, None)?;
    }
    let root = registry::resolve_drivers_root(params.drivers_dir.as_deref());
    if uses_jdbc(params.db_type, &params.jdbc_url, params.driver_mode, &root)
        && registry::find_jdbc_agent_jar(&root).is_some()
        && {
            let jars = registry::collect_jdbc_jars(&root);
            let has_primary = jars
                .iter()
                .any(|path| registry::matches_jdbc_jar(params.db_type, path));
            let has_missing_companions =
                !registry::missing_companion_artifacts(params.db_type, &jars).is_empty();
            if has_primary && !has_missing_companions {
                registry::find_java_bin(&root).is_none()
            } else {
                components::default_maven_artifact(params.db_type).is_some()
            }
        }
    {
        prepare_components_inner(params.db_type, &root, None, true)
            .await
            .map_err(|err| {
                let endpoint = parse_endpoint(params.db_type, &params.jdbc_url)
                    .map(|ep| crate::i18n::drivers::format_endpoint_note(&ep.host, ep.port))
                    .unwrap_or_default();
                ZqlError::new(
                    err.status,
                    err.code,
                    crate::i18n::drivers::format_component_prepare_failed(
                        params.db_type,
                        &endpoint,
                        &err.message,
                    ),
                )
            })?;
    }
    let route = registry::resolve_driver_route(params)?;
    let session: Arc<dyn DbSession> = match route {
        registry::DriverRoute::NativeBuiltin => match params.db_type {
            DbType::Sqlite => Arc::new(sqlite::SqliteSession::connect(params).await?),
            DbType::PostgreSql => {
                #[cfg(feature = "driver-postgres")]
                {
                    Arc::new(postgres::PostgresSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-postgres"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-postgres",
                    ));
                }
            }
            DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql => {
                #[cfg(feature = "driver-mysql")]
                {
                    Arc::new(mysql::MySqlSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-mysql"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-mysql",
                    ));
                }
            }
            DbType::SqlServer => {
                #[cfg(feature = "driver-mssql")]
                {
                    Arc::new(mssql::MsSqlSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-mssql"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-mssql",
                    ));
                }
            }
            DbType::ClickHouse => {
                #[cfg(feature = "driver-clickhouse")]
                {
                    Arc::new(clickhouse::ClickHouseSession::connect(params).await?)
                }
                #[cfg(not(feature = "driver-clickhouse"))]
                {
                    return Err(unsupported::feature_disabled_driver_diagnostic(
                        params.db_type,
                        &params.jdbc_url,
                        "driver-clickhouse",
                    ));
                }
            }
            DbType::H2 => {
                if uses_postgres_wire_protocol(params.db_type, &params.jdbc_url) {
                    #[cfg(feature = "driver-postgres")]
                    {
                        Arc::new(postgres::PostgresSession::connect(params).await?)
                    }
                    #[cfg(not(feature = "driver-postgres"))]
                    {
                        return Err(unsupported::feature_disabled_driver_diagnostic(
                            params.db_type,
                            &params.jdbc_url,
                            "driver-postgres",
                        ));
                    }
                } else {
                    return Err(unsupported::h2_embedded_diagnostic(&params.jdbc_url));
                }
            }
            DbType::Oracle | DbType::OceanBaseOracle | DbType::Dameng => {
                return Err(unsupported::proprietary_driver_diagnostic(
                    params.db_type,
                    &params.jdbc_url,
                ));
            }
        },
        registry::DriverRoute::ExternalBinaryAgent { binary_path } => {
            Arc::new(agent::AgentSession::connect_binary(&binary_path, params).await?)
        }
        registry::DriverRoute::JdbcAgent {
            java_bin,
            agent_jar,
            jdbc_dir,
            extra_jars,
        } => Arc::new(
            agent::AgentSession::connect_jdbc(
                &java_bin,
                &agent_jar,
                &jdbc_dir,
                &extra_jars,
                params,
            )
            .await?,
        ),
    };

    if matches!(
        params.db_type,
        DbType::OceanBaseMySql | DbType::OceanBaseOracle
    ) {
        verify_oceanbase_compatibility_mode(params.db_type, session.as_ref()).await?;
    }

    if let Some(init_sql) = params
        .init_sql
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        for span in SqlSplitter::split_for_classification(init_sql, params.db_type) {
            let stmt = span.sql.as_str();
            session
                .execute_update(
                    stmt,
                    &[],
                    params.connect_timeout_secs,
                    CancellationToken::new(),
                )
                .await
                .map_err(|e| {
                    ZqlError::new(
                        e.status,
                        zql_core::ErrorCode::ConnectionOperationFailed,
                        crate::i18n::drivers::format_init_sql_failed(&e.message),
                    )
                })?;
        }
    }

    if let Some(ns) = params
        .default_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        session.activate_namespace(ns).await?;
    }

    Ok(session)
}

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

/// Append lowercase hexadecimal digits for `bytes` directly into `out` without per-byte allocations.
pub(crate) fn encode_hex_into(out: &mut String, bytes: &[u8]) {
    out.reserve(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0x0f) as usize] as char);
    }
}

/// Encode `bytes` as lowercase hex with a leading prefix (e.g. `"0x"` or `"\\x"`) in a single allocation.
pub(crate) fn encode_hex_prefixed(prefix: &str, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(prefix.len() + bytes.len() * 2);
    out.push_str(prefix);
    encode_hex_into(&mut out, bytes);
    out
}

/// Verify that an OceanBase connection's selected compatibility mode (`OceanBaseMySql` vs
/// `OceanBaseOracle`) matches the actual target tenant compatibility mode (R-12).
pub(crate) async fn verify_oceanbase_compatibility_mode(
    db_type: DbType,
    session: &dyn DbSession,
) -> ZqlResult<()> {
    fn extract_mode_value(res: &RawQueryResult) -> Option<String> {
        let row = res.rows.first()?;
        // `SHOW VARIABLES LIKE ...` returns `(Variable_name, Value)`; single-col queries return `(Value,)`
        let cell = if row.len() >= 2 {
            row.get(1)
        } else {
            row.first()
        }?;
        if cell.is_null() {
            return None;
        }
        let val = cell.as_display_string().trim().to_ascii_uppercase();
        (!val.is_empty()).then_some(val)
    }

    match db_type {
        DbType::OceanBaseMySql => {
            match session
                .execute_query(
                    "SHOW VARIABLES LIKE 'ob_compatibility_mode'",
                    &[],
                    5,
                    5,
                    CancellationToken::new(),
                )
                .await
            {
                Ok(res) => {
                    if let Some(mode) = extract_mode_value(&res)
                        && mode.contains("ORACLE")
                    {
                        return Err(ZqlError::new(
                            400,
                            zql_core::ErrorCode::ConnectionTestFailed,
                            crate::i18n::drivers::format_oceanbase_mode_mismatch(
                                DbType::OceanBaseMySql,
                                "ORACLE",
                            ),
                        ));
                    }
                }
                Err(err) => {
                    let upper = err.message.to_ascii_uppercase();
                    if upper.contains("ORA-") || upper.contains("OBE-") {
                        // Confirm whether the target tenant responds to Oracle compatibility probes
                        if let Ok(res) = session
                            .execute_query(
                                "SELECT COMPATIBILITY_MODE FROM DBA_OB_TENANTS WHERE TENANT_NAME = SYS_CONTEXT('USERENV', 'CON_NAME')",
                                &[],
                                1,
                                5,
                                CancellationToken::new(),
                            )
                            .await
                            && let Some(mode) = extract_mode_value(&res)
                            && mode.contains("ORACLE")
                        {
                            return Err(ZqlError::new(
                                400,
                                zql_core::ErrorCode::ConnectionTestFailed,
                                crate::i18n::drivers::format_oceanbase_mode_mismatch(
                                    DbType::OceanBaseMySql,
                                    "ORACLE",
                                ),
                            ));
                        }
                        if session
                            .execute_query(
                                "SELECT 1 FROM DUAL",
                                &[],
                                1,
                                5,
                                CancellationToken::new(),
                            )
                            .await
                            .is_ok()
                        {
                            return Err(ZqlError::new(
                                400,
                                zql_core::ErrorCode::ConnectionTestFailed,
                                crate::i18n::drivers::format_oceanbase_mode_mismatch(
                                    DbType::OceanBaseMySql,
                                    "ORACLE",
                                ),
                            ));
                        }
                    }
                }
            }
        }
        DbType::OceanBaseOracle => {
            for probe_sql in [
                "SELECT COMPATIBILITY_MODE FROM DBA_OB_TENANTS WHERE TENANT_NAME = SYS_CONTEXT('USERENV', 'CON_NAME')",
                "SELECT VALUE FROM V$OB_PARAMETERS WHERE NAME = 'ob_compatibility_mode'",
            ] {
                if let Ok(res) = session
                    .execute_query(probe_sql, &[], 5, 5, CancellationToken::new())
                    .await
                    && let Some(mode) = extract_mode_value(&res)
                {
                    if mode.contains("MYSQL") {
                        return Err(ZqlError::new(
                            400,
                            zql_core::ErrorCode::ConnectionTestFailed,
                            crate::i18n::drivers::format_oceanbase_mode_mismatch(
                                DbType::OceanBaseOracle,
                                "MYSQL",
                            ),
                        ));
                    }
                    if mode.contains("ORACLE") {
                        return Ok(());
                    }
                }
            }
            // Fallback: if Oracle dictionary views lacked privileges or failed because target is MySQL tenant
            if let Ok(res) = session
                .execute_query(
                    "SHOW VARIABLES LIKE 'ob_compatibility_mode'",
                    &[],
                    5,
                    5,
                    CancellationToken::new(),
                )
                .await
                && let Some(mode) = extract_mode_value(&res)
                && mode.contains("MYSQL")
            {
                return Err(ZqlError::new(
                    400,
                    zql_core::ErrorCode::ConnectionTestFailed,
                    crate::i18n::drivers::format_oceanbase_mode_mismatch(
                        DbType::OceanBaseOracle,
                        "MYSQL",
                    ),
                ));
            }
        }
        _ => {}
    }
    Ok(())
}

#[allow(deprecated)]
fn install_component_rustls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_jdbc_routes_request_components() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        for (db, url, mode, expected) in [
            (DbType::H2, "jdbc:h2:mem:test", DriverMode::Auto, true),
            (
                DbType::H2,
                "jdbc:postgresql://localhost/test",
                DriverMode::Auto,
                !cfg!(feature = "driver-postgres"),
            ),
            (
                DbType::SqlServer,
                "",
                DriverMode::Auto,
                !cfg!(feature = "driver-mssql"),
            ),
            (DbType::SqlServer, "", DriverMode::JdbcAgent, true),
            (DbType::Oracle, "", DriverMode::ExternalAgent, false),
            (DbType::Dameng, "", DriverMode::Native, false),
        ] {
            assert_eq!(uses_jdbc(db, url, mode, &root), expected, "{db:?} {mode:?}");
        }
    }

    #[test]
    fn parses_and_rewrites_urls_for_ssh_tunnel() {
        let ep = parse_endpoint(
            DbType::PostgreSql,
            "jdbc:postgresql://db.internal:5432/prod?sslmode=require",
        )
        .unwrap();
        assert_eq!(ep.host, "db.internal");
        assert_eq!(ep.port, 5432);
        assert_eq!(ep.database, "prod");
        assert_eq!(
            rewrite_url_for_tunnel(
                DbType::PostgreSql,
                "jdbc:postgresql://db.internal:5432/prod",
                40123
            ),
            "jdbc:postgresql://127.0.0.1:40123/prod"
        );

        let ms = parse_endpoint(
            DbType::SqlServer,
            "jdbc:sqlserver://mssql.local:1433;databaseName=erp",
        )
        .unwrap();
        assert_eq!(ms.host, "mssql.local");
        assert_eq!(ms.port, 1433);
        assert_eq!(ms.database, "erp");

        let ora = parse_endpoint(
            DbType::Oracle,
            "jdbc:oracle:thin:@//ora.local:1521/ORCLPDB1",
        )
        .unwrap();
        assert_eq!(ora.host, "ora.local");
        assert_eq!(ora.port, 1521);
        assert_eq!(ora.database, "ORCLPDB1");
    }

    #[test]
    fn encodes_hex_lut_matches_format_bytes() {
        assert_eq!(encode_hex_prefixed("0x", &[]), "0x");
        assert_eq!(
            encode_hex_prefixed("0x", &[0x00, 0x0a, 0x7f, 0xde, 0xad, 0xbe, 0xef, 0xff]),
            "0x000a7fdeadbeefff"
        );
        assert_eq!(encode_hex_prefixed("\\x", &[0x12, 0xab]), "\\x12ab");
        let mut buf = String::from("p:");
        encode_hex_into(&mut buf, &[0x01, 0xfe]);
        assert_eq!(buf, "p:01fe");
    }

    #[cfg(not(all(
        feature = "driver-postgres",
        feature = "driver-mysql",
        feature = "driver-mssql",
        feature = "driver-clickhouse"
    )))]
    #[tokio::test]
    async fn minimal_feature_build_keeps_sqlite_and_returns_501_for_disabled_drivers() {
        let sqlite_params = ConnectParams {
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
        let sess = open_session(&sqlite_params).await.unwrap();
        let res = sess
            .execute_query("SELECT 1", &[], 10, 5, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(res.rows.len(), 1);

        let checks: &[(bool, DbType, &str, &str)] = &[
            (
                cfg!(feature = "driver-postgres"),
                DbType::PostgreSql,
                "jdbc:postgresql://127.0.0.1:5432/demo",
                "driver-postgres",
            ),
            (
                cfg!(feature = "driver-mysql"),
                DbType::MySql,
                "jdbc:mysql://127.0.0.1:3306/demo",
                "driver-mysql",
            ),
            (
                cfg!(feature = "driver-mssql"),
                DbType::SqlServer,
                "jdbc:sqlserver://127.0.0.1:1433;databaseName=demo",
                "driver-mssql",
            ),
            (
                cfg!(feature = "driver-clickhouse"),
                DbType::ClickHouse,
                "jdbc:clickhouse://127.0.0.1:8123/default",
                "driver-clickhouse",
            ),
        ];
        for &(enabled, db_type, url, expected_feature) in checks {
            if enabled {
                continue;
            }
            let params = ConnectParams {
                db_type,
                jdbc_url: url.into(),
                username: "sa".into(),
                password: String::new(),
                default_schema: None,
                init_sql: None,
                connect_timeout_secs: 5,
                driver_mode: DriverMode::Native,
                drivers_dir: None,
                readonly: false,
            };
            let err = match open_session(&params).await {
                Ok(_) => panic!("expected 501 for disabled {db_type:?}"),
                Err(err) => err,
            };
            assert_eq!(err.status, 501, "{db_type:?}");
            assert!(
                err.message.contains(expected_feature),
                "{db_type:?}: {}",
                err.message
            );
            assert_eq!(
                err.details
                    .as_ref()
                    .and_then(|d| d.get("missingFeature"))
                    .and_then(|v| v.as_str()),
                Some(expected_feature)
            );
        }
    }

    #[test]
    fn parses_and_rewrites_edge_case_urls_without_breaking_scheme_ipv6_or_query_at() {
        // Hostname matching scheme substring must not corrupt scheme (P1-13)
        assert_eq!(
            rewrite_url_for_tunnel(DbType::PostgreSql, "jdbc:postgresql://postgres/app", 40123),
            "jdbc:postgresql://127.0.0.1:40123/app"
        );
        assert_eq!(
            rewrite_url_for_tunnel(DbType::MySql, "jdbc:mysql://mysql/app", 40124),
            "jdbc:mysql://127.0.0.1:40124/app"
        );
        // IPv6 host must not leave dangling brackets
        let ipv6 = parse_endpoint(DbType::PostgreSql, "jdbc:postgresql://[::1]:5432/prod").unwrap();
        assert_eq!(ipv6.host, "::1");
        assert_eq!(ipv6.port, 5432);
        assert_eq!(
            rewrite_url_for_tunnel(
                DbType::PostgreSql,
                "jdbc:postgresql://[::1]:5432/prod",
                40125
            ),
            "jdbc:postgresql://127.0.0.1:40125/prod"
        );
        // `@` in query parameters must not split authority (P1-13)
        let with_query_at = parse_endpoint(
            DbType::PostgreSql,
            "jdbc:postgresql://db.internal:5432/prod?applicationName=ops@corp",
        )
        .unwrap();
        assert_eq!(with_query_at.host, "db.internal");
        assert_eq!(with_query_at.port, 5432);
        assert_eq!(with_query_at.database, "prod");
        assert_eq!(
            with_query_at
                .params
                .get("applicationName")
                .map(String::as_str),
            Some("ops@corp")
        );
        assert_eq!(
            rewrite_url_for_tunnel(
                DbType::PostgreSql,
                "jdbc:postgresql://user:pass@postgres/prod?applicationName=ops@corp",
                40126
            ),
            "jdbc:postgresql://user:pass@127.0.0.1:40126/prod?applicationName=ops@corp"
        );
        // ClickHouse HTTPS via `jdbc:clickhouse:https://` and via port 8443 over SSH tunnel (P1-13)
        let ch_https = parse_endpoint(
            DbType::ClickHouse,
            "jdbc:clickhouse:https://ch.internal/analytics",
        )
        .unwrap();
        assert_eq!(ch_https.scheme, "clickhouse:https");
        assert_eq!(ch_https.port, 8443);
        assert!(clickhouse_endpoint_uses_tls(&ch_https));

        let ch_tunnel_8443 = rewrite_url_for_tunnel(
            DbType::ClickHouse,
            "jdbc:clickhouse://ch.internal:8443/analytics",
            40127,
        );
        assert_eq!(
            ch_tunnel_8443,
            "jdbc:clickhouse:https://127.0.0.1:40127/analytics"
        );
        let ch_tunnel_ep = parse_endpoint(DbType::ClickHouse, &ch_tunnel_8443).unwrap();
        assert!(clickhouse_endpoint_uses_tls(&ch_tunnel_ep));
    }

    #[test]
    fn sanitizes_jdbc_url_credentials_across_all_supported_formats() {
        assert_eq!(
            sanitize_jdbc_url_for_display(
                "jdbc:postgresql://alice:s3cr3t@db.local:5432/app?sslmode=require&password=xyz"
            ),
            "jdbc:postgresql://alice:***@db.local:5432/app?sslmode=require&password=***"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display(
                "jdbc:sqlserver://sa:p@ss@mssql.local:1433;databaseName=erp;Password={top;s}}ecret};encrypt=true"
            ),
            "jdbc:sqlserver://sa:***@mssql.local:1433;databaseName=erp;Password=***;encrypt=true"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display("jdbc:oracle:thin:scott/p@ss@//ora.local:1521/ORCLPDB1"),
            "jdbc:oracle:thin:scott/***@//ora.local:1521/ORCLPDB1"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display("jdbc:oracle:oci:scott/Secret99@//ora.local:1521/orcl"),
            "jdbc:oracle:oci:scott/***@//ora.local:1521/orcl"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display(
                "jdbc:mysql://host:3306/db?useSSL=false;password=LeakMe99&foo=1"
            ),
            "jdbc:mysql://host:3306/db?useSSL=false;password=***&foo=1"
        );
        // Oracle tunnel endpoint parsing & rewrite when password itself contains `@`
        let ora_at = parse_endpoint(
            DbType::Oracle,
            "jdbc:oracle:thin:scott/p@ss@//ora.local:1521/ORCLPDB1?app=ops@corp",
        )
        .unwrap();
        assert_eq!(ora_at.host, "ora.local");
        assert_eq!(ora_at.port, 1521);
        assert_eq!(ora_at.database, "ORCLPDB1");
        assert_eq!(
            rewrite_url_for_tunnel(
                DbType::Oracle,
                "jdbc:oracle:thin:scott/p@ss@//ora.local:1521/ORCLPDB1?app=ops@corp",
                40128
            ),
            "jdbc:oracle:thin:scott/p@ss@//127.0.0.1:40128/ORCLPDB1?app=ops@corp"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display("jdbc:oracle:thin:scott/tiger@//ora.local:1521/ORCLPDB1"),
            "jdbc:oracle:thin:scott/***@//ora.local:1521/ORCLPDB1"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display(
                "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(HOST=ora)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=orcl)(PASSWORD=mySecret)))"
            ),
            "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(HOST=ora)(PORT=1521))(CONNECT_DATA=(SERVICE_NAME=orcl)(PASSWORD=***)))"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display(
                "jdbc:mysql://host:3306/db?pwd=123&applicationName=ops@corp"
            ),
            "jdbc:mysql://host:3306/db?pwd=***&applicationName=ops@corp"
        );
        assert_eq!(
            sanitize_jdbc_url_for_display("jdbc:h2:mem:test;USER=sa;PASSWORD=secret"),
            "jdbc:h2:mem:test;USER=sa;PASSWORD=***"
        );
    }

    #[tokio::test]
    async fn oceanbase_compatibility_mode_probe_rejects_mismatched_tenant() {
        struct MockObSession {
            ob_mode: &'static str,
        }

        #[async_trait]
        impl DbSession for MockObSession {
            async fn ping(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn server_info(&self) -> ZqlResult<DatabaseServerInfo> {
                Ok(DatabaseServerInfo {
                    db_type: DbType::OceanBaseMySql,
                    product_name: "OceanBase".into(),
                    product_version: "4.2".into(),
                    driver_name: "mock".into(),
                    current_namespace: None,
                    current_user: None,
                })
            }
            async fn execute_query(
                &self,
                sql: &str,
                _params: &[CellValue],
                _max_rows: usize,
                _timeout_secs: u64,
                _cancel: CancellationToken,
            ) -> ZqlResult<RawQueryResult> {
                if sql.contains("ob_compatibility_mode") || sql.contains("DBA_OB_TENANTS") {
                    let row = if sql.starts_with("SHOW ") {
                        vec![
                            CellValue::String("ob_compatibility_mode".into()),
                            CellValue::String(self.ob_mode.into()),
                        ]
                    } else {
                        vec![CellValue::String(self.ob_mode.into())]
                    };
                    return Ok(RawQueryResult {
                        rows: CellRows::from(vec![row]),
                        ..Default::default()
                    });
                }
                Ok(RawQueryResult::default())
            }
            async fn execute_update(
                &self,
                _sql: &str,
                _params: &[CellValue],
                _t: u64,
                _c: CancellationToken,
            ) -> ZqlResult<i64> {
                Ok(0)
            }
            async fn begin_transaction(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn commit_transaction(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn rollback_transaction(&self) -> ZqlResult<()> {
                Ok(())
            }
            async fn current_namespace(&self) -> ZqlResult<Option<String>> {
                Ok(None)
            }
            async fn activate_namespace(&self, _ns: &str) -> ZqlResult<()> {
                Ok(())
            }
            async fn list_namespaces(&self) -> ZqlResult<Vec<String>> {
                Ok(vec![])
            }
            async fn list_objects(&self, _ns: Option<&str>) -> ZqlResult<Vec<RawObjectSummary>> {
                Ok(vec![])
            }
            async fn inspect_columns(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<ColumnInfo>> {
                Ok(vec![])
            }
            async fn inspect_indexes(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<IndexInfo>> {
                Ok(vec![])
            }
            async fn inspect_foreign_keys(
                &self,
                _ns: Option<&str>,
                _t: &str,
            ) -> ZqlResult<Vec<ForeignKeyInfo>> {
                Ok(vec![])
            }
            async fn inspect_ddl(&self, _ns: Option<&str>, _o: &str) -> ZqlResult<Option<String>> {
                Ok(None)
            }
        }

        let oracle_tenant = MockObSession { ob_mode: "oracle" };
        let mysql_tenant = MockObSession { ob_mode: "mysql" };

        assert!(
            verify_oceanbase_compatibility_mode(DbType::OceanBaseMySql, &mysql_tenant)
                .await
                .is_ok()
        );
        assert!(
            verify_oceanbase_compatibility_mode(DbType::OceanBaseOracle, &oracle_tenant)
                .await
                .is_ok()
        );

        let err1 = verify_oceanbase_compatibility_mode(DbType::OceanBaseMySql, &oracle_tenant)
            .await
            .unwrap_err();
        assert_eq!(err1.code, zql_core::ErrorCode::ConnectionTestFailed);
        assert!(err1.message.contains("ORACLE"));

        let err2 = verify_oceanbase_compatibility_mode(DbType::OceanBaseOracle, &mysql_tenant)
            .await
            .unwrap_err();
        assert_eq!(err2.code, zql_core::ErrorCode::ConnectionTestFailed);
        assert!(err2.message.contains("MYSQL"));
    }

    #[cfg(any(
        feature = "driver-postgres",
        feature = "driver-mysql",
        feature = "driver-mssql",
        feature = "driver-clickhouse"
    ))]
    #[tokio::test]
    async fn driver_url_parse_errors_redact_inline_passwords() {
        let secret = "S3cr3tPass!99";
        let mk = |db_type: DbType, jdbc_url: String| ConnectParams {
            db_type,
            jdbc_url,
            username: "admin".into(),
            password: String::new(),
            default_schema: None,
            init_sql: None,
            connect_timeout_secs: 2,
            driver_mode: zql_core::DriverMode::Native,
            drivers_dir: None,
            readonly: false,
        };

        #[cfg(feature = "driver-postgres")]
        {
            let pg_err = postgres::PostgresSession::connect(&mk(
                DbType::PostgreSql,
                format!("jdbc:postgresql://admin:{secret}@:notaport/db?password={secret}"),
            ))
            .await
            .err()
            .unwrap();
            assert!(
                !pg_err.message.contains(secret),
                "pg leaked: {}",
                pg_err.message
            );
        }

        #[cfg(feature = "driver-mysql")]
        {
            let mysql_err = mysql::MySqlSession::connect(&mk(
                DbType::MySql,
                format!("jdbc:mysql://admin:{secret}@:notaport/db?password={secret}"),
            ))
            .await
            .err()
            .unwrap();
            assert!(
                !mysql_err.message.contains(secret),
                "mysql leaked: {}",
                mysql_err.message
            );
        }

        #[cfg(feature = "driver-mssql")]
        {
            let mssql_err = mssql::MsSqlSession::connect(&mk(
                DbType::SqlServer,
                format!("jdbc:sqlserver://:notaport;user=sa;password={secret}"),
            ))
            .await
            .err()
            .unwrap();
            assert!(
                !mssql_err.message.contains(secret),
                "mssql leaked: {}",
                mssql_err.message
            );
        }

        #[cfg(feature = "driver-clickhouse")]
        {
            let ch_err = clickhouse::ClickHouseSession::connect(&mk(
                DbType::ClickHouse,
                format!("jdbc:clickhouse://admin:{secret}@:notaport/default?password={secret}"),
            ))
            .await
            .err()
            .unwrap();
            assert!(
                !ch_err.message.contains(secret),
                "clickhouse leaked: {}",
                ch_err.message
            );
        }
    }
}
