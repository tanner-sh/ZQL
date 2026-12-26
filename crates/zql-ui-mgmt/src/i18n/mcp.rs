//! Trilingual i18n dictionary for `mcp_panel.rs` and `mcp_clients.rs`.

use zql_core::i18n::Locale;

zql_core::define_messages! {
    pub enum McpMsg {
        // Sub-tabs
        SubTabSettings => ("服务与资源限额", "服務與資源限額", "Server & Limits"),
        SubTabGuides => ("客户端接入与一键配置", "用戶端接入與一鍵設定", "Clients & Setup"),

        // Client labels
        ClientGenericHttp => ("通用 Streamable HTTP", "通用 Streamable HTTP", "Generic Streamable HTTP"),

        // Client config & validation errors
        ErrReadConfigFile => ("无法读取配置文件", "無法讀取設定檔", "Unable to read config file"),
        ErrJsonRootNotObject => (
            "现有 JSON 根节点不是对象，已取消写入",
            "現有 JSON 根節點不是物件，已取消寫入",
            "Existing JSON root is not an object; write aborted"
        ),
        ErrGenericHttpNoAutoWrite => (
            "通用 HTTP 模板不支持自动写入，请使用复制配置片段。",
            "通用 HTTP 範本不支援自動寫入，請使用複製設定片段。",
            "Generic HTTP template does not support auto-config; copy the snippet instead."
        ),
        ErrMissingApiKey => (
            "缺少有效的 Agent 访问密钥。",
            "缺少有效的 Agent 存取金鑰。",
            "A valid Agent API key is required."
        ),
        ErrAgentIdRequired => (
            "Agent 标识不能为空。",
            "Agent 識別碼不能為空。",
            "Agent ID cannot be empty."
        ),
        ErrReadonlyConnWriteDenied => (
            "目标连接已设置为只读，禁止授予 MCP 写入或完全权限。",
            "目標連線已設為唯讀，禁止授予 MCP 寫入或完整權限。",
            "Target connection is read-only; DataWrite and Full MCP grants are forbidden."
        ),
        ErrProdGrantRequiresAllowProd => (
            "授予生产连接写入或完全权限前，必须先为该 Agent 开启「允许生产连接」特权。",
            "授予正式環境連線寫入或完整權限前，必須先為該 Agent 開啟「允許正式環境連線」特權。",
            "Enable \"Allow Production\" on this Agent before granting DataWrite or Full access to a Production connection."
        ),
        GrantReadonlyDisabledSub => (
            "只读连接不可写",
            "唯讀連線不可寫入",
            "Read-only conn"
        ),
        ConfirmRotateKeyTitle => (
            "确认轮换 Agent 访问密钥",
            "確認輪替 Agent 存取金鑰",
            "Confirm Rotate Agent API Key"
        ),
        ConfirmRotateKeyBtn => ("确认轮换", "確認輪替", "Rotate Key"),
        ConfirmDeleteAgentTitle => (
            "确认删除 MCP Agent",
            "確認刪除 MCP Agent",
            "Confirm Delete MCP Agent"
        ),
        ConfirmEnableProdTitle => (
            "确认开启生产连接权限",
            "確認開啟正式環境連線權限",
            "Confirm Enable Production Access"
        ),
        ConfirmEnableConnMgmtTitle => (
            "确认开启连接管理权限",
            "確認開啟連線管理權限",
            "Confirm Enable Connection Management"
        ),
        ConfirmRemoveOriginTitle => (
            "确认移除允许来源 (Origin)",
            "確認移除允許來源 (Origin)",
            "Confirm Remove Allowed Origin"
        ),
        ConfirmUninstallClientTitle => (
            "确认移除客户端 MCP 配置",
            "確認移除用戶端 MCP 設定",
            "Confirm Remove Client MCP Config"
        ),
        BtnConfirmAction => ("确认执行", "確認執行", "Confirm"),
        BtnConfirmDelete => ("确认删除", "確認刪除", "Delete"),
        DetectingClientsLoading => (
            "正在后台检测本机已安装的 MCP 客户端…",
            "正在背景偵測本機已安裝的 MCP 用戶端…",
            "Detecting installed MCP clients in background..."
        ),
        GuideEnvVarTitle => (
            "推荐安全接入方式：持久化环境变量（避免明文写入配置文件）",
            "建議安全接入方式：持久化環境變數（避免明文寫入設定檔）",
            "Recommended Secure Setup: Environment Variable (Avoid Inline Plaintext Keys)"
        ),
        GuideEnvVarDesc => (
            "建议在 shell 启动脚本（~/.zshrc / ~/.bashrc）或系统凭据管理器中导出 ZQL_MCP_API_KEY，并在客户端配置中引用环境变量，避免将明文密钥提交至版本控制或同步目录。",
            "建議在 shell 啟動指令碼（~/.zshrc / ~/.bashrc）或系統憑證管理員中匯出 ZQL_MCP_API_KEY，並在用戶端設定中參照環境變數，避免將明文金鑰提交至版本控制或同步目錄。",
            "Export ZQL_MCP_API_KEY in your shell profile (~/.zshrc / ~/.bashrc) or OS keychain and reference it from client configs instead of storing plaintext tokens in dotfiles."
        ),
        BtnCopyEnvGuide => ("复制环境变量示例", "複製環境變數範例", "Copy Env Snippet"),
        GuideToolTiersTitle => (
            "MCP 工具权限档位矩阵（20 个标准工具）",
            "MCP 工具權限檔位矩陣（20 個標準工具）",
            "MCP Tool Access Tier Matrix (20 Standard Tools)"
        ),
        GuideTierReadOnlyTools => (
            "db_list_connections, db_list_schemas, db_list_objects, db_describe_table, db_get_ddl, db_query, db_explain, db_search_objects, db_list_sessions, db_get_server_info, db_export_query, db_schema_diff, db_data_diff",
            "db_list_connections, db_list_schemas, db_list_objects, db_describe_table, db_get_ddl, db_query, db_explain, db_search_objects, db_list_sessions, db_get_server_info, db_export_query, db_schema_diff, db_data_diff",
            "db_list_connections, db_list_schemas, db_list_objects, db_describe_table, db_get_ddl, db_query, db_explain, db_search_objects, db_list_sessions, db_get_server_info, db_export_query, db_schema_diff, db_data_diff"
        ),
        GuideTierDataWriteTools => (
            "db_execute (INSERT / UPDATE / DELETE DML，不含 DDL)",
            "db_execute (INSERT / UPDATE / DELETE DML，不含 DDL)",
            "db_execute (INSERT / UPDATE / DELETE DML only; no DDL)"
        ),
        GuideTierFullTools => (
            "db_execute (含 DDL / 事务脚本)、db_run_script、db_backup_now、db_restore_preflight",
            "db_execute (含 DDL / 交易指令碼)、db_run_script、db_backup_now、db_restore_preflight",
            "db_execute (DDL & scripts), db_run_script, db_backup_now, db_restore_preflight"
        ),
        GuideTierConnAdminTools => (
            "db_create_connection, db_update_connection, db_delete_connection（需单独开启「允许连接管理」）",
            "db_create_connection, db_update_connection, db_delete_connection（須單獨開啟「允許連線管理」）",
            "db_create_connection, db_update_connection, db_delete_connection (requires Allow Connection Mgmt)"
        ),
        GuideSafetyGatesTitle => (
            "db_execute 三道不可绕过安全门禁（ExecutionGuard）",
            "db_execute 三道不可繞過安全門禁（ExecutionGuard）",
            "db_execute Three Unbypassable Safety Gates (ExecutionGuard)"
        ),
        GuideSafetyGate1 => (
            "1. 只读硬拦截：目标连接开启只读（readonly=true）时，任何写操作、DML 或 DDL 均由核心层直接拒绝。",
            "1. 唯讀硬攔截：目標連線開啟唯讀（readonly=true）時，任何寫入操作、DML 或 DDL 均由核心層直接拒絕。",
            "1. Read-only hard block: Any write, DML, or DDL against a readonly connection is rejected unconditionally in Rust core."
        ),
        GuideSafetyGate2 => (
            "2. 生产双确认：目标为生产连接（PROD）时，Agent 必须开启 allow_production 且调用方须显式传入精确连接名 confirmation。",
            "2. 正式環境雙確認：目標為正式環境連線（PROD）時，Agent 必須開啟 allow_production 且呼叫端須明確傳入精確連線名稱 confirmation。",
            "2. Production confirmation: Target PROD connections require Agent allow_production=true plus exact connection name confirmation."
        ),
        GuideSafetyGate3 => (
            "3. 无顶层 WHERE 拦截：不含顶层 WHERE 子句的 UPDATE / DELETE 将强制拦截，必须显式二次确认方可放行并写入防篡改审计链。",
            "3. 無頂層 WHERE 攔截：不含頂層 WHERE 子句的 UPDATE / DELETE 將強制攔截，必須明確二次確認方可放行並寫入防竄改稽核鏈。",
            "3. Unscoped mutation block: UPDATE/DELETE without a top-level WHERE clause is intercepted and requires explicit confirmation, logged to the tamper-evident audit chain."
        ),

        // Input placeholders
        OriginInputPlaceholder => (
            "例如 http://localhost:3000",
            "例如 http://localhost:3000",
            "e.g. http://localhost:3000"
        ),
        AgentIdInputPlaceholder => (
            "例如 codex、antigravity 或 cursor",
            "例如 codex、antigravity 或 cursor",
            "e.g. codex, antigravity, or cursor"
        ),

        // Common status & badges
        StatusSettingsSaved => (
            "已保存 MCP Server 全局设置与资源限额",
            "已儲存 MCP Server 全域設定與資源限額",
            "Saved MCP Server global settings and resource limits"
        ),
        StatusLoopbackRunning => ("Loopback 运行中", "Loopback 執行中", "Loopback Running"),
        StatusEnabled => ("已启用", "已啟用", "Enabled"),
        StatusDisabled => ("已停用", "已停用", "Disabled"),
        BadgeAllowProduction => ("允许生产连接", "允許正式環境連線", "Production Allowed"),
        BadgeAllowConnMgmt => ("允许连接管理", "允許連線管理", "Connection Mgmt"),
        RemoveButton => ("移除", "移除", "Remove"),

        // Settings tab
        CopyEndpointTooltip => (
            "复制 MCP Streamable HTTP 端点地址",
            "複製 MCP Streamable HTTP 端點位址",
            "Copy MCP Streamable HTTP endpoint URL"
        ),
        EnableEmbeddedServerLabel => (
            "启用嵌入式 MCP Server",
            "啟用嵌入式 MCP Server",
            "Enable Embedded MCP Server"
        ),
        SaveConfigButton => ("保存配置", "儲存設定", "Save Settings"),
        ToolTierLabel => (
            "20 个标准工具权限分级：",
            "20 個標準工具權限分級：",
            "20 Standard Tool Access Tiers:"
        ),
        ToolTierReadOnly => ("只读查询与元数据", "唯讀查詢與中繼資料", "Read-Only & Metadata"),
        ToolTierDml => ("数据写入 (DML)", "資料寫入 (DML)", "Data Write (DML)"),
        ToolTierDdl => (
            "DDL 与连接管理（受限）",
            "DDL 與連線管理（受限）",
            "DDL & Connection Mgmt (Restricted)"
        ),
        SectionQueryLimitsTitle => ("查询与结果集限额", "查詢與結果集限額", "Query & Result Set Limits"),
        SectionQueryLimitsSubtitle => (
            "约束单次 MCP 工具调用返回的行数、单元格数与文本总长度",
            "限制單次 MCP 工具呼叫傳回的列數、儲存格數與文字總長度",
            "Cap rows, cells, and total text length returned per MCP tool call"
        ),
        FieldDefaultQueryRows => (
            "默认查询行数 (defaultQueryRows)",
            "預設查詢列數 (defaultQueryRows)",
            "Default Query Rows (defaultQueryRows)"
        ),
        FieldMaxQueryRows => (
            "最大查询行数 (maxQueryRows)",
            "最大查詢列數 (maxQueryRows)",
            "Max Query Rows (maxQueryRows)"
        ),
        FieldMaxResultCells => (
            "最大单元格数 (maxResultCells)",
            "最大儲存格數 (maxResultCells)",
            "Max Result Cells (maxResultCells)"
        ),
        FieldMaxResultTextChars => (
            "最大结果总字符数 (maxResultTextChars)",
            "最大結果總字元數 (maxResultTextChars)",
            "Max Result Text Chars (maxResultTextChars)"
        ),
        FieldMaxCellTextChars => (
            "单格最大字符数 (maxCellTextChars)",
            "單一儲存格最大字元數 (maxCellTextChars)",
            "Max Cell Text Chars (maxCellTextChars)"
        ),
        FieldMaxSqlChars => (
            "最大 SQL 长度 (maxSqlChars)",
            "最大 SQL 長度 (maxSqlChars)",
            "Max SQL Length (maxSqlChars)"
        ),
        SectionQuotasTitle => (
            "超时、并发与分页配额",
            "逾時、並行與分頁配額",
            "Timeouts, Concurrency & Pagination"
        ),
        SectionQuotasSubtitle => (
            "防止外部 Agent 慢查询或大批量拉取占满连接池与会话资源",
            "防止外部 Agent 慢查詢或大批量擷取佔滿連線池與工作階段資源",
            "Prevent slow queries or bulk fetches from exhausting connection pools and sessions"
        ),
        FieldQueryTimeout => ("只读查询超时（秒）", "唯讀查詢逾時（秒）", "Read-Only Query Timeout (s)"),
        FieldExecTimeout => ("变更执行超时（秒）", "變更執行逾時（秒）", "Mutation Execute Timeout (s)"),
        FieldExportMaxKb => ("单次导出上限 (KB)", "單次匯出上限 (KB)", "Max Export Size (KB)"),
        FieldScriptMaxConc => (
            "单连接脚本并发上限 (1–16)",
            "單一連線指令碼並行上限 (1–16)",
            "Max Concurrent Scripts / Conn (1–16)"
        ),
        FieldMetaPageSize => ("元数据默认分页", "中繼資料預設分頁", "Default Metadata Page Size"),
        FieldMaxMetaPageSize => ("元数据最大分页", "中繼資料最大分頁", "Max Metadata Page Size"),
        FieldTablePageSize => ("表浏览默认分页", "資料表瀏覽預設分頁", "Default Table Page Size"),
        FieldMaxTablePageSize => ("表浏览最大分页", "資料表瀏覽最大分頁", "Max Table Page Size"),
        FieldSessionTtl => (
            "会话存活时间 TTL（分钟）",
            "工作階段存活時間 TTL（分鐘）",
            "Session TTL (minutes)"
        ),
        SectionOriginsSubtitle => (
            "限制允许跨域访问 Streamable HTTP 端点的浏览器来源；留空默认仅允许本地无 Origin 客户端",
            "限制允許跨來源存取 Streamable HTTP 端點的瀏覽器來源；留空預設僅允許本機無 Origin 用戶端",
            "Restrict browser origins allowed to access the Streamable HTTP endpoint; leave empty to allow only local clients without an Origin header"
        ),
        AddOriginButton => ("添加 Origin", "新增 Origin", "Add Origin"),

        // Agents tab
        IssueNewAgentTitle => ("签发新 Agent 访问密钥", "簽發新 Agent 存取金鑰", "Issue New Agent API Key"),
        CreateAgentButton => ("创建 Agent 并签发密钥", "建立 Agent 並簽發金鑰", "Create Agent & Issue Key"),
        FieldNewAgentId => ("新 Agent 标识 *", "新 Agent 識別碼 *", "New Agent ID *"),
        FieldGlobalPrivileges => ("全局特权开关", "全域特權開關", "Global Privileges"),
        CheckboxAllowProduction => ("允许访问生产连接", "允許存取正式環境連線", "Allow Production"),
        CheckboxAllowConnMgmt => ("允许连接管理", "允許連線管理", "Manage Connections"),
        CopyKeyButton => ("复制密钥", "複製金鑰", "Copy Key"),
        DismissButton => ("收起", "收合", "Dismiss"),
        AgentsListSubtitle => (
            "按连接下拉直选权限级别：未授权 / 只读 / 读写 / 完全访问",
            "依連線下拉直選權限層級：未授權 / 唯讀 / 讀寫 / 完全存取",
            "Select per-connection access level: None / Read-Only / Read/Write / Full"
        ),
        EmptyAgentsTitle => (
            "尚未签发任何 MCP Agent 密钥",
            "尚未簽發任何 MCP Agent 金鑰",
            "No MCP Agent Keys Issued"
        ),
        EmptyAgentsSubtitle => (
            "在上方输入 Agent 标识并点击「创建 Agent 并签发密钥」后，即可在此配置连接级权限",
            "在上方輸入 Agent 識別碼並點擊「建立 Agent 並簽發金鑰」後，即可在此設定連線層級權限",
            "Enter an Agent ID above and click \"Create Agent & Issue Key\" to configure per-connection access"
        ),
        ConnectionGrantsLabel => (
            "连接授权：",
            "連線授權：",
            "Connection grants:"
        ),
        GrantNone => ("未授权", "未授權", "None"),
        GrantReadOnly => ("只读", "唯讀", "Read-Only"),
        GrantDataWrite => ("读写", "讀寫", "Read/Write"),
        GrantFull => ("完全", "完全", "Full"),
        RotateKeyButton => ("轮换密钥", "輪替金鑰", "Rotate Key"),
        MoreActionsTooltip => ("更多权限与管理操作", "更多權限與管理操作", "More permissions & actions"),
        MenuDisableAgent => ("停用此 Agent", "停用此 Agent", "Disable Agent"),
        MenuEnableAgent => ("启用此 Agent", "啟用此 Agent", "Enable Agent"),
        MenuDisableProduction => ("关闭生产环境访问", "關閉正式環境存取", "Disable Production Access"),
        MenuEnableProduction => ("允许生产环境访问", "允許正式環境存取", "Allow Production Access"),
        MenuDisableConnMgmt => ("关闭连接管理权限", "關閉連線管理權限", "Disable Connection Management"),
        MenuEnableConnMgmt => ("允许连接管理权限", "允許連線管理權限", "Allow Connection Management"),
        MenuDeleteAgent => ("删除 Agent", "刪除 Agent", "Delete Agent"),

        // Guides tab & confirmation
        ConfirmRotateAndConfigure => ("轮换并一键配置", "輪替並一鍵設定", "Rotate & Configure"),
        ClientStatusConfigured => ("已接入", "已接入", "Configured"),
        ClientStatusStale => ("端点需更新", "端點需更新", "Endpoint Outdated"),
        ClientStatusInvalid => ("配置格式异常", "設定格式異常", "Invalid Config"),
        ClientStatusInstalledUnconfigured => (
            "已安装 · 未配置",
            "已安裝 · 未設定",
            "Installed · Not Configured"
        ),
        ClientStatusNotDetected => ("未检测到", "未偵測到", "Not Detected"),
        UpdateConfigButton => ("更新配置", "更新設定", "Update Config"),
        OneClickConfigButton => ("一键配置", "一鍵設定", "Auto-Configure"),
        PreviewSnippetTooltip => (
            "在下方预览此客户端配置片段",
            "在下方預覽此用戶端設定片段",
            "Preview this client's config snippet below"
        ),
        DetectedClientsTitle => (
            "本机 Agent 工具自动检测与一键配置",
            "本機 Agent 工具自動偵測與一鍵設定",
            "Local Agent Detection & One-Click Setup"
        ),
        RedetectButton => ("重新检测", "重新偵測", "Re-detect"),
        SnippetPreviewTitle => (
            "配置片段预览与手动复制",
            "設定片段預覽與手動複製",
            "Config Snippet Preview & Manual Copy"
        ),
        CopySnippetButton => ("复制配置片段", "複製設定片段", "Copy Snippet"),
    }
}

