//! Trilingual i18n dictionary and typed formatters for `migration_panel.rs`.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys owned by `migration_panel.rs`.
    pub enum MigrationMsg {
        // Connection & artifact selectors
        SelectDbConnection => (
            "请选择数据库连接",
            "請選擇資料庫連線",
            "Select a database connection"
        ),
        NoAvailableConnections => (
            "暂无可用连接",
            "暫無可用連線",
            "No connections available"
        ),
        SelectOfflinePackage => (
            "请选择 .zqlpkg 离线迁移包",
            "請選擇 .zqlpkg 離線遷移套件",
            "Select a .zqlpkg migration package"
        ),
        NoPackagesExportFirst => (
            "暂无迁移包资产，请先执行导出",
            "暫無遷移套件資產，請先執行匯出",
            "No migration packages yet; export one first"
        ),

        // Production environment confirmation prompts
        ConfirmReadSourceAction => (
            "读取迁移源库",
            "讀取遷移來源資料庫",
            "Read Migration Source Database"
        ),
        ConfirmReadSourceDetail => (
            "迁移任务将读取所选源表的数据。",
            "遷移任務將讀取所選來源資料表的資料。",
            "The migration job will read data from the selected source tables."
        ),
        ConfirmWriteTargetAction => (
            "写入迁移目标库",
            "寫入遷移目標資料庫",
            "Write Migration Target Database"
        ),
        ConfirmWriteTargetDetail => (
            "迁移任务将在目标库建表并批量写入数据。",
            "遷移任務將在目標資料庫建立資料表並批次寫入資料。",
            "The migration job will create tables and batch-write data to the target database."
        ),

        // Input placeholders
        PlaceholderDefaultSchema => (
            "留空使用默认 Schema",
            "留空以使用預設 Schema",
            "Leave blank for default schema"
        ),
        PlaceholderTablesCsv => (
            "逗号分隔表名，留空迁移全部基础表",
            "以逗號分隔資料表名稱，留空則遷移全部基礎資料表",
            "Comma-separated table names; blank for all base tables"
        ),
        PlaceholderArtifactName => (
            "例如 orders_v1.zqlpkg（留空自动生成）",
            "例如 orders_v1.zqlpkg（留空將自動產生）",
            "e.g., orders_v1.zqlpkg (blank to auto-generate)"
        ),
        PlaceholderConcurrency => ("1–8", "1–8", "1–8"),

        // Pre-flight validation errors
        ErrSelectSourceConn => (
            "请选择源连接",
            "請選擇來源連線",
            "Please select a source connection"
        ),
        ErrSelectTargetConn => (
            "请选择目标连接",
            "請選擇目標連線",
            "Please select a target connection"
        ),
        ErrSelectArtifact => (
            "请选择迁移包 (.zqlpkg)",
            "請選擇遷移套件 (.zqlpkg)",
            "Please select a migration package (.zqlpkg)"
        ),
        ErrInvalidConcurrency => (
            "并行迁移工作线程须为 1–8 之间的正整数",
            "並行遷移工作執行緒須為 1–8 之間的正整數",
            "Parallel migration workers must be an integer between 1 and 8"
        ),
        ConfirmDestructiveConflictTitle => (
            "确认破坏性目标表覆盖策略",
            "確認破壞性目標資料表覆寫策略",
            "Confirm Destructive Target Policy"
        ),
        ConfirmDestructiveConflictTruncateDesc => (
            "目标同名表冲突策略已设为「清空重写 (TRUNCATE)」，目标库匹配表中的已有数据将被清空后重写。确认继续？",
            "目標同名資料表衝突策略已設為「清空重寫 (TRUNCATE)」，目標資料庫符合資料表中的既有資料將被清空後重寫。確認繼續？",
            "Target conflict policy is set to TRUNCATE. Existing rows in matching target tables will be cleared before writing. Continue?"
        ),
        ConfirmDestructiveConflictRecreateDesc => (
            "目标同名表冲突策略已设为「删表重建 (DROP & RECREATE)」，目标库中同名表及其数据将被删除并重建。确认继续？",
            "目標同名資料表衝突策略已設為「刪表重建 (DROP & RECREATE)」，目標資料庫中同名資料表及其資料將被刪除並重建。確認繼續？",
            "Target conflict policy is set to DROP & RECREATE. Matching target tables and their data will be dropped and recreated. Continue?"
        ),
        ConfirmDestructiveConflictBtn => (
            "确认并开始迁移",
            "確認並開始遷移",
            "Confirm & Start Migration"
        ),
        BtnCancelJob => ("取消任务", "取消任務", "Cancel Job"),
        ReportNotifTitle => (
            "导出迁移校验报告",
            "匯出遷移驗證報告",
            "Export Migration Report"
        ),
        BtnShowAllTables => ("展开全部", "展開全部", "Show All"),
        BtnCollapseTables => (
            "收起至前 20 张表",
            "收合至前 20 張資料表",
            "Show First 20"
        ),

        // Top sub-tabs
        SubTabWizard => (
            "迁移向导与评估",
            "遷移精靈與評估",
            "Wizard & Assessment"
        ),

        // Wizard step bar
        StepModeAndConnections => (
            "模式与连接",
            "模式與連線",
            "Mode & Connections"
        ),
        StepScopeAndPolicy => (
            "范围与策略",
            "範圍與策略",
            "Scope & Policy"
        ),
        StepAssessAndStart => (
            "评估与启动",
            "評估與啟動",
            "Assess & Run"
        ),

        // Wizard Step 0: Mode & Endpoints
        SectionExecutionMode => (
            "迁移执行模式",
            "遷移執行模式",
            "Migration Mode"
        ),
        SectionExecutionModeDesc => (
            "选择在线跨库流式直迁，或通过含完整性清单的 .zqlpkg 迁移包离线传输",
            "選擇線上跨資料庫串流直遷，或透過含完整性清單的 .zqlpkg 遷移套件離線傳輸",
            "Stream directly between live databases or transfer offline via integrity-checked .zqlpkg packages"
        ),
        ModeDirectOnline => (
            "在线直迁 (Direct)",
            "線上直遷 (Direct)",
            "Direct Online"
        ),
        ModeExportArtifact => (
            "导出迁移包 (.zqlpkg)",
            "匯出遷移套件 (.zqlpkg)",
            "Export Package (.zqlpkg)"
        ),
        ModeImportArtifact => (
            "导入迁移包 (.zqlpkg)",
            "匯入遷移套件 (.zqlpkg)",
            "Import Package (.zqlpkg)"
        ),
        SectionEndpoints => (
            "源端与目标端",
            "來源端與目標端",
            "Source & Target"
        ),
        SectionEndpointsDesc => (
            "左右两列分别配置数据来源与写入目标，目标为生产环境时将触发连接名确认",
            "左右兩欄分別設定資料來源與寫入目標，目標為正式環境時將觸發連線名稱確認",
            "Configure data source on the left and destination on the right; PROD targets require connection-name confirmation"
        ),
        FieldSourceArtifact => (
            "源 .zqlpkg 迁移包 *",
            "來源 .zqlpkg 遷移套件 *",
            "Source .zqlpkg Package *"
        ),
        HintSourceArtifactTab => (
            "可在顶部「迁移包资产 .zqlpkg」标签页查看全部已生成归档",
            "可在頂部「遷移套件資產 .zqlpkg」分頁檢視全部已產生封存檔",
            "View all generated archives in the \".zqlpkg Packages\" tab above"
        ),
        FieldSourceConn => (
            "源数据库连接 *",
            "來源資料庫連線 *",
            "Source Connection *"
        ),
        FieldSourceSchema => (
            "源 Schema（可选）",
            "來源 Schema（選填）",
            "Source Schema (Optional)"
        ),
        FieldExportArtifactName => (
            "导出迁移包文件名（可选）",
            "匯出遷移套件檔案名稱（選填）",
            "Export Package Filename (Optional)"
        ),
        HintExportArtifactName => (
            "留空将按源库名称与时间戳自动生成 .zqlpkg 文件",
            "留空將依來源資料庫名稱與時間戳記自動產生 .zqlpkg 檔案",
            "Leave blank to auto-name using source database and timestamp"
        ),
        FieldTargetConn => (
            "目标数据库连接 *",
            "目標資料庫連線 *",
            "Target Connection *"
        ),
        FieldTargetSchema => (
            "目标 Schema（可选）",
            "目標 Schema（選填）",
            "Target Schema (Optional)"
        ),
        WarnTargetProd => (
            "目标数据库为 PROD 生产环境：启动迁移将在目标库建表并写入数据，执行前须输入完整连接名二次确认。",
            "目標資料庫為 PROD 正式環境：啟動遷移將在目標資料庫建立資料表並寫入資料，執行前須輸入完整連線名稱二次確認。",
            "Target database is PROD: starting migration will create tables and write data; exact connection-name confirmation is required before execution."
        ),
        WarnTargetReadonly => (
            "目标数据库连接已开启「只读保护」：ExecutionGuard 将硬拦截写入与建表，请更换目标或解除只读。",
            "目標資料庫連線已開啟「唯讀保護」：ExecutionGuard 將強制攔截寫入與建表，請更換目標或解除唯讀。",
            "Target connection has read-only protection enabled: ExecutionGuard will block writes and DDL; choose another target or disable read-only mode."
        ),

        // Wizard Step 1: Scope, Policies & Overrides
        SectionScopeAndConcurrency => (
            "迁移对象范围与并发度",
            "遷移物件範圍與並行度",
            "Migration Scope & Concurrency"
        ),
        SectionScopeAndConcurrencyDesc => (
            "不指定表名时将按外键拓扑依赖顺序迁移 Schema 下的全部基础表",
            "未指定資料表名稱時，將依外鍵拓撲相依順序遷移 Schema 下的全部基礎資料表",
            "When no tables are listed, all base tables in the schema are migrated in foreign-key topological order"
        ),
        FieldTables => (
            "指定表名（逗号分隔，可选）",
            "指定資料表名稱（逗號分隔，選填）",
            "Specific Tables (Comma-separated, Optional)"
        ),
        FieldConcurrency => (
            "并行迁移工作线程 (1–8)",
            "並行遷移工作執行緒 (1–8)",
            "Parallel Migration Workers (1–8)"
        ),
        SectionPolicies => (
            "冲突处理、标识符与校验策略",
            "衝突處理、識別碼與驗證策略",
            "Conflict, Identifier & Verification Policies"
        ),
        SectionPoliciesDesc => (
            "控制目标同名表行为、跨方言大小写映射与迁移后数据一致性核验",
            "控制目標同名資料表行為、跨方言大小寫對應與遷移後資料一致性驗證",
            "Control existing-table handling, cross-dialect identifier casing, and post-migration verification"
        ),
        FieldConflictMode => (
            "目标同名表冲突策略",
            "目標同名資料表衝突策略",
            "Target Table Conflict Policy"
        ),
        ConflictFail => (
            "冲突失败",
            "衝突即失敗",
            "Fail on Conflict"
        ),
        ConflictSkip => (
            "跳过已存在",
            "略過已存在",
            "Skip Existing"
        ),
        ConflictTruncate => (
            "清空重写",
            "清空重寫",
            "Truncate"
        ),
        ConflictRecreate => (
            "删表重建",
            "刪表重建",
            "Drop & Recreate"
        ),
        FieldCasePolicy => (
            "标识符大小写策略",
            "識別碼大小寫策略",
            "Identifier Case Policy"
        ),
        CasePreserve => (
            "保留大小写",
            "保留大小寫",
            "Preserve"
        ),
        CaseLower => (
            "全小写",
            "全小寫",
            "Lowercase"
        ),
        CaseUpper => (
            "全大写",
            "全大寫",
            "Uppercase"
        ),
        FieldVerifyLevel => (
            "迁移后数据校验级别",
            "遷移後資料驗證層級",
            "Post-Migration Verification"
        ),
        VerifyL1Count => (
            "L1 行数",
            "L1 列數",
            "L1 Count"
        ),
        VerifyL2Sampled => (
            "L2 采样",
            "L2 取樣",
            "L2 Sample"
        ),
        VerifyL3FullHash => (
            "L3 全量哈希",
            "L3 全量雜湊",
            "L3 Full Hash"
        ),
        CheckboxCreateIndexes => (
            "数据写入完成后自动创建目标表二级索引",
            "資料寫入完成後自動建立目標資料表次要索引",
            "Create target secondary indexes automatically after writing data"
        ),
        SectionTypeOverrides => (
            "列类型映射覆盖（可选）",
            "欄位型別對應覆寫（選填）",
            "Column Type Mapping Overrides (Optional)"
        ),
        SectionTypeOverridesDesc => (
            "每行一条：table.column=TARGET_TYPE（以 # 开头表示注释）",
            "每行一筆：table.column=TARGET_TYPE（以 # 開頭表示註解）",
            "One entry per line: table.column=TARGET_TYPE (lines starting with # are comments)"
        ),

        // Wizard Step 2: Summary, Assessment & Action Bar
        UnselectedArtifact => (
            "未选择迁移包",
            "未選擇遷移套件",
            "No package selected"
        ),
        UnselectedSourceConn => (
            "未选择源连接",
            "未選擇來源連線",
            "No source connection selected"
        ),
        UnselectedTargetConn => (
            "未选择目标连接",
            "未選擇目標連線",
            "No target connection selected"
        ),
        AutoNamedArchive => (
            "自动命名 .zqlpkg 归档",
            "自動命名 .zqlpkg 封存檔",
            "Auto-named .zqlpkg archive"
        ),
        SectionSummaryAndAssess => (
            "迁移配置摘要与兼容性评估",
            "遷移設定摘要與相容性評估",
            "Migration Summary & Compatibility Assessment"
        ),
        SectionSummaryAndAssessDesc => (
            "确认源端与目标端摘要；可先运行拓扑序与列类型映射评估，再启动后台迁移",
            "確認來源端與目標端摘要；可先執行拓撲順序與欄位型別對應評估，再啟動背景遷移",
            "Review endpoints; optionally run topological order and type-mapping assessment before starting migration"
        ),
        LabelExecutionMode => (
            "执行模式",
            "執行模式",
            "Execution Mode"
        ),
        LabelPolicyAndVerify => (
            "策略与校验级别",
            "策略與驗證層級",
            "Policy & Verification"
        ),
        AutoCreateSecondaryIndexes => (
            "自动创建二级索引",
            "自動建立次要索引",
            "Auto-create secondary indexes"
        ),
        SkipSecondaryIndexes => (
            "跳过二级索引",
            "略過次要索引",
            "Skip secondary indexes"
        ),
        EmptyAssessmentTitle => (
            "尚未生成迁移兼容性评估",
            "尚未產生遷移相容性評估",
            "No Compatibility Assessment Yet"
        ),
        EmptyAssessmentSubtitle => (
            "点击左下角「迁移评估与 DDL 预览」检查方言类型映射与表拓扑依赖，或直接点击右下角启动迁移",
            "點擊左下角「遷移評估與 DDL 預覽」檢查方言型別對應與資料表拓撲相依，或直接點擊右下角啟動遷移",
            "Click \"Assess & Preview DDL\" at bottom-left to inspect type mappings and table order, or start migration directly"
        ),
        BtnAssessAndPreview => (
            "迁移评估与 DDL 预览",
            "遷移評估與 DDL 預覽",
            "Assess & Preview DDL"
        ),
        BtnPrevStep => ("上一步", "上一步", "Previous"),
        BtnNextStep => ("下一步", "下一步", "Next"),
        BtnStartDirect => (
            "开始在线迁移",
            "開始線上遷移",
            "Start Direct Migration"
        ),
        BtnStartExport => (
            "开始导出迁移包",
            "開始匯出遷移套件",
            "Start Package Export"
        ),
        BtnStartImport => (
            "开始导入迁移包",
            "開始匯入遷移套件",
            "Start Package Import"
        ),

        // Jobs & Verification tab
        BtnRefresh => ("刷新", "重新整理", "Refresh"),
        EmptyJobsTitle => (
            "暂无异构迁移任务",
            "暫無異質遷移任務",
            "No Migration Jobs Yet"
        ),
        EmptyJobsSubtitle => (
            "通过「迁移向导与评估」启动在线直迁或导出/导入迁移包后，可在此监控进度与校验报告",
            "透過「遷移精靈與評估」啟動線上直遷或匯出/匯入遷移套件後，可在此監控進度與驗證報告",
            "Start a direct migration or package export/import from \"Wizard & Assessment\" to track progress and verification reports here"
        ),
        VerifyPillPassed => ("校验通过", "驗證通過", "Verified"),
        VerifyPillMismatch => ("校验差异", "驗證差異", "Mismatch"),
        VerifyPillUnverified => ("未校验", "未驗證", "Unverified"),
        BtnTableDetails => ("表详情", "資料表詳情", "Table Details"),
        BtnRetryFailed => ("重试失败项", "重試失敗項目", "Retry Failed"),
        BtnVerifyL3AndReport => (
            "L3 校验 & 报告",
            "L3 驗證與報告",
            "L3 Verify & Report"
        ),
        VerifyBannerPassed => (
            "一致性校验通过",
            "一致性驗證通過",
            "Consistency Verified"
        ),
        VerifyBannerMismatch => (
            "检测到数据差异",
            "偵測到資料差異",
            "Data Discrepancy Found"
        ),
        ReportMarkdownTitle => (
            "迁移校验报告 (Markdown)",
            "遷移驗證報告 (Markdown)",
            "Migration Verification Report (Markdown)"
        ),
        BtnCopyReport => ("复制报告", "複製報告", "Copy Report"),
        BtnDownloadMd => ("下载 .md", "下載 .md", "Download .md"),

        // Artifacts tab
        EmptyArtifactsTitle => (
            "暂无 .zqlpkg 迁移包资产",
            "暫無 .zqlpkg 遷移套件資產",
            "No .zqlpkg Migration Packages"
        ),
        EmptyArtifactsSubtitle => (
            "在向导中选择「导出迁移包 (.zqlpkg)」即可打包源库结构与数据供离线导入",
            "在精靈中選擇「匯出遷移套件 (.zqlpkg)」即可封裝來源資料庫結構與資料供離線匯入",
            "Select \"Export Package (.zqlpkg)\" in the wizard to bundle source schema and data for offline import"
        ),
        BtnUseForImport => ("用于导入", "用於匯入", "Use for Import"),
        BtnUploadArtifact => ("上传 .zqlpkg", "上傳 .zqlpkg", "Upload .zqlpkg"),
        PromptUploadArtifact => (
            "选择迁移包 (.zqlpkg)",
            "選擇遷移套件 (.zqlpkg)",
            "Select migration package (.zqlpkg)"
        ),
        BtnDownloadArtifact => ("下载", "下載", "Download"),
        BtnDeleteArtifact => ("删除", "刪除", "Delete"),
        ConfirmDeleteArtifactTitle => (
            "删除迁移包资产",
            "刪除遷移套件資產",
            "Delete Migration Package"
        ),
        ConfirmDeleteArtifactDesc => (
            "删除后将移除该 .zqlpkg 迁移包记录与文件。确认删除？",
            "刪除後將移除該 .zqlpkg 遷移套件記錄與檔案。確認刪除？",
            "This removes the .zqlpkg package record and artifact file. Delete this package?"
        ),
        StatusArtifactUploaded => (
            "迁移包已上传就绪",
            "遷移套件已上傳就緒",
            "Migration package uploaded"
        ),
        StatusArtifactDownloaded => (
            "迁移包已保存",
            "遷移套件已儲存",
            "Migration package saved"
        ),
        StatusArtifactDeleted => (
            "迁移包已删除",
            "遷移套件已刪除",
            "Migration package deleted"
        ),
    }
}

