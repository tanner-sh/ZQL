//! Trilingual messages and formatters for schema diff, data diff, schema snapshots,
//! data transfer, full-schema data search, and batch schema DDL export.

use std::fmt::{Debug, Display};
use zql_core::i18n::{Locale, current_locale, en_plural};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum DiffSide {
    Source,
    Target,
}

zql_core::define_messages! {
    /// Static trilingual message keys for diff, snapshot, transfer, search, and export services.
    pub enum DiffTransferMsg {
        SchemaDiffTooManyTables => (
            "单次结构对比最多支持 500 张表。",
            "單次結構比對最多支援 500 張資料表。",
            "Schema diff supports at most 500 tables per comparison."
        ),
        SchemaDiffTargetOnlyTable => (
            "仅存在于目标端",
            "僅存在於目標端",
            "Exists only in target"
        ),
        SnapshotDriftTableRemoved => (
            "当前结构较基线已删除表",
            "目前結構較基線已刪除資料表",
            "Table dropped since baseline"
        ),
        DiffNoneValue => (
            "<无>",
            "<無>",
            "<none>"
        ),
        DataDiffNoKey => (
            "数据对比要求源表与目标表均具有主键。",
            "資料比對要求來源資料表與目標資料表皆具有主鍵。",
            "Data diff requires both source and target tables to have primary keys."
        ),
        DataDiffDuplicateKeyParam => (
            "比对键不能重复。",
            "比對鍵不能重複。",
            "Comparison key columns cannot contain duplicates."
        ),
        DataDiffMemoryLimitWithScript => (
            "数据对比内存预算已达上限（64 MiB，含同步脚本），请缩小对比范围。",
            "資料比對記憶體預算已達上限（64 MiB，含同步指令碼），請縮小比對範圍。",
            "Data diff memory budget reached (64 MiB including sync script); please narrow the comparison scope."
        ),
        DataDiffMemoryLimit => (
            "数据对比内存预算已达上限（64 MiB），请缩小对比范围。",
            "資料比對記憶體預算已達上限（64 MiB），請縮小比對範圍。",
            "Data diff memory budget reached (64 MiB); please narrow the comparison scope."
        ),
        DataDiffNullKey => (
            "比对键包含空值，无法安全生成同步 SQL。",
            "比對鍵包含空值，無法安全產生同步 SQL。",
            "Comparison key contains NULL values; cannot safely generate sync SQL."
        ),
        DataDiffSerializeKeyFailed => (
            "无法序列化比对键。",
            "無法序列化比對鍵。",
            "Failed to serialize comparison key."
        ),
        DataDiffKeyCollisionSuppressed => (
            "检测到源端与目标端主键值在目标比较语义下存在冲突或歧义，已停止生成自动同步脚本以避免互相冲突的语句。",
            "偵測到來源端與目標端主鍵值在目標比對語意下存在衝突或歧義，已停止產生自動同步指令碼以避免互相衝突的陳述式。",
            "Detected ambiguous or conflicting source/target primary key values under target comparison semantics; automatic sync script generation was suppressed."
        ),
        SnapshotScheduledLabel => (
            "定时快照",
            "排程快照",
            "Scheduled Snapshot"
        ),
        SnapshotBaselineWrongConnection => (
            "基线快照不属于当前连接。",
            "基線快照不屬於目前連線。",
            "Baseline snapshot does not belong to this connection."
        ),
        SnapshotDifferentScope => (
            "两个快照应来自同一连接及命名空间。",
            "兩個快照應來自同一連線及命名空間。",
            "Both snapshots must belong to the same connection and schema."
        ),
        SnapshotParseTargetFailed => (
            "解析目标快照失败。",
            "解析目標快照失敗。",
            "Failed to parse target snapshot."
        ),
        SnapshotAuditNoneFound => (
            "审计记录中未找到经由本工具发起的结构变更 —— 这表示变更不是从 ZQL 发起的，不代表没人改过库。",
            "稽核記錄中找不到經由本工具發起的結構變更 —— 這表示變更不是從 ZQL 發起的，不代表沒人改過資料庫。",
            "No ZQL-initiated schema changes were found in audit logs — this means changes were not made through ZQL, not that the database was unmodified."
        ),
        SnapshotTooManyTables => (
            "单次快照采集最多支持 500 张表。",
            "單次快照擷取最多支援 500 張資料表。",
            "Schema snapshot capture supports at most 500 tables at a time."
        ),
        TransferSourceReadonlyRequired => (
            "跨连接传输源 SQL 必须是单条只读查询语句。",
            "跨連線傳輸來源 SQL 必須是單條唯讀查詢陳述式。",
            "Cross-connection transfer source SQL must be a single read-only query statement."
        ),
        TransferSourceMissing => (
            "必须指定源表或源查询 SQL。",
            "必須指定來源資料表或來源查詢 SQL。",
            "A source table or source query SQL must be specified."
        ),
        TransferNoMatchingColumns => (
            "源结果集与目标表没有任何同名列，请在源 SQL 中使用 AS 对齐列名。",
            "來源結果集與目標資料表沒有任何同名欄位，請在來源 SQL 中使用 AS 對齊欄位名稱。",
            "Source result set shares no column names with the target table; use AS aliases in source SQL to align column names."
        ),
        TransferPrepareCancelled => (
            "数据传输准备已取消。",
            "資料傳輸準備已取消。",
            "Data transfer preparation was cancelled."
        ),
        TransferCancelled => (
            "数据传输已取消。",
            "資料傳輸已取消。",
            "Data transfer was cancelled."
        ),
        SearchKeywordEmpty => (
            "检索关键字不能为空。",
            "搜尋關鍵字不能為空。",
            "Search keyword cannot be empty."
        ),
    }
}

