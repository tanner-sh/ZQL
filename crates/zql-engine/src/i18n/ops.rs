//! Trilingual message catalog and formatters for data editing, import, table design, metadata, and schema objects.

use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale, en_plural};
use zql_core::{DbType, ImportConflictMode, SchemaObjectKind};

zql_core::define_messages! {
    /// Static trilingual message keys for data editing, import, design, metadata, and schema objects.
    pub enum OpsMsg {
        // Data edit & browse
        CannotSerializePagination => (
            "无法序列化分页条件。",
            "無法序列化分頁條件。",
            "Failed to serialize pagination criteria."
        ),
        CursorMismatch => (
            "分页游标与当前表或查询条件不匹配。",
            "分頁游標與目前資料表或查詢條件不符。",
            "Pagination cursor does not match the current table or query criteria."
        ),
        PaginationPrimaryKeyChanged => (
            "分页主键已变化，请重新查询。",
            "分頁主鍵已變更，請重新查詢。",
            "Pagination primary key has changed; please re-run the query."
        ),
        EditDisabledReadonly => (
            "只读连接不允许编辑表数据。",
            "唯讀連線不允許編輯資料表資料。",
            "Inline table editing is disabled on read-only connections."
        ),
        EditDisabledClickHouse => (
            "ClickHouse 不支持事务性行内编辑，已禁用编辑。",
            "ClickHouse 不支援交易式行內編輯，已停用編輯。",
            "ClickHouse does not support transactional inline row editing; editing is disabled."
        ),
        EditDisabledNoPrimaryKey => (
            "该表没有主键，无法安全定位行，已禁用编辑。",
            "該資料表沒有主鍵，無法安全定位資料列，已停用編輯。",
            "This table has no primary key to safely locate rows; editing is disabled."
        ),
        RowLocatorMismatchCurrentTable => (
            "行定位令牌与当前表不匹配。",
            "資料列定位權杖與目前資料表不符。",
            "Row locator token does not match the current table."
        ),
        DeleteConflict => (
            "删除冲突：目标行已不存在或已被修改。",
            "刪除衝突：目標資料列已不存在或已被修改。",
            "Delete conflict: the target row no longer exists or has been modified."
        ),
        ExportReadonlySingleQueryOnly => (
            "导出仅接受单条只读查询语句。",
            "匯出僅接受單一唯讀查詢陳述式。",
            "Export only accepts a single read-only query statement."
        ),
        ExportCancelled => (
            "导出已取消。",
            "匯出已取消。",
            "Export was cancelled."
        ),
        RowLocatorMismatchTargetTable => (
            "行定位令牌与目标表不匹配。",
            "資料列定位權杖與目標資料表不符。",
            "Row locator token does not match the target table."
        ),
        RowLocatorMissingPrimaryKey => (
            "行定位令牌缺少主键值。",
            "資料列定位權杖缺少主鍵值。",
            "Row locator token is missing primary key values."
        ),
        OpInsertRow => ("新增行", "新增資料列", "Inserted row"),
        OpUpdateRow => ("更新行", "更新資料列", "Updated row"),

        // Table design
        StaleTableDesign => (
            "表结构已被其他会话修改，请刷新设计稿后再提交。",
            "資料表結構已被其他工作階段修改，請重新整理設計稿後再提交。",
            "Table schema was modified by another session; refresh the table designer before submitting."
        ),
        TablePropertiesMysqlOnly => (
            "表属性修改仅支持 MySQL / MariaDB / OceanBase(MySQL)。",
            "資料表屬性修改僅支援 MySQL / MariaDB / OceanBase(MySQL)。",
            "Modifying table properties is only supported for MySQL / MariaDB / OceanBase (MySQL)."
        ),
        InvalidMysqlTableOptions => (
            "引擎、字符集或排序规则不合法。",
            "引擎、字元集或排序規則不合法。",
            "Invalid storage engine, character set, or collation."
        ),
        InvalidAutoIncrementOrComment => (
            "自增值或表注释不合法。",
            "自動遞增值或資料表註解不合法。",
            "Invalid AUTO_INCREMENT value or table comment."
        ),
        MysqlIdentEngine => (
            "存储引擎 (ENGINE)",
            "儲存引擎 (ENGINE)",
            "storage engine (ENGINE)"
        ),
        MysqlIdentCharset => (
            "字符集 (CHARSET)",
            "字元集 (CHARSET)",
            "character set (CHARSET)"
        ),
        MysqlIdentCollate => (
            "排序规则 (COLLATE)",
            "排序規則 (COLLATE)",
            "collation (COLLATE)"
        ),

        // Data import
        SqlImportNotUtf8 => (
            "SQL 导入文件不是有效的 UTF-8 文本。",
            "SQL 匯入檔案不是有效的 UTF-8 文字。",
            "SQL import file is not valid UTF-8 text."
        ),
        JsonImportMustBeObjectArray => (
            "JSON 导入必须是对象数组。",
            "JSON 匯入必須為物件陣列。",
            "JSON import payload must be an array of objects."
        ),

        // Metadata
        RowCountTimeout => (
            "统计表行数超时，大表请改用估算值。",
            "統計資料表列數逾時，大型資料表請改用估算值。",
            "Table row count timed out; use the estimated row count for large tables."
        ),
        MysqlPropertiesConnectionOnly => (
            "表属性管理仅支持 MySQL / MariaDB / OceanBase(MySQL) 连接。",
            "資料表屬性管理僅支援 MySQL / MariaDB / OceanBase(MySQL) 連線。",
            "Table properties management is only supported for MySQL / MariaDB / OceanBase (MySQL) connections."
        ),
        OracleStoragePanelOnly => (
            "存储与分区面板仅支持 Oracle / 达梦 / OceanBase(Oracle) 连接。",
            "儲存與分區面板僅支援 Oracle / 達夢 / OceanBase(Oracle) 連線。",
            "Storage and partitions inspection is only supported for Oracle / Dameng / OceanBase (Oracle) connections."
        ),
        DialectStoragePartitionUnsupported => (
            "当前方言暂不支持表存储与分区检查。",
            "目前方言暫不支援資料表儲存與分區檢查。",
            "The current dialect does not support table storage and partition inspection."
        ),

        // Schema objects
        ObjectDdlEmpty => (
            "对象定义 DDL 不能为空。",
            "物件定義 DDL 不能為空。",
            "Object definition DDL cannot be empty."
        ),
        DropTriggerRequiresTable => (
            "删除该触发器需要所属表名（请提供 target_table 或使用 `table.trigger` 格式）。",
            "刪除此觸發程序需要所屬資料表名稱（請提供 target_table 或使用 `table.trigger` 格式）。",
            "Dropping this trigger requires its owning table name (provide target_table or use `table.trigger` format)."
        ),
        DropObjectKindUnsupported => (
            "当前方言不支持删除该对象类型。",
            "目前方言不支援刪除該物件類型。",
            "The current dialect does not support dropping this object kind."
        ),
        RefreshMaterializedViewUnsupported => (
            "当前方言不支持刷新该物化视图。",
            "目前方言不支援重新整理該實體化檢視表。",
            "The current dialect does not support refreshing this materialized view."
        ),
        EnableTriggerUnsupported => (
            "当前方言不支持启用该触发器（或缺少所属表名）。",
            "目前方言不支援啟用該觸發程序（或缺少所屬資料表名稱）。",
            "The current dialect does not support enabling this trigger (or the owning table name is missing)."
        ),
        DisableTriggerUnsupported => (
            "当前方言不支持禁用该触发器（或缺少所属表名）。",
            "目前方言不支援停用該觸發程序（或缺少所屬資料表名稱）。",
            "The current dialect does not support disabling this trigger (or the owning table name is missing)."
        ),
        ObjectLifecycleOpUnsupported => (
            "不支持的对象生命周期操作。",
            "不支援的物件生命週期操作。",
            "Unsupported schema object lifecycle operation."
        ),
        ObjectLifecycleDdlRequired => (
            "对象创建或替换仅允许执行 DDL 定义语句，不允许夹带查询、DML 或其他非 DDL 语句。",
            "物件建立或取代僅允許執行 DDL 定義陳述式，不允許夾帶查詢、DML 或其他非 DDL 陳述式。",
            "Object create/replace lifecycle only accepts DDL definition statements; queries, DML, or other non-DDL statements are forbidden."
        ),
    }
}

