//! JDBC and native URL parsers for Oracle, OceanBase-Oracle, Dameng DM8, and H2.

use crate::i18n::{self, Locale};
use crate::sql_util::format_host_port;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OracleConnectTarget {
    ServiceName {
        host: String,
        port: u16,
        service_name: String,
    },
    Sid {
        host: String,
        port: u16,
        sid: String,
    },
    TnsDescriptor {
        raw: String,
        host: Option<String>,
        port: Option<u16>,
    },
}

impl OracleConnectTarget {
    pub fn host_port(&self) -> Option<(&str, u16)> {
        match self {
            Self::ServiceName { host, port, .. } | Self::Sid { host, port, .. } => {
                Some((host.as_str(), *port))
            }
            Self::TnsDescriptor { host, port, .. } => {
                host.as_deref().map(|h| (h, port.unwrap_or(1521)))
            }
        }
    }

    /// Format into an Oracle Easy Connect string or raw TNS descriptor suitable for OCI `OCILogon2`.
    pub fn to_oci_connect_string(&self) -> String {
        match self {
            Self::ServiceName {
                host,
                port,
                service_name,
            } => {
                let hp = format_host_port(host, *port);
                if service_name.is_empty() {
                    hp
                } else {
                    format!("//{hp}/{service_name}")
                }
            }
            Self::Sid { host, port, sid } => format!(
                "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST={host})(PORT={port}))(CONNECT_DATA=(SID={sid})))"
            ),
            Self::TnsDescriptor { raw, .. } => raw.clone(),
        }
    }

    /// Format into a canonical TNS connect descriptor for the pure-Rust TNS handshake layer.
    pub fn to_tns_descriptor(&self) -> String {
        match self {
            Self::ServiceName {
                host,
                port,
                service_name,
            } => format!(
                "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST={host})(PORT={port}))(CONNECT_DATA=(SERVICE_NAME={service_name})(CID=(PROGRAM=zql-agent-oracle)(HOST=zql)(USER=zql))))"
            ),
            Self::Sid { host, port, sid } => format!(
                "(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST={host})(PORT={port}))(CONNECT_DATA=(SID={sid})(CID=(PROGRAM=zql-agent-oracle)(HOST=zql)(USER=zql))))"
            ),
            Self::TnsDescriptor { raw, .. } => raw.clone(),
        }
    }
}

/// Parse Oracle Thin, TNS descriptor, or OceanBase-Oracle JDBC URLs.
pub fn parse_oracle_url(raw_url: &str) -> Result<OracleConnectTarget, String> {
    parse_oracle_url_for(raw_url, i18n::current_locale())
}