pub fn format_assess_completed(
    source_db: &str,
    target_db: &str,
    table_count: usize,
    cyclic_count: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "迁移评估完成：{source_db} → {target_db}（{table_count} 张表，循环依赖表 {cyclic_count}）"
        ),
        Locale::ZhTw => format!(
            "遷移評估完成：{source_db} → {target_db}（{table_count} 張資料表，循環相依資料表 {cyclic_count}）"
        ),
        Locale::En => format!(
            "Assessment complete: {source_db} → {target_db} ({table_count} {}, {cyclic_count} cyclic)",
            en_plural(table_count, "table", "tables")
        ),
    }
}

pub fn format_migration_job_summary(
    job_id: i64,
    status: &str,
    completed: i64,
    total: i64,
    failed: i64,
    migrated_rows: i64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "迁移任务 #{job_id} 状态：{status}（成功 {completed}/{total}，失败 {failed}，迁移 {migrated_rows} 行）"
        ),
        Locale::ZhTw => format!(
            "遷移任務 #{job_id} 狀態：{status}（成功 {completed}/{total}，失敗 {failed}，遷移 {migrated_rows} 列）"
        ),
        Locale::En => format!(
            "Migration job #{job_id} status: {status} ({completed}/{total} succeeded, {failed} failed, {migrated_rows} {} migrated)",
            en_plural(migrated_rows.max(0) as u64, "row", "rows")
        ),
    }
}

