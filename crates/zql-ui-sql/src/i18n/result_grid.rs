//! Trilingual messages and formatters for `result_grid`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum ResultGridMsg {
        // Copy format labels
        CopyShortPipe => ("管道 |", "管線 |", "Pipe |"),
        CopyShortMarkdown => ("管道表 MD", "管線表 MD", "MD Table"),
        CopyMenuTsv => ("TSV（制表符分隔）", "TSV（定位字元分隔）", "TSV (Tab-separated)"),
        CopyMenuPipe => ("管道风格（| 分隔）", "管線風格（| 分隔）", "Pipe-delimited (|)"),
        CopyMenuMarkdown => ("管道表格（Markdown）", "管線表格（Markdown）", "Markdown Table"),
        CopyMenuInsertSql => ("SQL INSERT 语句", "SQL INSERT 陳述式", "SQL INSERT Statements"),
        CopyMenuCsv => ("CSV（含表头）", "CSV（含表頭）", "CSV (with header)"),
        CopyMenuJson => ("JSON 数组", "JSON 陣列", "JSON Array"),

        // Column header tooltip segments
        ColTypeUndeclared => ("类型: 未声明", "類型: 未宣告", "Type: unspecified"),
        ColNullable => ("可空 (NULL)", "可為空 (NULL)", "Nullable (NULL)"),
        ColNotNull => ("非空 (NOT NULL)", "非空 (NOT NULL)", "NOT NULL"),
        ColReadonlyPk => ("只读/主键", "唯讀/主鍵", "Read-only / PK"),

        // Filter operators
        OpContains => ("包含", "包含", "Contains"),
        OpNotContains => ("不包含", "不包含", "Does not contain"),
        OpEq => ("等于 (=)", "等於 (=)", "Equals (=)"),
        OpNe => ("不等于 (!=)", "不等於 (!=)", "Not equal (!=)"),
        OpGt => ("大于 (>)", "大於 (>)", "Greater than (>)"),
        OpGte => ("大于等于 (>=)", "大於等於 (>=)", "Greater or equal (>=)"),
        OpLt => ("小于 (<)", "小於 (<)", "Less than (<)"),
        OpLte => ("小于等于 (<=)", "小於等於 (<=)", "Less or equal (<=)"),
        OpStartsWith => ("前缀匹配", "開頭符合", "Starts with"),
        OpEndsWith => ("后缀匹配", "結尾符合", "Ends with"),
        OpIsNull => ("为 NULL", "為 NULL", "Is NULL"),
        OpIsNotNull => ("非 NULL", "非 NULL", "Is not NULL"),

        // Context menu static items
        CtxCopyRowTsv => ("复制整行 (TSV)", "複製整列 (TSV)", "Copy Row (TSV)"),
        CtxCopyRowPipe => ("复制整行 (管道分隔 |)", "複製整列 (管線分隔 |)", "Copy Row (Pipe |)"),
        CtxCopyRowInsert => ("复制整行为 INSERT", "複製整列為 INSERT", "Copy Row as INSERT"),
        CtxEditRow => ("编辑此行", "編輯此列", "Edit Row"),
        CtxSetNull => ("设为 NULL", "設為 NULL", "Set NULL"),
        CtxSetEmptyString => ("设为空字符串", "設為空字串", "Set Empty String"),
        CtxUndoCellEdit => ("撤销此单元格修改", "復原此儲存格修改", "Revert Cell Edit"),

        // Input placeholders
        QuickFilterPlaceholder => (
            "筛选结果（回车查询）",
            "篩選結果（按 Enter 查詢）",
            "Filter results (Enter)"
        ),
        DraftFilterValPlaceholder => (
            "输入筛选值后按 Enter 添加...",
            "輸入篩選值後按 Enter 新增...",
            "Filter value (Enter to add)..."
        ),
        CustomPageSizePlaceholder => ("1~10000", "1~10000", "1-10000"),

        // Status & validation messages
        PendingEditsWarning => (
            "请先提交或放弃当前结果集的行内修改",
            "請先提交或捨棄目前結果集的列內修改",
            "Commit or discard pending inline edits first"
        ),
        InvalidPageSizeError => (
            "请输入 1 ~ 10000 之间的有效每页行数",
            "請輸入 1 ~ 10000 之間的有效每頁列數",
            "Enter a valid page size between 1 and 10,000"
        ),
        ReadonlyCannotEdit => (
            "当前连接为只读模式，无法编辑查询结果",
            "目前連線為唯讀模式，無法編輯查詢結果",
            "Connection is read-only; query results cannot be edited"
        ),
        ResultNotEditable => (
            "当前查询结果不可编辑（仅支持包含主键的单表查询）",
            "目前查詢結果不可編輯（僅支援包含主鍵的單表查詢）",
            "Query results are not editable (requires single-table query with primary key)"
        ),
        ReadonlyColRedirected => (
            "主键或只读列不可修改，已进入该行可编辑字段",
            "主鍵或唯讀欄位不可修改，已進入此列可編輯欄位",
            "Primary key or read-only column cannot be edited; focused an editable column"
        ),
        UnknownColSourceError => (
            "列来源不明确，无法提交修改",
            "欄位來源不明確，無法提交修改",
            "Ambiguous column source; cannot commit changes"
        ),
        MissingRowLocatorError => (
            "缺少行定位信息，无法提交修改",
            "缺少列定位資訊，無法提交修改",
            "Missing row locator; cannot commit changes"
        ),
        ConfirmCommitInlineEditsAction => (
            "提交结果集行内修改",
            "提交結果集列內修改",
            "Commit Inline Result Edits"
        ),

        // Pane mode & tabs
        PaneCollapseTooltip => ("折叠结果区", "摺疊結果區", "Collapse results pane"),
        PaneNormalTooltip => ("标准分屏", "標準分割", "Standard split view"),
        PaneRestoreTooltip => ("还原分屏", "還原分割", "Restore split view"),
        PaneMaximizeTooltip => ("最大化结果区", "最大化結果區", "Maximize results pane"),
        ResultsHeading => ("执行结果", "執行結果", "Results"),
        TabResult => ("结果", "結果", "Result"),
        TabExplain => ("执行计划", "執行計畫", "EXPLAIN"),
        ColFilterTooltip => ("列筛选", "欄位篩選", "Column Filters"),
        ClearSelectionMenuItem => (
            "清空当前选区 (Esc)",
            "清除目前選取 (Esc)",
            "Clear Selection (Esc)"
        ),
        EditCurrentRowTooltip => ("编辑当前行", "編輯目前列", "Edit current row"),
        ExportResultsTooltip => ("导出查询结果", "匯出查詢結果", "Export query results"),
        PageSizeLabel => ("每页行数:", "每頁列數:", "Rows/page:"),
        PageSizeIdleTooltip => (
            "设置查询每页返回的最大行数（1 ~ 10000）",
            "設定查詢每頁傳回的最大列數（1 ~ 10000）",
            "Set maximum rows returned per page (1-10,000)"
        ),
        PageSizeFooterTooltip => (
            "切换或自定义查询每页行数（1 ~ 10000）",
            "切換或自訂查詢每頁列數（1 ~ 10000）",
            "Change or customize rows per page (1-10,000)"
        ),
        CustomPageSizeItem => ("自定义每页行数…", "自訂每頁列數…", "Custom page size…"),
        SharedElapsedPrefix => ("总耗时 ", "總耗時 ", "Total "),
        ZeroRows => ("0 行", "0 列", "0 rows"),
        LocalFilterSortBadge => ("本地筛选/排序", "本機篩選/排序", "Local filter/sort"),
        FooterPerPagePrefix => ("每页", "每頁", "Per page"),
        FooterRowsSuffix => ("行", "列", "rows"),
        PrevPageTooltip => ("上一页", "上一頁", "Previous page"),
        NextPageTooltip => ("下一页", "下一頁", "Next page"),

        // Inline edit footer bar
        EditBarSetNull => ("设为 NULL", "設為 NULL", "Set NULL"),
        EditBarEmptyStr => ("空字符串", "空字串", "Empty"),
        EditBarCancel => ("取消", "取消", "Cancel"),
        EditBarApply => ("完成", "完成", "Done"),

        // States & empty guidance
        SqlExecFailedTitle => ("SQL 执行失败", "SQL 執行失敗", "SQL Execution Failed"),
        LoadingQuery => ("正在执行查询...", "正在執行查詢...", "Running query..."),
        StatementCompleted => ("语句执行完成", "陳述式執行完成", "Statement Completed"),
        EmptyResultsTitle => ("尚无执行结果", "尚無執行結果", "No Results Yet"),
        EmptyResultsHint => (
            "按 ⌘↵ 执行当前语句，或点击右上角「执行」运行查询",
            "按 ⌘↵ 執行目前陳述式，或點擊右上角「執行」執行查詢",
            "Press ⌘↵ to run the current statement, or click Run in the toolbar"
        ),
        EvictedResultsTitle => (
            "已自动释放后台标签页缓存的结果集以节省内存",
            "已自動釋放背景分頁快取的結果集以節省記憶體",
            "Background result set released to save memory"
        ),
        EvictedResultsHint => (
            "ZQL 不会将目标库业务数据落盘本地；按 ⌘↵ 或点击「执行」即可重新加载结果",
            "ZQL 不會將目標庫業務資料寫入本機磁碟；按 ⌘↵ 或點擊「執行」即可重新載入結果",
            "ZQL never caches remote table data on disk; press ⌘↵ or click Run to reload"
        ),

        // Conflict modal
        ConflictRowDeleted => ("(行已删除)", "(列已刪除)", "(Row deleted)"),
        ConflictModalTitle => (
            "行内编辑并发冲突",
            "列內編輯並行衝突",
            "Concurrent Edit Conflict"
        ),
        ConflictColHeader => ("列", "欄位", "Column"),
        ConflictOriginalHeader => ("原始值", "原始值", "Original"),
        ConflictMineHeader => ("我的修改", "我的修改", "My Changes"),
        ConflictLiveHeader => ("线上最新", "線上最新", "Latest in DB"),
        ConflictDismiss => ("稍后处理", "稍後處理", "Later"),
        ConflictDiscardAndRefresh => (
            "放弃修改并刷新最新行",
            "捨棄修改並重新整理最新列",
            "Discard & Reload Latest"
        ),

        // Column filter builder
        FilterSelectColumn => ("选择列", "選擇欄位", "Select column"),
        FilterLogicAnd => ("逻辑: AND", "邏輯: AND", "Logic: AND"),
        FilterLogicOr => ("逻辑: OR", "邏輯: OR", "Logic: OR"),
        FilterAddRule => ("添加条件", "新增條件", "Add Filter"),
        FilterClearAll => ("清空全部", "清除全部", "Clear All"),

        // Inline edit guardrails & commit preview modal
        NotNullCannotSetNull => (
            "该列为 NOT NULL，无法设为 NULL",
            "此欄位為 NOT NULL，無法設為 NULL",
            "Column is NOT NULL and cannot be set to NULL"
        ),
        OracleEmptyStringHint => (
            "提示：Oracle / OceanBase Oracle 会将空字符串 \"\" 视为 NULL",
            "提示：Oracle / OceanBase Oracle 會將空字串 \"\" 視為 NULL",
            "Note: Oracle / OceanBase Oracle treats empty string \"\" as NULL"
        ),
        OracleEmptyStringNotNullError => (
            "Oracle 会将空字符串 \"\" 视为 NULL，无法写入 NOT NULL 列",
            "Oracle 會將空字串 \"\" 視為 NULL，無法寫入 NOT NULL 欄位",
            "Oracle treats empty string \"\" as NULL, which violates NOT NULL"
        ),
        CommitPreviewTitle => (
            "确认提交 SQL 预览",
            "確認提交 SQL 預覽",
            "Review SQL Before Commit"
        ),
        CommitPreviewLoading => (
            "正在生成变更 SQL 预览...",
            "正在產生變更 SQL 預覽...",
            "Generating SQL change preview..."
        ),
        CommitPreviewConfirm => ("确认提交", "確認提交", "Confirm Commit"),
        CommitPreviewCancel => ("取消", "取消", "Cancel"),
    }
}