pub fn format_detected_dir(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目录: {path}"),
        Locale::ZhTw => format!("目錄: {path}"),
        Locale::En => format!("Dir: {path}"),
    }
}

pub fn format_detected_app(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("应用: {path}"),
        Locale::ZhTw => format!("應用程式: {path}"),
        Locale::En => format!("App: {path}"),
    }
}

pub fn format_detected_config(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("配置: {path}"),
        Locale::ZhTw => format!("設定: {path}"),
        Locale::En => format!("Config: {path}"),
    }
}

pub fn format_err_json_parse(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("JSON 解析失败：{err}"),
        Locale::ZhTw => format!("JSON 解析失敗：{err}"),
        Locale::En => format!("JSON parse failed: {err}"),
    }
}

pub fn format_err_existing_json_invalid_aborted(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("现有 JSON 格式无效，已取消写入：{err}"),
        Locale::ZhTw => format!("現有 JSON 格式無效，已取消寫入：{err}"),
        Locale::En => format!("Existing JSON is invalid; write aborted: {err}"),
    }
}

pub fn format_err_json_key_not_object(root_key: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("现有配置中的 `{root_key}` 不是 JSON 对象，已取消写入"),
        Locale::ZhTw => format!("現有設定中的 `{root_key}` 不是 JSON 物件，已取消寫入"),
        Locale::En => {
            format!("`{root_key}` in existing config is not a JSON object; write aborted")
        }
    }
}