pub fn format_retry_completed(job_id: i64, status: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("断点续传重试完成 #{job_id}：{status}"),
        Locale::ZhTw => format!("斷點續傳重試完成 #{job_id}：{status}"),
        Locale::En => format!("Checkpoint retry finished for #{job_id}: {status}"),
    }
}

pub fn format_verify_completed(level: &str, passed: bool, locale: Locale) -> String {
    match (locale, passed) {
        (Locale::ZhCn, true) => format!("校验完成 ({level})：全部通过"),
        (Locale::ZhCn, false) => format!("校验完成 ({level})：存在差异"),
        (Locale::ZhTw, true) => format!("驗證完成 ({level})：全部通過"),
        (Locale::ZhTw, false) => format!("驗證完成 ({level})：存在差異"),
        (Locale::En, true) => format!("Verification complete ({level}): all passed"),
        (Locale::En, false) => format!("Verification complete ({level}): discrepancies found"),
    }
}

pub fn format_supported_dialects(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("支持 {count} 种数据库方言"),
        Locale::ZhTw => format!("支援 {count} 種資料庫方言"),
        Locale::En => format!(
            "{count} Supported {}",
            en_plural(count, "Dialect", "Dialects")
        ),
    }
}

pub fn format_artifact_selected_label(
    id: i64,
    name: &str,
    table_count: i64,
    total_rows: i64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("#{id} {name} ({table_count} 表 · {total_rows} 行)"),
        Locale::ZhTw => format!("#{id} {name} ({table_count} 資料表 · {total_rows} 列)"),
        Locale::En => format!(
            "#{id} {name} ({table_count} {} · {total_rows} {})",
            en_plural(table_count.max(0) as u64, "table", "tables"),
            en_plural(total_rows.max(0) as u64, "row", "rows")
        ),
    }
}