pub(crate) fn format_schema_diff_read_table_failed(
    side: DiffSide,
    table: &str,
    err: impl Display,
) -> String {
    match (current_locale(), side) {
        (Locale::ZhCn, DiffSide::Source) => {
            format!("未能读取源端表「{table}」的结构（已跳过）：{err}")
        }
        (Locale::ZhCn, DiffSide::Target) => {
            format!("未能读取目标端表「{table}」的结构（已跳过）：{err}")
        }
        (Locale::ZhTw, DiffSide::Source) => {
            format!("無法讀取來源端資料表「{table}」的結構（已略過）：{err}")
        }
        (Locale::ZhTw, DiffSide::Target) => {
            format!("無法讀取目標端資料表「{table}」的結構（已略過）：{err}")
        }
        (Locale::En, DiffSide::Source) => {
            format!("Failed to read source table \"{table}\" schema (skipped): {err}")
        }
        (Locale::En, DiffSide::Target) => {
            format!("Failed to read target table \"{table}\" schema (skipped): {err}")
        }
    }
}

pub(crate) fn format_schema_diff_create_ddl_failed(table: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」未能自动生成建表 DDL（已保留差异明细）：{err}"),
        Locale::ZhTw => format!("資料表「{table}」無法自動產生建表 DDL（已保留差異明細）：{err}"),
        Locale::En => format!(
            "Failed to generate CREATE TABLE DDL for \"{table}\" (diff details preserved): {err}"
        ),
    }
}

pub(crate) fn format_schema_diff_added_table(col_count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("源端新增表（{col_count} 列）"),
        Locale::ZhTw => format!("來源端新增資料表（{col_count} 個欄位）"),
        Locale::En => format!(
            "New table in source ({col_count} {})",
            en_plural(col_count, "column", "columns")
        ),
    }
}

pub(crate) fn format_schema_diff_alter_ddl_failed(table: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」未能自动生成同步 DDL（已保留差异明细）：{err}"),
        Locale::ZhTw => format!("資料表「{table}」無法自動產生同步 DDL（已保留差異明細）：{err}"),
        Locale::En => {
            format!("Failed to generate sync DDL for \"{table}\" (diff details preserved): {err}")
        }
    }
}

