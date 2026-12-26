//! Trilingual i18n dictionary and typed formatters for `data_panels.rs`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum DataMsg {
        // ── Shared status pills, connection picker & common labels ──
        StatusNotRun => ("未运行", "未執行", "Not run"),
        StatusSuccess => ("成功", "成功", "Success"),
        StatusFailed => ("失败", "失敗", "Failed"),
        StatusRunning => ("执行中", "執行中", "Running"),
        StatusEnabled => ("已启用", "已啟用", "Enabled"),
        StatusDisabled => ("已停用", "已停用", "Disabled"),
        SelectConnectionPlaceholder => ("请选择数据库连接", "請選擇資料庫連線", "Select database connection"),
        NoConnectionsAvailable => ("暂无可用连接", "暫無可用連線", "No connections available"),
        ErrSelectSourceAndTargetConn => (
            "请选择源连接和目标连接。",
            "請選擇來源連線與目標連線。",
            "Please select both source and target connections."
        ),
        LabelSourceConnRequired => ("源数据库连接 *", "來源資料庫連線 *", "Source Connection *"),
        LabelTargetConnRequired => ("目标数据库连接 *", "目標資料庫連線 *", "Target Connection *"),
        LabelSourceSchemaOptional => ("源 Schema（可选）", "來源 Schema（選填）", "Source Schema (Optional)"),
        LabelTargetSchemaOptional => ("目标 Schema（可选）", "目標 Schema（選填）", "Target Schema (Optional)"),
        LabelTimezone => ("调度时区", "排程時區", "Schedule Timezone"),
        BtnSendToSqlWorkbench => ("发送到 SQL 工作台", "傳送至 SQL 工作台", "Send to SQL Workbench"),
        BtnEdit => ("编辑", "編輯", "Edit"),
        BtnDelete => ("确认删除", "確認刪除", "Delete"),
        BtnRefresh => ("刷新", "重新整理", "Refresh"),
        BtnCollapse => ("收起", "收合", "Collapse"),
        PlaceholderDefaultSchema => ("默认 Schema", "預設 Schema", "Default schema"),
        PlaceholderLeaveBlankDefaultSchema => (
            "留空使用默认 Schema",
            "留空使用預設 Schema",
            "Leave blank for default schema"
        ),
        LabelSchema => ("Schema", "Schema", "Schema"),

        // ── 1. Schema Diff (`SchemaDiffPanelView`) ──
        SchemaDiffSrcSchemaPlaceholder => (
            "留空使用源连接默认 Schema",
            "留空使用來源連線預設 Schema",
            "Leave blank for source default schema"
        ),
        SchemaDiffDstSchemaPlaceholder => (
            "留空使用目标连接默认 Schema",
            "留空使用目標連線預設 Schema",
            "Leave blank for target default schema"
        ),
        SchemaDiffIncludeDrops => (
            "包含删表 / 删列语句 (DROP，默认关闭)",
            "包含刪表 / 刪欄陳述式 (DROP，預設關閉)",
            "Include DROP table/column statements (off by default)"
        ),
        SchemaDiffBtnCopyDdl => ("复制 DDL", "複製 DDL", "Copy DDL"),
        SchemaDiffMigrationTabTitle => ("结构差异迁移 DDL", "結構差異遷移 DDL", "Schema Diff Migration DDL"),
        SchemaDiffBtnCompare => ("开始结构对比", "開始結構比對", "Compare Schemas"),
        SchemaDiffResultHeading => ("结构差异结果", "結構差異結果", "Schema Diff Results"),
        SchemaDiffIdenticalTitle => (
            "源库与目标库表结构完全一致",
            "來源與目標資料庫結構完全一致",
            "Source and target schemas are identical"
        ),
        SchemaDiffStatusAdded => ("新增表", "新增資料表", "Added Table"),
        SchemaDiffStatusRemoved => ("目标多余表", "目標多餘資料表", "Target Only"),
        SchemaDiffStatusModified => ("结构变更", "結構變更", "Modified"),
        SchemaDiffEmptyTitle => (
            "选择源库与目标库后开始结构对比",
            "選擇來源與目標資料庫後開始結構比對",
            "Select source and target connections to compare schemas"
        ),
        SchemaDiffEmptySubtitle => (
            "支持跨连接或跨 Schema 比对表、列、主键与索引差异，并自动生成增量迁移 DDL",
            "支援跨連線或跨 Schema 比對資料表、欄位、主鍵與索引差異，並自動產生增量遷移 DDL",
            "Compare tables, columns, primary keys, and indexes across connections or schemas and generate incremental migration DDL"
        ),
        SchemaDiffDdlPreviewHeading => ("迁移 DDL 脚本预览", "遷移 DDL 指令碼預覽", "Migration DDL Preview"),

        // ── 2. Schema Snapshots & Drift (`SchemaSnapshotsPanelView`) ──
        SnapshotsSchemaPlaceholder => ("Schema / 数据库名称", "Schema / 資料庫名稱", "Schema / database name"),
        SnapshotsLabelPlaceholder => (
            "例如 v1.2 发布前基线（可选）",
            "例如 v1.2 發布前基準（選填）",
            "e.g. Pre-v1.2 release baseline (optional)"
        ),
        SnapshotsBtnCompareAb => ("对比快照 A ↔ B", "比對快照 A ↔ B", "Compare A ↔ B"),
        SnapshotsBtnCapture => ("捕获当前快照", "擷取目前快照", "Capture Snapshot"),
        SnapshotsLabelSchemaRequired => ("Schema / 数据库名称 *", "Schema / 資料庫名稱 *", "Schema / Database *"),
        SnapshotsLabelNoteOptional => ("快照备注标签（可选）", "快照備註標籤（選填）", "Snapshot Label (Optional)"),
        SnapshotsScheduleHeading => ("定时基线策略", "排程基準策略", "Scheduled Baseline Policies"),
        SnapshotsScheduleSubtitle => (
            "按 Cron 周期自动采集结构快照并按 SHA-256 去重归档",
            "依 Cron 週期自動擷取結構快照並以 SHA-256 去重封存",
            "Automatically capture schema snapshots on a Cron schedule with SHA-256 deduplication"
        ),
        SnapshotsBtnSaveTarget => ("保存定时策略", "儲存排程策略", "Save Schedule"),
        SnapshotsLabelCron => ("Cron 表达式", "Cron 運算式", "Cron Expression"),
        SnapshotsLabelKeepCount => ("保留份数", "保留份數", "Keep Snapshots"),
        SnapshotsMenuDisableTarget => ("停用定时策略", "停用排程策略", "Disable Schedule"),
        SnapshotsMenuEnableTarget => ("启用定时策略", "啟用排程策略", "Enable Schedule"),
        SnapshotsMenuDeleteTarget => ("删除定时策略", "刪除排程策略", "Delete Schedule"),
        SnapshotsEmptyTitle => ("暂无结构快照记录", "尚無結構快照紀錄", "No schema snapshots yet"),
        SnapshotsEmptySubtitle => (
            "确认上方 Schema 名称后点击右上角「捕获当前快照」，即可保存去重结构基线并诊断漂移",
            "確認上方 Schema 名稱後點擊右上角「擷取目前快照」，即可儲存去重結構基準並診斷漂移",
            "Confirm the schema name above and click \"Capture Snapshot\" to save a deduplicated baseline and detect drift"
        ),
        SnapshotsBadgeBaselineA => ("基线 A", "基準 A", "Baseline A"),
        SnapshotsBadgeTargetB => ("目标 B", "目標 B", "Target B"),
        SnapshotsBtnDriftLive => ("与当前漂移", "與目前漂移", "Check Drift"),
        SnapshotsTooltipTargetMore => ("定时策略操作", "排程策略操作", "Schedule actions"),
        SnapshotsTooltipMore => ("基线选择与管理", "基準選擇與管理", "Baseline selection & actions"),
        SnapshotsMenuClearA => ("取消基线 A", "取消基準 A", "Clear Baseline A"),
        SnapshotsMenuSetA => ("设为对比基线 A", "設為比對基準 A", "Set as Baseline A"),
        SnapshotsMenuClearB => ("取消目标 B", "取消目標 B", "Clear Target B"),
        SnapshotsMenuSetB => ("设为对比目标 B", "設為比對目標 B", "Set as Target B"),
        SnapshotsMenuDeleteSnapshot => ("删除历史快照", "刪除歷史快照", "Delete Snapshot"),
        SnapshotsConfirmDeleteTargetTitle => (
            "删除定时基线策略",
            "刪除排程基準策略",
            "Delete Scheduled Baseline Policy"
        ),
        SnapshotsConfirmDeleteTargetDesc => (
            "删除后将停止该 Schema 的定时结构快照采集（不影响已保存历史快照）。确认删除？",
            "刪除後將停止該 Schema 的排程結構快照擷取（不影響已儲存歷史快照）。確認刪除？",
            "Deleting this policy stops scheduled schema snapshot capture for this schema (existing snapshots remain). Continue?"
        ),
        SnapshotsConfirmDeleteSnapshotTitle => (
            "删除历史结构快照",
            "刪除歷史結構快照",
            "Delete Historical Schema Snapshot"
        ),
        SnapshotsConfirmDeleteSnapshotDesc => (
            "确认永久删除该历史结构快照？此操作不可撤销。",
            "確認永久刪除該歷史結構快照？此操作無法復原。",
            "Permanently delete this historical schema snapshot? This action cannot be undone."
        ),
        SnapshotsErrKeepCount => (
            "保留份数须为 1–3650 之间的正整数。",
            "保留份數須為 1–3650 之間的正整數。",
            "Keep snapshots count must be an integer between 1 and 3650."
        ),
        DriftStatusAdded => ("新增", "新增", "Added"),
        DriftStatusRemoved => ("删除", "刪除", "Removed"),
        DriftStatusModified => ("变更", "變更", "Modified"),

        // ── 3. Data Diff (`DataDiffPanelView`) ──
        DataDiffSchemaPlaceholder => ("留空使用默认", "留空使用預設", "Optional"),
        DataDiffTablePlaceholder => ("例如 orders", "例如 orders", "e.g. orders"),
        ErrDataDiffTablesRequired => (
            "请填写源表名和目标表名。",
            "請填寫來源資料表與目標資料表名稱。",
            "Please enter both source and target table names."
        ),
        DataDiffIncludeDelete => (
            "同步脚本包含 DELETE 语句（默认关闭防误删）",
            "同步指令碼包含 DELETE 陳述式（預設關閉以防誤刪）",
            "Include DELETE statements in sync script (off by default)"
        ),
        DataDiffSyncTabTitle => ("数据差异同步脚本", "資料差異同步指令碼", "Data Diff Sync Script"),
        DataDiffBtnCompare => ("开始数据对比", "開始資料比對", "Compare Data"),
        DataDiffSourceSchemaLabel => ("源 Schema（可选）", "來源 Schema（選填）", "Source Schema"),
        DataDiffTargetSchemaLabel => ("目标 Schema（可选）", "目標 Schema（選填）", "Target Schema"),
        LabelSourceTableRequired => ("源表名 *", "來源資料表 *", "Source Table *"),
        LabelTargetTableRequired => ("目标表名 *", "目標資料表 *", "Target Table *"),
        DataDiffColDiffType => ("差异类型", "差異類型", "Diff Type"),
        DataDiffColValuesCompare => (
            "逐列值对比（源值 → 目标值，变更列高亮）",
            "逐欄值比對（來源值 → 目標值，變更欄位醒目提示）",
            "Column Value Diff (Source → Target, changed columns highlighted)"
        ),
        DataDiffFilteredEmptyTitle => (
            "当前筛选条件下无差异行",
            "目前篩選條件下無差異資料列",
            "No differing rows match the current filter"
        ),
        DataDiffFilteredEmptySubtitle => (
            "源表与目标表在所选维度的数据完全一致",
            "來源與目標資料表在所選維度的資料完全一致",
            "Source and target tables are identical for this filter"
        ),
        DataDiffKindSourceOnly => ("仅源表", "僅來源", "Source Only"),
        DataDiffKindTargetOnly => ("仅目标", "僅目標", "Target Only"),
        DataDiffKindModified => ("已修改", "已修改", "Modified"),
        DataDiffEmptyTitle => (
            "配置源表与目标表后执行主键哈希对比",
            "設定來源與目標資料表後執行主鍵雜湊比對",
            "Configure source and target tables to compare rows by primary key"
        ),
        DataDiffEmptySubtitle => (
            "支持跨数据库方言按主键比对新增、修改与缺失行，并一键生成同步 DML 脚本",
            "支援跨資料庫方言依主鍵比對新增、修改與缺失資料列，並一鍵產生同步 DML 指令碼",
            "Compare added, modified, and missing rows by primary key across dialects and generate sync DML scripts"
        ),
        DataDiffSyncPreviewHeading => ("数据同步脚本预览", "資料同步指令碼預覽", "Data Sync Script Preview"),
        DataDiffBtnCollapseScript => ("收起脚本", "收合指令碼", "Hide Script"),
        DataDiffBtnExpandScript => ("展开脚本", "展開指令碼", "Show Script"),

        // ── 4. Schema Export (`SchemaExportPanelView`) ──
        SchemaExportFilterPlaceholder => ("过滤对象名...", "篩選物件名稱...", "Filter objects..."),
        SchemaExportBtnRefreshObjects => ("刷新对象", "重新整理物件", "Refresh Objects"),
        SchemaExportBtnBackendSearch => ("全库检索", "全庫檢索", "Search DB"),
        SchemaExportBtnSaveSql => ("另存为 .sql…", "另存為 .sql…", "Save as .sql…"),
        SchemaExportNotifTitle => ("导出 Schema DDL", "匯出 Schema DDL", "Export Schema DDL"),
        SchemaExportBtnOpenSql => ("在 SQL 工作台打开", "在 SQL 工作台開啟", "Open in SQL Workbench"),
        SchemaExportTabTitle => ("Schema 批量导出 DDL", "Schema 批次匯出 DDL", "Schema Batch Export DDL"),
        SchemaExportBtnGenerate => ("生成拓扑序 DDL", "產生拓撲順序 DDL", "Generate DDL"),
        SchemaExportEmptyTitle => (
            "当前 Schema 暂无可导出对象",
            "目前 Schema 尚無可匯出物件",
            "No exportable objects in this schema"
        ),
        SchemaExportEmptySubtitle => (
            "确认上方 Schema 名称后点击「刷新对象」即可加载表、视图与可编程对象",
            "確認上方 Schema 名稱後點擊「重新整理物件」即可載入資料表、檢視與可程式化物件",
            "Confirm the schema name above and click \"Refresh Objects\" to load tables, views, and routines"
        ),
        SchemaExportBtnSelectAll => ("全选当前", "全選目前項目", "Select All"),
        SchemaExportBtnClearSelection => ("清空选择", "清除選取", "Clear"),
        SchemaExportDdlPreviewHeading => ("导出拓扑序 DDL 预览", "匯出拓撲順序 DDL 預覽", "Exported DDL Preview"),

        // ── 5. Scheduled Exports (`ScheduledExportsPanelView`) ──
        ScheduledNamePlaceholder => (
            "例如 每日订单汇总报表",
            "例如 每日訂單彙總報表",
            "e.g. Daily order summary"
        ),
        ScheduledCronValidMsg => (
            "Cron 表达式有效，已计算最近 5 次触发时间",
            "Cron 運算式有效，已計算接下來 5 次觸發時間",
            "Cron expression is valid; next 5 runs calculated"
        ),
        ErrScheduledNameOrSqlEmpty => (
            "任务名称和只读 SELECT 语句不能为空。",
            "任務名稱與唯讀 SELECT 陳述式不可為空。",
            "Task name and read-only SELECT query cannot be empty."
        ),
        ScheduledProdSaveDetail => (
            "生产环境定时导出需在保存时完成名称确认。",
            "正式環境排程匯出須於儲存時完成名稱確認。",
            "Production scheduled exports require connection-name confirmation when saving."
        ),
        ExportFmtCsv => ("CSV · 逗号分隔表格 (.csv)", "CSV · 逗號分隔表格 (.csv)", "CSV · Comma-separated (.csv)"),
        ExportFmtJson => ("JSON · 结构化数组 (.json)", "JSON · 結構化陣列 (.json)", "JSON · Structured array (.json)"),
        ExportFmtSql => ("SQL · INSERT 脚本 (.sql)", "SQL · INSERT 指令碼 (.sql)", "SQL · INSERT script (.sql)"),
        ExportFmtXml => ("XML · 标记文档 (.xml)", "XML · 標記文件 (.xml)", "XML · Markup document (.xml)"),
        ExportFmtMarkdown => ("Markdown · 文本表格 (.md)", "Markdown · 文字表格 (.md)", "Markdown · Text table (.md)"),
        ExportFmtXlsx => ("Excel · 工作簿 (.xlsx)", "Excel · 活頁簿 (.xlsx)", "Excel · Workbook (.xlsx)"),
        ScheduledBtnCommonTimezones => ("常用时区", "常用時區", "Presets"),
        ScheduledToolbarEditingHint => (
            "正在编辑定时导出任务（仅允许只读 SELECT 查询）",
            "正在編輯排程匯出任務（僅允許唯讀 SELECT 查詢）",
            "Editing scheduled export task (read-only SELECT queries only)"
        ),
        ScheduledBtnCancelEdit => ("取消编辑", "取消編輯", "Cancel Edit"),
        ScheduledBtnCronPreview => ("Cron 预览", "Cron 預覽", "Preview Cron"),
        ScheduledBtnUpdate => ("更新定时导出", "更新排程匯出", "Update Schedule"),
        ScheduledBtnCreate => ("创建定时导出", "建立排程匯出", "Create Schedule"),
        ScheduledLabelTaskNameRequired => ("任务名称 *", "任務名稱 *", "Task Name *"),
        ScheduledLabelExportFormat => ("导出文件格式", "匯出檔案格式", "Export Format"),
        ScheduledLabelCronRequired => ("Cron 调度表达式 *", "Cron 排程運算式 *", "Cron Schedule *"),
        ScheduledLabelReadonlySqlRequired => ("只读查询 SQL (SELECT) *", "唯讀查詢 SQL (SELECT) *", "Read-Only SQL (SELECT) *"),
        ScheduledEmptyTitle => ("暂无定时查询导出任务", "尚無排程查詢匯出任務", "No scheduled export tasks yet"),
        ScheduledEmptySubtitle => (
            "配置上方 Cron 周期、导出格式与只读查询后点击右上角「创建定时导出」",
            "設定上方 Cron 週期、匯出格式與唯讀查詢後點擊右上角「建立排程匯出」",
            "Configure Cron schedule, format, and read-only SQL above, then click \"Create Schedule\""
        ),
        ScheduledBtnRunNow => ("立即执行", "立即執行", "Run Now"),
        ScheduledTooltipTaskMore => ("定时任务操作", "排程任務操作", "Schedule actions"),
        ScheduledMenuDisableTask => ("停用定时任务", "停用排程任務", "Disable Schedule"),
        ScheduledMenuEnableTask => ("启用定时任务", "啟用排程任務", "Enable Schedule"),
        ScheduledMenuDeleteTask => ("删除定时任务", "刪除排程任務", "Delete Schedule"),
        ScheduledConfirmDeleteTitle => (
            "删除定时查询导出任务",
            "刪除排程查詢匯出任務",
            "Delete Scheduled Export Task"
        ),
        ScheduledConfirmDeleteDesc => (
            "删除后将停止后续定时调度执行。确认删除该定时导出任务？",
            "刪除後將停止後續排程執行。確認刪除該排程匯出任務？",
            "Deleting this task stops future scheduled runs. Delete this scheduled export task?"
        ),
        ScheduledBtnOpenFile => ("打开文件", "開啟檔案", "Open File"),
        ScheduledBtnDownloadSave => ("下载另存", "下載另存", "Save As"),
        ScheduledDownloadNotifTitle => ("下载导出产物", "下載匯出檔案", "Download Export"),
        ScheduledTooltipCopyArtifactPath => ("复制产物路径", "複製檔案路徑", "Copy file path"),

        // ── 6. Data Transfer (`DataTransferPanelView`) ──
        TransferTablePlaceholder => ("输入或从右侧选表", "輸入或從右側選表", "Type or pick table"),
        ErrTransferTargetTableEmpty => (
            "目标表名不能为空。",
            "目標資料表名稱不可為空。",
            "Target table name cannot be empty."
        ),
        TransferProdPrepareReadAction => (
            "跨连接数据传输（准备脚本 — 读取生产源库）",
            "跨連線資料傳輸（準備指令碼 — 讀取正式來源庫）",
            "Cross-connection transfer (prepare script — read production source)"
        ),
        TransferProdDirectReadAction => (
            "跨连接数据传输（读取生产源库）",
            "跨連線資料傳輸（讀取正式來源庫）",
            "Cross-connection transfer (read production source)"
        ),
        TransferLabelCustomSqlRequired => (
            "自定义源查询 SQL (SELECT) *",
            "自訂來源查詢 SQL (SELECT) *",
            "Custom Source SQL (SELECT) *"
        ),
        TransferTooltipPickSourceSchema => ("选择源 Schema", "選擇來源 Schema", "Select source schema"),
        TransferTooltipPickTargetSchema => ("选择目标 Schema", "選擇目標 Schema", "Select target schema"),
        TransferNoSchemasAvailable => ("暂无 Schema", "尚無 Schema", "No schemas available"),
        TransferBtnPickTable => ("选表", "選表", "Tables"),
        TransferNoTablesAvailable => ("暂无可选表", "尚無可選資料表", "No tables available"),
        TransferToolbarHint => (
            "支持两阶段流式落盘预检（推荐）或在线直接流式传输",
            "支援兩階段串流暫存預檢（建議）或線上直接串流傳輸",
            "Supports 2-stage staged preview (recommended) or direct streaming transfer"
        ),
        TransferBtnDirect => ("直接传输", "直接傳輸", "Direct Transfer"),
        TransferBtnRegenerateScript => ("重新生成脚本", "重新產生指令碼", "Regenerate Script"),
        TransferBtnPrepareStage1 => ("准备流式脚本 (阶段 1)", "準備串流指令碼 (階段 1)", "Prepare Script (Stage 1)"),
        TransferLabelSourceMode => ("源数据读取方式", "來源資料讀取方式", "Source Mode"),
        TransferModeTable => ("源表直传", "來源資料表直傳", "Source Table"),
        TransferModeCustomSql => ("自定义 SELECT 查询", "自訂 SELECT 查詢", "Custom SELECT"),
        TransferLabelConflictMode => ("目标写入冲突策略", "目標寫入衝突策略", "Target Conflict Policy"),
        TransferBtnCopyScriptPath => ("复制路径", "複製路徑", "Copy Path"),
        TransferBtnExecuted => ("已执行", "已執行", "Executed"),
        TransferBtnExecuteStage2 => ("启动后台执行 (阶段 2)", "啟動背景執行 (階段 2)", "Run in Background (Stage 2)"),
        TransferColumnMappingLabel => ("列映射：", "欄位對應：", "Columns:"),
        TransferProgressRunning => ("传输中", "傳輸中", "Transferring"),
        TransferBtnCancel => ("取消传输", "取消傳輸", "Cancel Transfer"),

        // ── 7. Full-Schema Data Search (`DataSearchPanelView`) ──
        SearchKeywordPlaceholder => (
            "输入要检索的字段值关键字...",
            "輸入要檢索的欄位值關鍵字...",
            "Enter keyword to search across columns..."
        ),
        PlaceholderUnlimited => ("不限制", "不限制", "Unlimited"),
        SearchStoppingStatus => (
            "正在停止全库数据检索...",
            "正在停止全庫資料檢索...",
            "Stopping full-schema data search..."
        ),
        ErrSearchSelectConn => (
            "请先选择要检索的数据库连接。",
            "請先選擇要檢索的資料庫連線。",
            "Please select a database connection first."
        ),
        ErrSearchKeywordEmpty => (
            "检索关键字不能为空。",
            "檢索關鍵字不可為空。",
            "Search keyword cannot be empty."
        ),
        SearchLabelMaxTables => ("扫描表数上限", "掃描資料表上限", "Max Tables"),
        SearchLabelMaxRows => ("每表采样行数", "每表取樣筆數", "Max Rows / Table"),
        SearchLabelTimeBudget => ("时间预算（秒）", "時間預算（秒）", "Time Budget (s)"),
        SearchProdDetail => (
            "将在目标连接 / Schema 下扫描基础表以检索匹配值。",
            "將在目標連線 / Schema 下掃描基礎資料表以檢索符合的值。",
            "Will scan base tables in the target connection / schema for matching values."
        ),
        SearchToolbarDefaultHint => (
            "自动跳过视图与二进制/LOB 列，默认不限制表数、行数与时间预算，可随时停止",
            "自動略過檢視與二進位/LOB 欄位，預設不限制資料表數、筆數與時間預算，可隨時停止",
            "Skips views and binary/LOB columns automatically; unlimited by default and cancellable at any time"
        ),
        SearchLoadingSchemas => ("加载 Schema 中...", "載入 Schema 中...", "Loading schemas..."),
        SearchDefaultSchemaUnbounded => (
            "默认 Schema（不限定）",
            "預設 Schema（不限定）",
            "Default schema (unscoped)"
        ),
        SearchSchemaPlaceholder => ("搜索 Schema…", "搜尋 Schema…", "Search schemas…"),
        SearchBtnStop => ("停止检索", "停止檢索", "Stop Search"),
        SearchBtnStart => ("开始检索", "開始檢索", "Start Search"),
        SearchLabelConnectionRequired => ("数据库连接 *", "資料庫連線 *", "Connection *"),
        SearchLabelScopeSchemaOptional => ("限定 Schema（可选）", "限定 Schema（選填）", "Scope Schema (Optional)"),
        SearchLabelKeywordRequired => ("检索关键字 *", "檢索關鍵字 *", "Search Keyword *"),
        SearchIncompleteDefaultNotice => (
            "本次检索未完整覆盖所有基础表。",
            "本次檢索未完整涵蓋所有基礎資料表。",
            "Search did not scan all base tables."
        ),
        SearchNoHitsTitle => (
            "未检索到包含该关键字的数据行",
            "未檢索到包含該關鍵字的資料列",
            "No rows matched this keyword"
        ),
        SearchMatchedColumnsLabel => ("命中列：", "命中欄位：", "Matched columns:"),
        SearchBtnDrillDown => ("打开钻取查询", "開啟鑽取查詢", "Open Drill-Down"),
        SearchEmptyTitle => (
            "选择数据库连接并输入关键字开始检索",
            "選擇資料庫連線並輸入關鍵字開始檢索",
            "Select a connection and enter a keyword to search"
        ),
        SearchEmptySubtitle => (
            "默认不限制表数、行数与时间预算，命中目标表后可一键跳转至 SQL 工作台执行钻取查询",
            "預設不限制資料表數、筆數與時間預算，命中目標資料表後可一鍵跳轉至 SQL 工作台執行鑽取查詢",
            "Unlimited by default; jump straight to the SQL Workbench with a drill-down query for any matched table"
        ),
    }
}