pub fn format_artifact_menu_item(id: i64, name: &str, table_count: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("#{id} {name} ({table_count} 表)"),
        Locale::ZhTw => format!("#{id} {name} ({table_count} 資料表)"),
        Locale::En => format!(
            "#{id} {name} ({table_count} {})",
            en_plural(table_count.max(0) as u64, "table", "tables")
        ),
    }
}

pub fn format_artifact_ref(id: i64, name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("迁移包 #{id} {name}"),
        Locale::ZhTw => format!("遷移套件 #{id} {name}"),
        Locale::En => format!("Package #{id} {name}"),
    }
}

pub fn format_conflict_and_verify_summary(
    conflict_label: &str,
    verify_level: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("{conflict_label} · 校验 {verify_level}"),
        Locale::ZhTw => format!("{conflict_label} · 驗證 {verify_level}"),
        Locale::En => format!("{conflict_label} · Verify {verify_level}"),
    }
}

pub fn format_assessment_result_header(table_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("评估结果：共 {table_count} 张表按拓扑序迁移"),
        Locale::ZhTw => format!("評估結果：共 {table_count} 張資料表依拓撲順序遷移"),
        Locale::En => format!(
            "Assessment Result: {table_count} {} in topological order",
            en_plural(table_count, "table", "tables")
        ),
    }
}