pub fn format_err_existing_json_invalid(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("现有 JSON 格式无效：{err}"),
        Locale::ZhTw => format!("現有 JSON 格式無效：{err}"),
        Locale::En => format!("Existing JSON is invalid: {err}"),
    }
}

pub fn format_err_create_config_dir(dir: &str, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("无法创建配置目录 {dir}：{err}"),
        Locale::ZhTw => format!("無法建立設定目錄 {dir}：{err}"),
        Locale::En => format!("Failed to create config directory {dir}: {err}"),
    }
}

pub fn format_err_backup_config(bak: &str, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("备份原配置文件失败（{bak}）：{err}"),
        Locale::ZhTw => format!("備份原設定檔失敗（{bak}）：{err}"),
        Locale::En => format!("Failed to back up existing config ({bak}): {err}"),
    }
}

pub fn format_err_write_temp_config(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("写入临时配置文件失败：{err}"),
        Locale::ZhTw => format!("寫入暫存設定檔失敗：{err}"),
        Locale::En => format!("Failed to write temporary config file: {err}"),
    }
}

pub fn format_err_replace_config(path: &str, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("替换目标配置文件失败（{path}）：{err}"),
        Locale::ZhTw => format!("取代目標設定檔失敗（{path}）：{err}"),
        Locale::En => format!("Failed to replace target config file ({path}): {err}"),
    }
}

