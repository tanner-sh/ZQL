//! Resource Explorer trilingual messages and formatters.

use zql_core::i18n::Locale;

zql_core::define_messages! {
    pub enum ExplorerMsg {
        // Object kind labels
        KindTables => ("表", "資料表", "Tables"),
        KindViews => ("视图", "檢視表", "Views"),
        KindMaterializedViews => ("物化视图", "實體化檢視表", "Materialized Views"),
        KindSequences => ("序列", "序列", "Sequences"),
        KindTriggers => ("触发器", "觸發程序", "Triggers"),
        KindProcedures => ("存储过程", "預存程序", "Procedures"),
        KindFunctions => ("函数", "函式", "Functions"),

        // Sidebar head & filter bar
        FilterPlaceholder => ("过滤对象...", "篩選物件...", "Filter objects..."),
        RefreshMetadataTooltip => ("刷新元数据", "重新整理中繼資料", "Refresh Metadata"),
        TreeOptionsTooltip => ("对象树选项", "物件樹選項", "Object Tree Options"),
        ExpandAllGroups => ("展开全部分组", "展開全部分組", "Expand All Groups"),
        CollapseAllNodes => ("折叠全部节点", "收合全部節點", "Collapse All Nodes"),
        ShowFavoritesOnly => ("仅显示收藏对象", "僅顯示收藏物件", "Show Favorites Only"),
        ShowObjectComments => ("显示对象注释", "顯示物件註解", "Show Object Comments"),
        HideSidebar => ("收起侧栏", "收合側邊欄", "Hide Sidebar"),
        ConnectDatabase => ("连接数据库", "連線資料庫", "Connect to Database"),
        SchemaDefault => ("默认", "預設", "Default"),
        NoSchemasAvailable => ("暂无可用 Schema", "暫無可用 Schema", "No schemas available"),
        SystemSchemasHeading => ("系统 Schema (SYS)", "系統 Schema (SYS)", "System Schemas (SYS)"),
        LoadingMetadata => ("加载元数据...", "載入中繼資料...", "Loading metadata..."),

        // Empty states & group headers
        NoMatchingFavorites => ("未找到匹配的收藏对象", "找不到符合的收藏物件", "No matching favorites"),
        NoFavoritesForConnection => (
            "当前连接暂无收藏对象",
            "目前連線暫無收藏物件",
            "No favorite objects in this connection"
        ),
        FavoritesEmptyHint => (
            "在对象行悬停或右键点击星标即可加入收藏",
            "將游標停在物件列或右鍵點擊星號即可加入收藏",
            "Hover an object row or right-click and star it to add favorites"
        ),
        NoMatchingObjects => ("未找到匹配对象", "找不到符合的物件", "No matching objects"),
        NoObjectsInSchema => ("当前 Schema 暂无对象", "目前 Schema 暫無物件", "No objects in this schema"),
        FavoritesGroupLabel => ("收藏", "收藏", "Favorites"),
        NewTableMenuItem => ("新建表…", "建立資料表…", "New Table…"),
        RefreshTablesMenuItem => ("刷新表列表", "重新整理資料表清單", "Refresh Table List"),
        EmptyGroupHint => ("暂无对象", "暫無物件", "No objects"),
        LoadingColumns => ("正在加载字段…", "正在載入欄位…", "Loading columns…"),
        NoColumnMetadata => ("无字段元数据", "無欄位中繼資料", "No column metadata"),

        // Row quick actions & context menus
        OpenTableStructureTooltip => ("打开表结构", "開啟資料表結構", "Open Table Structure"),
        NewSelectQueryTooltip => ("新建查询 SELECT", "新增查詢 SELECT", "New SELECT Query"),
        AddFavorite => ("加入收藏", "加入收藏", "Add to Favorites"),
        RemoveFavorite => ("取消收藏", "取消收藏", "Remove from Favorites"),
        CtxOpenData => ("打开数据", "開啟資料", "Open Data"),
        CtxTableDesign => ("表结构 / 设计", "資料表結構 / 設計", "Structure / Design"),
        CtxViewSource => ("查看定义 / 源码", "檢視定義 / 原始碼", "View Definition / Source"),
        CtxGenerateDdl => ("生成 DDL", "產生 DDL", "Generate DDL"),
        CtxRenameTable => ("重命名表…", "重新命名資料表…", "Rename Table…"),
        CtxCopyName => ("复制名称", "複製名稱", "Copy Name"),
        CtxDataSearch => ("数据检索", "資料搜尋", "Search Data"),
        CtxDropTable => ("删除表…", "刪除資料表…", "Drop Table…"),

        // Column context menu
        CtxInsertColumnToSql => ("插入字段名到 SQL", "插入欄位名稱至 SQL", "Insert Column into SQL"),
        CtxCopyColumnName => ("复制字段名", "複製欄位名稱", "Copy Column Name"),
        CtxCopyQualifiedColumnName => (
            "复制限定名 (表.字段)",
            "複製完整名稱 (資料表.欄位)",
            "Copy Qualified Name (table.column)"
        ),
    }
}

pub fn format_explorer_jump_label(shortcut: &str, locale: Locale) -> String {
    let base = match locale {
        Locale::ZhCn => "快速跳转对象…",
        Locale::ZhTw => "快速跳轉物件…",
        Locale::En => "Jump to Object…",
    };
    if shortcut.is_empty() {
        base.to_string()
    } else {
        format!("{base} ({shortcut})")
    }
}

pub fn format_explorer_schema_tooltip(schema_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("浏览 Schema：{schema_label}（切换侧栏对象树，不影响 SQL 执行 Schema）")
        }
        Locale::ZhTw => {
            format!("瀏覽 Schema：{schema_label}（切換側邊欄物件樹，不影響 SQL 執行 Schema）")
        }
        Locale::En => format!(
            "Browsing schema: {schema_label} (changes sidebar tree only, not SQL execution schema)"
        ),
    }
}

pub fn format_explorer_columns_error(message: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("加载失败: {message}"),
        Locale::ZhTw => format!("載入失敗: {message}"),
        Locale::En => format!("Failed to load: {message}"),
    }
}

pub fn format_explorer_load_more(remaining: usize, loading_more: bool, locale: Locale) -> String {
    if loading_more {
        return match locale {
            Locale::ZhCn => "正在加载更多对象…",
            Locale::ZhTw => "正在載入更多物件…",
            Locale::En => "Loading more objects…",
        }
        .to_string();
    }
    if remaining > 0 {
        match locale {
            Locale::ZhCn => format!("加载更多（剩余 {remaining} 个）"),
            Locale::ZhTw => format!("載入更多（剩餘 {remaining} 個）"),
            Locale::En => format!("Load more ({remaining} remaining)"),
        }
    } else {
        match locale {
            Locale::ZhCn => "加载更多",
            Locale::ZhTw => "載入更多",
            Locale::En => "Load more",
        }
        .to_string()
    }
}

pub fn format_explorer_server_search(keyword: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("在服务端检索「{keyword}」"),
        Locale::ZhTw => format!("在伺服器搜尋「{keyword}」"),
        Locale::En => format!("Search server for \"{keyword}\""),
    }
}

pub fn format_table_structure_tab_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name} · 结构"),
        Locale::ZhTw => format!("{name} · 結構"),
        Locale::En => format!("{name} · Structure"),
    }
}

pub fn format_table_query_tab_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name} · 查询"),
        Locale::ZhTw => format!("{name} · 查詢"),
        Locale::En => format!("{name} · Query"),
    }
}