pub fn format_inline_commit_label(pending: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交 {pending} 处修改"),
        Locale::ZhTw => format!("提交 {pending} 處修改"),
        Locale::En => format!("Commit ({pending})"),
    }
}

pub fn format_col_type(ty: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("类型: {ty}"),
        Locale::ZhTw => format!("類型: {ty}"),
        Locale::En => format!("Type: {ty}"),
    }
}

pub fn format_col_source(tbl: &str, src_col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("来源: {tbl}.{src_col}"),
        Locale::ZhTw => format!("來源: {tbl}.{src_col}"),
        Locale::En => format!("Source: {tbl}.{src_col}"),
    }
}

pub fn format_col_remarks(header_line: &str, rem: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{header_line}\n备注: {rem}"),
        Locale::ZhTw => format!("{header_line}\n備註: {rem}"),
        Locale::En => format!("{header_line}\nComment: {rem}"),
    }
}

pub fn format_fallback_col_name(col_num: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列 {col_num}"),
        Locale::ZhTw => format!("欄位 {col_num}"),
        Locale::En => format!("Col {col_num}"),
    }
}

pub fn format_ctx_view_cell(col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("查看完整内容 / JSON ({col})"),
        Locale::ZhTw => format!("檢視完整內容 / JSON ({col})"),
        Locale::En => format!("View Full Content / JSON ({col})"),
    }
}