// ── 1. Schema Diff formatters ────────────────────────────────────────────────

pub fn format_schema_diff_added(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("新增 {count}"),
        Locale::ZhTw => format!("新增 {count}"),
        Locale::En => format!("Added {count}"),
    }
}

pub fn format_schema_diff_modified(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("修改 {count}"),
        Locale::ZhTw => format!("修改 {count}"),
        Locale::En => format!("Modified {count}"),
    }
}

pub fn format_schema_diff_removed(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("删除 {count}"),
        Locale::ZhTw => format!("刪除 {count}"),
        Locale::En => format!("Removed {count}"),
    }
}

pub fn format_schema_diff_identical(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("一致 {count}"),
        Locale::ZhTw => format!("一致 {count}"),
        Locale::En => format!("Identical {count}"),
    }
}

pub fn format_schema_diff_warnings_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结构对比告警 ({count})"),
        Locale::ZhTw => format!("結構比對警告 ({count})"),
        Locale::En => format!(
            "Schema Diff {} ({count})",
            en_plural(count, "Warning", "Warnings")
        ),
    }
}

pub fn format_schema_diff_identical_subtitle(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共比对 {count} 张表，未检测到表、列或索引差异"),
        Locale::ZhTw => format!("共比對 {count} 張資料表，未偵測到資料表、欄位或索引差異"),
        Locale::En => format!(
            "Compared {count} {}; no table, column, or index differences found",
            en_plural(count, "table", "tables")
        ),
    }
}

