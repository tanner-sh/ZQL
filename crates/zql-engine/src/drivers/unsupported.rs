use super::parse_endpoint;
use zql_core::{DbType, ErrorCode, ZqlError};

/// Actionable diagnostic when Oracle / OceanBase-Oracle / Dameng native client libraries
/// are not configured in this pure-Rust build.
pub fn proprietary_driver_diagnostic(db_type: DbType, jdbc_url: &str) -> ZqlError {
    let endpoint_note = match parse_endpoint(db_type, jdbc_url) {
        Some(ep) => format!("目标端点 {}:{}（库/服务：{}）已解析。", ep.host, ep.port, ep.database),
        None => format!("连接地址「{jdbc_url}」格式未识别。"),
    };
    let hint = match db_type {
        DbType::Oracle | DbType::OceanBaseOracle => {
            "当前已指定「纯 Rust 原生」模式，内置引擎未直接捆绑 Oracle 协议驱动。请切换驱动模式为「自动」或「通用 JDBC Agent」，并将厂商驱动 JAR 放入 `<ZQL_HOME>/drivers/jdbc/`（或部署独立原生 Agent `zql-agent-oracle`）。"
        }
        DbType::Dameng => {
            "达梦（DM）使用专有网络协议，当前已指定「纯 Rust 原生」模式。请切换驱动模式为「自动」或「通用 JDBC Agent」，并将 `DmJdbcDriver18.jar` 放入 `<ZQL_HOME>/drivers/jdbc/`。"
        }
        _ => "该数据库驱动在当前构建中未启用。",
    };
    ZqlError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format!("{} 驱动未就绪：{} {}", db_type.label(), endpoint_note, hint),
    )
}

/// Actionable diagnostic when an embedded JVM H2 URL (`jdbc:h2:mem:` / `jdbc:h2:file:`) is given.
pub fn h2_embedded_diagnostic(jdbc_url: &str) -> ZqlError {
    ZqlError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format!(
            "H2 嵌入式地址「{jdbc_url}」依赖 JVM 引擎。纯 Rust 版本支持通过 H2 PostgreSQL 兼容协议连接（`jdbc:postgresql://host:5435/db`），或改用内置零依赖的 SQLite（`jdbc:sqlite::memory:`）。"
        ),
    )
}