pub fn format_err_read_existing_config(path: &str, err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("读取现有配置失败（{path}）：{err}"),
        Locale::ZhTw => format!("讀取現有設定失敗（{path}）：{err}"),
        Locale::En => format!("Failed to read existing config ({path}): {err}"),
    }
}

pub fn format_origin_added(origin: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已添加允许 Origin：{origin}"),
        Locale::ZhTw => format!("已新增允許 Origin：{origin}"),
        Locale::En => format!("Added allowed origin: {origin}"),
    }
}

pub fn format_agent_created(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已创建 MCP Agent「{agent_id}」，请立即复制保存一次性密钥"),
        Locale::ZhTw => format!("已建立 MCP Agent「{agent_id}」，請立即複製並保存一次性金鑰"),
        Locale::En => {
            format!("Created MCP Agent \"{agent_id}\". Copy and save this one-time key now.")
        }
    }
}

pub fn format_client_config_installed(
    client_label: &str,
    config_path: &str,
    agent_id: &str,
    auto_created: bool,
    backup_path: Option<&str>,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            let bak_hint = backup_path
                .map(|p| format!("（原文件已备份至 {p}）"))
                .unwrap_or_default();
            let agent_hint = if auto_created {
                format!(
                    "，已自动创建最小权限 Agent「{agent_id}」（请前往「Agents 与授权」按需开放只读连接）"
                )
            } else {
                format!("（使用 Agent「{agent_id}」密钥）")
            };
            format!("已为 {client_label} 写入配置 {config_path}{agent_hint}{bak_hint}")
        }
        Locale::ZhTw => {
            let bak_hint = backup_path
                .map(|p| format!("（原檔案已備份至 {p}）"))
                .unwrap_or_default();
            let agent_hint = if auto_created {
                format!(
                    "，已自動建立最小權限 Agent「{agent_id}」（請前往「Agents 與授權」按需開放唯讀連線）"
                )
            } else {
                format!("（使用 Agent「{agent_id}」金鑰）")
            };
            format!("已為 {client_label} 寫入設定 {config_path}{agent_hint}{bak_hint}")
        }
        Locale::En => {
            let bak_hint = backup_path
                .map(|p| format!(" (backup saved to {p})"))
                .unwrap_or_default();
            let agent_hint = if auto_created {
                format!(
                    "; auto-created least-privilege Agent \"{agent_id}\" (grant read-only connections in \"Agents & Access\" as needed)"
                )
            } else {
                format!(" (using Agent \"{agent_id}\" key)")
            };
            format!("Wrote {client_label} config to {config_path}{agent_hint}{bak_hint}")
        }
    }
}