// ── 2. Schema Snapshots & Drift formatters ───────────────────────────────────

pub fn format_snapshot_deduplicated(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("结构未变化，已推进快照 #{id} 最近观测时间 (last_seen_at)"),
        Locale::ZhTw => format!("結構未變更，已更新快照 #{id} 最近觀測時間 (last_seen_at)"),
        Locale::En => format!("Schema unchanged; updated last_seen_at for snapshot #{id}"),
    }
}

pub fn format_snapshot_captured(id: i64, table_count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已捕获新快照 #{id}（{table_count} 张表）"),
        Locale::ZhTw => format!("已擷取新快照 #{id}（{table_count} 張資料表）"),
        Locale::En => format!(
            "Captured new snapshot #{id} ({table_count} {})",
            en_plural(table_count, "table", "tables")
        ),
    }
}

pub fn format_snapshot_target_saved(schema: &str, cron: &str, tz: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已保存定时快照策略：{schema} ({cron} · {tz})"),
        Locale::ZhTw => format!("已儲存排程快照策略：{schema} ({cron} · {tz})"),
        Locale::En => format!("Saved scheduled snapshot policy: {schema} ({cron} · {tz})"),
    }
}

pub fn format_snapshot_target_toggled(enabled: bool, schema: &str, locale: Locale) -> String {
    match (locale, enabled) {
        (Locale::ZhCn, true) => format!("已启用定时快照策略「{schema}」"),
        (Locale::ZhCn, false) => format!("已停用定时快照策略「{schema}」"),
        (Locale::ZhTw, true) => format!("已啟用排程快照策略「{schema}」"),
        (Locale::ZhTw, false) => format!("已停用排程快照策略「{schema}」"),
        (Locale::En, true) => format!("Enabled scheduled snapshot policy \"{schema}\""),
        (Locale::En, false) => format!("Disabled scheduled snapshot policy \"{schema}\""),
    }
}

