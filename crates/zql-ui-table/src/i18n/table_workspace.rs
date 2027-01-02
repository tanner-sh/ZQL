//! Trilingual messages and formatters for `table_workspace.rs` (Table Data Workspace).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum TableWorkspaceMsg {
        // Dock & narrow inline toolbar actions
        DockFilter => ("筛选与排序", "篩選與排序", "Filter"),
        TooltipFilterSort => ("筛选与排序", "篩選與排序", "Filter & Sort"),
        ShortFilter => ("筛选", "篩選", "Filter"),
        ActionExport => ("导出", "匯出", "Export"),
        DockRefresh => ("刷新数据", "重新整理資料", "Refresh"),
        ActionAddRow => ("新增行", "新增列", "Add Row"),
        ShortAddRow => ("新增", "新增", "Add"),
        ActionImport => ("导入", "匯入", "Import"),
        ActionStructure => ("表结构", "資料表結構", "Structure"),
        ActionUndo => ("撤销", "復原", "Undo"),
        ActionRedo => ("重做", "重做", "Redo"),
        ActionDiscardAll => ("撤销全部", "放棄全部", "Discard"),
        BadgeNotEditable => ("不可编辑", "不可編輯", "Read-only"),
        FallbackNotEditableReason => (
            "不可编辑（缺少主键或只读）",
            "不可編輯（缺少主鍵或唯讀）",
            "Read-only (missing primary key or read-only connection)"
        ),
        TooltipCommitChanges => ("提交暂存变更 (⌘S)", "提交暫存變更 (⌘S)", "Commit changes (⌘S)"),

        // Page navigation & row count
        BtnFirstPage => ("回到首页", "首頁", "First"),
        BtnPrevPage => ("上一页", "上一頁", "Prev"),
        BtnNextPage => ("下一页", "下一頁", "Next"),
        CountingRows => ("统计中...", "統計中...", "Counting..."),
        BtnCountRows => ("统计总行数 COUNT(*)", "統計總列數 COUNT(*)", "Count Rows COUNT(*)"),
        RowCountTimeoutErr => (
            "COUNT(*) 超时（大表保护）",
            "COUNT(*) 逾時（大型資料表保護）",
            "COUNT(*) timed out (large table protection)"
        ),
        BtnClearAllQuery => ("清空条件", "清除條件", "Clear"),
        LoadingTableData => ("正在加载表数据...", "正在載入資料表資料...", "Loading table data..."),

        // Editing / page guard / conflict notices
        StatusFinishInlineEditFirst => (
            "请先完成当前单元格编辑",
            "請先完成目前儲存格編輯",
            "Please finish editing the current cell first"
        ),
        DiscardStagedDesc => (
            "继续加载会放弃本页暂存的增删改及撤销记录。要先提交，请取消并使用提交按钮。",
            "繼續載入將會放棄本頁暫存的新增、修改、刪除與復原記錄。若需先提交，請取消並點擊提交按鈕。",
            "Reloading will discard staged inserts, updates, deletes, and undo history on this page. Cancel and commit first to keep them."
        ),
        DiscardStagedConfirm => ("放弃修改", "放棄修改", "Discard Changes"),
        StatusKeptPendingOnLoad => (
            "加载期间有新的编辑，已保留原页面和暂存修改",
            "載入期間有新的編輯，已保留原頁面與暫存修改",
            "New edits were made while loading; kept current page and staged changes"
        ),
        ErrStagedChangedReopenPreview => (
            "暂存内容已变化，请关闭并重新预览。",
            "暫存內容已變更，請關閉並重新預覽。",
            "Staged changes were modified; close and reopen the preview."
        ),
        StatusConflictRebaseMine => (
            "已基于数据库最新行重放本地修改，正在重新打开提交预览...",
            "已依資料庫最新列重播本機修改，正在重新開啟提交預覽...",
            "Rebased local edits on the latest database row; reopening commit preview..."
        ),
        StatusConflictTookLatest => (
            "已采用数据库最新行数据并丢弃冲突编辑",
            "已採用資料庫最新列資料並放棄衝突編輯",
            "Adopted latest database row and discarded conflicting edits"
        ),
        StatusConflictAlreadyDeleted => (
            "该行在数据库中已被删除，已清除本地待删除标记",
            "該列在資料庫中已被刪除，已清除本機待刪除標記",
            "Row was already deleted in the database; cleared pending delete"
        ),
        ErrExportMaxRowsInvalid => (
            "最大导出行数必须为正整数（留空则使用默认上限）。",
            "最大匯出列數必須為正整數（留空則使用預設上限）。",
            "Max export rows must be a positive integer (leave blank for default)."
        ),
        ErrFilterEmptyColumn => (
            "筛选条件的列名不能为空",
            "篩選條件的欄位名稱不能為空",
            "Filter column name cannot be empty"
        ),
        BtnCountFilteredRows => (
            "统计筛选行数 COUNT(*)",
            "統計篩選列數 COUNT(*)",
            "Count Filtered COUNT(*)"
        ),
        StagingStripHint => (
            "本地暂存变更尚未提交事务",
            "本機暫存變更尚未提交交易",
            "Uncommitted local staged changes"
        ),
        BtnSqlChangePreview => ("SQL 变更预览", "SQL 變更預覽", "Preview SQL"),

        // Commit preview modal
        CommitModalTitle => ("SQL 变更预览与提交", "SQL 變更預覽與提交", "Preview & Commit SQL Changes"),
        BtnConfirmCommit => ("确认提交事务", "確認提交交易", "Commit Transaction"),

        // Export modal
        ExportMaxRowsPlaceholder => ("最大行数 (默认 10000)", "最大列數（預設 10000）", "Max rows (default 10000)"),
        ExportNotifTitle => ("导出表数据", "匯出資料表資料", "Export Table Data"),
        ExportLabelFormat => ("导出格式", "匯出格式", "Export Format"),
        ExportLabelMaxRows => ("最大导出行数", "最大匯出列數", "Max Rows"),
        ExportFooterHint => (
            "按当前筛选与排序条件重新查询导出",
            "依目前篩選與排序條件重新查詢匯出",
            "Re-queries and exports using active filters and sorts"
        ),
        BtnChoosePathAndExport => ("选择路径并导出…", "選擇路徑並匯出…", "Choose Path & Export…"),
        BtnDownloadExport => ("导出并下载", "匯出並下載", "Export & Download"),

        // Import modal
        ImportPathPlaceholder => (
            "输入本地 CSV / XLSX / JSON / SQL 文件路径（留空则使用下方文本）",
            "輸入本機 CSV / XLSX / JSON / SQL 檔案路徑（留空則使用下方文字）",
            "Local CSV / XLSX / JSON / SQL file path (leave blank to use pasted text)"
        ),
        ImportWebFilePlaceholder => (
            "点击右侧选择 CSV / XLSX / JSON / SQL 文件（留空则使用下方文本）",
            "點擊右側選擇 CSV / XLSX / JSON / SQL 檔案（留空則使用下方文字）",
            "Choose a CSV / XLSX / JSON / SQL file (or paste data below)"
        ),
        BtnClearFile => ("清除已选文件", "清除已選檔案", "Clear selected file"),
        ErrImportEmptySource => (
            "请指定待导入文件路径或在下方粘贴数据内容。",
            "請指定待匯入檔案路徑或在下方貼上資料內容。",
            "Specify an import file path or paste data below."
        ),
        BtnBrowseFile => ("选择文件…", "選擇檔案…", "Browse…"),
        PromptChooseImportFile => ("选择要导入的数据文件", "選擇要匯入的資料檔案", "Select Data File to Import"),
        ImportLabelFormat => ("导入格式", "匯入格式", "Import Format"),
        ImportLabelConflict => ("主键 / 唯一键冲突策略", "主鍵 / 唯一鍵衝突策略", "PK / Unique Conflict Policy"),
        ImportConflictInsert => ("INSERT（默认插入）", "INSERT（預設插入）", "INSERT (Default)"),
        ImportConflictSkip => ("SKIP（跳过冲突行）", "SKIP（略過衝突列）", "SKIP (Ignore Conflicts)"),
        ImportConflictUpsert => ("UPSERT（冲突更新）", "UPSERT（衝突更新）", "UPSERT (Update on Conflict)"),
        ImportLabelLocalFile => (
            "本地数据文件（留空则读取下方文本区）",
            "本機資料檔案（留空則讀取下方文字區）",
            "Local Data File (leave blank to read pasted text below)"
        ),
        ImportDirectNotice => (
            "SKIP 和 UPSERT 将直接导入数据库，不经过本地暂存。",
            "SKIP 與 UPSERT 將直接匯入資料庫，不經過本機暫存。",
            "SKIP and UPSERT import directly to the database without local staging."
        ),
        ImportStageSwitchLabel => (
            "小文件（≤ 10 MB）先暂存为表格待新增行，逐行核对后再提交（大于 10 MB 或 Excel 自动流式导入）",
            "小型檔案（≤ 10 MB）先暫存為資料表待新增列，逐列核對後再提交（大於 10 MB 或 Excel 自動串流匯入）",
            "Stage small files (≤ 10 MB) as pending insert rows to review before commit (> 10 MB or Excel streams directly)"
        ),
        ImportLabelInlinePaste => (
            "或直接粘贴 CSV / JSON / SQL 内容",
            "或直接貼上 CSV / JSON / SQL 內容",
            "Or Paste CSV / JSON / SQL Directly"
        ),
        BtnPreviewImportSql => ("预览生成 SQL", "預覽產生 SQL", "Preview SQL"),
        BtnRunImport => ("执行导入", "執行匯入", "Run Import"),
    }
}