pub(crate) fn format_snapshot_drift_added_table(col_count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前结构较基线新增表（{col_count} 列）"),
        Locale::ZhTw => format!("目前結構較基線新增資料表（{col_count} 個欄位）"),
        Locale::En => format!(
            "New table added since baseline ({col_count} {})",
            en_plural(col_count, "column", "columns")
        ),
    }
}

pub(crate) fn format_diff_added_column(col_name: &str, type_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("新增列 {col_name} ({type_name})"),
        Locale::ZhTw => format!("新增欄位 {col_name} ({type_name})"),
        Locale::En => format!("Added column {col_name} ({type_name})"),
    }
}

pub(crate) fn format_diff_column_type_changed(col_name: &str, from: &str, to: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列 {col_name} 类型变化：{from} -> {to}"),
        Locale::ZhTw => format!("欄位 {col_name} 型別變更：{from} -> {to}"),
        Locale::En => format!("Column {col_name} type changed: {from} -> {to}"),
    }
}

pub(crate) fn format_diff_column_nullable_changed(col_name: &str, from: bool, to: bool) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列 {col_name} 可空性变化：{from} -> {to}"),
        Locale::ZhTw => format!("欄位 {col_name} 可空性變更：{from} -> {to}"),
        Locale::En => format!("Column {col_name} nullability changed: {from} -> {to}"),
    }
}

pub fn format_diff_column_default_changed(col_name: &str, from: &str, to: &str) -> String {
    let locale = current_locale();
    let none_label = DiffTransferMsg::DiffNoneValue.get(locale);
    let from_disp = if from.is_empty() { none_label } else { from };
    let to_disp = if to.is_empty() { none_label } else { to };
    match locale {
        Locale::ZhCn => format!("列 {col_name} 默认值变化：{from_disp} -> {to_disp}"),
        Locale::ZhTw => format!("欄位 {col_name} 預設值變更：{from_disp} -> {to_disp}"),
        Locale::En => format!("Column {col_name} default value changed: {from_disp} -> {to_disp}"),
    }
}

pub(crate) fn format_diff_column_auto_inc_changed(col_name: &str, from: bool, to: bool) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列 {col_name} 自增属性变化：{from} -> {to}"),
        Locale::ZhTw => format!("欄位 {col_name} 自動遞增屬性變更：{from} -> {to}"),
        Locale::En => format!("Column {col_name} auto-increment changed: {from} -> {to}"),
    }
}

pub(crate) fn format_diff_column_comment_changed(col_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("列 {col_name} 注释变化"),
        Locale::ZhTw => format!("欄位 {col_name} 註解變更"),
        Locale::En => format!("Column {col_name} comment changed"),
    }
}

pub(crate) fn format_diff_extra_column(col_name: &str, is_drift: bool) -> String {
    match (current_locale(), is_drift) {
        (Locale::ZhCn, false) => format!("目标端多余列 {col_name}"),
        (Locale::ZhCn, true) => format!("较基线已删除列 {col_name}"),
        (Locale::ZhTw, false) => format!("目標端多餘欄位 {col_name}"),
        (Locale::ZhTw, true) => format!("較基線已刪除欄位 {col_name}"),
        (Locale::En, false) => format!("Extra column in target: {col_name}"),
        (Locale::En, true) => format!("Column dropped since baseline: {col_name}"),
    }
}

pub fn format_diff_pk_changed(from_pks: &str, to_pks: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("主键变化：[{from_pks}] -> [{to_pks}]"),
        Locale::ZhTw => format!("主鍵變更：[{from_pks}] -> [{to_pks}]"),
        Locale::En => format!("Primary key changed: [{from_pks}] -> [{to_pks}]"),
    }
}