pub fn format_topological_order(order_joined: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("拓扑序：{order_joined}"),
        Locale::ZhTw => format!("拓撲順序：{order_joined}"),
        Locale::En => format!("Topological order: {order_joined}"),
    }
}

pub fn format_jobs_section_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("迁移任务执行记录 ({count})"),
        Locale::ZhTw => format!("遷移任務執行記錄 ({count})"),
        Locale::En => format!("Migration Jobs ({count})"),
    }
}

pub fn format_job_progress(
    completed: i64,
    total: i64,
    failed: i64,
    migrated_rows: i64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            format!("完成 {completed}/{total} 表 · 失败 {failed} · 迁移 {migrated_rows} 行")
        }
        Locale::ZhTw => {
            format!("完成 {completed}/{total} 資料表 · 失敗 {failed} · 遷移 {migrated_rows} 列")
        }
        Locale::En => format!(
            "Done {completed}/{total} {} · Failed {failed} · {migrated_rows} {} migrated",
            en_plural(total.max(0) as u64, "table", "tables"),
            en_plural(migrated_rows.max(0) as u64, "row", "rows")
        ),
    }
}

pub fn format_table_items_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("表迁移明细 ({count})"),
        Locale::ZhTw => format!("資料表遷移明細 ({count})"),
        Locale::En => format!("Table Migration Details ({count})"),
    }
}