pub fn format_rotate_and_install_title(
    agent_id: &str,
    client_label: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("轮换「{agent_id}」密钥并写入 {client_label}？"),
        Locale::ZhTw => format!("輪替「{agent_id}」金鑰並寫入 {client_label}？"),
        Locale::En => format!("Rotate \"{agent_id}\" key and configure {client_label}?"),
    }
}

pub fn format_rotate_and_install_desc(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "Agent「{agent_id}」已存在。因本地仅保存不可逆密钥哈希，一键写入配置需要轮换该 Agent 的密钥（旧密钥将立即失效）。"
        ),
        Locale::ZhTw => format!(
            "Agent「{agent_id}」已存在。因本機僅儲存不可逆金鑰雜湊，一鍵寫入設定需要輪替該 Agent 的金鑰（舊金鑰將立即失效）。"
        ),
        Locale::En => format!(
            "Agent \"{agent_id}\" already exists. Because only an irreversible key hash is stored locally, one-click setup must rotate its API key (the previous key will stop working immediately)."
        ),
    }
}

pub fn format_client_config_uninstalled(
    config_path: &str,
    backup_path: Option<&str>,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            let bak_hint = backup_path
                .map(|p| format!("（原文件已备份至 {p}）"))
                .unwrap_or_default();
            format!("已从 {config_path} 移除 ZQL MCP 配置{bak_hint}")
        }
        Locale::ZhTw => {
            let bak_hint = backup_path
                .map(|p| format!("（原檔案已備份至 {p}）"))
                .unwrap_or_default();
            format!("已從 {config_path} 移除 ZQL MCP 設定{bak_hint}")
        }
        Locale::En => {
            let bak_hint = backup_path
                .map(|p| format!(" (backup saved to {p})"))
                .unwrap_or_default();
            format!("Removed ZQL MCP config from {config_path}{bak_hint}")
        }
    }
}