// ── Data edit formatters ─────────────────────────────────────────────────────

pub(crate) fn format_update_conflict(affected: i64) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("更新冲突：目标行已被其他会话修改或删除（影响行数 {affected}），请刷新后重试。")
        }
        Locale::ZhTw => format!(
            "更新衝突：目標資料列已被其他工作階段修改或刪除（影響列數 {affected}），請重新整理後重試。"
        ),
        Locale::En => format!(
            "Update conflict: the target row was modified or deleted by another session (affected {affected} {}); refresh and retry.",
            en_plural(affected.unsigned_abs(), "row", "rows")
        ),
    }
}

pub(crate) fn format_commit_changes_exceeded(total_changes: usize, max_changes: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("单次提交变更总数（{total_changes}）超过上限 {max_changes} 条，请分批提交。")
        }
        Locale::ZhTw => {
            format!("單次提交變更總數（{total_changes}）超過上限 {max_changes} 筆，請分批提交。")
        }
        Locale::En => format!(
            "Total staged changes ({total_changes}) exceed the single-commit limit of {max_changes}; please commit in smaller batches."
        ),
    }
}

pub(crate) fn format_unknown_column_in_change(op: OpsMsg, col_name: &str) -> String {
    let loc = current_locale();
    let op_label = op.get(loc);
    match loc {
        Locale::ZhCn => format!("{op_label}包含目标表不存在的列名「{col_name}」。"),
        Locale::ZhTw => format!("{op_label}包含目標資料表不存在的欄位名稱「{col_name}」。"),
        Locale::En => format!(
            "{op_label} contains column \"{col_name}\" which does not exist in the target table."
        ),
    }
}