pub fn format_read_file_err(path: &str, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取文件失败（{path}）：{err}"),
        Locale::ZhTw => format!("讀取檔案失敗（{path}）：{err}"),
        Locale::En => format!("Failed to read file ({path}): {err}"),
    }
}

pub fn format_dock_filter_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("筛选与排序 ({count})"),
        Locale::ZhTw => format!("篩選與排序 ({count})"),
        Locale::En => format!("Filter ({count})"),
    }
}

pub fn format_short_filter_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("筛选 ({count})"),
        Locale::ZhTw => format!("篩選 ({count})"),
        Locale::En => format!("Filter ({count})"),
    }
}

pub fn format_commit_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交 ({count})"),
        Locale::ZhTw => format!("提交 ({count})"),
        Locale::En => format!("Commit ({count})"),
    }
}

pub fn format_discard_prompt_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("放弃「{table}」的暂存修改？"),
        Locale::ZhTw => format!("放棄「{table}」的暫存修改？"),
        Locale::En => format!("Discard staged changes for \"{table}\"?"),
    }
}

pub fn format_loaded_page_status(
    table: &str,
    page: usize,
    rows: usize,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已加载 {table} 第 {page} 页（{rows} 行，{elapsed_ms} ms）"),
        Locale::ZhTw => format!("已載入 {table} 第 {page} 頁（{rows} 列，{elapsed_ms} ms）"),
        Locale::En => format!(
            "Loaded {table} page {page} ({rows} {}, {elapsed_ms} ms)",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_commit_refresh_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交已成功，但刷新失败。请重试刷新：{err}"),
        Locale::ZhTw => format!("提交已成功，但重新整理失敗。請重試重新整理：{err}"),
        Locale::En => format!("Commit succeeded, but refresh failed. Please retry: {err}"),
    }
}