pub fn format_snapshot_target_loaded(schema: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("已载入定时快照目标「{schema}」，修改后点击「保存定时策略」即可更新")
        }
        Locale::ZhTw => {
            format!("已載入排程快照目標「{schema}」，修改後點擊「儲存排程策略」即可更新")
        }
        Locale::En => format!(
            "Loaded scheduled snapshot target \"{schema}\". Edit and click \"Save Schedule\" to update."
        ),
    }
}

pub fn format_snapshot_count_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 份快照"),
        Locale::ZhTw => format!("{count} 份快照"),
        Locale::En => format!("{count} {}", en_plural(count, "snapshot", "snapshots")),
    }
}

pub fn format_snapshot_target_count_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个定时策略"),
        Locale::ZhTw => format!("{count} 個排程策略"),
        Locale::En => format!("{count} {}", en_plural(count, "schedule", "schedules")),
    }
}

pub fn format_snapshot_baseline_a_pill(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("基线 A: #{id}"),
        Locale::ZhTw => format!("基準 A: #{id}"),
        Locale::En => format!("Baseline A: #{id}"),
    }
}

pub fn format_snapshot_target_b_pill(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目标 B: #{id}"),
        Locale::ZhTw => format!("目標 B: #{id}"),
        Locale::En => format!("Target B: #{id}"),
    }
}