pub fn format_ctx_copy_cell(col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制单元格原值 ({col})"),
        Locale::ZhTw => format!("複製儲存格原始值 ({col})"),
        Locale::En => format!("Copy Cell Value ({col})"),
    }
}

pub fn format_ctx_copy_range_tsv(r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制框选 {r_cnt}×{c_cnt} 格 (TSV)"),
        Locale::ZhTw => format!("複製框選 {r_cnt}×{c_cnt} 格 (TSV)"),
        Locale::En => format!("Copy Selection {r_cnt}×{c_cnt} (TSV)"),
    }
}

pub fn format_ctx_copy_range_pipe(r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制框选 {r_cnt}×{c_cnt} 格 (管道分隔 |)"),
        Locale::ZhTw => format!("複製框選 {r_cnt}×{c_cnt} 格 (管線分隔 |)"),
        Locale::En => format!("Copy Selection {r_cnt}×{c_cnt} (Pipe |)"),
    }
}

pub fn format_ctx_copy_range_md(r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制框选 {r_cnt}×{c_cnt} 格 (管道表格 MD)"),
        Locale::ZhTw => format!("複製框選 {r_cnt}×{c_cnt} 格 (管線表格 MD)"),
        Locale::En => format!("Copy Selection {r_cnt}×{c_cnt} (Markdown)"),
    }
}