pub(crate) fn format_binary_column_not_editable(col_name: &str, type_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("列「{col_name}」类型为 {type_name}（二进制/BLOB 列），不支持行内直接编辑。")
        }
        Locale::ZhTw => format!(
            "欄位「{col_name}」類型為 {type_name}（二進位/BLOB 欄位），不支援行內直接編輯。"
        ),
        Locale::En => format!(
            "Column \"{col_name}\" has type {type_name} (binary/BLOB column) and does not support inline editing."
        ),
    }
}

pub(crate) fn format_filter_parse_integer(col_name: &str, raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{col_name}」为整数类型，无法将筛选值「{raw}」解析为整数。"),
        Locale::ZhTw => format!("欄位「{col_name}」為整數類型，無法將篩選值「{raw}」解析為整數。"),
        Locale::En => format!(
            "Column \"{col_name}\" is an integer type; cannot parse filter value \"{raw}\" as an integer."
        ),
    }
}

pub(crate) fn format_filter_parse_float(col_name: &str, raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{col_name}」为浮点类型，无法将筛选值「{raw}」解析为数值。"),
        Locale::ZhTw => {
            format!("欄位「{col_name}」為浮點數類型，無法將篩選值「{raw}」解析為數值。")
        }
        Locale::En => format!(
            "Column \"{col_name}\" is a floating-point type; cannot parse filter value \"{raw}\" as a number."
        ),
    }
}

pub(crate) fn format_filter_parse_decimal(col_name: &str, raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("列「{col_name}」为精确数值类型，无法将筛选值「{raw}」解析为有效数值。")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」為精確數值類型，無法將篩選值「{raw}」解析為有效數值。")
        }
        Locale::En => format!(
            "Column \"{col_name}\" is a decimal type; cannot parse filter value \"{raw}\" as a valid number."
        ),
    }
}

pub(crate) fn format_filter_parse_boolean(col_name: &str, raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "列「{col_name}」为布尔类型，无法将筛选值「{raw}」解析为布尔值（支持 true/false/1/0）。"
        ),
        Locale::ZhTw => format!(
            "欄位「{col_name}」為布林類型，無法將篩選值「{raw}」解析為布林值（支援 true/false/1/0）。"
        ),
        Locale::En => format!(
            "Column \"{col_name}\" is a boolean type; cannot parse filter value \"{raw}\" as a boolean (supported: true/false/1/0)."
        ),
    }
}

pub(crate) fn format_filter_between_bounds(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{col_name}」的 BETWEEN 筛选需要两个边界值。"),
        Locale::ZhTw => format!("欄位「{col_name}」的 BETWEEN 篩選需要兩個邊界值。"),
        Locale::En => {
            format!("BETWEEN filter on column \"{col_name}\" requires two boundary values.")
        }
    }
}

pub(crate) fn format_filter_in_requires_value(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{col_name}」的 IN 筛选至少需要一个值。"),
        Locale::ZhTw => format!("欄位「{col_name}」的 IN 篩選至少需要一個值。"),
        Locale::En => format!("IN filter on column \"{col_name}\" requires at least one value."),
    }
}