pub fn format_table_item_progress(
    source: &str,
    target: &str,
    migrated_rows: i64,
    source_rows: i64,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("{source} → {target} · {migrated_rows}/{source_rows} 行"),
        Locale::ZhTw => format!("{source} → {target} · {migrated_rows}/{source_rows} 列"),
        Locale::En => format!(
            "{source} → {target} · {migrated_rows}/{source_rows} {}",
            en_plural(source_rows.max(0) as u64, "row", "rows")
        ),
    }
}

pub fn format_verified_matched_tables(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("一致 {count} 表"),
        Locale::ZhTw => format!("一致 {count} 資料表"),
        Locale::En => format!("{count} {} matched", en_plural(count, "table", "tables")),
    }
}

pub fn format_verified_diff_tables(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("差异 {count} 表"),
        Locale::ZhTw => format!("差異 {count} 資料表"),
        Locale::En => format!("{count} {} mismatched", en_plural(count, "table", "tables")),
    }
}

pub fn format_verified_at(timestamp: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("校验时间：{timestamp}"),
        Locale::ZhTw => format!("驗證時間：{timestamp}"),
        Locale::En => format!("Verified at: {timestamp}"),
    }
}

pub fn format_report_saved(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("报告已保存至 {path}"),
        Locale::ZhTw => format!("報告已儲存至 {path}"),
        Locale::En => format!("Report saved to {path}"),
    }
}