pub fn format_ctx_copy_range_insert(r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制框选 {r_cnt}×{c_cnt} 格为 INSERT"),
        Locale::ZhTw => format!("複製框選 {r_cnt}×{c_cnt} 格為 INSERT"),
        Locale::En => format!("Copy Selection {r_cnt}×{c_cnt} as INSERT"),
    }
}

pub fn format_ctx_copy_selected_tsv(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制已选 {count} 行 (TSV)"),
        Locale::ZhTw => format!("複製已選 {count} 列 (TSV)"),
        Locale::En => format!(
            "Copy {count} Selected {} (TSV)",
            en_plural(count, "Row", "Rows")
        ),
    }
}

pub fn format_ctx_copy_selected_pipe(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制已选 {count} 行 (管道分隔 |)"),
        Locale::ZhTw => format!("複製已選 {count} 列 (管線分隔 |)"),
        Locale::En => format!(
            "Copy {count} Selected {} (Pipe |)",
            en_plural(count, "Row", "Rows"),
        ),
    }
}

pub fn format_ctx_copy_selected_insert(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制已选 {count} 行为 INSERT"),
        Locale::ZhTw => format!("複製已選 {count} 列為 INSERT"),
        Locale::En => format!(
            "Copy {count} Selected {} as INSERT",
            en_plural(count, "Row", "Rows"),
        ),
    }
}