pub fn format_snapshot_keep_pill(keep: i32, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("最多保留 {keep} 份"),
        Locale::ZhTw => format!("最多保留 {keep} 份"),
        Locale::En => format!("Keep up to {keep}"),
    }
}

pub fn format_snapshot_pair_diff_title(
    baseline_id: i64,
    target_id: i64,
    added: usize,
    modified: usize,
    removed: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "双快照对比（基线 #{baseline_id} ↔ 目标 #{target_id} · 新增 {added} / 修改 {modified} / 删除 {removed}）"
        ),
        Locale::ZhTw => format!(
            "雙快照比對（基準 #{baseline_id} ↔ 目標 #{target_id} · 新增 {added} / 修改 {modified} / 刪除 {removed}）"
        ),
        Locale::En => format!(
            "Snapshot Diff (Baseline #{baseline_id} ↔ Target #{target_id} · +{added} / ~{modified} / -{removed})"
        ),
    }
}

pub fn format_snapshot_live_drift_title(
    baseline_id: i64,
    added: usize,
    modified: usize,
    removed: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "结构漂移诊断（基线 #{baseline_id} ↔ 当前实时库 · 新增 {added} / 修改 {modified} / 删除 {removed}）"
        ),
        Locale::ZhTw => format!(
            "結構漂移診斷（基準 #{baseline_id} ↔ 目前即時庫 · 新增 {added} / 修改 {modified} / 刪除 {removed}）"
        ),
        Locale::En => format!(
            "Schema Drift (Baseline #{baseline_id} ↔ Live DB · +{added} / ~{modified} / -{removed})"
        ),
    }
}

pub fn format_snapshot_timeline_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("去重快照时间线 ({count})"),
        Locale::ZhTw => format!("去重快照時間軸 ({count})"),
        Locale::En => format!("Deduplicated Snapshot Timeline ({count})"),
    }
}

pub fn format_table_count_pill(count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 张表"),
        Locale::ZhTw => format!("{count} 張資料表"),
        Locale::En => format!("{count} {}", en_plural(count, "table", "tables")),
    }
}

pub fn format_snapshot_meta_line(
    captured_at: &str,
    last_seen_at: &str,
    sha_short: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("首次捕获：{captured_at} · 最近观测：{last_seen_at} · SHA-256：{sha_short}")
        }
        Locale::ZhTw => {
            format!("首次擷取：{captured_at} · 最近觀測：{last_seen_at} · SHA-256：{sha_short}")
        }
        Locale::En => {
            format!("Captured: {captured_at} · Last seen: {last_seen_at} · SHA-256: {sha_short}")
        }
    }
}

pub fn format_snapshot_deleted(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除历史快照 #{id}"),
        Locale::ZhTw => format!("已刪除歷史快照 #{id}"),
        Locale::En => format!("Deleted snapshot #{id}"),
    }
}

pub fn format_snapshot_target_deleted(schema: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除定时快照策略「{schema}」"),
        Locale::ZhTw => format!("已刪除排程快照策略「{schema}」"),
        Locale::En => format!("Deleted scheduled snapshot policy \"{schema}\""),
    }
}

// ── 3. Data Diff formatters ──────────────────────────────────────────────────

pub fn format_filter_all(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("全部 ({count})"),
        Locale::ZhTw => format!("全部 ({count})"),
        Locale::En => format!("All ({count})"),
    }
}

pub fn format_data_diff_source_only_tab(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("仅源表 ({count})"),
        Locale::ZhTw => format!("僅來源 ({count})"),
        Locale::En => format!("Source Only ({count})"),
    }
}

pub fn format_data_diff_modified_tab(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("差异行 ({count})"),
        Locale::ZhTw => format!("差異列 ({count})"),
        Locale::En => format!("Modified ({count})"),
    }
}

pub fn format_data_diff_target_only_tab(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("仅目标 ({count})"),
        Locale::ZhTw => format!("僅目標 ({count})"),
        Locale::En => format!("Target Only ({count})"),
    }
}

pub fn format_data_diff_view_count_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前视图 {count} 条"),
        Locale::ZhTw => format!("目前檢視 {count} 筆"),
        Locale::En => format!("{count} in view"),
    }
}

pub fn format_data_diff_identical_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("一致 {count} 行"),
        Locale::ZhTw => format!("一致 {count} 筆"),
        Locale::En => format!("{count} identical {}", en_plural(count, "row", "rows")),
    }
}

pub fn format_data_diff_truncated_notice(shown: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "差异结果已达单次展示阈值：已虚拟加载全部 {shown} 条明细与同步语句，上方计数为全量统计。"
        ),
        Locale::ZhTw => format!(
            "差異結果已達單次顯示上限：已虛擬載入全部 {shown} 筆明細與同步陳述式，上方計數為完整統計。"
        ),
        Locale::En => format!(
            "Diff output reached batch limit: virtually loaded all {shown} {} and sync statements; summary counts above remain full totals.",
            en_plural(shown, "row", "rows")
        ),
    }
}

pub fn format_data_diff_extra_cols_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("+{count} 列"),
        Locale::ZhTw => format!("+{count} 欄"),
        Locale::En => format!("+{count} {}", en_plural(count, "col", "cols")),
    }
}

pub fn format_data_diff_skipped_lob(cols: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已跳过二进制/LOB 列：{cols}"),
        Locale::ZhTw => format!("已略過二進位/LOB 欄位：{cols}"),
        Locale::En => format!("Skipped binary/LOB columns: {cols}"),
    }
}

