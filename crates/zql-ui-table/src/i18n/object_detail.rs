//! Trilingual messages and formatters for `object_detail.rs` (Object Detail Workspace).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ObjectDetailMsg {
        // Tabs
        TabColumnsShort => ("列", "欄位", "Columns"),
        TabColumns => ("字段", "欄位", "Columns"),
        TabIndexes => ("索引", "索引", "Indexes"),
        TabOracleStorage => ("存储与分区", "儲存與分割區", "Storage & Partitions"),
        TabMySqlProperties => ("表属性", "資料表屬性", "Properties"),
        TabRelations => ("外键关系", "外鍵關聯", "Relations"),
        TabDdl => ("DDL", "DDL", "DDL"),
        TabDesigner => ("表设计器", "資料表設計器", "Designer"),
        TabDesignerDirty => ("表设计器 *", "資料表設計器 *", "Designer *"),

        // Dock & toolbar actions
        DockOpenData => ("打开数据", "開啟資料", "Data"),
        InlineOpenData => ("打开数据", "開啟資料", "Open Data"),
        DockOpenDdl => ("SQL 打开 DDL", "以 SQL 開啟 DDL", "Open DDL"),
        DockRename => ("重命名", "重新命名", "Rename"),
        TooltipRefreshStructure => ("刷新结构", "重新整理結構", "Refresh Structure"),
        TooltipLifecycleMenu => ("表生命周期操作", "資料表生命週期操作", "Table Lifecycle Actions"),
        MenuCreateTable => ("新建表（可视化建表）…", "新建資料表（視覺化建表）…", "Create Table…"),
        MenuRenameTable => ("重命名当前表…", "重新命名目前資料表…", "Rename Table…"),
        MenuDropTable => ("删除当前表…", "刪除目前資料表…", "Drop Table…"),

        // MySQL properties placeholders & form labels
        MysqlEnginePlaceholder => ("例如 InnoDB", "例如 InnoDB", "e.g. InnoDB"),
        MysqlCharsetPlaceholder => ("例如 utf8mb4", "例如 utf8mb4", "e.g. utf8mb4"),
        MysqlCollationPlaceholder => ("例如 utf8mb4_unicode_ci", "例如 utf8mb4_unicode_ci", "e.g. utf8mb4_unicode_ci"),
        MysqlAutoIncPlaceholder => ("自增起始值", "自增起始值", "Auto-increment start"),
        MysqlCommentPlaceholder => ("表注释...", "資料表註解...", "Table comment..."),
        MysqlNoChangeComment => ("-- 无属性变更", "-- 無屬性變更", "-- No property changes"),
        MysqlNotSupported => (
            "当前连接不支持 MySQL 表属性面板",
            "目前連線不支援 MySQL 資料表屬性面板",
            "MySQL table properties are not supported for this connection"
        ),
        MysqlPropsLoadFailedHint => (
            "加载 MySQL 表属性失败，已禁用保存以避免覆盖原有表注释或物理属性，请刷新重试。",
            "載入 MySQL 資料表屬性失敗，已停用儲存以避免覆寫原有資料表註解或實體屬性，請重新整理後重試。",
            "Failed to load MySQL table properties. Saving is disabled to avoid overwriting existing comments or options; please refresh and retry."
        ),
        MysqlAutoIncInvalidErr => (
            "自增起始值 (AUTO_INCREMENT) 必须为正整数（≥ 1），留空则保持不变。",
            "自增起始值 (AUTO_INCREMENT) 必須為正整數（≥ 1），留空則維持不變。",
            "AUTO_INCREMENT must be a positive integer (>= 1), or leave blank to keep unchanged."
        ),
        ReloadDesignerDirtyTitle => (
            "放弃表设计器中未保存的修改？",
            "放棄資料表設計器中未儲存的修改？",
            "Discard unsaved Table Designer changes?"
        ),
        ReloadDesignerDirtyDesc => (
            "刷新表结构会覆盖当前表设计器中尚未执行的列/索引变更。",
            "重新整理資料表結構將會覆寫目前資料表設計器中尚未執行的欄位/索引變更。",
            "Refreshing table structure will overwrite unapplied column/index changes in Table Designer."
        ),
        ReloadDesignerDirtyConfirm => ("放弃并刷新", "放棄並重新整理", "Discard & Refresh"),
        MysqlSectionTitle => (
            "MySQL / MariaDB 表级物理属性",
            "MySQL / MariaDB 資料表實體屬性",
            "MySQL / MariaDB Table Properties"
        ),
        MysqlLabelEngine => ("存储引擎 (ENGINE)", "儲存引擎 (ENGINE)", "Storage Engine (ENGINE)"),
        MysqlLabelAutoInc => ("自增起始值 (AUTO_INCREMENT)", "自增起始值 (AUTO_INCREMENT)", "Auto Increment (AUTO_INCREMENT)"),
        MysqlLabelCharset => ("字符集 (DEFAULT CHARSET)", "字元集 (DEFAULT CHARSET)", "Character Set (DEFAULT CHARSET)"),
        MysqlLabelCollation => ("排序规则 (COLLATE)", "定序 (COLLATE)", "Collation (COLLATE)"),
        MysqlLabelComment => ("表注释 (COMMENT)", "資料表註解 (COMMENT)", "Table Comment (COMMENT)"),
        BtnPreviewAlterTable => ("预览 ALTER TABLE", "預覽 ALTER TABLE", "Preview ALTER TABLE"),
        BtnExecPropsChange => ("执行属性变更", "執行屬性變更", "Apply Changes"),

        // Columns tab headers
        ColHeaderName => ("列名", "欄位名稱", "Column"),
        ColHeaderType => ("数据类型", "資料類型", "Data Type"),
        ColHeaderLengthPrec => ("长度/精度", "長度/精度", "Size / Prec."),
        ColHeaderConstraint => ("约束", "限制條件", "Constraint"),
        ColHeaderDefault => ("默认值", "預設值", "Default"),
        ColHeaderComment => ("注释", "註解", "Comment"),

        // Indexes tab
        EmptyIndexes => ("该表暂无索引定义", "此資料表暫無索引定義", "No indexes defined on this table"),
        IdxHeaderName => ("索引名", "索引名稱", "Index Name"),
        IdxHeaderType => ("类型", "類型", "Type"),
        IdxHeaderColumns => ("包含列", "包含欄位", "Columns"),
        IdxHeaderMethod => ("方法", "方法", "Method"),

        // Oracle storage tab
        OracleEmptyTitle => (
            "未获取到 Oracle 存储与分区信息",
            "未取得 Oracle 儲存與分割區資訊",
            "Oracle storage and partition info unavailable"
        ),
        OracleEmptyDesc => (
            "请确认当前账号具备查询 ALL_TABLES / USER_TABLES 权限。",
            "請確認目前帳號具備查詢 ALL_TABLES / USER_TABLES 權限。",
            "Verify the account has privileges to query ALL_TABLES / USER_TABLES."
        ),
        OracleKvOwner => ("所有者 (OWNER)", "擁有者 (OWNER)", "Owner (OWNER)"),
        OracleKvTablespace => ("表空间 (TABLESPACE)", "資料表空間 (TABLESPACE)", "Tablespace (TABLESPACE)"),
        OracleKvPartitioned => ("是否分区表 (PARTITIONED)", "是否為分割區資料表 (PARTITIONED)", "Partitioned (PARTITIONED)"),
        OracleKvTemporary => ("是否临时表 (TEMPORARY)", "是否為暫存資料表 (TEMPORARY)", "Temporary (TEMPORARY)"),
        OracleKvCompression => ("压缩模式 (COMPRESSION)", "壓縮模式 (COMPRESSION)", "Compression (COMPRESSION)"),
        OracleKvPctFree => ("空闲保留百分比 (PCT_FREE)", "空閒保留百分比 (PCT_FREE)", "Free Space (PCT_FREE)"),
        OracleKvInitialExtent => ("初始区大小 (INITIAL_EXTENT)", "初始延伸區大小 (INITIAL_EXTENT)", "Initial Extent (INITIAL_EXTENT)"),
        OracleKvNextExtent => ("下一区大小 (NEXT_EXTENT)", "下一延伸區大小 (NEXT_EXTENT)", "Next Extent (NEXT_EXTENT)"),
        OracleKvNumRows => ("统计估算行数 (NUM_ROWS)", "統計估算資料列數 (NUM_ROWS)", "Estimated Rows (NUM_ROWS)"),
        OracleKvBlocks => ("数据块数 (BLOCKS)", "資料區塊數 (BLOCKS)", "Blocks (BLOCKS)"),
        OracleKvPartType => ("分区类型 (PARTITIONING_TYPE)", "分割區類型 (PARTITIONING_TYPE)", "Partitioning Type (PARTITIONING_TYPE)"),
        OracleKvSubpartType => ("子分区类型 (SUBPARTITIONING_TYPE)", "子分割區類型 (SUBPARTITIONING_TYPE)", "Subpartitioning Type (SUBPARTITIONING_TYPE)"),
        OracleKvPartCount => ("分区数量 (PARTITION_COUNT)", "分割區數量 (PARTITION_COUNT)", "Partition Count (PARTITION_COUNT)"),
        OracleBoolYes => ("是 (YES)", "是 (YES)", "Yes (YES)"),
        OracleBoolNo => ("否 (NO)", "否 (NO)", "No (NO)"),
        OracleStorageParamsTitle => (
            "表空间与物理存储参数",
            "資料表空間與實體儲存參數",
            "Tablespace & Physical Storage Parameters"
        ),
        OracleNoPartitionsDetail => (
            "未查询到分区明细（请确认账号具备 ALL_TAB_PARTITIONS / USER_TAB_PARTITIONS 权限）。",
            "未查詢到分割區明細（請確認帳號具備 ALL_TAB_PARTITIONS / USER_TAB_PARTITIONS 權限）。",
            "No partition details found (verify privileges on ALL_TAB_PARTITIONS / USER_TAB_PARTITIONS)."
        ),
        PartHeaderName => ("分区名", "分割區名稱", "Partition"),
        PartHeaderTablespace => ("表空间", "資料表空間", "Tablespace"),
        PartHeaderCompression => ("压缩", "壓縮", "Compression"),
        PartHeaderEstRows => ("估算行数", "估算列數", "Est. Rows"),
        PartHeaderHighValue => ("分区上限 (HIGH_VALUE)", "分割區上限 (HIGH_VALUE)", "High Value (HIGH_VALUE)"),

        // Relations tab
        BtnViewStructure => ("查看结构", "檢視結構", "Structure"),
        EmptyOutboundFk => ("无出向外键引用", "無對外外鍵參照", "No outbound foreign key references"),
        EmptyInboundFk => (
            "暂无其他表通过外键引用当前表",
            "暫無其他資料表透過外鍵參照目前資料表",
            "No other tables reference this table via foreign keys"
        ),

        // DDL tab & workspace states
        BtnCopyDdl => ("复制 DDL", "複製 DDL", "Copy DDL"),
        StatusCopiedDdl => ("已复制表 DDL 到剪贴板", "已複製資料表 DDL 至剪貼簿", "Table DDL copied to clipboard"),
        BtnOpenInSql => ("在 SQL 工作台打开", "在 SQL 工作台開啟", "Open in SQL Workbench"),
        EmptyDdl => ("暂无 DDL 内容", "暫無 DDL 內容", "No DDL available"),
        LoadingStructure => ("正在加载对象结构...", "正在載入物件結構...", "Loading object structure..."),
        DesignerNotInitialized => ("设计器尚未初始化", "設計器尚未初始化", "Designer not initialized"),
        EmptyTableDetail => ("暂无表结构详情", "暫無資料表結構詳情", "No table structure details available"),
    }
}