pub fn format_ctx_copy_column_all(col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制列「{col}」全部值"),
        Locale::ZhTw => format!("複製欄位「{col}」全部值"),
        Locale::En => format!("Copy All Values in \"{col}\""),
    }
}

pub fn format_ctx_batch_set_null(count: usize, col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将已选 {count} 行「{col}」设为 NULL"),
        Locale::ZhTw => format!("將已選 {count} 列「{col}」設為 NULL"),
        Locale::En => format!(
            "Set \"{col}\" to NULL for {count} Selected {}",
            en_plural(count, "Row", "Rows"),
        ),
    }
}

pub fn format_copied_matrix_status(
    fmt_short: &str,
    row_cnt: usize,
    col_cnt: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已按 {fmt_short} 复制 {row_cnt} 行 × {col_cnt} 列"),
        Locale::ZhTw => format!("已以 {fmt_short} 複製 {row_cnt} 列 × {col_cnt} 欄"),
        Locale::En => format!(
            "Copied {row_cnt} {} × {col_cnt} {} as {fmt_short}",
            en_plural(row_cnt, "row", "rows"),
            en_plural(col_cnt, "col", "cols"),
        ),
    }
}

pub fn format_copied_rows_tsv_status(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制已选 {count} 行 (TSV)"),
        Locale::ZhTw => format!("已複製已選 {count} 列 (TSV)"),
        Locale::En => format!(
            "Copied {count} selected {} (TSV)",
            en_plural(count, "row", "rows")
        ),
    }
}

pub fn format_copied_rows_pipe_status(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制已选 {count} 行 (管道分隔 |)"),
        Locale::ZhTw => format!("已複製已選 {count} 列 (管線分隔 |)"),
        Locale::En => format!(
            "Copied {count} selected {} (Pipe |)",
            en_plural(count, "row", "rows"),
        ),
    }
}

pub fn format_copied_rows_insert_status(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制已选 {count} 行 INSERT 语句"),
        Locale::ZhTw => format!("已複製已選 {count} 列 INSERT 陳述式"),
        Locale::En => format!(
            "Copied INSERT statements for {count} selected {}",
            en_plural(count, "row", "rows"),
        ),
    }
}

pub fn format_committed_inline_edits(updated: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已提交行内修改 ({updated} 行受影响)"),
        Locale::ZhTw => format!("已提交列內修改 ({updated} 列受影響)"),
        Locale::En => format!(
            "Committed inline edits ({updated} {} affected)",
            en_plural(updated, "row", "rows"),
        ),
    }
}

pub fn format_conflict_detected(message: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检测到并发修改冲突：{message}"),
        Locale::ZhTw => format!("偵測到並行修改衝突：{message}"),
        Locale::En => format!("Concurrent edit conflict detected: {message}"),
    }
}

pub fn format_commit_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交失败: {err}"),
        Locale::ZhTw => format!("提交失敗: {err}"),
        Locale::En => format!("Commit failed: {err}"),
    }
}

pub fn format_result_tab_single(row_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结果 ({row_cnt})"),
        Locale::ZhTw => format!("結果 ({row_cnt})"),
        Locale::En => format!("Result ({row_cnt})"),
    }
}