pub fn format_data_diff_pk_header(cols: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("主键 ({cols})"),
        Locale::ZhTw => format!("主鍵 ({cols})"),
        Locale::En => format!("Primary Key ({cols})"),
    }
}

pub fn format_data_diff_load_more(shown: usize, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("加载更多差异行（已显示 {shown} / {total}）"),
        Locale::ZhTw => format!("載入更多差異列（已顯示 {shown} / {total}）"),
        Locale::En => format!("Load more rows (showing {shown} / {total})"),
    }
}

// ── 4. Schema Export formatters ──────────────────────────────────────────────

pub fn format_schema_export_done(obj_count: usize, cycle_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("已按外键拓扑序导出 {obj_count} 个对象（循环依赖组 {cycle_count}）")
        }
        Locale::ZhTw => {
            format!("已依外鍵拓撲順序匯出 {obj_count} 個物件（循環相依群組 {cycle_count}）")
        }
        Locale::En => format!(
            "Exported {obj_count} {} in foreign-key dependency order ({cycle_count} dependency {})",
            en_plural(obj_count, "object", "objects"),
            en_plural(cycle_count, "cycle", "cycles")
        ),
    }
}

pub fn format_saved_to_path(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已保存至 {path}"),
        Locale::ZhTw => format!("已儲存至 {path}"),
        Locale::En => format!("Saved to {path}"),
    }
}

pub fn format_all_types_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("全部类型 ({count})"),
        Locale::ZhTw => format!("全部類型 ({count})"),
        Locale::En => format!("All Types ({count})"),
    }
}

pub fn format_schema_export_selection_summary(
    selected: usize,
    matched: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已选 {selected} / 匹配 {matched}（不选默认导出全部）"),
        Locale::ZhTw => format!("已選 {selected} / 符合 {matched}（未選取時預設匯出全部）"),
        Locale::En => format!("Selected {selected} / {matched} matched (empty = export all)"),
    }
}

pub fn format_schema_export_search_truncated(shown: usize, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!(
                "后端对象检索已截断：显示前 {shown} / 共匹配 {total} 个对象，请输入更精确关键字"
            )
        }
        Locale::ZhTw => {
            format!(
                "後端物件檢索已截斷：顯示前 {shown} / 共符合 {total} 個物件，請輸入更精確關鍵字"
            )
        }
        Locale::En => format!(
            "Backend object search truncated: showing top {shown} of {total} matched {}; narrow the keyword to refine",
            en_plural(total, "object", "objects")
        ),
    }
}

pub fn format_scheduled_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除定时导出任务「{name}」"),
        Locale::ZhTw => format!("已刪除排程匯出任務「{name}」"),
        Locale::En => format!("Deleted scheduled export \"{name}\""),
    }
}

// ── 5. Scheduled Exports formatters ──────────────────────────────────────────

pub fn format_scheduled_editing_status(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("正在编辑定时导出「{name}」"),
        Locale::ZhTw => format!("正在編輯排程匯出「{name}」"),
        Locale::En => format!("Editing scheduled export \"{name}\""),
    }
}

pub fn format_scheduled_export_toggle_action(enable: bool, name: &str, locale: Locale) -> String {
    match (locale, enable) {
        (Locale::ZhCn, true) => format!("启用定时导出任务 ({name})"),
        (Locale::ZhCn, false) => format!("停用定时导出任务 ({name})"),
        (Locale::ZhTw, true) => format!("啟用排程匯出任務 ({name})"),
        (Locale::ZhTw, false) => format!("停用排程匯出任務 ({name})"),
        (Locale::En, true) => format!("Enable scheduled export ({name})"),
        (Locale::En, false) => format!("Disable scheduled export ({name})"),
    }
}

pub fn format_scheduled_export_toggled(enabled: bool, name: &str, locale: Locale) -> String {
    match (locale, enabled) {
        (Locale::ZhCn, true) => format!("已启用定时导出「{name}」"),
        (Locale::ZhCn, false) => format!("已停用定时导出「{name}」"),
        (Locale::ZhTw, true) => format!("已啟用排程匯出「{name}」"),
        (Locale::ZhTw, false) => format!("已停用排程匯出「{name}」"),
        (Locale::En, true) => format!("Enabled scheduled export \"{name}\""),
        (Locale::En, false) => format!("Disabled scheduled export \"{name}\""),
    }
}

pub fn format_scheduled_export_save_action(is_edit: bool, name: &str, locale: Locale) -> String {
    match (locale, is_edit) {
        (Locale::ZhCn, true) => format!("更新定时导出任务 ({name})"),
        (Locale::ZhCn, false) => format!("创建定时导出任务 ({name})"),
        (Locale::ZhTw, true) => format!("更新排程匯出任務 ({name})"),
        (Locale::ZhTw, false) => format!("建立排程匯出任務 ({name})"),
        (Locale::En, true) => format!("Update scheduled export ({name})"),
        (Locale::En, false) => format!("Create scheduled export ({name})"),
    }
}

pub fn format_scheduled_export_saved(is_edit: bool, name: &str, locale: Locale) -> String {
    match (locale, is_edit) {
        (Locale::ZhCn, true) => format!("已更新定时导出「{name}」"),
        (Locale::ZhCn, false) => format!("已创建定时导出「{name}」"),
        (Locale::ZhTw, true) => format!("已更新排程匯出「{name}」"),
        (Locale::ZhTw, false) => format!("已建立排程匯出「{name}」"),
        (Locale::En, true) => format!("Updated scheduled export \"{name}\""),
        (Locale::En, false) => format!("Created scheduled export \"{name}\""),
    }
}

pub fn format_scheduled_run_done(path: &str, status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("导出完成：{path}（{status}）"),
        Locale::ZhTw => format!("匯出完成：{path}（{status}）"),
        Locale::En => format!("Export finished: {path} ({status})"),
    }
}

pub fn format_scheduled_toolbar_summary(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 个定时任务 · 单任务自动保留最近 30 份导出产物"),
        Locale::ZhTw => format!("共 {count} 個排程任務 · 單一任務自動保留最近 30 份匯出檔案"),
        Locale::En => format!(
            "{count} scheduled {} · Retains the latest 30 exports per task",
            en_plural(count, "task", "tasks")
        ),
    }
}

pub fn format_scheduled_cron_next_runs(runs: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("后续 5 次触发：{runs}"),
        Locale::ZhTw => format!("接下來 5 次觸發：{runs}"),
        Locale::En => format!("Next 5 runs: {runs}"),
    }
}

pub fn format_scheduled_tasks_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("定时导出任务 ({count})"),
        Locale::ZhTw => format!("排程匯出任務 ({count})"),
        Locale::En => format!("Scheduled Exports ({count})"),
    }
}

pub fn format_scheduled_artifacts_heading(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("最近导出产物 ({count})"),
        Locale::ZhTw => format!("最近匯出檔案 ({count})"),
        Locale::En => format!("Recent Exports ({count})"),
    }
}

pub fn format_downloaded_to_path(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已下载保存至 {path}"),
        Locale::ZhTw => format!("已下載儲存至 {path}"),
        Locale::En => format!("Downloaded to {path}"),
    }
}

pub fn format_save_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("保存失败：{err}"),
        Locale::ZhTw => format!("儲存失敗：{err}"),
        Locale::En => format!("Save failed: {err}"),
    }
}

// ── 6. Data Transfer formatters ──────────────────────────────────────────────