/// Parse Oracle Thin, TNS descriptor, or OceanBase-Oracle JDBC URLs with explicit locale.
pub fn parse_oracle_url_for(raw_url: &str, locale: Locale) -> Result<OracleConnectTarget, String> {
    let url = raw_url.trim();
    if url.is_empty() {
        return Err(i18n::oracle_url_empty(locale).into());
    }
    let stripped = url.strip_prefix("jdbc:").unwrap_or(url);

    // OceanBase URL: `oceanbase://host:port/db` or `oceanbase:oracle://host:port/db`
    if let Some(rest) = stripped
        .strip_prefix("oceanbase:oracle://")
        .or_else(|| stripped.strip_prefix("oceanbase://"))
    {
        let (path_part, _) = split_query(rest);
        let (authority, db) = split_host_path(path_part);
        let hp = strip_userinfo(authority);
        let (host, port) = split_host_port(hp, 2881);
        return Ok(OracleConnectTarget::ServiceName {
            host,
            port,
            service_name: db,
        });
    }

    // Oracle Thin format: `oracle:thin:@...`
    if let Some(rest) = stripped
        .strip_prefix("oracle:thin:@")
        .or_else(|| stripped.strip_prefix("oracle:oci:@"))
    {
        let trimmed = rest.trim();
        if trimmed.starts_with('(') {
            return Ok(OracleConnectTarget::TnsDescriptor {
                raw: trimmed.to_string(),
                host: extract_tns_attr(trimmed, "HOST"),
                port: extract_tns_attr(trimmed, "PORT").and_then(|p| p.parse().ok()),
            });
        }
        let cleaned = trimmed.strip_prefix("//").unwrap_or(trimmed);
        let (without_q, _) = split_query(cleaned);
        if let Some((authority, svc)) = without_q.split_once('/') {
            let hp = strip_userinfo(authority);
            let (host, port) = split_host_port(hp, 1521);
            return Ok(OracleConnectTarget::ServiceName {
                host,
                port,
                service_name: svc.to_string(),
            });
        }
        if let Some(after_open) = without_q.strip_prefix('[')
            && let Some((ipv6, rest)) = after_open.split_once(']')
        {
            let rest = rest.strip_prefix(':').unwrap_or(rest);
            let mut segs = rest.splitn(2, ':');
            let port = segs
                .next()
                .and_then(|p| p.trim().parse::<u16>().ok())
                .unwrap_or(1521);
            let sid = segs.next().unwrap_or("").trim().to_string();
            if !sid.is_empty() {
                return Ok(OracleConnectTarget::Sid {
                    host: ipv6.trim().to_string(),
                    port,
                    sid,
                });
            }
            return Ok(OracleConnectTarget::ServiceName {
                host: ipv6.trim().to_string(),
                port,
                service_name: String::new(),
            });
        }
        let mut segs = without_q.splitn(3, ':');
        let host = segs.next().unwrap_or("localhost").trim().to_string();
        let port = segs
            .next()
            .and_then(|p| p.trim().parse::<u16>().ok())
            .unwrap_or(1521);
        let sid = segs.next().unwrap_or("").trim().to_string();
        if !sid.is_empty() {
            return Ok(OracleConnectTarget::Sid { host, port, sid });
        }
        return Ok(OracleConnectTarget::ServiceName {
            host,
            port,
            service_name: String::new(),
        });
    }

    // Generic `oracle://host:port/service`
    if let Some(rest) = stripped.strip_prefix("oracle://") {
        let (path_part, _) = split_query(rest);
        let (authority, svc) = split_host_path(path_part);
        let hp = strip_userinfo(authority);
        let (host, port) = split_host_port(hp, 1521);
        return Ok(OracleConnectTarget::ServiceName {
            host,
            port,
            service_name: svc,
        });
    }

    if stripped.starts_with('(') {
        return Ok(OracleConnectTarget::TnsDescriptor {
            raw: stripped.to_string(),
            host: extract_tns_attr(stripped, "HOST"),
            port: extract_tns_attr(stripped, "PORT").and_then(|p| p.parse().ok()),
        });
    }

    Err(i18n::oracle_url_unrecognized(locale, &sanitize_url_for_error(raw_url)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmEndpoint {
    pub host: String,
    pub port: u16,
    pub schema: Option<String>,
    pub params: HashMap<String, String>,
}

/// Parse Dameng DM8 URL: `jdbc:dm://host:port[/schema][?k=v&...]` or `dm://host:port`.
pub fn parse_dm_url(raw_url: &str) -> Result<DmEndpoint, String> {
    parse_dm_url_for(raw_url, i18n::current_locale())
}

/// Parse Dameng DM8 URL with explicit locale.
pub fn parse_dm_url_for(raw_url: &str, locale: Locale) -> Result<DmEndpoint, String> {
    let url = raw_url.trim();
    if url.is_empty() {
        return Err(i18n::dm_url_empty(locale).into());
    }
    let stripped = url.strip_prefix("jdbc:").unwrap_or(url);
    let rest = stripped
        .strip_prefix("dm://")
        .or_else(|| stripped.strip_prefix("dameng://"))
        .ok_or_else(|| i18n::dm_url_unrecognized(locale, &sanitize_url_for_error(raw_url)))?;

    let (path_part, query_params) = split_query(rest);
    let (authority, db) = split_host_path(path_part);
    let hp = strip_userinfo(authority);
    let (host, port) = split_host_port(hp, 5236);
    let schema = if !db.is_empty() {
        Some(db)
    } else {
        query_params
            .get("schema")
            .or_else(|| query_params.get("SCHEMA"))
            .cloned()
    };

    Ok(DmEndpoint {
        host,
        port,
        schema,
        params: query_params,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum H2Endpoint {
    /// H2 PostgreSQL Wire Server (`jdbc:postgresql://...`, `postgres://...`, `jdbc:h2:pg://...`).
    PgWire {
        host: String,
        port: u16,
        database: String,
        params: HashMap<String, String>,
    },
    /// H2 native TCP server (`jdbc:h2:tcp://host[:port]/path`).
    TcpServer {
        host: String,
        port: u16,
        path: String,
    },
    /// H2 embedded mode (`jdbc:h2:mem:...`, `jdbc:h2:file:...`, `jdbc:h2:~/...`).
    Embedded {
        mode: String,
        target: String,
    },
}

/// Parse H2 URL into PostgreSQL wire, TCP server, or embedded mode.
pub fn parse_h2_url(raw_url: &str) -> Result<H2Endpoint, String> {
    parse_h2_url_for(raw_url, i18n::current_locale())
}

/// Parse H2 URL into PostgreSQL wire, TCP server, or embedded mode with explicit locale.
pub fn parse_h2_url_for(raw_url: &str, locale: Locale) -> Result<H2Endpoint, String> {
    let url = raw_url.trim();
    if url.is_empty() {
        return Err(i18n::h2_url_empty(locale).into());
    }
    let stripped = url.strip_prefix("jdbc:").unwrap_or(url);
    let lower = stripped.to_ascii_lowercase();

    if lower.starts_with("postgresql://")
        || lower.starts_with("postgres://")
        || lower.starts_with("h2:pg://")
    {
        let after_scheme = stripped
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(stripped);
        let (path_part, params) = split_query(after_scheme);
        let (authority, db) = split_host_path(path_part);
        let hp = strip_userinfo(authority);
        let (host, port) = split_host_port(hp, 5435);
        return Ok(H2Endpoint::PgWire {
            host,
            port,
            database: db,
            params,
        });
    }

    if let Some(rest) = stripped
        .strip_prefix("h2:tcp://")
        .or_else(|| stripped.strip_prefix("h2:ssl://"))
    {
        let (authority, path) = split_host_path(rest);
        let hp = strip_userinfo(authority);
        let (host, port) = split_host_port(hp, 9092);
        return Ok(H2Endpoint::TcpServer { host, port, path });
    }

    if let Some(rest) = stripped.strip_prefix("h2:") {
        let mode = if rest.starts_with("mem:") {
            "mem"
        } else if rest.starts_with("file:") {
            "file"
        } else {
            "embedded"
        };
        return Ok(H2Endpoint::Embedded {
            mode: mode.to_string(),
            target: rest.to_string(),
        });
    }

    Err(i18n::h2_url_unrecognized(locale, &sanitize_url_for_error(raw_url)))
}

/// Redact inline userinfo (`user:pass@`), query/semicolon password parameters, and Oracle
/// inline `user/pass@` or TNS `(PASSWORD=...)` segments before placing a URL into error messages.
pub fn sanitize_url_for_error(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Separate trailing query (?...) and semicolon properties (;...)
    let (base, suffix) = match trimmed.find(['?', ';']) {
        Some(idx) => (&trimmed[..idx], Some(&trimmed[idx..])),
        None => (trimmed, None),
    };

    let sanitized_base = if let Some(scheme_pos) = base.find("://") {
        let prefix = &base[..scheme_pos + 3];
        let rest = &base[scheme_pos + 3..];
        let (authority, path) = match rest.find('/') {
            Some(slash) => (&rest[..slash], &rest[slash..]),
            None => (rest, ""),
        };
        let clean_auth = match authority.rsplit_once('@') {
            Some((_, host_part)) => format!("***@{host_part}"),
            None => authority.to_string(),
        };
        format!("{prefix}{clean_auth}{path}")
    } else if base.to_ascii_lowercase().starts_with("jdbc:oracle:")
        || base.to_ascii_lowercase().starts_with("oracle:")
    {
        // Redact TNS (PASSWORD=...) first so '@' inside TNS passwords cannot skew target detection.
        let tns_redacted = redact_tns_password(base);
        // Locate the last '@' before any TNS descriptor '(' so passwords containing '@' or ':'
        // (e.g. `jdbc:oracle:thin:scott/p:1@ss@//host:1521/ORCL`) are fully redacted.
        let search_end = tns_redacted.find('(').unwrap_or(tns_redacted.len());
        if let Some(at_pos) = tns_redacted[..search_end].rfind('@') {
            let before_at = &tns_redacted[..at_pos];
            let after_at = &tns_redacted[at_pos + 1..];
            let scheme_end = oracle_scheme_prefix_end(before_at);
            let clean_prefix = if scheme_end >= before_at.len() {
                format!("{before_at}@")
            } else {
                format!("{}***@", &before_at[..scheme_end])
            };
            format!("{clean_prefix}{after_at}")
        } else {
            tns_redacted
        }
    } else {
        redact_tns_password(base)
    };

    let Some(raw_suffix) = suffix else {
        return sanitized_base;
    };

    let mut out = sanitized_base;
    let mut start = 0usize;
    let bytes = raw_suffix.as_bytes();
    while start < bytes.len() {
        let delim = raw_suffix[start..].chars().next().unwrap();
        out.push(delim);
        start += delim.len_utf8();
        let next_delim = raw_suffix[start..]
            .find(['&', ';'])
            .map_or(bytes.len(), |rel| start + rel);
        let seg = &raw_suffix[start..next_delim];
        if let Some((k, v)) = seg.split_once('=') {
            let kl = k.trim().to_ascii_lowercase();
            if kl.contains("password")
                || kl.contains("passwd")
                || kl == "pwd"
                || kl.contains("secret")
                || kl.contains("token")
            {
                out.push_str(k);
                out.push_str("=***");
            } else {
                out.push_str(k);
                out.push('=');
                out.push_str(v);
            }
        } else {
            out.push_str(seg);
        }
        start = next_delim;
    }
    out
}

fn oracle_scheme_prefix_end(s: &str) -> usize {
    let lower = s.to_ascii_lowercase();
    let after_oracle = if lower.starts_with("jdbc:oracle:") {
        "jdbc:oracle:".len()
    } else if lower.starts_with("oracle:") {
        "oracle:".len()
    } else {
        return 0;
    };
    match s[after_oracle..].find(':') {
        Some(rel) => after_oracle + rel + 1,
        None => after_oracle,
    }
}

fn redact_tns_password(s: &str) -> String {
    let upper = s.to_ascii_uppercase();
    let mut out = String::with_capacity(s.len());
    let mut i = 0usize;
    while i < s.len() {
        if let Some(rel) = upper[i..].find("(PASSWORD=") {
            let pos = i + rel;
            out.push_str(&s[i..pos]);
            out.push_str("(PASSWORD=***)");
            let after_eq = pos + "(PASSWORD=".len();
            if let Some(close_rel) = s[after_eq..].find(')') {
                i = after_eq + close_rel + 1;
            } else {
                i = s.len();
            }
        } else {
            out.push_str(&s[i..]);
            break;
        }
    }
    out
}

fn split_query(s: &str) -> (&str, HashMap<String, String>) {
    let mut map = HashMap::new();
    let Some((path, q)) = s.split_once('?') else {
        return (s, map);
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && !k.is_empty()
        {
            map.insert(k.to_string(), v.to_string());
        }
    }
    (path, map)
}

fn strip_userinfo(authority: &str) -> &str {
    authority.rsplit_once('@').map(|(_, r)| r).unwrap_or(authority)
}

fn split_host_path(s: &str) -> (&str, String) {
    match s.split_once('/') {
        Some((hp, db)) => (hp, db.to_string()),
        None => (s, String::new()),
    }
}

fn split_host_port(hp: &str, default_port: u16) -> (String, u16) {
    let trimmed = hp.trim();
    if let Some(after_open) = trimmed.strip_prefix('[')
        && let Some((ipv6, rest)) = after_open.split_once(']')
    {
        if let Some(port_str) = rest.strip_prefix(':')
            && let Ok(port) = port_str.trim().parse::<u16>()
        {
            return (ipv6.trim().to_string(), port);
        }
        return (ipv6.trim().to_string(), default_port);
    }
    if let Some((h, p)) = trimmed.rsplit_once(':')
        && !h.contains(':')
        && let Ok(port) = p.trim().parse::<u16>()
    {
        return (h.trim().to_string(), port);
    }
    (trimmed.to_string(), default_port)
}

fn extract_tns_attr(desc: &str, key: &str) -> Option<String> {
    let upper = desc.to_ascii_uppercase();
    let needle = format!("({key}=");
    let start = upper.find(&needle)? + needle.len();
    let rest = &desc[start..];
    let end = rest.find(')')?;
    let val = rest[..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_oracle_and_oceanbase_urls() {
        let svc = parse_oracle_url("jdbc:oracle:thin:@//db.example:1521/ORCLPDB1").unwrap();
        assert_eq!(
            svc,
            OracleConnectTarget::ServiceName {
                host: "db.example".into(),
                port: 1521,
                service_name: "ORCLPDB1".into(),
            }
        );

        let sid = parse_oracle_url("jdbc:oracle:thin:@10.0.0.5:1522:XE").unwrap();
        assert_eq!(
            sid,
            OracleConnectTarget::Sid {
                host: "10.0.0.5".into(),
                port: 1522,
                sid: "XE".into(),
            }
        );

        let ob = parse_oracle_url("jdbc:oceanbase://127.0.0.1:2881/DEMO").unwrap();
        assert_eq!(ob.host_port(), Some(("127.0.0.1", 2881)));

        let tns = parse_oracle_url(
            "jdbc:oracle:thin:@(DESCRIPTION=(ADDRESS=(PROTOCOL=TCP)(HOST=ora.local)(PORT=1526))(CONNECT_DATA=(SERVICE_NAME=PROD)))",
        )
        .unwrap();
        assert_eq!(tns.host_port(), Some(("ora.local", 1526)));
    }

    #[test]
    fn parses_dm_and_h2_urls() {
        let dm = parse_dm_url("jdbc:dm://127.0.0.1:5236/SYSDBA?charset=utf8").unwrap();
        assert_eq!(dm.host, "127.0.0.1");
        assert_eq!(dm.port, 5236);
        assert_eq!(dm.schema.as_deref(), Some("SYSDBA"));

        let h2_pg = parse_h2_url("jdbc:postgresql://localhost:5435/mem:test").unwrap();
        assert!(matches!(h2_pg, H2Endpoint::PgWire { port: 5435, .. }));

        let h2_custom_pg = parse_h2_url("jdbc:h2:pg://127.0.0.1:5435/demo").unwrap();
        assert!(matches!(h2_custom_pg, H2Endpoint::PgWire { port: 5435, .. }));

        let h2_tcp = parse_h2_url("jdbc:h2:tcp://127.0.0.1:9092/~/test").unwrap();
        assert!(matches!(h2_tcp, H2Endpoint::TcpServer { port: 9092, .. }));

        let h2_mem = parse_h2_url("jdbc:h2:mem:testdb;DB_CLOSE_DELAY=-1").unwrap();
        assert!(matches!(h2_mem, H2Endpoint::Embedded { ref mode, .. } if mode == "mem"));
    }

    #[test]
    fn parses_bare_and_bracketed_ipv6_and_at_sign_in_database_path() {
        let dm_v6 = parse_dm_url("jdbc:dm://[::1]/SYSDBA").unwrap();
        assert_eq!(dm_v6.host, "::1");
        assert_eq!(dm_v6.port, 5236);
        assert_eq!(dm_v6.schema.as_deref(), Some("SYSDBA"));

        let dm_v6_port = parse_dm_url("jdbc:dm://[2001:db8::1]:5237/HR").unwrap();
        assert_eq!(dm_v6_port.host, "2001:db8::1");
        assert_eq!(dm_v6_port.port, 5237);

        let ora_v6 = parse_oracle_url("jdbc:oracle:thin:@//[::1]/ORCLPDB1").unwrap();
        assert_eq!(
            ora_v6,
            OracleConnectTarget::ServiceName {
                host: "::1".into(),
                port: 1521,
                service_name: "ORCLPDB1".into(),
            }
        );
        assert_eq!(ora_v6.to_oci_connect_string(), "//[::1]:1521/ORCLPDB1");

        // '@' inside database path must NOT swallow the host
        let pg_at_path = parse_h2_url("jdbc:postgresql://user:pw@db.local:5435/app@v2").unwrap();
        assert_eq!(
            pg_at_path,
            H2Endpoint::PgWire {
                host: "db.local".into(),
                port: 5435,
                database: "app@v2".into(),
                params: HashMap::new(),
            }
        );
    }

    #[test]
    fn error_messages_redact_passwords_and_userinfo() {
        let err1 = parse_oracle_url("unknown://admin:SuperSecret99@db.local:1521/orcl?password=LeakMe&ssl=true")
            .unwrap_err();
        assert!(!err1.contains("SuperSecret99"), "err={err1}");
        assert!(!err1.contains("LeakMe"), "err={err1}");
        assert!(err1.contains("db.local:1521/orcl"), "err={err1}");

        let err2 = parse_dm_url("jdbc:sqlserver://host:1433;user=sa;password=SemicolonSecret;encrypt=true")
            .unwrap_err();
        assert!(!err2.contains("SemicolonSecret"), "err={err2}");

        let sanitized_ora = sanitize_url_for_error("jdbc:oracle:thin:scott/tiger123@//ora.local:1521/ORCL");
        assert!(!sanitized_ora.contains("tiger123"), "sanitized={sanitized_ora}");
        assert!(sanitized_ora.contains("ora.local:1521/ORCL"), "sanitized={sanitized_ora}");

        // Oracle inline passwords containing '@' and ':' must be completely redacted
        let ora_at = sanitize_url_for_error("jdbc:oracle:thin:scott/p:1@ssw@rd@//ora.local:1521/ORCL");
        assert!(!ora_at.contains("scott"), "sanitized={ora_at}");
        assert!(!ora_at.contains("ssw"), "sanitized={ora_at}");
        assert!(!ora_at.contains("rd@"), "sanitized={ora_at}");
        assert_eq!(ora_at, "jdbc:oracle:thin:***@//ora.local:1521/ORCL");

        let ora_tns_at = sanitize_url_for_error(
            "jdbc:oracle:thin:scott/p@ss@(DESCRIPTION=(ADDRESS=(HOST=db.local)(PORT=1521))(PASSWORD=x@y))",
        );
        assert!(!ora_tns_at.contains("p@ss"), "sanitized={ora_tns_at}");
        assert!(!ora_tns_at.contains("x@y"), "sanitized={ora_tns_at}");
        assert!(ora_tns_at.contains("HOST=db.local"), "sanitized={ora_tns_at}");
    }
}
