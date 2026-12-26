//! Trilingual message catalog and dynamic formatters for `zql-dialects`.

use zql_core::DbType;
use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    /// Static trilingual message keys owned by `zql-dialects`.
    pub enum DialectMsg {
        AtLeastOneColumnRequired => (
            "至少需要定义一个字段。",
            "至少需要定義一個欄位。",
            "At least one column must be defined."
        ),
        SqliteAlterPrimaryKeyUnsupported => (
            "SQLite 不支持通过 ALTER TABLE 直接新增、删除或修改主键，请通过重建表（创建新表 -> 迁移数据 -> 重命名）方式调整主键。",
            "SQLite 不支援透過 ALTER TABLE 直接新增、刪除或修改主鍵，請透過重建資料表（建立新資料表 -> 遷移資料 -> 重新命名）方式調整主鍵。",
            "SQLite does not support adding, dropping, or modifying primary keys via ALTER TABLE; rebuild the table (create new table -> copy data -> rename) instead."
        ),
        ClickHouseAlterPrimaryKeyUnsupported => (
            "ClickHouse 不支持通过 ALTER TABLE 直接修改主键，请重新创建表或调整排序键。",
            "ClickHouse 不支援透過 ALTER TABLE 直接修改主鍵，請重新建立資料表或調整排序鍵。",
            "ClickHouse does not support modifying primary keys via ALTER TABLE; recreate the table or adjust the sorting key instead."
        ),
        PushdownNotPageableFallback => (
            "当前结果不支持服务端翻页，筛选与排序仅作用于当前结果。",
            "目前結果不支援伺服器端分頁，篩選與排序僅套用於目前結果。",
            "Server-side pagination is not supported for this result; filtering and sorting apply to the current result only."
        ),
        PushdownCteUnsupportedFallback => (
            "当前数据库不支持把 CTE 包进分页子查询，已退回本地筛选与排序。",
            "目前資料庫不支援將 CTE 包入分頁子查詢，已退回本機篩選與排序。",
            "This database does not support wrapping CTEs in a paginated subquery; falling back to local filtering and sorting."
        ),
    }
}

pub(crate) fn format_column_comments_unsupported(db_type: DbType) -> String {
    let locale = current_locale();
    let db = db_type.label_for(locale);
    match locale {
        Locale::ZhCn => format!("{db} 不支持修改列注释。"),
        Locale::ZhTw => format!("{db} 不支援修改欄位註解。"),
        Locale::En => format!("{db} does not support modifying column comments."),
    }
}

pub(crate) fn format_sqlite_alter_column_unsupported(column_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "SQLite 不支持直接 ALTER COLUMN 修改列「{column_name}」，请通过重建表方式修改列类型、可空性或默认值。"
        ),
        Locale::ZhTw => format!(
            "SQLite 不支援直接以 ALTER COLUMN 修改欄位「{column_name}」，請透過重建資料表方式修改欄位類型、可為空性或預設值。"
        ),
        Locale::En => format!(
            "SQLite does not support ALTER COLUMN on \"{column_name}\"; rebuild the table to change column type, nullability, or default value."
        ),
    }
}

pub(crate) fn format_missing_sql_param(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("缺少 SQL 参数值：:{name}"),
        Locale::ZhTw => format!("缺少 SQL 參數值：:{name}"),
        Locale::En => format!("Missing value for SQL parameter: :{name}"),
    }
}

pub(crate) fn format_pushdown_duplicate_column(label: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("结果中存在同名列「{label}」，筛选与排序已退回当前页本地处理。"),
        Locale::ZhTw => {
            format!("結果中存在同名欄位「{label}」，篩選與排序已退回目前頁面本機處理。")
        }
        Locale::En => format!(
            "Result contains duplicate column name \"{label}\"; falling back to local filtering and sorting on the current page."
        ),
    }
}

pub(crate) fn format_pushdown_between_bounds(column: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{column}」的 BETWEEN 筛选需要两个边界值。"),
        Locale::ZhTw => format!("欄位「{column}」的 BETWEEN 篩選需要兩個邊界值。"),
        Locale::En => {
            format!("BETWEEN filter on column \"{column}\" requires two boundary values.")
        }
    }
}

pub(crate) fn format_pushdown_in_requires_value(column: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{column}」的 IN 筛选至少需要一个值。"),
        Locale::ZhTw => format!("欄位「{column}」的 IN 篩選至少需要一個值。"),
        Locale::En => format!("IN filter on column \"{column}\" requires at least one value."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, with_locale};

    #[test]
    fn dialect_dictionary_is_complete_and_clean() {
        assert_messages_valid(DialectMsg::ALL, DialectMsg::get);
    }

    #[test]
    fn dialect_formatters_produce_clean_english() {
        with_locale(Locale::En, || {
            for s in [
                format_column_comments_unsupported(DbType::Sqlite),
                format_sqlite_alter_column_unsupported("email"),
                format_missing_sql_param("user_id"),
                format_pushdown_duplicate_column("id"),
                format_pushdown_between_bounds("amount"),
                format_pushdown_in_requires_value("status"),
            ] {
                assert!(!s.trim().is_empty());
                assert!(!contains_cjk(&s), "English formatter leaked CJK: {s}");
            }
        });
    }
}