pub fn format_transfer_prod_prepare_write_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("跨连接数据传输（准备脚本 → {table}）"),
        Locale::ZhTw => format!("跨連線資料傳輸（準備指令碼 → {table}）"),
        Locale::En => format!("Cross-connection transfer (prepare script → {table})"),
    }
}

pub fn format_transfer_prod_direct_write_action(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("跨连接数据传输 → {table}"),
        Locale::ZhTw => format!("跨連線資料傳輸 → {table}"),
        Locale::En => format!("Cross-connection transfer → {table}"),
    }
}

pub fn format_transfer_prepared_status(exec_id: i64, rows: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("传输脚本已准备就绪（任务 #{exec_id}，暂存 {rows} 行），可确认后启动后台执行")
        }
        Locale::ZhTw => {
            format!(
                "傳輸指令碼已準備就緒（任務 #{exec_id}，暫存 {rows} 筆），確認後即可啟動背景執行"
            )
        }
        Locale::En => format!(
            "Transfer script ready (Task #{exec_id}, staged {rows} {}); confirm to start background execution",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_transfer_exec_prod_action(exec_id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("执行跨连接传输脚本（任务 #{exec_id}）"),
        Locale::ZhTw => format!("執行跨連線傳輸指令碼（任務 #{exec_id}）"),
        Locale::En => format!("Execute cross-connection transfer script (Task #{exec_id})"),
    }
}

pub fn format_transfer_exec_prod_detail(file_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("即将流式执行已落盘传输脚本 {file_name}。"),
        Locale::ZhTw => format!("即將串流執行已暫存的傳輸指令碼 {file_name}。"),
        Locale::En => format!("About to stream-execute staged transfer script {file_name}."),
    }
}

pub fn format_transfer_two_stage_done(id: i64, status: &str, done: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("两阶段传输任务 #{id} 完成（{status}）：已执行 {done} 条语句"),
        Locale::ZhTw => format!("兩階段傳輸任務 #{id} 完成（{status}）：已執行 {done} 筆陳述式"),
        Locale::En => format!(
            "Two-stage transfer task #{id} finished ({status}): executed {done} {}",
            en_plural(done, "statement", "statements")
        ),
    }
}

pub fn format_transfer_task_pill(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("任务 #{id}"),
        Locale::ZhTw => format!("任務 #{id}"),
        Locale::En => format!("Task #{id}"),
    }
}

pub fn format_transfer_stage1_ready_title(
    rows: usize,
    size: &str,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("阶段 1 脚本已落盘（{rows} 行 · {size} · {elapsed_ms} ms）"),
        Locale::ZhTw => format!("階段 1 指令碼已寫入磁碟（{rows} 筆 · {size} · {elapsed_ms} ms）"),
        Locale::En => format!(
            "Stage 1 script staged ({rows} {} · {size} · {elapsed_ms} ms)",
            en_plural(rows, "row", "rows")
        ),
    }
}

pub fn format_transfer_script_file_line(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("脚本文件：{path}"),
        Locale::ZhTw => format!("指令碼檔案：{path}"),
        Locale::En => format!("Script file: {path}"),
    }
}

pub fn format_transfer_more_matched_cols(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("+{count} 匹配列"),
        Locale::ZhTw => format!("+{count} 個對應欄位"),
        Locale::En => format!("+{count} matched"),
    }
}

pub fn format_transfer_skipped_col_pill(col: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("跳过 {col}"),
        Locale::ZhTw => format!("略過 {col}"),
        Locale::En => format!("Skip {col}"),
    }
}

pub fn format_transfer_bg_finished(
    id: i64,
    status: &str,
    done: i64,
    file_name: &str,
    message: Option<&str>,
    locale: Locale,
) -> String {
    let suffix = message.map(|m| format!(" · {m}")).unwrap_or_default();
    match locale {
        Locale::ZhCn => {
            format!(
                "后台传输任务 #{id} 结束（{status}）：已执行 {done} 条语句（{file_name}）{suffix}"
            )
        }
        Locale::ZhTw => {
            format!(
                "背景傳輸任務 #{id} 結束（{status}）：已執行 {done} 筆陳述式（{file_name}）{suffix}"
            )
        }
        Locale::En => format!(
            "Background transfer task #{id} finished ({status}): executed {done} {} ({file_name}){suffix}",
            en_plural(done, "statement", "statements")
        ),
    }
}

pub fn format_transfer_completed(
    rows: usize,
    elapsed_ms: u64,
    matched: &[String],
    skipped: &[String],
    locale: Locale,
) -> String {
    let matched_str = matched.join(", ");
    match locale {
        Locale::ZhCn => {
            let skipped_str = if skipped.is_empty() {
                "无".to_string()
            } else {
                skipped.join(", ")
            };
            format!(
                "传输完成：共写入 {rows} 行（耗时 {elapsed_ms} ms）· 匹配列: {matched_str} · 跳过列: {skipped_str}"
            )
        }
        Locale::ZhTw => {
            let skipped_str = if skipped.is_empty() {
                "無".to_string()
            } else {
                skipped.join(", ")
            };
            format!(
                "傳輸完成：共寫入 {rows} 筆（耗時 {elapsed_ms} ms）· 對應欄位: {matched_str} · 略過欄位: {skipped_str}"
            )
        }
        Locale::En => {
            let skipped_str = if skipped.is_empty() {
                "None".to_string()
            } else {
                skipped.join(", ")
            };
            format!(
                "Transfer complete: wrote {rows} {} ({elapsed_ms} ms) · Matched: {matched_str} · Skipped: {skipped_str}",
                en_plural(rows, "row", "rows")
            )
        }
    }
}

// ── 7. Full-Schema Data Search formatters ────────────────────────────────────

pub fn format_positive_int_required(label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{label}需填写正整数，或留空表示不限制。"),
        Locale::ZhTw => format!("{label}須填寫正整數，或留空表示不限制。"),
        Locale::En => format!("{label} must be a positive integer, or leave blank for unlimited."),
    }
}

pub fn format_search_prod_action(keyword: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("全库数据检索 ({keyword})"),
        Locale::ZhTw => format!("全庫資料檢索 ({keyword})"),
        Locale::En => format!("Full-schema data search ({keyword})"),
    }
}

pub fn format_search_done_status(
    scanned: usize,
    total: usize,
    hits: usize,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!(
                "数据检索完成：扫描 {scanned}/{total} 张表，命中 {hits} 张表（{elapsed_ms} ms）"
            )
        }
        Locale::ZhTw => {
            format!(
                "資料檢索完成：掃描 {scanned}/{total} 張資料表，命中 {hits} 張資料表（{elapsed_ms} ms）"
            )
        }
        Locale::En => format!(
            "Search complete: scanned {scanned}/{total} {}, matched {hits} ({elapsed_ms} ms)",
            en_plural(total, "table", "tables")
        ),
    }
}

pub fn format_search_toolbar_summary(
    scanned: usize,
    total: usize,
    hits: usize,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("已扫描 {scanned}/{total} 张表 · 命中 {hits} 张表（{elapsed_ms} ms）")
        }
        Locale::ZhTw => {
            format!("已掃描 {scanned}/{total} 張資料表 · 命中 {hits} 張資料表（{elapsed_ms} ms）")
        }
        Locale::En => format!(
            "Scanned {scanned}/{total} {} · {hits} matched ({elapsed_ms} ms)",
            en_plural(total, "table", "tables")
        ),
    }
}

pub fn format_search_results_heading(hits: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检索结果（命中 {hits} 张表）"),
        Locale::ZhTw => format!("檢索結果（命中 {hits} 張資料表）"),
        Locale::En => format!(
            "Search Results ({hits} matched {})",
            en_plural(hits, "table", "tables")
        ),
    }
}