pub(crate) fn format_diff_added_index(idx_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("新增索引 {idx_name}"),
        Locale::ZhTw => format!("新增索引 {idx_name}"),
        Locale::En => format!("Added index {idx_name}"),
    }
}

pub(crate) fn format_diff_index_changed(idx_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("索引 {idx_name} 定义变化"),
        Locale::ZhTw => format!("索引 {idx_name} 定義變更"),
        Locale::En => format!("Index {idx_name} definition changed"),
    }
}

pub(crate) fn format_diff_extra_index(idx_name: &str, is_drift: bool) -> String {
    match (current_locale(), is_drift) {
        (Locale::ZhCn, false) => format!("目标端多余索引 {idx_name}"),
        (Locale::ZhCn, true) => format!("较基线已删除索引 {idx_name}"),
        (Locale::ZhTw, false) => format!("目標端多餘索引 {idx_name}"),
        (Locale::ZhTw, true) => format!("較基線已刪除索引 {idx_name}"),
        (Locale::En, false) => format!("Extra index in target: {idx_name}"),
        (Locale::En, true) => format!("Index dropped since baseline: {idx_name}"),
    }
}

pub(crate) fn format_data_diff_busy(max_concurrent: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已有 {max_concurrent} 个数据对比任务正在运行，请稍后重试。"),
        Locale::ZhTw => format!("已有 {max_concurrent} 個資料比對任務正在執行，請稍後重試。"),
        Locale::En => format!(
            "{max_concurrent} data diff {} already running; please retry later.",
            en_plural(max_concurrent, "task is", "tasks are")
        ),
    }
}

pub(crate) fn format_data_diff_src_only_col(col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("源表独有列「{col}」在目标表不存在，已跳过。"),
        Locale::ZhTw => format!("來源資料表獨有欄位「{col}」在目標資料表不存在，已略過。"),
        Locale::En => {
            format!("Source-only column \"{col}\" does not exist in target table and was skipped.")
        }
    }
}

pub(crate) fn format_data_diff_binary_col_skipped(col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("二进制/大对象列「{col}」不参与数据对比，已跳过。"),
        Locale::ZhTw => format!("二進位/大物件欄位「{col}」不參與資料比對，已略過。"),
        Locale::En => {
            format!("Binary/LOB column \"{col}\" is excluded from data diff and was skipped.")
        }
    }
}

pub(crate) fn format_data_diff_dst_only_col(col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("目标表独有列「{col}」在源表不存在，已跳过。"),
        Locale::ZhTw => format!("目標資料表獨有欄位「{col}」在來源資料表不存在，已略過。"),
        Locale::En => {
            format!("Target-only column \"{col}\" does not exist in source table and was skipped.")
        }
    }
}

pub(crate) fn format_data_diff_key_not_comparable(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("比对键 {name} 必须是两表共有的可比较列。"),
        Locale::ZhTw => format!("比對鍵 {name} 必須是兩張資料表共有的可比對欄位。"),
        Locale::En => {
            format!("Comparison key \"{name}\" must be a comparable column present in both tables.")
        }
    }
}

pub fn format_data_diff_truncated(max_diffs: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "差异行数超过单次展示上限（{max_diffs} 行），已截断差异明细与同步脚本，汇总计数保持完整。"
        ),
        Locale::ZhTw => format!(
            "差異列數超過單次顯示上限（{max_diffs} 列），已截斷差異明細與同步指令碼，彙總計數維持完整。"
        ),
        Locale::En => format!(
            "Difference count exceeded the single-run display limit ({max_diffs} {}); diff details and sync script were truncated while summary counts remain complete.",
            en_plural(max_diffs, "row", "rows")
        ),
    }
}

pub(crate) fn format_data_diff_too_many_rows(table: &str, max_rows: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」超过数据对比单侧行数上限（{max_rows} 行）。"),
        Locale::ZhTw => format!("資料表「{table}」超過資料比對單側列數上限（{max_rows} 列）。"),
        Locale::En => format!(
            "Table \"{table}\" exceeded the per-side data diff limit ({max_rows} {}).",
            en_plural(max_rows, "row", "rows")
        ),
    }
}

