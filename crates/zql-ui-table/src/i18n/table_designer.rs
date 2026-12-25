//! Trilingual messages and formatters for `table_designer.rs` (Visual Table Designer).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum TableDesignerMsg {
        // Placeholders
        ColNamePlaceholder => ("列名", "欄位名稱", "Column"),
        ColTypePlaceholder => ("类型", "類型", "Type"),
        ColDefaultPlaceholder => ("默认值", "預設值", "Default"),
        ColCommentExistingPlaceholder => (
            "列注释（留空则清除）",
            "欄位註解（留空則清除）",
            "Comment (empty to clear)"
        ),
        ColCommentNewPlaceholder => ("列注释", "欄位註解", "Comment"),
        IdxNamePlaceholder => ("索引名", "索引名稱", "Index name"),
        IdxColumnsPlaceholder => ("列名（逗号分隔）", "欄位名稱（以逗號分隔）", "Columns (comma-separated)"),

        // Diff & SQL preview comments
        DiffReorderColumns => (
            "REORDER COLUMNS（列顺序已调整）",
            "REORDER COLUMNS（欄位順序已調整）",
            "REORDER COLUMNS (column order changed)"
        ),
        NoChangesSqlComment => (
            "-- 未检测到表结构变更",
            "-- 未偵測到資料表結構變更",
            "-- No table structure changes detected"
        ),
        ProdAlterDetail => (
            "此操作将执行 ALTER TABLE DDL 并修改目标表结构。",
            "此操作將執行 ALTER TABLE DDL 並修改目標資料表結構。",
            "This will execute ALTER TABLE DDL and modify the target table structure."
        ),

        // Sub-tabs & column headers
        SubTabDdlPreview => ("DDL 预览", "DDL 預覽", "DDL Preview"),
        ColHeaderOrder => ("顺序", "順序", "#"),
        ColHeaderName => ("列名", "欄位名稱", "Column"),
        ColHeaderType => ("数据类型", "資料類型", "Data Type"),
        ColHeaderPk => ("主键", "主鍵", "PK"),
        ColHeaderNotNull => ("非空", "非空", "NN"),
        ColHeaderAutoInc => ("自增", "自增", "AI"),
        ColHeaderDefault => ("默认值", "預設值", "Default"),
        ColHeaderCommentClear => (
            "列注释（清空即移除注释）",
            "欄位註解（清空即移除註解）",
            "Comment (clear to remove)"
        ),
        ToggleNullable => ("可空", "可空", "Null"),
        ToggleNotNull => ("NN 非空", "NN 非空", "NN"),
        ToggleAutoInc => ("AI 自增", "AI 自增", "AI"),

        // Index tab
        IdxHeaderName => ("索引名", "索引名稱", "Index Name"),
        IdxHeaderType => ("索引类型", "索引類型", "Index Type"),
        IdxHeaderColumns => ("包含列（逗号分隔）", "包含欄位（以逗號分隔）", "Columns (comma-separated)"),
        IdxEmptyTitle => ("当前表暂无二级索引", "目前資料表暫無次要索引", "No secondary indexes"),
        IdxEmptyDesc => (
            "点击右上角「添加索引」新建普通或唯一（UQ）二级索引。",
            "點擊右上角「新增索引」建立一般或唯一（UQ）次要索引。",
            "Click \"Add Index\" above to create a normal or unique (UQ) secondary index."
        ),
        IdxNormal => ("普通", "一般", "Normal"),
        IdxUnique => ("UQ 唯一", "UQ 唯一", "Unique"),

        // Constraints tab
        NoPrimaryKey => ("未定义主键", "未定義主鍵", "No primary key"),
        OutboundFkHint => (
            "复合外键与 CHECK 约束请通过 SQL 工作台精确执行 ALTER TABLE DDL",
            "複合外鍵與 CHECK 限制條件請透過 SQL 工作台精確執行 ALTER TABLE DDL",
            "Use the SQL Workbench to execute ALTER TABLE DDL for composite FKs and CHECK constraints."
        ),
        NoOutboundFks => (
            "当前表暂无出向外键约束。",
            "目前資料表暫無對外外鍵限制條件。",
            "No outbound foreign key constraints."
        ),

        // Diff & DDL tab
        DiffSectionTitle => ("结构草稿变更 Diff 对照", "結構草稿變更 Diff 對照", "Structural Draft Diff"),
        DiffEmptyHint => (
            "当前草稿与线上表结构一致，尚未产生未提交结构变更。",
            "目前草稿與線上資料表結構一致，尚未產生未提交的結構變更。",
            "Draft matches the live table schema. No pending structural changes."
        ),
        BtnGenerateDdl => ("生成最新 DDL", "產生最新 DDL", "Generate DDL"),
        PreviewDdlPrompt => (
            "点击右上角「预览 DDL」或「生成最新 DDL」向数据库方言引擎请求精确 ALTER TABLE 语句。",
            "點擊右上角「預覽 DDL」或「產生最新 DDL」向資料庫方言引擎請求精確的 ALTER TABLE 陳述式。",
            "Click \"Preview DDL\" or \"Generate DDL\" to generate dialect-specific ALTER TABLE statements."
        ),

        // Toolbar buttons
        BtnAddColumn => ("添加列", "新增欄位", "Add Column"),
        BtnAddIndex => ("添加索引", "新增索引", "Add Index"),
        MoveColUpTooltip => ("上移列", "上移欄位", "Move column up"),
        MoveColDownTooltip => ("下移列", "下移欄位", "Move column down"),
        DeleteColTooltip => ("删除列", "刪除欄位", "Delete column"),
        DeleteIdxTooltip => ("删除索引", "刪除索引", "Delete index"),
        BtnResetDraft => ("重置草稿", "重設草稿", "Reset"),
        BtnPreviewDdl => ("预览 DDL", "預覽 DDL", "Preview DDL"),
        BtnExecuteDesign => ("执行表结构变更", "執行資料表結構變更", "Apply Changes"),
        BtnReloadStale => ("重新加载最新结构", "重新載入最新結構", "Reload Schema"),
    }
}