pub fn format_result_tab_numbered(num: usize, row_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结果 {num} ({row_cnt})"),
        Locale::ZhTw => format!("結果 {num} ({row_cnt})"),
        Locale::En => format!("Result {num} ({row_cnt})"),
    }
}

pub fn format_script_log_tab(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("日志 ({count})"),
        Locale::ZhTw => format!("日誌 ({count})"),
        Locale::En => format!("Log ({count})"),
    }
}

pub fn format_script_log_tab_with_failure(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("日志 ({count} · 有失败)"),
        Locale::ZhTw => format!("日誌 ({count} · 有失敗)"),
        Locale::En => format!("Log ({count} · failed)"),
    }
}

pub fn format_col_filter_active_tooltip(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("列筛选（已启用 {count} 条规则）"),
        Locale::ZhTw => format!("欄位篩選（已啟用 {count} 條規則）"),
        Locale::En => format!(
            "Column Filters ({count} active {})",
            en_plural(count, "rule", "rules"),
        ),
    }
}

pub fn format_copy_btn_label(fmt_short: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("复制: {fmt_short}"),
        Locale::ZhTw => format!("複製: {fmt_short}"),
        Locale::En => format!("Copy: {fmt_short}"),
    }
}

pub fn format_copy_tip_rows(fmt_menu: &str, count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("默认复制格式：{fmt_menu}（当前已勾选 {count} 行，按 ⌘C 立即复制）")
        }
        Locale::ZhTw => {
            format!("預設複製格式：{fmt_menu}（目前已勾選 {count} 列，按 ⌘C 立即複製）")
        }
        Locale::En => format!(
            "Default copy format: {fmt_menu} ({count} {} selected; press ⌘C to copy)",
            en_plural(count, "row", "rows"),
        ),
    }
}

pub fn format_copy_tip_range(fmt_menu: &str, r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("默认复制格式：{fmt_menu}（当前已选 {r_cnt} 行 × {c_cnt} 列，按 ⌘C 立即复制）")
        }
        Locale::ZhTw => {
            format!("預設複製格式：{fmt_menu}（目前已選 {r_cnt} 列 × {c_cnt} 欄，按 ⌘C 立即複製）")
        }
        Locale::En => format!(
            "Default copy format: {fmt_menu} ({r_cnt} {} × {c_cnt} {} selected; press ⌘C to copy)",
            en_plural(r_cnt, "row", "rows"),
            en_plural(c_cnt, "col", "cols"),
        ),
    }
}

pub fn format_copy_tip_default(fmt_menu: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("切换 ⌘C 默认复制格式（当前：{fmt_menu}）"),
        Locale::ZhTw => format!("切換 ⌘C 預設複製格式（目前：{fmt_menu}）"),
        Locale::En => format!("Switch default ⌘C copy format (current: {fmt_menu})"),
    }
}

pub fn format_copy_now_menu_item(fmt_short: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("立即复制当前选区 ({fmt_short})  ⌘C"),
        Locale::ZhTw => format!("立即複製目前選取 ({fmt_short})  ⌘C"),
        Locale::En => format!("Copy Selection Now ({fmt_short})  ⌘C"),
    }
}

pub fn format_default_copy_format_item(fmt_menu: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("默认格式：{fmt_menu}"),
        Locale::ZhTw => format!("預設格式：{fmt_menu}"),
        Locale::En => format!("Default: {fmt_menu}"),
    }
}

pub fn format_discard_pending_tooltip(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("放弃 {count} 处未提交修改"),
        Locale::ZhTw => format!("捨棄 {count} 處未提交修改"),
        Locale::En => format!(
            "Discard {count} pending {}",
            en_plural(count, "edit", "edits"),
        ),
    }
}

pub fn format_commit_pending_tooltip(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交 {count} 处行内修改"),
        Locale::ZhTw => format!("提交 {count} 處列內修改"),
        Locale::En => format!(
            "Commit {count} inline {}",
            en_plural(count, "edit", "edits"),
        ),
    }
}