pub(crate) fn format_data_diff_cell_limit(col: &str, max_chars: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("列「{col}」存在超过单字段长度上限（{max_chars} 字符）的值。")
        }
        Locale::ZhTw => {
            format!("欄位「{col}」存在超過單一欄位長度上限（{max_chars} 字元）的值。")
        }
        Locale::En => format!(
            "Column \"{col}\" contains a value exceeding the single-cell limit ({max_chars} {}).",
            en_plural(max_chars, "character", "characters")
        ),
    }
}

pub(crate) fn format_data_diff_duplicate_key(table: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("表「{table}」存在重复主键值，无法执行主键哈希对比。"),
        Locale::ZhTw => format!("資料表「{table}」存在重複主鍵值，無法執行主鍵雜湊比對。"),
        Locale::En => format!(
            "Table \"{table}\" contains duplicate primary key values; cannot perform primary-key hash diff."
        ),
    }
}

pub(crate) fn format_snapshot_serialize_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化结构快照失败：{err}"),
        Locale::ZhTw => format!("序列化結構快照失敗：{err}"),
        Locale::En => format!("Failed to serialize schema snapshot: {err}"),
    }
}

pub(crate) fn format_snapshot_unchanged_msg(keep: i32, pruned: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("结构无变化（保留最新 {keep} 份，本次清理 {pruned} 份）"),
        Locale::ZhTw => format!("結構無變化（保留最新 {keep} 份，本次清理 {pruned} 份）"),
        Locale::En => format!(
            "Schema unchanged (keeping latest {keep}, pruned {pruned} old {})",
            en_plural(pruned, "snapshot", "snapshots")
        ),
    }
}

pub(crate) fn format_snapshot_captured_msg(id: i64, table_count: i64, pruned: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("已采集快照 #{id}（{table_count} 张表，清理 {pruned} 份旧快照）")
        }
        Locale::ZhTw => {
            format!("已擷取快照 #{id}（{table_count} 張資料表，清理 {pruned} 份舊快照）")
        }
        Locale::En => format!(
            "Captured snapshot #{id} ({table_count} {}, pruned {pruned} old {})",
            en_plural(table_count, "table", "tables"),
            en_plural(pruned, "snapshot", "snapshots")
        ),
    }
}

pub(crate) fn format_snapshot_parse_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析快照内容失败：{err}"),
        Locale::ZhTw => format!("解析快照內容失敗：{err}"),
        Locale::En => format!("Failed to parse snapshot content: {err}"),
    }
}

pub(crate) fn format_snapshot_audit_found(count: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("以下 {count} 条记录为经由本工具发起的结构变更线索（外部客户端变更不在此列）。")
        }
        Locale::ZhTw => {
            format!("以下 {count} 筆記錄為經由本工具發起的結構變更線索（外部用戶端變更不在此列）。")
        }
        Locale::En => format!(
            "Found {count} ZQL-initiated schema change {} below (changes from external clients are not included).",
            en_plural(count, "audit event", "audit events")
        ),
    }
}

pub(crate) fn format_snapshot_read_table_failed(table: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未能读取表「{table}」的结构（快照不完整）：{err}"),
        Locale::ZhTw => format!("無法讀取資料表「{table}」的結構（快照不完整）：{err}"),
        Locale::En => {
            format!("Failed to read schema for table \"{table}\" (snapshot incomplete): {err}")
        }
    }
}

pub(crate) fn format_transfer_binary_col_unsupported(col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("跨连接数据传输暂不支持二进制/大对象列「{col}」（请改用「数据库转换」）。")
        }
        Locale::ZhTw => {
            format!("跨連線資料傳輸暫不支援二進位/大物件欄位「{col}」（請改用「資料庫轉換」）。")
        }
        Locale::En => format!(
            "Cross-connection data transfer does not support binary/LOB column \"{col}\" (use Database Migration instead)."
        ),
    }
}