pub fn format_diff_alter_col_old(desc: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("ALTER COLUMN (旧) {desc}"),
        Locale::ZhTw => format!("ALTER COLUMN (舊) {desc}"),
        Locale::En => format!("ALTER COLUMN (old) {desc}"),
    }
}

pub fn format_diff_alter_col_new(desc: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("ALTER COLUMN (新) {desc}"),
        Locale::ZhTw => format!("ALTER COLUMN (新) {desc}"),
        Locale::En => format!("ALTER COLUMN (new) {desc}"),
    }
}

pub fn format_diff_idx_old(desc: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("INDEX (旧) {desc}"),
        Locale::ZhTw => format!("INDEX (舊) {desc}"),
        Locale::En => format!("INDEX (old) {desc}"),
    }
}

pub fn format_diff_idx_new(desc: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("INDEX (新) {desc}"),
        Locale::ZhTw => format!("INDEX (新) {desc}"),
        Locale::En => format!("INDEX (new) {desc}"),
    }
}

pub fn format_prod_alter_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行表结构设计变更 ({table})"),
        Locale::ZhTw => format!("執行資料表結構設計變更 ({table})"),
        Locale::En => format!("Apply table design changes ({table})"),
    }
}

pub fn format_executed_ddl_status(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("表结构变更已执行（{count} 条 DDL）"),
        Locale::ZhTw => format!("資料表結構變更已執行（{count} 筆 DDL）"),
        Locale::En => format!(
            "Table structure changes applied ({count} DDL {})",
            en_plural(count, "statement", "statements")
        ),
    }
}

pub fn format_sub_tab_columns(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列 ({count})"),
        Locale::ZhTw => format!("欄位 ({count})"),
        Locale::En => format!("Columns ({count})"),
    }
}

pub fn format_sub_tab_indexes(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("索引 ({count})"),
        Locale::ZhTw => format!("索引 ({count})"),
        Locale::En => format!("Indexes ({count})"),
    }
}

pub fn format_sub_tab_constraints(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("外键与约束 ({count})"),
        Locale::ZhTw => format!("外鍵與限制條件 ({count})"),
        Locale::En => format!("Constraints ({count})"),
    }
}

pub fn format_sub_tab_diff(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("变更 Diff ({count})"),
        Locale::ZhTw => format!("變更 Diff ({count})"),
        Locale::En => format!("Diff ({count})"),
    }
}

pub fn format_pk_columns(cols: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("主键列：{cols}"),
        Locale::ZhTw => format!("主鍵欄位：{cols}"),
        Locale::En => format!("Primary key: {cols}"),
    }
}

pub fn format_nn_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("非空约束 {count} 列"),
        Locale::ZhTw => format!("非空限制條件 {count} 欄"),
        Locale::En => format!("NOT NULL: {count} {}", en_plural(count, "col", "cols")),
    }
}

pub fn format_uq_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("唯一索引 {count} 项"),
        Locale::ZhTw => format!("唯一索引 {count} 項"),
        Locale::En => format!(
            "Unique {}: {count}",
            en_plural(count, "index", "indexes")
        ),
    }
}

pub fn format_outbound_fk_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("出向外键约束 ({count})"),
        Locale::ZhTw => format!("對外外鍵限制條件 ({count})"),
        Locale::En => format!("Outbound Foreign Keys ({count})"),
    }
}

pub fn format_diff_added_badge(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("+{count} 新增/新态"),
        Locale::ZhTw => format!("+{count} 新增/新態"),
        Locale::En => format!("+{count} Added / New"),
    }
}

pub fn format_diff_removed_badge(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("-{count} 移除/旧态"),
        Locale::ZhTw => format!("-{count} 移除/舊態"),
        Locale::En => format!("-{count} Removed / Old"),
    }
}

pub fn format_target_ddl_heading(dialect_label: &str, count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目标方言可执行 DDL 预览（{dialect_label} · {count} 条语句）"),
        Locale::ZhTw => format!("目標方言可執行 DDL 預覽（{dialect_label} · {count} 筆陳述式）"),
        Locale::En => format!(
            "Executable Dialect DDL Preview ({dialect_label} · {count} {})",
            en_plural(count, "statement", "statements")
        ),
    }
}

pub fn format_no_inline_comments_badge(dialect_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{dialect_label} 无内联注释"),
        Locale::ZhTw => format!("{dialect_label} 無內嵌註解"),
        Locale::En => format!("{dialect_label}: no inline comments"),
    }
}