pub fn format_report_save_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("保存迁移报告失败：{err}"),
        Locale::ZhTw => format!("儲存遷移報告失敗：{err}"),
        Locale::En => format!("Failed to save migration report: {err}"),
    }
}

pub fn format_job_cancelled(job_id: i64, cancelled: bool, locale: Locale) -> String {
    match (locale, cancelled) {
        (Locale::ZhCn, true) => format!("已请求取消迁移任务 #{job_id}"),
        (Locale::ZhCn, false) => format!("迁移任务 #{job_id} 已结束或无法取消"),
        (Locale::ZhTw, true) => format!("已請求取消遷移任務 #{job_id}"),
        (Locale::ZhTw, false) => format!("遷移任務 #{job_id} 已結束或無法取消"),
        (Locale::En, true) => format!("Cancellation requested for migration job #{job_id}"),
        (Locale::En, false) => format!("Migration job #{job_id} is no longer running"),
    }
}

pub fn format_assessment_showing_summary(shown: usize, total: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("当前显示 {shown} / 共 {total} 张表"),
        Locale::ZhTw => format!("目前顯示 {shown} / 共 {total} 張資料表"),
        Locale::En => format!(
            "Showing {shown} of {total} {}",
            en_plural(total, "table", "tables")
        ),
    }
}

pub fn format_artifacts_section_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("本地 .zqlpkg 迁移包资产 ({count})"),
        Locale::ZhTw => format!("本機 .zqlpkg 遷移套件資產 ({count})"),
        Locale::En => format!("Local .zqlpkg Packages ({count})"),
    }
}

pub fn format_artifact_row_meta(
    table_count: i64,
    total_rows: i64,
    size: &str,
    file_path: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("{table_count} 表 · {total_rows} 行 · {size} · {file_path}"),
        Locale::ZhTw => format!("{table_count} 資料表 · {total_rows} 列 · {size} · {file_path}"),
        Locale::En => format!(
            "{table_count} {} · {total_rows} {} · {size} · {file_path}",
            en_plural(table_count.max(0) as u64, "table", "tables"),
            en_plural(total_rows.max(0) as u64, "row", "rows")
        ),
    }
}

pub fn format_sub_tab_jobs(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("任务监控与校验 ({count})"),
        Locale::ZhTw => format!("任務監控與驗證 ({count})"),
        Locale::En => format!("Jobs & Verification ({count})"),
    }
}