pub(crate) fn format_transfer_prepare_title(target_table: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("准备传输到 {target_table}"),
        Locale::ZhTw => format!("準備傳輸至 {target_table}"),
        Locale::En => format!("Prepare transfer to {target_table}"),
    }
}

pub(crate) fn format_transfer_create_dir_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建传输脚本目录失败：{err}"),
        Locale::ZhTw => format!("建立傳輸指令碼目錄失敗：{err}"),
        Locale::En => format!("Failed to create transfer script directory: {err}"),
    }
}

pub(crate) fn format_transfer_create_staging_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("创建传输暂存脚本失败：{err}"),
        Locale::ZhTw => format!("建立傳輸暫存指令碼失敗：{err}"),
        Locale::En => format!("Failed to create transfer staging script: {err}"),
    }
}

pub(crate) fn format_transfer_write_script_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("写入传输脚本失败：{err}"),
        Locale::ZhTw => format!("寫入傳輸指令碼失敗：{err}"),
        Locale::En => format!("Failed to write transfer script: {err}"),
    }
}

pub(crate) fn format_transfer_conflict_mode_unsupported(
    db_label: &str,
    mode: impl Debug,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("{db_label} 不支持导入冲突策略 {mode:?}。"),
        Locale::ZhTw => format!("{db_label} 不支援匯入衝突策略 {mode:?}。"),
        Locale::En => format!("{db_label} does not support import conflict policy {mode:?}."),
    }
}

pub(crate) fn format_transfer_flush_script_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("刷新传输脚本失败：{err}"),
        Locale::ZhTw => format!("重新整理傳輸指令碼失敗：{err}"),
        Locale::En => format!("Failed to flush transfer script: {err}"),
    }
}

pub(crate) fn format_transfer_publish_script_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("发布传输脚本失败：{err}"),
        Locale::ZhTw => format!("發布傳輸指令碼失敗：{err}"),
        Locale::En => format!("Failed to publish transfer script: {err}"),
    }
}

pub(crate) fn format_transfer_prepared_message(rows: usize, stmts: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("已流式生成传输脚本（{rows} 行，{stmts} 条语句），等待执行"),
        Locale::ZhTw => format!("已串流產生傳輸指令碼（{rows} 列，{stmts} 條陳述式），等待執行"),
        Locale::En => format!(
            "Streamed transfer script generated ({rows} {}, {stmts} {}), ready to execute",
            en_plural(rows, "row", "rows"),
            en_plural(stmts, "statement", "statements")
        ),
    }
}

pub(crate) fn format_transfer_title(target_table: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("传输到 {target_table}"),
        Locale::ZhTw => format!("傳輸至 {target_table}"),
        Locale::En => format!("Transfer to {target_table}"),
    }
}

pub(crate) fn format_search_keyword_too_long(max_chars: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("检索关键字长度不能超过 {max_chars} 个字符。"),
        Locale::ZhTw => format!("搜尋關鍵字長度不能超過 {max_chars} 個字元。"),
        Locale::En => format!(
            "Search keyword length cannot exceed {max_chars} {}.",
            en_plural(max_chars, "character", "characters")
        ),
    }
}

pub fn format_search_stopped_manually(scanned: usize, total: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("检索已手动停止（已扫描 {scanned}/{total} 张表），结果不完整。")
        }
        Locale::ZhTw => {
            format!("搜尋已手動停止（已掃描 {scanned}/{total} 張資料表），結果不完整。")
        }
        Locale::En => format!(
            "Search was manually stopped (scanned {scanned}/{total} {}); results are incomplete.",
            en_plural(total, "table", "tables")
        ),
    }
}