pub fn format_table_data_error_source(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("表数据: {table}"),
        Locale::ZhTw => format!("資料表資料: {table}"),
        Locale::En => format!("Table Data: {table}"),
    }
}

pub fn format_total_rows_status(table: &str, count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{table} 总行数：{count} 行"),
        Locale::ZhTw => format!("{table} 總列數：{count} 列"),
        Locale::En => format!(
            "{table} total: {count} {}",
            en_plural(count.unsigned_abs(), "row", "rows")
        ),
    }
}

pub fn format_validation_blocked_status(
    row_1based: usize,
    msg: &str,
    total: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("提交已阻断：第 {row_1based} 行校验失败（{msg}），共 {total} 处错误")
        }
        Locale::ZhTw => {
            format!("提交已阻斷：第 {row_1based} 列驗證失敗（{msg}），共 {total} 處錯誤")
        }
        Locale::En => format!(
            "Commit blocked: row {row_1based} validation failed ({msg}); {total} total {}",
            en_plural(total, "error", "errors")
        ),
    }
}

pub fn format_prod_commit_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交表数据修改 ({table})"),
        Locale::ZhTw => format!("提交資料表資料修改 ({table})"),
        Locale::En => format!("Commit table edits ({table})"),
    }
}

pub fn format_prod_commit_detail(
    table: &str,
    inserts: usize,
    updates: usize,
    deletes: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "即将提交表 {table} 的数据变更（新增 {inserts} / 更新 {updates} / 删除 {deletes}）。"
        ),
        Locale::ZhTw => format!(
            "即將提交資料表 {table} 的資料變更（新增 {inserts} / 更新 {updates} / 刪除 {deletes}）。"
        ),
        Locale::En => format!(
            "About to commit edits to {table} ({inserts} insert, {updates} update, {deletes} delete)."
        ),
    }
}