pub fn format_origins_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("允许的 Origin 白名单 ({count})"),
        Locale::ZhTw => format!("允許的 Origin 白名單 ({count})"),
        Locale::En => format!("Allowed Origins ({count})"),
    }
}

pub fn format_onetime_key_banner(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Agent「{agent_id}」一次性访问密钥（关闭后不可再次查看）："),
        Locale::ZhTw => format!("Agent「{agent_id}」一次性存取金鑰（關閉後無法再次檢視）："),
        Locale::En => format!(
            "One-time API key for Agent \"{agent_id}\" (cannot be viewed again once dismissed):"
        ),
    }
}

pub fn format_agents_list_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Agent 与连接授权列表 ({count})"),
        Locale::ZhTw => format!("Agent 與連線授權清單 ({count})"),
        Locale::En => format!("Agents & Connection Grants ({count})"),
    }
}

pub fn format_agent_key_rotated(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已轮换「{agent_id}」访问密钥"),
        Locale::ZhTw => format!("已輪替「{agent_id}」存取金鑰"),
        Locale::En => format!("Rotated API key for \"{agent_id}\""),
    }
}

pub fn format_auto_config_hint(revealed_agent_id: Option<&str>, locale: Locale) -> String {
    match (revealed_agent_id, locale) {
        (Some(aid), Locale::ZhCn) => format!(
            "当前将使用 Agent「{aid}」的刚签发密钥写入配置；写入前自动备份原文件为 .zql.bak，保留其他 MCP 配置不变。"
        ),
        (Some(aid), Locale::ZhTw) => format!(
            "目前將使用 Agent「{aid}」剛簽發的金鑰寫入設定；寫入前自動備份原檔案為 .zql.bak，保留其他 MCP 設定不變。"
        ),
        (Some(aid), Locale::En) => format!(
            "Will configure using the newly issued key for Agent \"{aid}\". Existing files are backed up to .zql.bak while preserving other MCP servers."
        ),
        (None, Locale::ZhCn) => {
            "一键配置时将自动为未建档工具创建同名最小权限（默认只读、禁生产）Agent 密钥；写入前自动备份原文件为 .zql.bak，保留其他 MCP 配置不变。"
                .to_string()
        }
        (None, Locale::ZhTw) => {
            "一鍵設定時將自動為未建檔工具建立同名最小權限（預設唯讀、禁正式環境）Agent 金鑰；寫入前自動備份原檔案為 .zql.bak，保留其他 MCP 設定不變。"
                .to_string()
        }
        (None, Locale::En) => {
            "One-click setup auto-creates a least-privilege Agent key (read-only, no production) if none exists. Existing files are backed up to .zql.bak while preserving other MCP servers."
                .to_string()
        }
    }
}

