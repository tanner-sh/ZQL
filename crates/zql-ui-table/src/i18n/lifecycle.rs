//! Trilingual messages and formatters for `lifecycle.rs` (Create / Rename / Drop Table drawer).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum LifecycleMsg {
        // Placeholders
        CreateTablePlaceholder => ("输入新表名称...", "輸入新資料表名稱...", "Enter new table name..."),
        RenameTablePlaceholder => ("输入重命名后的表名...", "輸入重新命名後的資料表名稱...", "Enter new table name..."),
        ColNamePlaceholder => ("列名", "欄位名稱", "Column name"),
        ColTypePlaceholder => ("数据类型", "資料類型", "Data type"),
        ColDefaultPlaceholder => ("默认值", "預設值", "Default"),
        ColCommentPlaceholder => ("注释", "註解", "Comment"),
        IdxNamePlaceholder => ("索引名", "索引名稱", "Index name"),
        IdxColumnsPlaceholder => ("列名（逗号分隔）", "欄位名稱（以逗號分隔）", "Columns (comma-separated)"),

        // Validation errors
        ErrTableNameEmpty => ("表名不能为空。", "資料表名稱不可為空。", "Table name cannot be empty."),
        ErrMinOneColumn => ("至少需要定义一个列。", "至少需要定義一個欄位。", "At least one column is required."),
        ErrNewTableNameEmpty => ("新表名不能为空。", "新資料表名稱不可為空。", "New table name cannot be empty."),

        // Header & mode tabs
        TitleCreate => ("新建表（可视化建表）", "新建資料表（視覺化建表）", "Create Table"),
        LabelMode => ("操作模式", "操作模式", "Action"),
        TabCreate => ("新建表", "新建資料表", "Create"),
        TabRename => ("重命名", "重新命名", "Rename"),
        TabDrop => ("删除表", "刪除資料表", "Drop"),

        // Column table headers & toggles
        ColHeaderName => ("列名", "欄位名稱", "Column"),
        ColHeaderType => ("数据类型", "資料類型", "Data Type"),
        ColHeaderPk => ("主键", "主鍵", "PK"),
        ColHeaderNotNull => ("非空", "非空", "NN"),
        ColHeaderDefault => ("默认值", "預設值", "Default"),
        ColHeaderComment => ("注释", "註解", "Comment"),
        ToggleNullable => ("可空", "可空", "Null"),
        ToggleNotNull => ("NN 非空", "NN 非空", "NN"),

        // Index options & empty state
        IdxNormal => ("普通", "一般", "Normal"),
        IdxUnique => ("UQ 唯一", "UQ 唯一", "UQ"),
        IdxEmptyHint => (
            "尚未添加二级索引，可点击右上角「添加索引」按需创建。",
            "尚未新增次要索引，可點擊右上角「新增索引」按需建立。",
            "No secondary indexes yet. Click \"Add Index\" above to create one."
        ),

        // Form labels & buttons
        LabelNewTableName => ("新表名称 *", "新資料表名稱 *", "New Table Name *"),
        LabelTargetSchema => ("目标 Schema", "目標 Schema", "Target Schema"),
        BtnAddColumn => ("添加列", "新增欄位", "Add Column"),
        BtnAddIndex => ("添加索引", "新增索引", "Add Index"),
        RemoveColumnTooltip => ("移除列", "移除欄位", "Remove column"),
        RemoveIndexTooltip => ("移除索引", "移除索引", "Remove index"),
        LabelCurrentTableName => ("当前表名", "目前資料表名稱", "Current Table Name"),
        LabelRenamedTableName => ("重命名后的新表名 *", "重新命名後的新資料表名稱 *", "New Table Name *"),
        LabelDropTableName => ("待删除表名", "待刪除資料表名稱", "Table to Drop"),
        DangerDropDescription => (
            "删除后将永久清除该表结构与全部数据且不可撤销。建议先点击下方「预览 DDL」核对 DROP TABLE 语句，执行前须完整输入表名二次确认。",
            "刪除後將永久清除該資料表結構與全部資料且無法復原。建議先點擊下方「預覽 DDL」核對 DROP TABLE 陳述式，執行前須完整輸入資料表名稱再次確認。",
            "Dropping this table permanently removes its schema and all data. Preview the DROP TABLE DDL below first; exact table-name confirmation is required before execution."
        ),
        BtnPreviewDdl => ("预览 DDL", "預覽 DDL", "Preview DDL"),
        BtnExecCreate => ("执行建表", "執行建表", "Create Table"),
        BtnExecRename => ("执行重命名", "執行重新命名", "Rename Table"),
        BtnExecDrop => ("确认删除表", "確認刪除資料表", "Drop Table"),
    }
}

pub fn format_drop_confirm_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确认删除表 {table}"),
        Locale::ZhTw => format!("確認刪除資料表 {table}"),
        Locale::En => format!("Confirm Drop Table {table}"),
    }
}

pub fn format_drop_confirm_desc(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除表 {table} 将永久清除表结构及全部数据，无法恢复。"),
        Locale::ZhTw => format!("刪除資料表 {table} 將永久清除資料表結構及全部資料，無法復原。"),
        Locale::En => format!(
            "Dropping table {table} permanently deletes its schema and all data and cannot be undone."
        ),
    }
}

pub fn format_prod_create_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("新建表 ({table})"),
        Locale::ZhTw => format!("新建資料表 ({table})"),
        Locale::En => format!("Create table ({table})"),
    }
}

pub fn format_prod_rename_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("重命名表 → {table}"),
        Locale::ZhTw => format!("重新命名資料表 → {table}"),
        Locale::En => format!("Rename table → {table}"),
    }
}

pub fn format_prod_drop_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除表 ({table})"),
        Locale::ZhTw => format!("刪除資料表 ({table})"),
        Locale::En => format!("Drop table ({table})"),
    }
}

pub fn format_completed_status(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("表生命周期操作已完成：{table}"),
        Locale::ZhTw => format!("資料表生命週期操作已完成：{table}"),
        Locale::En => format!("Table lifecycle operation completed: {table}"),
    }
}

pub fn format_rename_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("重命名表 — {table}"),
        Locale::ZhTw => format!("重新命名資料表 — {table}"),
        Locale::En => format!("Rename Table — {table}"),
    }
}

pub fn format_drop_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除表 — {table}"),
        Locale::ZhTw => format!("刪除資料表 — {table}"),
        Locale::En => format!("Drop Table — {table}"),
    }
}

pub fn format_columns_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列定义 ({count})"),
        Locale::ZhTw => format!("欄位定義 ({count})"),
        Locale::En => format!("Columns ({count})"),
    }
}

pub fn format_indexes_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("索引定义 ({count})"),
        Locale::ZhTw => format!("索引定義 ({count})"),
        Locale::En => format!("Indexes ({count})"),
    }
}

pub fn format_danger_drop_heading(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("危险操作：永久删除表 {table}"),
        Locale::ZhTw => format!("危險操作：永久刪除資料表 {table}"),
        Locale::En => format!("Danger: Permanently Drop Table {table}"),
    }
}

pub fn format_ddl_preview_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("DDL 预览（{count} 条语句）"),
        Locale::ZhTw => format!("DDL 預覽（{count} 筆陳述式）"),
        Locale::En => format!(
            "DDL Preview ({count} {})",
            en_plural(count, "statement", "statements")
        ),
    }
}