pub fn format_committed_status(
    inserted: usize,
    updated: usize,
    deleted: usize,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("已提交：新增 {inserted}，更新 {updated}，删除 {deleted}（{elapsed_ms} ms）")
        }
        Locale::ZhTw => {
            format!("已提交：新增 {inserted}，更新 {updated}，刪除 {deleted}（{elapsed_ms} ms）")
        }
        Locale::En => format!(
            "Committed: {inserted} inserted, {updated} updated, {deleted} deleted ({elapsed_ms} ms)"
        ),
    }
}

pub fn format_commit_error_source(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("提交表数据: {table}"),
        Locale::ZhTw => format!("提交資料表資料: {table}"),
        Locale::En => format!("Commit Table Data: {table}"),
    }
}

pub fn format_prod_export_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出表数据 ({table})"),
        Locale::ZhTw => format!("匯出資料表資料 ({table})"),
        Locale::En => format!("Export table data ({table})"),
    }
}

pub fn format_prod_export_detail(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将按当前筛选与排序条件重新查询并导出 {table}。"),
        Locale::ZhTw => format!("將依目前篩選與排序條件重新查詢並匯出 {table}。"),
        Locale::En => format!("Will re-query and export {table} using active filters and sorts."),
    }
}

pub fn format_export_truncated(rows: usize, limit: usize, path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出已截断，仅保存前 {rows} 行（上限 {limit} 行）→ {path}"),
        Locale::ZhTw => format!("匯出已截斷，僅儲存前 {rows} 列（上限 {limit} 列）→ {path}"),
        Locale::En => format!(
            "Export truncated: saved first {rows} {} (limit {limit}) → {path}",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_export_success(rows: usize, bytes: usize, path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出成功：共 {rows} 行（{bytes} 字节）→ {path}"),
        Locale::ZhTw => format!("匯出成功：共 {rows} 列（{bytes} 位元組）→ {path}"),
        Locale::En => format!(
            "Exported {rows} {} ({bytes} B) → {path}",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_export_download_success(bytes: usize, file_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出成功（{bytes} 字节）→ {file_name}"),
        Locale::ZhTw => format!("匯出成功（{bytes} 位元組）→ {file_name}"),
        Locale::En => format!("Exported ({bytes} B) → {file_name}"),
    }
}

pub fn format_export_download_truncated(
    limit: Option<usize>,
    file_name: &str,
    locale: Locale,
) -> String {
    match (locale, limit) {
        (Locale::ZhCn, Some(lim)) => format!("导出已截断（上限 {lim} 行）→ {file_name}"),
        (Locale::ZhTw, Some(lim)) => format!("匯出已截斷（上限 {lim} 列）→ {file_name}"),
        (Locale::En, Some(lim)) => format!("Export truncated (limit {lim}) → {file_name}"),
        (Locale::ZhCn, None) => format!("导出已截断 → {file_name}"),
        (Locale::ZhTw, None) => format!("匯出已截斷 → {file_name}"),
        (Locale::En, None) => format!("Export truncated → {file_name}"),
    }
}

pub fn format_import_preview_ok(rows: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("预览成功：将导入约 {rows} 行（展示前 10 条 SQL）"),
        Locale::ZhTw => format!("預覽成功：將匯入約 {rows} 列（顯示前 10 筆 SQL）"),
        Locale::En => format!(
            "Preview ready: ~{rows} {} to import (showing first 10 SQL statements)",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_import_staged_status(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已暂存 {count} 条待新增行，请核对后按 Cmd/Ctrl+S 预览并提交"),
        Locale::ZhTw => format!("已暫存 {count} 筆待新增列，請核對後按 Cmd/Ctrl+S 預覽並提交"),
        Locale::En => format!(
            "Staged {count} pending insert {}; review and press Cmd/Ctrl+S to preview & commit",
            en_plural(count, "row", "rows")
        ),
    }
}

pub fn format_prod_import_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导入数据到表 ({table})"),
        Locale::ZhTw => format!("匯入資料至資料表 ({table})"),
        Locale::En => format!("Import data into table ({table})"),
    }
}

pub fn format_prod_import_detail(conflict: &str, format: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("冲突策略：{conflict}，格式：{format}"),
        Locale::ZhTw => format!("衝突策略：{conflict}，格式：{format}"),
        Locale::En => format!("Conflict policy: {conflict}, Format: {format}"),
    }
}

pub fn format_import_stream_done(rows: usize, stmts: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("流式导入完成：共导入 {rows} 行（执行 {stmts} 条语句）"),
        Locale::ZhTw => format!("串流匯入完成：共匯入 {rows} 列（執行 {stmts} 筆陳述式）"),
        Locale::En => format!(
            "Streaming import complete: {rows} {} imported ({stmts} {})",
            en_plural(rows, "row", "rows"),
            en_plural(stmts, "statement", "statements")
        ),
    }
}