// ── Design formatters ────────────────────────────────────────────────────────

pub(crate) fn format_invalid_mysql_ident_value(label: OpsMsg, value: &str) -> String {
    let loc = current_locale();
    let lbl = label.get(loc);
    match loc {
        Locale::ZhCn => format!("无效的 MySQL {lbl} 值「{value}」：仅允许字母、数字和下划线。"),
        Locale::ZhTw => format!("無效的 MySQL {lbl} 值「{value}」：僅允許字母、數字與底線。"),
        Locale::En => format!(
            "Invalid MySQL {lbl} value \"{value}\": only letters, digits, and underscores are allowed."
        ),
    }
}

// ── Import formatters ────────────────────────────────────────────────────────

pub(crate) fn format_xlsx_row_column_mismatch(
    row_1based: usize,
    actual: usize,
    expected: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("XLSX 第 {row_1based} 数据行列数（{actual}）与表头列数（{expected}）不一致。")
        }
        Locale::ZhTw => format!(
            "XLSX 第 {row_1based} 筆資料列欄位數（{actual}）與表頭欄位數（{expected}）不符。"
        ),
        Locale::En => format!(
            "XLSX data row {row_1based} has {actual} {}, but header has {expected}.",
            en_plural(actual, "column", "columns")
        ),
    }
}

pub(crate) fn format_import_conflict_unsupported(
    db_type: DbType,
    mode: ImportConflictMode,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 不支持导入冲突策略 {mode:?}（或目标表缺少主键）。"),
        Locale::ZhTw => format!("{db} 不支援匯入衝突策略 {mode:?}（或目標資料表缺少主鍵）。"),
        Locale::En => format!(
            "{db} does not support import conflict mode {mode:?} (or the target table lacks a primary key)."
        ),
    }
}

pub(crate) fn format_import_empty_header(col_1based: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导入文件第 {col_1based} 列表头为空，请检查表头定义。"),
        Locale::ZhTw => format!("匯入檔案第 {col_1based} 欄表頭為空，請檢查表頭定義。"),
        Locale::En => format!(
            "Import file header column #{col_1based} is empty; please check the header row."
        ),
    }
}

pub(crate) fn format_import_duplicate_header(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导入文件包含重复表头列「{name}」。"),
        Locale::ZhTw => format!("匯入檔案包含重複表頭欄位「{name}」。"),
        Locale::En => format!("Import file contains duplicate header column \"{name}\"."),
    }
}

pub(crate) fn format_import_unknown_columns(unknown: &[&str]) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导入文件包含目标表不存在的列：{}。", unknown.join("、")),
        Locale::ZhTw => format!(
            "匯入檔案包含目標資料表不存在的欄位：{}。",
            unknown.join("、")
        ),
        Locale::En => format!(
            "Import file contains {} not found in the target table: {}.",
            en_plural(unknown.len(), "a column", "columns"),
            unknown.join(", ")
        ),
    }
}

pub(crate) fn format_import_row_column_mismatch(
    row_1based: usize,
    actual: usize,
    expected: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "导入文件第 {row_1based} 数据行列数（{actual}）与表头列数（{expected}）不一致。"
        ),
        Locale::ZhTw => format!(
            "匯入檔案第 {row_1based} 筆資料列欄位數（{actual}）與表頭欄位數（{expected}）不符。"
        ),
        Locale::En => format!(
            "Import data row {row_1based} has {actual} {}, but header has {expected}.",
            en_plural(actual, "column", "columns")
        ),
    }
}

pub(crate) fn format_csv_header_parse_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 CSV 表头失败：{err}"),
        Locale::ZhTw => format!("解析 CSV 表頭失敗：{err}"),
        Locale::En => format!("Failed to parse CSV header: {err}"),
    }
}

pub(crate) fn format_csv_row_parse_failed(row_1based: usize, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 CSV 第 {row_1based} 行失败：{err}"),
        Locale::ZhTw => format!("解析 CSV 第 {row_1based} 列失敗：{err}"),
        Locale::En => format!("Failed to parse CSV row {row_1based}: {err}"),
    }
}

pub(crate) fn format_csv_row_column_mismatch(
    row_1based: usize,
    actual: usize,
    expected: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("CSV 第 {row_1based} 数据行列数（{actual}）与表头列数（{expected}）不一致。")
        }
        Locale::ZhTw => format!(
            "CSV 第 {row_1based} 筆資料列欄位數（{actual}）與表頭欄位數（{expected}）不符。"
        ),
        Locale::En => format!(
            "CSV data row {row_1based} has {actual} {}, but header has {expected}.",
            en_plural(actual, "column", "columns")
        ),
    }
}

