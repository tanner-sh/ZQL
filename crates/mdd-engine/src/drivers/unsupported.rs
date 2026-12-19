use super::parse_endpoint;
use mdd_core::{DbType, ErrorCode, MddError};

/// Actionable diagnostic when Oracle / OceanBase-Oracle / Dameng native client libraries
/// are not configured in this pure-Rust build.
pub fn proprietary_driver_diagnostic(db_type: DbType, jdbc_url: &str) -> MddError {
    let endpoint_note = match parse_endpoint(db_type, jdbc_url) {
        Some(ep) => format!("目标端点 {}:{}（库/服务：{}）已解析。", ep.host, ep.port, ep.database),
        None => format!("连接地址「{jdbc_url}」格式未识别。"),
    };
    let hint = match db_type {
        DbType::Oracle | DbType::OceanBaseOracle => {
            "当前纯 Rust 原生构建未内置专有 Oracle Instant Client（ODPI-C）动态库。请安装 Oracle Instant Client 并启用 `oracle-odpi` 特性，或通过兼容网关连接。"
        }
        DbType::Dameng => {
            "达梦（DM）使用专有网络协议，当前纯 Rust 原生构建未内置达梦客户端库。请安装达梦 ODBC 驱动并启用 ODBC 桥接特性。"
        }
        _ => "该数据库驱动在当前构建中未启用。",
    };
    MddError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format!("{} 驱动未就绪：{} {}", db_type.label(), endpoint_note, hint),
    )
}

/// Actionable diagnostic when an embedded JVM H2 URL (`jdbc:h2:mem:` / `jdbc:h2:file:`) is given.
pub fn h2_embedded_diagnostic(jdbc_url: &str) -> MddError {
    MddError::new(
        501,
        ErrorCode::ConnectionTestFailed,
        format!(
            "H2 嵌入式地址「{jdbc_url}」依赖 JVM 引擎。纯 Rust 版本支持通过 H2 PostgreSQL 兼容协议连接（`jdbc:postgresql://host:5435/db`），或改用内置零依赖的 SQLite（`jdbc:sqlite::memory:`）。"
        ),
    )
}