pub fn format_import_stream_done_with_skipped(
    imported: usize,
    skipped: usize,
    stmts: usize,
    locale: Locale,
) -> String {
    if skipped == 0 {
        return format_import_stream_done(imported, stmts, locale);
    }
    match locale {
        Locale::ZhCn => {
            format!("流式导入完成：写入 {imported} 行，跳过 {skipped} 行（执行 {stmts} 条语句）")
        }
        Locale::ZhTw => {
            format!("串流匯入完成：寫入 {imported} 列，略過 {skipped} 列（執行 {stmts} 筆陳述式）")
        }
        Locale::En => format!(
            "Streaming import complete: {imported} {} imported, {skipped} skipped ({stmts} {})",
            en_plural(imported, "row", "rows"),
            en_plural(stmts, "statement", "statements")
        ),
    }
}

pub fn format_badge_insert_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("+{count} 新增"),
        Locale::ZhTw => format!("+{count} 新增"),
        Locale::En => format!("+{count} Insert"),
    }
}

pub fn format_badge_update_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("~{count} 更新"),
        Locale::ZhTw => format!("~{count} 更新"),
        Locale::En => format!("~{count} Update"),
    }
}

pub fn format_badge_modify_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("~{count} 修改"),
        Locale::ZhTw => format!("~{count} 修改"),
        Locale::En => format!("~{count} Modified"),
    }
}

pub fn format_badge_delete_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("-{count} 删除"),
        Locale::ZhTw => format!("-{count} 刪除"),
        Locale::En => format!("-{count} Delete"),
    }
}

pub fn format_badge_pending_delete_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("-{count} 待删"),
        Locale::ZhTw => format!("-{count} 待刪"),
        Locale::En => format!("-{count} Pending Del"),
    }
}