pub fn format_tab_with_count(label: &str, count: usize) -> String {
    format!("{label} ({count})")
}

pub fn format_prod_mysql_props_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("修改 MySQL 表属性 ({table})"),
        Locale::ZhTw => format!("修改 MySQL 資料表屬性 ({table})"),
        Locale::En => format!("Modify MySQL table properties ({table})"),
    }
}

pub fn format_mysql_props_updated_status(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已更新表属性：{table}"),
        Locale::ZhTw => format!("已更新資料表屬性：{table}"),
        Locale::En => format!("Updated table properties: {table}"),
    }
}

pub fn format_structure_tab_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{table}（结构）"),
        Locale::ZhTw => format!("{table}（結構）"),
        Locale::En => format!("{table} (Structure)"),
    }
}

pub fn format_oracle_partition_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 分区"),
        Locale::ZhTw => format!("{count} 個分割區"),
        Locale::En => format!("{count} {}", en_plural(count, "partition", "partitions")),
    }
}

pub fn format_oracle_partition_list_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("分区清单 ({count})"),
        Locale::ZhTw => format!("分割區清單 ({count})"),
        Locale::En => format!("Partitions ({count})"),
    }
}

pub fn format_outbound_fk_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("出向外键 — 引用其他表 ({count})"),
        Locale::ZhTw => format!("對外外鍵 — 參照其他資料表 ({count})"),
        Locale::En => format!("Outbound Foreign Keys — Referenced Tables ({count})"),
    }
}

pub fn format_inbound_fk_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("入向外键 — 被其他表引用 ({count})"),
        Locale::ZhTw => format!("連入外鍵 — 被其他資料表參照 ({count})"),
        Locale::En => format!("Inbound Foreign Keys — Referencing Tables ({count})"),
    }
}

pub fn format_ddl_line_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 行"),
        Locale::ZhTw => format!("{count} 行"),
        Locale::En => format!("{count} {}", en_plural(count, "line", "lines")),
    }
}

pub fn format_summary_counts(cols: usize, idxs: usize, fks: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{cols} 字段 · {idxs} 索引 · {fks} 外键"),
        Locale::ZhTw => format!("{cols} 欄位 · {idxs} 索引 · {fks} 外鍵"),
        Locale::En => format!(
            "{cols} {} · {idxs} {} · {fks} {}",
            en_plural(cols, "col", "cols"),
            en_plural(idxs, "idx", "idxs"),
            en_plural(fks, "FK", "FKs")
        ),
    }
}