pub(crate) fn format_json_import_parse_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析 JSON 导入文件失败：{err}"),
        Locale::ZhTw => format!("解析 JSON 匯入檔案失敗：{err}"),
        Locale::En => format!("Failed to parse JSON import file: {err}"),
    }
}

pub(crate) fn format_json_element_not_object(item_1based: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 导入第 {item_1based} 条元素不是 JSON 对象。"),
        Locale::ZhTw => format!("JSON 匯入第 {item_1based} 筆元素不是 JSON 物件。"),
        Locale::En => format!("JSON import item #{item_1based} is not a JSON object."),
    }
}

pub(crate) fn format_json_record_field_mismatch(
    item_1based: usize,
    actual: usize,
    expected: usize,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "JSON 导入第 {item_1based} 条记录字段数（{actual}）与表头列数（{expected}）不一致。"
        ),
        Locale::ZhTw => format!(
            "JSON 匯入第 {item_1based} 筆記錄欄位數（{actual}）與表頭欄位數（{expected}）不符。"
        ),
        Locale::En => format!(
            "JSON import record #{item_1based} has {actual} {}, but header has {expected}.",
            en_plural(actual, "field", "fields")
        ),
    }
}

// ── Metadata & schema objects formatters ─────────────────────────────────────

pub(crate) fn format_oracle_table_storage_not_found(table: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("未找到表「{table}」的存储元数据，请确认表名与当前账号的 ALL_TABLES 权限。")
        }
        Locale::ZhTw => format!(
            "找不到資料表「{table}」的儲存中繼資料，請確認資料表名稱與目前帳號的 ALL_TABLES 權限。"
        ),
        Locale::En => format!(
            "Storage metadata for table \"{table}\" was not found; verify the table name and ALL_TABLES privileges."
        ),
    }
}

pub(crate) fn format_db_unsupported_object_kind(db_type: DbType, kind: SchemaObjectKind) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    let obj = kind.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 不支持 {obj} 对象。"),
        Locale::ZhTw => format!("{db} 不支援 {obj} 物件。"),
        Locale::En => format!("{db} does not support {obj} objects."),
    }
}

pub(crate) fn format_db_unsupported_object_source(
    db_type: DbType,
    kind: SchemaObjectKind,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    let obj = kind.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 不支持查看 {obj} 源码。"),
        Locale::ZhTw => format!("{db} 不支援檢視 {obj} 原始碼。"),
        Locale::En => format!("{db} does not support viewing {obj} source code."),
    }
}

pub(crate) fn format_db_unsupported_create_object(
    db_type: DbType,
    kind: SchemaObjectKind,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    let obj = kind.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 不支持创建 {obj}。"),
        Locale::ZhTw => format!("{db} 不支援建立 {obj}。"),
        Locale::En => format!("{db} does not support creating {obj}."),
    }
}

// ── Streaming export formatters ──────────────────────────────────────────────

pub(crate) fn format_export_create_dir_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建导出目录失败：{err}"),
        Locale::ZhTw => format!("建立匯出目錄失敗：{err}"),
        Locale::En => format!("Failed to create export directory: {err}"),
    }
}

pub(crate) fn format_export_create_tmp_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建导出临时文件失败：{err}"),
        Locale::ZhTw => format!("建立匯出暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to create temporary export file: {err}"),
    }
}

pub(crate) fn format_export_flush_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新导出文件缓冲区失败：{err}"),
        Locale::ZhTw => format!("重新整理匯出檔案緩衝區失敗：{err}"),
        Locale::En => format!("Failed to flush export file buffer: {err}"),
    }
}

pub(crate) fn format_export_finalize_tmp_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("落盘导出临时文件失败：{err}"),
        Locale::ZhTw => format!("寫入匯出暫存檔案失敗：{err}"),
        Locale::En => format!("Failed to finalize temporary export file: {err}"),
    }
}

pub(crate) fn format_export_rename_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("原子写入导出文件失败：{err}"),
        Locale::ZhTw => format!("原子寫入匯出檔案失敗：{err}"),
        Locale::En => format!("Failed to atomically write export file: {err}"),
    }
}