pub fn format_search_no_hits_subtitle(
    scanned: usize,
    total: usize,
    elapsed_ms: u64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已扫描 {scanned}/{total} 张表（耗时 {elapsed_ms} ms）"),
        Locale::ZhTw => format!("已掃描 {scanned}/{total} 張資料表（耗時 {elapsed_ms} ms）"),
        Locale::En => format!(
            "Scanned {scanned}/{total} {} ({elapsed_ms} ms)",
            en_plural(total, "table", "tables")
        ),
    }
}

pub fn format_search_drill_tab_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检索命中: {table}"),
        Locale::ZhTw => format!("檢索命中: {table}"),
        Locale::En => format!("Search Hit: {table}"),
    }
}

pub fn format_search_hit_rows_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 命中行"),
        Locale::ZhTw => format!("{count} 筆命中"),
        Locale::En => format!("{count} matched {}", en_plural(count, "row", "rows")),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(DataMsg::ALL, DataMsg::get);

    let cols_matched = vec!["id".to_string(), "name".to_string()];
    let cols_skipped = vec!["blob_col".to_string()];
    let cols_empty: Vec<String> = Vec::new();

    for &loc in Locale::ALL {
        let samples = vec![
            format_schema_diff_added(0, loc),
            format_schema_diff_added(1, loc),
            format_schema_diff_modified(2, loc),
            format_schema_diff_removed(3, loc),
            format_schema_diff_identical(4, loc),
            format_schema_diff_warnings_heading(1, loc),
            format_schema_diff_warnings_heading(2, loc),
            format_schema_diff_identical_subtitle(1, loc),
            format_schema_diff_identical_subtitle(5, loc),
            format_snapshot_deduplicated(12, loc),
            format_snapshot_captured(12, 1, loc),
            format_snapshot_captured(12, 8, loc),
            format_snapshot_target_saved("public", "0 3 * * *", "UTC", loc),
            format_snapshot_target_toggled(true, "public", loc),
            format_snapshot_target_toggled(false, "public", loc),
            format_snapshot_target_loaded("public", loc),
            format_snapshot_count_pill(1, loc),
            format_snapshot_count_pill(3, loc),
            format_snapshot_target_count_pill(1, loc),
            format_snapshot_target_count_pill(2, loc),
            format_snapshot_baseline_a_pill(7, loc),
            format_snapshot_target_b_pill(9, loc),
            format_snapshot_keep_pill(30, loc),
            format_snapshot_pair_diff_title(7, 9, 1, 2, 3, loc),
            format_snapshot_live_drift_title(7, 0, 1, 0, loc),
            format_snapshot_timeline_heading(4, loc),
            format_table_count_pill(1, loc),
            format_table_count_pill(10, loc),
            format_snapshot_meta_line("2026-01-01", "2026-01-02", "abcdef123456", loc),
            format_snapshot_deleted(7, loc),
            format_snapshot_target_deleted("public", loc),
            format_filter_all(5, loc),
            format_data_diff_source_only_tab(2, loc),
            format_data_diff_modified_tab(3, loc),
            format_data_diff_target_only_tab(1, loc),
            format_data_diff_view_count_pill(0, loc),
            format_data_diff_view_count_pill(12, loc),
            format_data_diff_identical_pill(1, loc),
            format_data_diff_identical_pill(20, loc),
            format_data_diff_truncated_notice(1, loc),
            format_data_diff_truncated_notice(100, loc),
            format_data_diff_extra_cols_pill(1, loc),
            format_data_diff_extra_cols_pill(4, loc),
            format_data_diff_skipped_lob("avatar, payload", loc),
            format_data_diff_pk_header("id", loc),
            format_data_diff_load_more(150, 400, loc),
            format_schema_export_done(1, 1, loc),
            format_schema_export_done(12, 2, loc),
            format_saved_to_path("/tmp/schema.sql", loc),
            format_all_types_count(18, loc),
            format_schema_export_selection_summary(3, 10, loc),
            format_schema_export_search_truncated(200, 350, loc),
            format_schema_export_search_truncated(1, 1, loc),
            format_scheduled_deleted("daily-orders", loc),
            format_scheduled_editing_status("daily-orders", loc),
            format_scheduled_export_toggle_action(true, "daily-orders", loc),
            format_scheduled_export_toggle_action(false, "daily-orders", loc),
            format_scheduled_export_toggled(true, "daily-orders", loc),
            format_scheduled_export_toggled(false, "daily-orders", loc),
            format_scheduled_export_save_action(true, "daily-orders", loc),
            format_scheduled_export_save_action(false, "daily-orders", loc),
            format_scheduled_export_saved(true, "daily-orders", loc),
            format_scheduled_export_saved(false, "daily-orders", loc),
            format_scheduled_run_done("/tmp/out.csv", "SUCCESS", loc),
            format_scheduled_toolbar_summary(1, loc),
            format_scheduled_toolbar_summary(4, loc),
            format_scheduled_cron_next_runs("2026-01-01 08:00", loc),
            format_scheduled_tasks_heading(3, loc),
            format_scheduled_artifacts_heading(6, loc),
            format_downloaded_to_path("/tmp/export.csv", loc),
            format_save_failed("disk full", loc),
            format_transfer_prod_prepare_write_action("orders", loc),
            format_transfer_prod_direct_write_action("orders", loc),
            format_transfer_prepared_status(42, 1, loc),
            format_transfer_prepared_status(42, 100, loc),
            format_transfer_exec_prod_action(42, loc),
            format_transfer_exec_prod_detail("transfer.sql", loc),
            format_transfer_two_stage_done(42, "SUCCESS", 1, loc),
            format_transfer_two_stage_done(42, "SUCCESS", 15, loc),
            format_transfer_task_pill(42, loc),
            format_transfer_stage1_ready_title(1, "2.0 KB", 120, loc),
            format_transfer_stage1_ready_title(500, "1.2 MB", 340, loc),
            format_transfer_script_file_line("/tmp/stage.sql", loc),
            format_transfer_more_matched_cols(3, loc),
            format_transfer_skipped_col_pill("blob_col", loc),
            format_transfer_bg_finished(42, "SUCCESS", 1, "stage.sql", None, loc),
            format_transfer_bg_finished(42, "FAILED", 10, "stage.sql", Some("timeout"), loc),
            format_transfer_completed(1, 50, &cols_matched, &cols_empty, loc),
            format_transfer_completed(250, 980, &cols_matched, &cols_skipped, loc),
            format_positive_int_required(DataMsg::SearchLabelMaxTables.get(loc), loc),
            format_search_prod_action("alice", loc),
            format_search_done_status(1, 1, 1, 25, loc),
            format_search_done_status(8, 10, 2, 140, loc),
            format_search_toolbar_summary(1, 1, 0, 12, loc),
            format_search_toolbar_summary(5, 10, 3, 210, loc),
            format_search_results_heading(1, loc),
            format_search_results_heading(4, loc),
            format_search_no_hits_subtitle(1, 1, 10, loc),
            format_search_no_hits_subtitle(5, 8, 95, loc),
            format_search_drill_tab_title("orders", loc),
            format_search_hit_rows_pill(1, loc),
            format_search_hit_rows_pill(7, loc),
        ];

        for s in samples {
            assert!(!s.trim().is_empty(), "empty formatted output for {loc:?}");
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&s),
                    "English formatted output contains CJK: {s:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_data_i18n() {
        assert_all_valid();
    }
}