pub(crate) fn format_search_table_limit(limit: usize, total: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("已达到单次检索表数上限（{limit}/{total} 张表），结果不完整。")
        }
        Locale::ZhTw => {
            format!("已達到單次搜尋資料表數量上限（{limit}/{total} 張資料表），結果不完整。")
        }
        Locale::En => format!(
            "Reached per-search table limit ({limit}/{total} {}); results are incomplete.",
            en_plural(total, "table", "tables")
        ),
    }
}

pub(crate) fn format_search_time_budget(secs: u64, scanned: usize, total: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("已达到总时间预算（{secs} 秒），已扫描 {scanned}/{total} 张表，结果不完整。")
        }
        Locale::ZhTw => format!(
            "已達到總時間預算（{secs} 秒），已掃描 {scanned}/{total} 張資料表，結果不完整。"
        ),
        Locale::En => format!(
            "Reached total time budget ({secs}s; scanned {scanned}/{total} {}); results are incomplete.",
            en_plural(total, "table", "tables")
        ),
    }
}

pub(crate) fn format_search_table_skipped(table: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("跳过表「{table}」：{err}"),
        Locale::ZhTw => format!("略過資料表「{table}」：{err}"),
        Locale::En => format!("Skipped table \"{table}\": {err}"),
    }
}

pub(crate) fn format_search_binary_col_skipped(table: &str, col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("跳过二进制/大对象列 {table}.{col}"),
        Locale::ZhTw => format!("略過二進位/大物件欄位 {table}.{col}"),
        Locale::En => format!("Skipped binary/LOB column {table}.{col}"),
    }
}

pub(crate) fn format_search_sample_limit(limit: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("部分命中表超过每表取样行数上限（{limit} 行），请点开查询查看完整结果。")
        }
        Locale::ZhTw => {
            format!("部分命中資料表超過每表取樣列數上限（{limit} 列），請開啟查詢檢視完整結果。")
        }
        Locale::En => format!(
            "Some matched tables exceeded the per-table sample limit ({limit} {}); open the drill-down query to view complete results.",
            en_plural(limit, "row", "rows")
        ),
    }
}

pub(crate) fn format_search_table_failed(table: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("检索表「{table}」失败：{err}"),
        Locale::ZhTw => format!("搜尋資料表「{table}」失敗：{err}"),
        Locale::En => format!("Failed to search table \"{table}\": {err}"),
    }
}

pub(crate) fn format_search_partial_failures(failed: usize, total: usize) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("有 {failed}/{total} 张表因元数据或查询错误被跳过，结果不完整。")
        }
        Locale::ZhTw => {
            format!("有 {failed}/{total} 張資料表因中繼資料或查詢錯誤被略過，結果不完整。")
        }
        Locale::En => format!(
            "{failed}/{total} {} skipped due to metadata or query errors; results are incomplete.",
            en_plural(failed, "table was", "tables were")
        ),
    }
}

pub(crate) fn format_schema_export_ddl_failed(kind: &str, name: &str, err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导出 {kind}「{name}」DDL 失败：{err}"),
        Locale::ZhTw => format!("匯出 {kind}「{name}」DDL 失敗：{err}"),
        Locale::En => format!("Failed to export DDL for {kind} \"{name}\": {err}"),
    }
}

pub(crate) fn format_transfer_duplicate_target_column(
    target_col: &str,
    first_src: &str,
    second_src: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "多个源列（「{first_src}」、「{second_src}」）同时映射到目标列「{target_col}」，请在源查询中使用唯一列别名后重试。"
        ),
        Locale::ZhTw => format!(
            "多個來源欄位（「{first_src}」、「{second_src}」）同時對應到目標欄位「{target_col}」，請在來源查詢中使用唯一欄位別名後重試。"
        ),
        Locale::En => format!(
            "Multiple source columns (\"{first_src}\", \"{second_src}\") map to the same target column \"{target_col}\"; use distinct column aliases in the source query."
        ),
    }
}