pub(crate) fn format_export_write_data_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入导出数据失败：{err}"),
        Locale::ZhTw => format!("寫入匯出資料失敗：{err}"),
        Locale::En => format!("Failed to write export data: {err}"),
    }
}

pub(crate) fn format_export_json_write_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 导出写入失败：{err}"),
        Locale::ZhTw => format!("JSON 匯出寫入失敗：{err}"),
        Locale::En => format!("Failed to write JSON export: {err}"),
    }
}

pub(crate) fn format_export_json_key_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 键序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 鍵序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON key: {err}"),
    }
}

pub(crate) fn format_export_json_num_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 数值序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 數值序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON number: {err}"),
    }
}

pub(crate) fn format_export_json_float_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 浮点序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 浮點數序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON float: {err}"),
    }
}

pub(crate) fn format_export_json_str_failed(err: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("JSON 字符串序列化失败：{err}"),
        Locale::ZhTw => format!("JSON 字串序列化失敗：{err}"),
        Locale::En => format!("Failed to serialize JSON string: {err}"),
    }
}

pub(crate) fn format_invalid_mssql_param_name(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "无效的 SQL Server 存储过程参数名「{name}」：仅允许可选前导 @ 后接 ASCII 字母、数字或下划线。"
        ),
        Locale::ZhTw => format!(
            "無效的 SQL Server 預存程序參數名稱「{name}」：僅允許選用前導 @ 後接 ASCII 字母、數字或底線。"
        ),
        Locale::En => format!(
            "Invalid SQL Server routine parameter name \"{name}\": only an optional leading @ followed by ASCII letters, digits, or underscores is allowed."
        ),
    }
}

pub(crate) fn format_invalid_routine_identifier(detail: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的例程或 Schema 标识符：{detail}"),
        Locale::ZhTw => format!("無效的常式或 Schema 識別碼：{detail}"),
        Locale::En => format!("Invalid routine or schema identifier: {detail}"),
    }
}

pub(crate) fn format_table_design_unsupported(db_type: DbType) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!("{db} 暂不支持可视化表结构设计与修改。"),
        Locale::ZhTw => format!("{db} 暫不支援視覺化資料表結構設計與修改。"),
        Locale::En => format!("{db} does not support visual table design operations."),
    }
}

pub(crate) fn format_empty_string_non_char_column(col_name: &str, type_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "列「{col_name}」（类型 {type_name}）为非字符类型，不能写入空字符串，请改用 NULL 或填写有效值。"
        ),
        Locale::ZhTw => format!(
            "欄位「{col_name}」（類型 {type_name}）為非字元類型，不能寫入空字串，請改用 NULL 或填寫有效值。"
        ),
        Locale::En => format!(
            "Column \"{col_name}\" (type {type_name}) is a non-character column and cannot accept an empty string; use NULL or a valid value."
        ),
    }
}

pub(crate) fn format_binary_storage_type_ambiguous(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("列「{col_name}」缺少二进制/文本存储类型快照，请刷新表数据后重试。")
        }
        Locale::ZhTw => {
            format!("欄位「{col_name}」缺少二進位/文字儲存類型快照，請重新整理資料表後重試。")
        }
        Locale::En => format!(
            "Column \"{col_name}\" is missing binary/text storage-type metadata; refresh the table data and retry."
        ),
    }
}

pub(crate) fn format_invalid_binary_snapshot_value(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列「{col_name}」的二进制快照值格式无效，请刷新表数据后重试。"),
        Locale::ZhTw => {
            format!("欄位「{col_name}」的二進位快照值格式無效，請重新整理資料表後重試。")
        }
        Locale::En => format!(
            "Column \"{col_name}\" has an invalid binary snapshot value; refresh the table data and retry."
        ),
    }
}

pub(crate) fn format_import_integer_out_of_range(
    row_1based: usize,
    col_name: &str,
    type_name: &str,
    value: &str,
    db_type: DbType,
) -> String {
    let loc = current_locale();
    let db = db_type.label_for(loc);
    match loc {
        Locale::ZhCn => format!(
            "导入第 {row_1based} 行列「{col_name}」（{db} {type_name}）的值「{value}」超出整数范围。"
        ),
        Locale::ZhTw => format!(
            "匯入第 {row_1based} 列欄位「{col_name}」（{db} {type_name}）的值「{value}」超出整數範圍。"
        ),
        Locale::En => format!(
            "Import row {row_1based} column \"{col_name}\" ({db} {type_name}) value \"{value}\" is out of integer range."
        ),
    }
}