pub fn format_client_stale_subtitle(path_display: &str, old_url: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{path_display}（当前指向 {old_url}）"),
        Locale::ZhTw => format!("{path_display}（目前指向 {old_url}）"),
        Locale::En => format!("{path_display} (currently points to {old_url})"),
    }
}

pub fn format_installed_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已安装 {count}"),
        Locale::ZhTw => format!("已安裝 {count}"),
        Locale::En => format!("{count} Installed"),
    }
}

pub fn format_configured_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已接入 {count}"),
        Locale::ZhTw => format!("已接入 {count}"),
        Locale::En => format!("{count} Configured"),
    }
}

pub fn format_active_endpoint_hint(endpoint: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "当前活动端点 {endpoint}（支持 10 种主流 Agent 与通用 Streamable HTTP；所有 20 个标准工具显式保留 null 字段）。"
        ),
        Locale::ZhTw => format!(
            "目前活動端點 {endpoint}（支援 10 種主流 Agent 與通用 Streamable HTTP；所有 20 個標準工具明確保留 null 欄位）。"
        ),
        Locale::En => format!(
            "Active endpoint: {endpoint} (supports 10 major Agents plus generic Streamable HTTP; all 20 standard tools explicitly preserve null fields)."
        ),
    }
}

pub fn format_sub_tab_agents(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Agents 与授权 ({count})"),
        Locale::ZhTw => format!("Agents 與授權 ({count})"),
        Locale::En => format!("Agents & Access ({count})"),
    }
}

pub fn format_err_invalid_limit_field(field: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("「{field}」必须为有效的正整数。"),
        Locale::ZhTw => format!("「{field}」必須為有效的正整數。"),
        Locale::En => format!("\"{field}\" must be a valid positive integer."),
    }
}

pub fn format_err_limit_bounds_conflict(lower: &str, upper: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("参数冲突：「{lower}」不能大于「{upper}」。"),
        Locale::ZhTw => format!("參數衝突：「{lower}」不可大於「{upper}」。"),
        Locale::En => format!("Invalid bounds: \"{lower}\" cannot exceed \"{upper}\"."),
    }
}

pub fn format_confirm_rotate_key_desc(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "轮换「{agent_id}」密钥后，旧密钥立即失效，正在使用该密钥的 IDE/CLI 客户端将断开连接。确认继续？"
        ),
        Locale::ZhTw => format!(
            "輪替「{agent_id}」金鑰後，舊金鑰立即失效，正在使用該金鑰的 IDE/CLI 用戶端將中斷連線。確認繼續？"
        ),
        Locale::En => format!(
            "Rotating the key for \"{agent_id}\" immediately invalidates the old key and disconnects active IDE/CLI clients. Continue?"
        ),
    }
}

pub fn format_confirm_delete_agent_desc(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "确定要永久删除 MCP Agent「{agent_id}」及其全部连接授权吗？请输入 Agent 标识确认。"
        ),
        Locale::ZhTw => format!(
            "確定要永久刪除 MCP Agent「{agent_id}」及其全部連線授權嗎？請輸入 Agent 識別碼確認。"
        ),
        Locale::En => format!(
            "Permanently delete MCP Agent \"{agent_id}\" and all its connection grants? Type the Agent ID to confirm."
        ),
    }
}

pub fn format_confirm_enable_prod_desc(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "高危操作：开启后，Agent「{agent_id}」将具备申请访问生产环境 (PROD) 连接的能力。确认开启？"
        ),
        Locale::ZhTw => format!(
            "高風險操作：開啟後，Agent「{agent_id}」將具備申請存取正式環境 (PROD) 連線的能力。確認開啟？"
        ),
        Locale::En => format!(
            "High-risk action: enabling this allows Agent \"{agent_id}\" to access Production (PROD) connections. Continue?"
        ),
    }
}

pub fn format_confirm_enable_conn_mgmt_desc(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "高危操作：开启后，Agent「{agent_id}」可通过 MCP 创建、修改或删除数据库连接配置。确认开启？"
        ),
        Locale::ZhTw => format!(
            "高風險操作：開啟後，Agent「{agent_id}」可透過 MCP 建立、修改或刪除資料庫連線設定。確認開啟？"
        ),
        Locale::En => format!(
            "High-risk action: enabling this allows Agent \"{agent_id}\" to create, modify, or delete database connections via MCP. Continue?"
        ),
    }
}