pub(crate) fn format_transfer_ambiguous_target_column(
    src_col: &str,
    candidates: &[String],
) -> String {
    let joined = candidates.join(", ");
    match current_locale() {
        Locale::ZhCn => format!(
            "源列「{src_col}」按忽略大小写匹配到多个目标列（{joined}），请在源查询中使用与目标列大小写完全一致的别名。"
        ),
        Locale::ZhTw => format!(
            "來源欄位「{src_col}」按忽略大小寫比對到多個目標欄位（{joined}），請在來源查詢中使用與目標欄位大小寫完全一致的別名。"
        ),
        Locale::En => format!(
            "Source column \"{src_col}\" ambiguously matches multiple target columns ({joined}) when ignoring case; use an alias matching the exact target column casing."
        ),
    }
}

pub(crate) fn format_transfer_column_count_mismatch(expected: usize, actual: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "分页读取结果集列数（{actual}）与源查询列头（{expected}）不一致，已中止数据传输。"
        ),
        Locale::ZhTw => format!(
            "分頁讀取結果集欄位數（{actual}）與來源查詢欄位標頭（{expected}）不一致，已中止資料傳輸。"
        ),
        Locale::En => format!(
            "Paged query column count ({actual}) does not match the source query header ({expected}); data transfer aborted."
        ),
    }
}

pub(crate) fn format_data_diff_key_type_incompatible(
    col: &str,
    src_type: &str,
    dst_type: &str,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "比对键列「{col}」在源端与目标端类型不兼容（源：{src_type}，目标：{dst_type}），无法无损比对，已停止生成自动同步脚本。"
        ),
        Locale::ZhTw => format!(
            "比對鍵欄位「{col}」在來源端與目標端型別不相容（來源：{src_type}，目標：{dst_type}），無法無損比對，已停止產生自動同步指令碼。"
        ),
        Locale::En => format!(
            "Comparison key column \"{col}\" has incompatible source/target types (source: {src_type}, target: {dst_type}); lossless comparison is not possible, so automatic sync script generation was suppressed."
        ),
    }
}

pub(crate) fn format_data_diff_key_value_mismatch(col: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "比对键列「{col}」在源端与目标端返回的值类型不一致（如整型与文本混用），已停止生成自动同步脚本以避免冲突。"
        ),
        Locale::ZhTw => format!(
            "比對鍵欄位「{col}」在來源端與目標端回傳的值型別不一致（如整數與文字混用），已停止產生自動同步指令碼以避免衝突。"
        ),
        Locale::En => format!(
            "Comparison key column \"{col}\" returned mismatched runtime value types across source and target (e.g. integer vs text); automatic sync script generation was suppressed to prevent conflicting statements."
        ),
    }
}

#[cfg(test)]
mod extra_i18n_tests {
    use super::*;
    use zql_core::i18n::{contains_cjk, with_locale};

    fn assert_trilingual(name: &str, f: impl Fn() -> String) {
        for &loc in Locale::ALL {
            let text = with_locale(loc, &f);
            assert!(!text.trim().is_empty(), "{name} empty for {loc:?}");
            if loc == Locale::En {
                assert!(!contains_cjk(&text), "{name} leaked CJK in en: {text:?}");
            }
        }
    }

    #[test]
    fn new_diff_transfer_formatters_are_trilingual_and_english_is_cjk_free() {
        let candidates = vec!["id".to_string(), "ID".to_string()];
        assert_trilingual("dup_target", || {
            format_transfer_duplicate_target_column("id", "id", "ID")
        });
        assert_trilingual("ambig_target", || {
            format_transfer_ambiguous_target_column("Id", &candidates)
        });
        assert_trilingual("col_cnt_mismatch", || {
            format_transfer_column_count_mismatch(2, 3)
        });
        assert_trilingual("key_type", || {
            format_data_diff_key_type_incompatible("id", "INTEGER", "TEXT")
        });
        assert_trilingual("key_val", || format_data_diff_key_value_mismatch("id"));
    }
}