pub fn format_page_size_option(sz: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("每页 {sz} 行"),
        Locale::ZhTw => format!("每頁 {sz} 列"),
        Locale::En => format!("{sz} / page"),
    }
}

pub fn format_row_range(start: usize, end: usize, page_rows: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {start}–{end} 行（本页 {page_rows} 行）"),
        Locale::ZhTw => format!("第 {start}–{end} 列（本頁 {page_rows} 列）"),
        Locale::En => format!("Rows {start}-{end} ({page_rows} on page)",),
    }
}

pub fn format_selected_rows_badge(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已选 {count} 行"),
        Locale::ZhTw => format!("已選 {count} 列"),
        Locale::En => format!("{count} {} selected", en_plural(count, "row", "rows")),
    }
}

pub fn format_selected_range_badge(r_cnt: usize, c_cnt: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已选 {r_cnt} 行 × {c_cnt} 列"),
        Locale::ZhTw => format!("已選 {r_cnt} 列 × {c_cnt} 欄"),
        Locale::En => format!("{r_cnt}×{c_cnt} selected"),
    }
}

pub fn format_page_number(page_num: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {page_num} 页"),
        Locale::ZhTw => format!("第 {page_num} 頁"),
        Locale::En => format!("Page {page_num}"),
    }
}

pub fn format_edit_bar_heading(row_num: usize, col_label: Option<&str>, locale: Locale) -> String {
    match (locale, col_label) {
        (Locale::ZhCn, Some(col)) => {
            format!("编辑第 {row_num} 行 · 字段「{col}」（Tab 切列 · Enter 完成 · Esc 取消）")
        }
        (Locale::ZhCn, None) => format!("编辑第 {row_num} 行（Tab 切列 · Enter 完成 · Esc 取消）"),
        (Locale::ZhTw, Some(col)) => {
            format!("編輯第 {row_num} 列 · 欄位「{col}」（Tab 切欄 · Enter 完成 · Esc 取消）")
        }
        (Locale::ZhTw, None) => format!("編輯第 {row_num} 列（Tab 切欄 · Enter 完成 · Esc 取消）"),
        (Locale::En, Some(col)) => {
            format!("Editing Row {row_num} · \"{col}\" (Tab next · Enter apply · Esc cancel)")
        }
        (Locale::En, None) => {
            format!("Editing Row {row_num} (Tab next · Enter apply · Esc cancel)")
        }
    }
}

pub fn format_affected_rows_badge(affected: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("影响 {affected} 行"),
        Locale::ZhTw => format!("影響 {affected} 列"),
        Locale::En => format!(
            "{affected} {} affected",
            en_plural(affected.max(0) as u64, "row", "rows"),
        ),
    }
}

pub fn format_elapsed_ms_badge(elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("耗时 {elapsed_ms} ms"),
        Locale::ZhTw => format!("耗時 {elapsed_ms} ms"),
        Locale::En => format!("Elapsed {elapsed_ms} ms"),
    }
}

pub fn format_commit_preview_summary(update_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("即将提交以下 {update_count} 条 UPDATE 语句，请核对后确认："),
        Locale::ZhTw => format!("即將提交以下 {update_count} 筆 UPDATE 陳述式，請核對後確認："),
        Locale::En => format!(
            "About to execute {update_count} UPDATE {}. Review before committing:",
            en_plural(update_count, "statement", "statements"),
        ),
    }
}

pub fn format_commit_preview_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("生成 SQL 预览失败: {err}"),
        Locale::ZhTw => format!("產生 SQL 預覽失敗: {err}"),
        Locale::En => format!("Failed to generate SQL preview: {err}"),
    }
}

pub fn format_tab_result_status(rows: usize, elapsed_ms: u64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结果集 · {rows} 行 · {elapsed_ms} ms"),
        Locale::ZhTw => format!("結果集 · {rows} 列 · {elapsed_ms} ms"),
        Locale::En => format!(
            "Result · {rows} {} · {elapsed_ms} ms",
            en_plural(rows, "row", "rows"),
        ),
    }
}