pub fn format_confirm_remove_origin_desc(origin: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确定要从允许来源白名单中移除「{origin}」吗？"),
        Locale::ZhTw => format!("確定要從允許來源白名單中移除「{origin}」嗎？"),
        Locale::En => format!("Remove \"{origin}\" from the allowed CORS origins list?"),
    }
}

pub fn format_confirm_uninstall_client_desc(
    client_label: &str,
    path: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "确定要从 {client_label} 配置文件（{path}）中移除 ZQL MCP 节点吗？原文件会备份为 .zql.bak。"
        ),
        Locale::ZhTw => format!(
            "確定要從 {client_label} 設定檔（{path}）中移除 ZQL MCP 節點嗎？原檔案會備份為 .zql.bak。"
        ),
        Locale::En => format!(
            "Remove the ZQL MCP entry from {client_label} config ({path})? The existing file will be backed up to .zql.bak."
        ),
    }
}

pub fn format_prod_grant_confirm_action(
    agent_id: &str,
    level_label: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("授予 MCP Agent「{agent_id}」生产连接「{level_label}」权限"),
        Locale::ZhTw => format!("授予 MCP Agent「{agent_id}」正式環境連線「{level_label}」權限"),
        Locale::En => {
            format!("Grant MCP Agent \"{agent_id}\" {level_label} access on Production connection")
        }
    }
}

pub fn format_agent_deleted(agent_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除 MCP Agent「{agent_id}」"),
        Locale::ZhTw => format!("已刪除 MCP Agent「{agent_id}」"),
        Locale::En => format!("Deleted MCP Agent \"{agent_id}\""),
    }
}

pub fn format_origin_removed(origin: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已移除允许来源「{origin}」"),
        Locale::ZhTw => format!("已移除允許來源「{origin}」"),
        Locale::En => format!("Removed allowed origin \"{origin}\""),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(McpMsg::ALL, McpMsg::get);

    for &loc in Locale::ALL {
        let samples = vec![
            format_detected_dir(".codex", loc),
            format_detected_app("Cursor.app", loc),
            format_detected_config("mcp.json", loc),
            format_err_json_parse("unexpected EOF", loc),
            format_err_existing_json_invalid_aborted("expected value", loc),
            format_err_json_key_not_object("mcpServers", loc),
            format_err_existing_json_invalid("trailing comma", loc),
            format_err_create_config_dir("cfg", "permission denied", loc),
            format_err_backup_config("cfg.zql.bak", "disk full", loc),
            format_err_write_temp_config("io error", loc),
            format_err_replace_config("cfg.json", "busy", loc),
            format_err_read_existing_config("cfg.json", "not found", loc),
            format_origin_added("http://localhost:3000", loc),
            format_agent_created("codex", loc),
            format_client_config_installed(
                "Codex CLI",
                "config.toml",
                "codex",
                true,
                Some("config.toml.zql.bak"),
                loc,
            ),
            format_client_config_installed("Cursor", "mcp.json", "cursor", false, None, loc),
            format_rotate_and_install_title("codex", "Codex CLI", loc),
            format_rotate_and_install_desc("codex", loc),
            format_client_config_uninstalled("mcp.json", Some("mcp.json.zql.bak"), loc),
            format_client_config_uninstalled("mcp.json", None, loc),
            format_origins_title(0, loc),
            format_origins_title(3, loc),
            format_onetime_key_banner("codex", loc),
            format_agents_list_title(2, loc),
            format_agent_key_rotated("codex", loc),
            format_auto_config_hint(Some("codex"), loc),
            format_auto_config_hint(None, loc),
            format_client_stale_subtitle("mcp.json", "http://127.0.0.1:9999/mcp", loc),
            format_installed_count(1, loc),
            format_installed_count(4, loc),
            format_configured_count(0, loc),
            format_configured_count(2, loc),
            format_active_endpoint_hint("http://127.0.0.1:15173/mcp", loc),
            format_sub_tab_agents(0, loc),
            format_sub_tab_agents(3, loc),
            format_err_invalid_limit_field("defaultQueryRows", loc),
            format_err_limit_bounds_conflict("defaultQueryRows", "maxQueryRows", loc),
            format_confirm_rotate_key_desc("codex", loc),
            format_confirm_delete_agent_desc("codex", loc),
            format_confirm_enable_prod_desc("codex", loc),
            format_confirm_enable_conn_mgmt_desc("codex", loc),
            format_confirm_remove_origin_desc("http://localhost:3000", loc),
            format_confirm_uninstall_client_desc("Cursor", "~/.cursor/mcp.json", loc),
            format_prod_grant_confirm_action("codex", "DataWrite", loc),
            format_agent_deleted("codex", loc),
            format_origin_removed("http://localhost:3000", loc),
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
    fn validate_mcp_i18n() {
        assert_all_valid();
    }
}
