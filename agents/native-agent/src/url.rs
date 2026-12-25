//! JDBC and native URL parsers for Oracle, OceanBase-Oracle, Dameng DM8, and H2.

use crate::i18n::{self, Locale};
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
                if service_name.is_empty() {
                    format!("{host}:{port}")
                } else {
                    format!("//{host}:{port}/{service_name}")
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
        let after_auth = strip_userinfo(path_part);
        let (hp, db) = split_host_path(after_auth);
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
        if let Some((hp, svc)) = without_q.split_once('/') {
            let (host, port) = split_host_port(hp, 1521);
            return Ok(OracleConnectTarget::ServiceName {
                host,
                port,
                service_name: svc.to_string(),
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
        let after_auth = strip_userinfo(path_part);
        let (hp, svc) = split_host_path(after_auth);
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

    Err(i18n::oracle_url_unrecognized(locale, raw_url))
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
        .ok_or_else(|| i18n::dm_url_unrecognized(locale, raw_url))?;

    let (path_part, query_params) = split_query(rest);
    let after_auth = strip_userinfo(path_part);
    let (hp, db) = split_host_path(after_auth);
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
        let after_auth = strip_userinfo(path_part);
        let (hp, db) = split_host_path(after_auth);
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
        let (hp, path) = split_host_path(rest);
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

    Err(i18n::h2_url_unrecognized(locale, raw_url))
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

fn strip_userinfo(s: &str) -> &str {
    s.rsplit_once('@').map(|(_, r)| r).unwrap_or(s)
}

fn split_host_path(s: &str) -> (&str, String) {
    match s.split_once('/') {
        Some((hp, db)) => (hp, db.to_string()),
        None => (s, String::new()),
    }
}

fn split_host_port(hp: &str, default_port: u16) -> (String, u16) {
    if let Some((h, p)) = hp.rsplit_once(':')
        && let Ok(port) = p.trim().parse::<u16>()
    {
        return (h.trim().trim_matches(['[', ']']).to_string(), port);
    }
    (hp.trim().trim_matches(['[', ']']).to_string(), default_port)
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
}