pub fn format_badge_total_sql(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 条 SQL"),
        Locale::ZhTw => format!("共 {count} 筆 SQL"),
        Locale::En => format!("{count} SQL {}", en_plural(count, "stmt", "stmts")),
    }
}

pub fn format_export_modal_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出表数据 — {table}"),
        Locale::ZhTw => format!("匯出資料表資料 — {table}"),
        Locale::En => format!("Export Table Data — {table}"),
    }
}

pub fn format_import_modal_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导入数据 — {table}"),
        Locale::ZhTw => format!("匯入資料 — {table}"),
        Locale::En => format!("Import Data — {table}"),
    }
}

pub fn format_count_recalc_label(count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("总计 {count} 行（重算）"),
        Locale::ZhTw => format!("總計 {count} 列（重算）"),
        Locale::En => format!(
            "Total {count} {} (Recount)",
            en_plural(count.unsigned_abs(), "row", "rows")
        ),
    }
}

pub fn format_page_summary(page: usize, rows: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("第 {page} 页 · 本页 {rows} 行"),
        Locale::ZhTw => format!("第 {page} 頁 · 本頁 {rows} 列"),
        Locale::En => format!("Page {page} · {rows} {}", en_plural(rows, "row", "rows")),
    }
}

pub fn format_page_size_label(size: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("每页 {size} 行"),
        Locale::ZhTw => format!("每頁 {size} 列"),
        Locale::En => format!("{size} / page"),
    }
}

pub fn format_filtered_rows_status(table: &str, count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{table} 筛选命中行数：{count} 行"),
        Locale::ZhTw => format!("{table} 篩選符合列數：{count} 列"),
        Locale::En => format!(
            "{table} filtered total: {count} {}",
            en_plural(count.unsigned_abs(), "row", "rows")
        ),
    }
}

pub fn format_filtered_count_recalc_label(count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命中 {count} 行（重算）"),
        Locale::ZhTw => format!("符合 {count} 列（重算）"),
        Locale::En => format!(
            "Matched {count} {} (Recount)",
            en_plural(count.unsigned_abs(), "row", "rows")
        ),
    }
}

pub fn format_import_file_too_large(
    path: &str,
    size_mb: u64,
    limit_mb: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "导入文件过大（{path}：{size_mb} MB，上限 {limit_mb} MB），请拆分文件或使用大 SQL 文件后台执行。"
        ),
        Locale::ZhTw => format!(
            "匯入檔案過大（{path}：{size_mb} MB，上限 {limit_mb} MB），請拆分檔案或使用大型 SQL 檔案背景執行。"
        ),
        Locale::En => format!(
            "Import file is too large ({path}: {size_mb} MB, limit {limit_mb} MB). Split the file or run a background SQL file task."
        ),
    }
}

pub fn format_filter_invalid_val(col: &str, raw: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("筛选列「{col}」的值 \"{raw}\" 格式无效"),
        Locale::ZhTw => format!("篩選欄位「{col}」的值 \"{raw}\" 格式無效"),
        Locale::En => format!("Invalid filter value \"{raw}\" for column \"{col}\""),
    }
}

pub fn format_filter_unknown_col(col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("筛选列「{col}」不在当前表元数据中"),
        Locale::ZhTw => format!("篩選欄位「{col}」不在目前資料表中繼資料中"),
        Locale::En => format!("Filter column \"{col}\" does not exist in table metadata"),
    }
}

pub fn format_prod_count_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("统计生产表 {table} 筛选行数 COUNT(*)"),
        Locale::ZhTw => format!("統計正式資料表 {table} 篩選列數 COUNT(*)"),
        Locale::En => format!("Count filtered rows COUNT(*) on production table {table}"),
    }
}

pub fn format_prod_count_detail(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将在生产环境对表 {table} 执行按当前筛选条件的 COUNT(*) 查询。"),
        Locale::ZhTw => {
            format!("將在正式環境對資料表 {table} 執行依目前篩選條件的 COUNT(*) 查詢。")
        }
        Locale::En => {
            format!("Will execute a filtered COUNT(*) query on production table {table}.")
        }
    }
}