pub fn format_sub_tab_artifacts(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("迁移包资产 .zqlpkg ({count})"),
        Locale::ZhTw => format!("遷移套件資產 .zqlpkg ({count})"),
        Locale::En => format!(".zqlpkg Packages ({count})"),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(MigrationMsg::ALL, MigrationMsg::get);

    for &loc in Locale::ALL {
        let samples = vec![
            format_assess_completed("PostgreSQL", "MySQL", 1, 0, loc),
            format_assess_completed("PostgreSQL", "MySQL", 5, 2, loc),
            format_migration_job_summary(1, "COMPLETED", 1, 1, 0, 1, loc),
            format_migration_job_summary(2, "PARTIAL_SUCCESS", 3, 4, 1, 2500, loc),
            format_retry_completed(2, "COMPLETED", loc),
            format_verify_completed("L3_FULL_HASH", true, loc),
            format_verify_completed("L3_FULL_HASH", false, loc),
            format_supported_dialects(1, loc),
            format_supported_dialects(11, loc),
            format_artifact_selected_label(1, "orders.zqlpkg", 1, 1, loc),
            format_artifact_selected_label(2, "sales.zqlpkg", 4, 120, loc),
            format_artifact_menu_item(1, "orders.zqlpkg", 1, loc),
            format_artifact_menu_item(2, "sales.zqlpkg", 4, loc),
            format_artifact_ref(3, "archive.zqlpkg", loc),
            format_conflict_and_verify_summary("Fail on Conflict", "L3_FULL_HASH", loc),
            format_assessment_result_header(1, loc),
            format_assessment_result_header(8, loc),
            format_topological_order("users → orders", loc),
            format_jobs_section_title(0, loc),
            format_jobs_section_title(6, loc),
            format_job_progress(1, 1, 0, 1, loc),
            format_job_progress(3, 5, 2, 1024, loc),
            format_table_items_header(3, loc),
            format_table_item_progress("users", "users", 1, 1, loc),
            format_table_item_progress("orders", "orders", 50, 100, loc),
            format_verified_matched_tables(1, loc),
            format_verified_matched_tables(4, loc),
            format_verified_diff_tables(1, loc),
            format_verified_diff_tables(2, loc),
            format_verified_at("2026-01-01T00:00:00Z", loc),
            format_report_saved("/tmp/migration-report.md", loc),
            format_report_save_failed("permission denied", loc),
            format_job_cancelled(7, true, loc),
            format_job_cancelled(7, false, loc),
            format_assessment_showing_summary(20, 42, loc),
            format_assessment_showing_summary(1, 1, loc),
            format_artifacts_section_title(2, loc),
            format_artifact_row_meta(1, 1, "1.0 KB", "/tmp/a.zqlpkg", loc),
            format_artifact_row_meta(4, 200, "2.5 MB", "/tmp/b.zqlpkg", loc),
            format_sub_tab_jobs(3, loc),
            format_sub_tab_artifacts(2, loc),
        ];

        for text in samples {
            assert!(
                !text.trim().is_empty(),
                "empty migration i18n output for {loc:?}"
            );
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&text),
                    "English migration i18n output contains CJK: {text:?}"
                );
            }
        }
    }

    assert_eq!(
        format_supported_dialects(1, Locale::En),
        "1 Supported Dialect"
    );
    assert_eq!(
        format_supported_dialects(11, Locale::En),
        "11 Supported Dialects"
    );
    assert_eq!(
        format_verified_matched_tables(1, Locale::En),
        "1 table matched"
    );
    assert_eq!(
        format_verified_matched_tables(3, Locale::En),
        "3 tables matched"
    );
    assert_eq!(
        format_verified_diff_tables(1, Locale::En),
        "1 table mismatched"
    );
    assert_eq!(
        format_verified_diff_tables(2, Locale::En),
        "2 tables mismatched"
    );
    assert_eq!(
        MigrationMsg::FieldSourceConn.get(Locale::ZhTw),
        "來源資料庫連線 *"
    );
    assert!(
        MigrationMsg::WarnTargetProd
            .get(Locale::ZhTw)
            .contains("正式環境")
    );
    assert!(
        MigrationMsg::WarnTargetReadonly
            .get(Locale::ZhTw)
            .contains("唯讀")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_migration_i18n() {
        assert_all_valid();
    }
}
