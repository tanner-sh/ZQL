//! 11 种数据库方言对应的内嵌产品矢量图标（单色/双层层次 `currentColor` SVG）。
//!
//! 静态内嵌至二进制，不依赖任何外部原生库或运行时文件路径，
//! 在浅色主题、深色主题与 `PROD` 红底警示态下均可自动着色保持高对比度。

use gpui_kit::{Hsla, IntoElement, Styled as _, px, svg};
use zql_core::DbType;

const SVG_POSTGRESQL: &[u8] = include_bytes!("../../../assets/icons/db/postgresql.svg");
const SVG_MYSQL: &[u8] = include_bytes!("../../../assets/icons/db/mysql.svg");
const SVG_MARIADB: &[u8] = include_bytes!("../../../assets/icons/db/mariadb.svg");
const SVG_SQLITE: &[u8] = include_bytes!("../../../assets/icons/db/sqlite.svg");
const SVG_CLICKHOUSE: &[u8] = include_bytes!("../../../assets/icons/db/clickhouse.svg");
const SVG_SQLSERVER: &[u8] = include_bytes!("../../../assets/icons/db/sqlserver.svg");
const SVG_ORACLE: &[u8] = include_bytes!("../../../assets/icons/db/oracle.svg");
const SVG_DAMENG: &[u8] = include_bytes!("../../../assets/icons/db/dameng.svg");
const SVG_OCEANBASE_MYSQL: &[u8] = include_bytes!("../../../assets/icons/db/oceanbase_mysql.svg");
const SVG_OCEANBASE_ORACLE: &[u8] = include_bytes!("../../../assets/icons/db/oceanbase_oracle.svg");
const SVG_H2: &[u8] = include_bytes!("../../../assets/icons/db/h2.svg");

/// 返回指定数据库类型对应的内嵌 SVG 原始字节。
pub const fn db_type_svg_bytes(db_type: DbType) -> &'static [u8] {
    match db_type {
        DbType::PostgreSql => SVG_POSTGRESQL,
        DbType::MySql => SVG_MYSQL,
        DbType::MariaDb => SVG_MARIADB,
        DbType::Sqlite => SVG_SQLITE,
        DbType::ClickHouse => SVG_CLICKHOUSE,
        DbType::SqlServer => SVG_SQLSERVER,
        DbType::Oracle => SVG_ORACLE,
        DbType::Dameng => SVG_DAMENG,
        DbType::OceanBaseMySql => SVG_OCEANBASE_MYSQL,
        DbType::OceanBaseOracle => SVG_OCEANBASE_ORACLE,
        DbType::H2 => SVG_H2,
    }
}

/// 返回指定数据库类型对应的静态资产路径（由桌面端 `ZqlAssets` 提供零拷贝只读字节）。
pub const fn db_type_icon_path(db_type: DbType) -> &'static str {
    match db_type {
        DbType::PostgreSql => "zql/db/postgresql.svg",
        DbType::MySql => "zql/db/mysql.svg",
        DbType::MariaDb => "zql/db/mariadb.svg",
        DbType::Sqlite => "zql/db/sqlite.svg",
        DbType::ClickHouse => "zql/db/clickhouse.svg",
        DbType::SqlServer => "zql/db/sqlserver.svg",
        DbType::Oracle => "zql/db/oracle.svg",
        DbType::Dameng => "zql/db/dameng.svg",
        DbType::OceanBaseMySql => "zql/db/oceanbase_mysql.svg",
        DbType::OceanBaseOracle => "zql/db/oceanbase_oracle.svg",
        DbType::H2 => "zql/db/h2.svg",
    }
}

/// 全部 11 种数据库方言内嵌 SVG 资产 `(path, bytes)` 清单，供 `AssetSource` 静态注册。
pub const ALL_DB_TYPE_SVG_ASSETS: &[(&str, &[u8])] = &[
    ("zql/db/postgresql.svg", SVG_POSTGRESQL),
    ("zql/db/mysql.svg", SVG_MYSQL),
    ("zql/db/mariadb.svg", SVG_MARIADB),
    ("zql/db/sqlite.svg", SVG_SQLITE),
    ("zql/db/clickhouse.svg", SVG_CLICKHOUSE),
    ("zql/db/sqlserver.svg", SVG_SQLSERVER),
    ("zql/db/oracle.svg", SVG_ORACLE),
    ("zql/db/dameng.svg", SVG_DAMENG),
    ("zql/db/oceanbase_mysql.svg", SVG_OCEANBASE_MYSQL),
    ("zql/db/oceanbase_oracle.svg", SVG_OCEANBASE_ORACLE),
    ("zql/db/h2.svg", SVG_H2),
];

/// 按静态资产路径查找内嵌数据库图标 SVG 字节（零拷贝）。
pub fn load_db_type_svg(path: &str) -> Option<&'static [u8]> {
    ALL_DB_TYPE_SVG_ASSETS
        .iter()
        .find_map(|&(p, bytes)| (p == path).then_some(bytes))
}

/// 渲染指定数据库类型的产品矢量图标，自动以 `color` 着色。
/// 通过 `svg().path(...)` 复用应用 `AssetSource`，避免 `svg().data(...)` 每帧对字节哈希与拷贝分配。
pub fn db_type_icon(db_type: DbType, size_px: f32, color: Hsla) -> impl IntoElement {
    svg()
        .path(db_type_icon_path(db_type))
        .w(px(size_px))
        .h(px(size_px))
        .text_color(color)
        .flex_shrink_0()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_11_db_type_svgs_are_valid_and_distinct() {
        let mut seen = std::collections::HashSet::new();
        for &db in DbType::ALL {
            let bytes = db_type_svg_bytes(db);
            let text = std::str::from_utf8(bytes)
                .unwrap_or_else(|e| panic!("invalid utf-8 svg for {db:?}: {e}"));
            assert!(text.contains("<svg"), "{db:?} missing <svg");
            assert!(
                text.contains("viewBox=\"0 0 24 24\""),
                "{db:?} missing 24x24 viewBox"
            );
            assert!(
                text.contains("currentColor"),
                "{db:?} must use currentColor for theme tinting"
            );
            assert!(
                seen.insert(bytes),
                "{db:?} must have a distinct product SVG asset"
            );
        }
        assert_eq!(seen.len(), DbType::ALL.len());
    }
}
