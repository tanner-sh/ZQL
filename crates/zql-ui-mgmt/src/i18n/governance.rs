//! Trilingual i18n dictionary and typed formatters for `governance_panels.rs`
//! (`AuditLogPanelView`, `UserManagementPanelView`, `AccessManagementPanelView`, `AccessTokenModal`).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum GovernanceMsg {
        // 7-permission connection access matrix
        PermViewMetadata => ("查看元数据", "檢視中繼資料", "View Metadata"),
        PermQuery => ("只读查询", "唯讀查詢", "Read-Only Query"),
        PermDataWrite => ("数据写入", "資料寫入", "Data Write"),
        PermDdl => ("结构变更 DDL", "結構變更 DDL", "Schema DDL"),
        PermExport => ("数据导出", "資料匯出", "Data Export"),
        PermBackupRestore => ("备份恢复", "備份還原", "Backup & Restore"),
        PermConnectionAdmin => ("连接管理", "連線管理", "Connection Admin"),

        // PAT lifecycle badges
        PatStatusRevoked => ("已吊销", "已撤銷", "Revoked"),
        PatStatusExpired => ("已过期", "已過期", "Expired"),
        PatStatusExpiringSoon => ("7天内到期", "7 天內到期", "Expires in 7d"),
        PatStatusValid => ("有效", "有效", "Active"),
        PatStatusNeverExpires => ("长期有效", "永久有效", "Never Expires"),

        // AuditLogPanelView — filter & webhook input placeholders
        AuditFilterActorPlaceholder => ("操作人", "操作者", "Actor"),
        AuditFilterActionPlaceholder => ("动作码", "動作碼", "Action"),
        AuditFilterConnIdPlaceholder => ("连接 ID", "連線 ID", "Conn ID"),
        AuditFilterKeywordPlaceholder => ("关键字检索...", "關鍵字搜尋...", "Search keywords..."),
        AuditFilterFromDatePlaceholder => ("起始 YYYY-MM-DD", "起始 YYYY-MM-DD", "From YYYY-MM-DD"),
        AuditFilterToDatePlaceholder => ("截止 YYYY-MM-DD", "截止 YYYY-MM-DD", "To YYYY-MM-DD"),
        AuditWebhookUrlPlaceholder => (
            "https://hooks.example.com/zql-audit",
            "https://hooks.example.com/zql-audit",
            "https://hooks.example.com/zql-audit"
        ),
        AuditWebhookSecretPlaceholder => (
            "HMAC 签名密钥（可选）",
            "HMAC 簽章金鑰（選填）",
            "HMAC secret (optional)"
        ),

        // AuditLogPanelView — toolbar, webhook & notifications
        AuditWebhookUrlRequired => (
            "请先填写告警 Webhook URL。",
            "請先填寫警示 Webhook URL。",
            "Please enter an alert Webhook URL first."
        ),
        AuditExportNotifTitle => ("导出审计日志", "匯出稽核日誌", "Export Audit Log"),
        AuditVerifyChainButton => ("SHA-256 哈希链校验", "SHA-256 雜湊鏈驗證", "Verify SHA-256 Chain"),
        AuditChainProtectedBadge => (
            "11 字段 SHA-256 链式防篡改保护中",
            "11 欄位 SHA-256 鏈式防竄改保護中",
            "11-field SHA-256 chain active"
        ),
        AuditWebhookToggleButton => ("告警 Webhook 测试", "警示 Webhook 測試", "Webhook Test"),
        AuditExportCsvButton => ("导出 CSV", "匯出 CSV", "Export CSV"),
        AuditExportCsvTooltip => (
            "按当前筛选条件导出 CSV（单次上限 10,000 行）",
            "依目前篩選條件匯出 CSV（單次上限 10,000 列）",
            "Export filtered audit logs to CSV (up to 10,000 rows)"
        ),
        AuditSearchButton => ("查询日志", "查詢日誌", "Search"),
        AuditWebhookUrlLabel => ("告警 Webhook URL", "警示 Webhook URL", "Alert Webhook URL"),
        AuditWebhookSecretLabel => ("HMAC Secret（可选）", "HMAC Secret（選填）", "HMAC Secret (Optional)"),
        AuditWebhookSendPingButton => ("发送测试 Ping", "傳送測試 Ping", "Send Test Ping"),
        AuditWebhookTestOnlyNotice => (
            "仅用于一次性连通性测试 Ping（不会持久化为服务端告警规则）；如需持久化开启审计告警，请通过环境变量 ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET 配置。",
            "僅用於一次性連線測試 Ping（不會持久化為伺服器端警示規則）；如需持久化啟用稽核警示，請透過環境變數 ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET 設定。",
            "One-off connectivity ping test only (not persisted as a server alert rule). For persistent audit alerting, configure ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET."
        ),
        AuditInvalidDateFilter => (
            "日期筛选格式无效，请使用 YYYY-MM-DD（例如 2026-01-15）。",
            "日期篩選格式無效，請使用 YYYY-MM-DD（例如 2026-01-15）。",
            "Invalid date filter format; please use YYYY-MM-DD (e.g. 2026-01-15)."
        ),
        AuditInvalidDateRange => (
            "起始日期不能晚于截止日期。",
            "起始日期不可晚於截止日期。",
            "Start date cannot be later than end date."
        ),
        AuditInvalidConnId => (
            "连接 ID 筛选必须为有效整数。",
            "連線 ID 篩選必須為有效整數。",
            "Connection ID filter must be a valid integer."
        ),
        AuditPrevPageButton => ("上一页", "上一頁", "Prev"),
        AuditNextPageButton => ("下一页", "下一頁", "Next"),
        PatInvalidExpiryDays => (
            "有效天数必须为 1–3650 之间的正整数（留空表示永不过期）。",
            "有效天數必須為 1–3650 之間的正整數（留空表示永不過期）。",
            "Expiry days must be a positive integer between 1 and 3650 (leave blank for never expires)."
        ),
        PatRevokedNotice => (
            "已吊销个人访问令牌",
            "已撤銷個人存取權杖",
            "Personal Access Token revoked"
        ),
        ConfirmDeleteGroupTitle => (
            "确认删除用户组",
            "確認刪除使用者群組",
            "Confirm Delete User Group"
        ),
        BtnConfirmDelete => ("确认删除", "確認刪除", "Delete"),

        // AuditLogPanelView — SHA-256 verification status & entry detail
        AuditChainVerified => (
            "VERIFIED · SHA-256 防篡改链完整",
            "VERIFIED · SHA-256 防竄改鏈完整",
            "VERIFIED · SHA-256 chain intact"
        ),
        AuditChainPartial => (
            "PARTIAL · 含未入链历史记录",
            "PARTIAL · 含未入鏈歷史記錄",
            "PARTIAL · Contains unchained history"
        ),
        AuditChainInvalid => (
            "TAMPER ALERT · 检测到篡改或断链",
            "TAMPER ALERT · 偵測到竄改或斷鏈",
            "TAMPER ALERT · Tampering or broken link detected"
        ),
        AuditChainHeadEmpty => ("Head:空链", "Head:空鏈", "Head:empty"),
        AuditUnchained => ("未入链", "未入鏈", "Unchained"),
        AuditCopyHashButton => ("复制哈希", "複製雜湊", "Copy Hash"),
        AuditCollapseButton => ("收起", "收合", "Collapse"),
        AuditEmptyTitle => ("暂无匹配的审计日志记录", "暫無符合的稽核日誌記錄", "No matching audit log entries"),
        AuditEmptySubtitle => (
            "所有数据库连接管理、SQL 执行、备份恢复与 MCP 调用均会自动写入防篡改哈希链",
            "所有資料庫連線管理、SQL 執行、備份還原與 MCP 呼叫均會自動寫入防竄改雜湊鏈",
            "All connection changes, SQL executions, backups, restores, and MCP calls are recorded in the tamper-evident hash chain"
        ),
        AuditNoExtraDetail => ("无附加详情", "無附加詳情", "No additional detail"),

        // UserManagementPanelView — placeholders, labels & actions
        UserUsernamePlaceholder => ("登录用户名", "登入使用者名稱", "Login username"),
        UserDisplayNamePlaceholder => ("显示名称（可选）", "顯示名稱（選填）", "Display name (optional)"),
        UserPasswordPlaceholder => ("初始密码（至少 12 位）", "初始密碼（至少 12 碼）", "Initial password (min. 12 chars)"),
        UserResetPasswordPlaceholder => (
            "输入新密码（至少 12 位）后点击用户行「重置密码」",
            "輸入新密碼（至少 12 碼）後點擊使用者列「重設密碼」",
            "Enter new password (min. 12 chars), then click Reset Password on a user row"
        ),
        UserCreateButton => ("新建本地用户", "新增本機使用者", "New Local User"),
        UserCreateSectionTitle => ("新建用户配置", "新增使用者設定", "Create Local User"),
        UserUsernameLabel => ("用户名 *", "使用者名稱 *", "Username *"),
        UserDisplayNameLabel => ("显示名称", "顯示名稱", "Display Name"),
        UserInitialPasswordLabel => ("初始密码 *", "初始密碼 *", "Initial Password *"),
        UserSystemRoleLabel => ("系统角色", "系統角色", "System Role"),
        UserEmptyTitle => ("暂无系统用户记录", "暫無系統使用者記錄", "No system users yet"),
        UserEmptySubtitle => (
            "桌面单机模式默认免登录运行；创建用户后可用于多角色访问控制与 PAT 签发",
            "桌面單機模式預設免登入執行；建立使用者後可用於多角色存取控制與 PAT 簽發",
            "Desktop mode runs without sign-in by default; create users to enable RBAC and PAT issuance"
        ),
        UserResetPasswordFieldLabel => (
            "密码重置输入区（填写后点击对应本地用户的「重置密码」）",
            "密碼重設輸入區（填寫後點擊對應本機使用者的「重設密碼」）",
            "Password Reset (enter a new password, then click Reset Password on a local user)"
        ),
        UserDisabledBadge => ("已禁用", "已停用", "Disabled"),
        UserDisableButton => ("禁用", "停用", "Disable"),
        UserEnableButton => ("启用", "啟用", "Enable"),
        UserResetPasswordButton => ("重置密码", "重設密碼", "Reset Password"),

        // AccessTokenModal — placeholders, labels, badges & actions
        PatNamePlaceholder => ("例如 ci-deploy", "例如 ci-deploy", "e.g. ci-deploy"),
        PatExpiryDaysPlaceholder => ("留空永不过期", "留空表示永不過期", "Leave blank for no expiration"),
        PatRequireUserFirst => (
            "请先在「用户管理」中创建至少一个用户。",
            "請先在「使用者管理」中建立至少一位使用者。",
            "Please create at least one user in User Management first."
        ),
        PatNameRequired => ("令牌名称不能为空。", "權杖名稱不能為空。", "Token name is required."),
        PatCreatedNotice => (
            "已生成个人访问令牌 (zql_pat_*)，请立即复制保存！",
            "已產生個人存取權杖 (zql_pat_*)，請立即複製儲存！",
            "Personal Access Token (zql_pat_*) created. Copy and store it now!"
        ),
        PatSelectOwnerPlaceholder => ("请选择归属用户", "請選擇所屬使用者", "Select token owner"),
        PatModalTitle => (
            "个人访问令牌 (PAT · zql_pat_*)",
            "個人存取權杖 (PAT · zql_pat_*)",
            "Personal Access Tokens (PAT · zql_pat_*)"
        ),
        PatOwnerLabel => ("归属用户 *", "所屬使用者 *", "Owner *"),
        PatNoUsersOption => ("暂无用户", "暫無使用者", "No users available"),
        PatNameLabel => ("令牌名称 *", "權杖名稱 *", "Token Name *"),
        PatExpiryDaysLabel => (
            "有效天数（留空永不过期）",
            "有效天數（留空表示永不過期）",
            "Expires in Days (blank = never)"
        ),
        PatScopeLabel => ("连接访问范围", "連線存取範圍", "Connection Scope"),
        PatScopeAllOption => ("全部连接", "全部連線", "All"),
        PatScopeSelectedOption => ("指定连接", "指定連線", "Selected"),
        PatScopeAllBadge => ("全部连接", "全部連線", "All Connections"),
        PatAllowedConnectionsLabel => (
            "勾选允许该 PAT 访问的连接",
            "勾選允許此 PAT 存取的連線",
            "Select connections accessible by this PAT"
        ),
        PatCopyButton => ("复制", "複製", "Copy"),
        PatRevokeButton => ("吊销", "撤銷", "Revoke"),
        PatFooterHint => (
            "PAT 仅用于 CLI/CI 数据访问，禁止调用管理员接口",
            "PAT 僅用於 CLI/CI 資料存取，禁止呼叫管理員介面",
            "CLI/CI data access only; admin endpoints blocked"
        ),
        PatCloseButton => ("关闭", "關閉", "Close"),
        PatIssueButton => ("签发 PAT", "簽發 PAT", "Issue PAT"),

        // AccessManagementPanelView — groups, policies, ExecutionGuard & templates
        GroupNamePlaceholder => ("例如 dba-team", "例如 dba-team", "e.g. dba-team"),
        GroupDescPlaceholder => ("职责描述（可选）", "職責說明（選填）", "Role description (optional)"),
        AccessSelectConnectionPlaceholder => ("请选择连接", "請選擇連線", "Select a connection"),
        AccessManagePatButton => (
            "管理个人访问令牌 (PAT)",
            "管理個人存取權杖 (PAT)",
            "Manage Personal Access Tokens (PAT)"
        ),
        GroupNameLabel => ("用户组名称 *", "使用者群組名稱 *", "Group Name *"),
        GroupDescLabel => ("描述（可选）", "說明（選填）", "Description (Optional)"),
        GroupCreateButton => ("新建用户组", "新增群組", "New Group"),
        GroupRemoveButton => ("移除", "移除", "Remove"),
        AccessPolicySectionTitle => (
            "连接级访问策略与权限矩阵",
            "連線級存取原則與權限矩陣",
            "Per-Connection Access Policy & Permission Matrix"
        ),
        AccessTargetConnLabel => ("目标数据库连接", "目標資料庫連線", "Target Connection"),
        AccessGuardLabel => (
            "ExecutionGuard 生效门禁：",
            "ExecutionGuard 生效門禁：",
            "Active ExecutionGuard:"
        ),
        AccessWritableConnBadge => ("可写连接", "可寫連線", "Writable"),
        AccessProdConfirmEnforcedBadge => (
            "PROD 精确连接名确认：强制",
            "PROD 精確連線名稱確認：強制",
            "PROD Exact Name Check: Enforced"
        ),
        AccessNonProdBadge => ("非生产环境", "非正式環境", "Non-Production"),
        AccessUnscopedWriteEnforcedBadge => (
            "无 WHERE 变更拦截：强制",
            "無 WHERE 變更攔截：強制",
            "Unscoped Write Block: Enforced"
        ),
        AccessModeLabel => ("连接访问模式", "連線存取模式", "Connection Access Mode"),
        AccessModeOpen => ("OPEN（开放）", "OPEN（開放）", "OPEN"),
        AccessModeRestricted => ("RESTRICTED（受控授权）", "RESTRICTED（受控授權）", "RESTRICTED"),
        AccessGranteeTypeLabel => ("授权对象类型", "授權對象類型", "Grantee Type"),
        AccessGranteeTargetLabel => ("授权对象", "授權對象", "Grantee"),
        AccessSelectUserPlaceholder => ("选择用户", "選擇使用者", "Select user"),
        AccessSelectGroupPlaceholder => ("选择用户组", "選擇使用者群組", "Select group"),
        AccessSearchGranteePlaceholder => ("搜索用户或用户组…", "搜尋使用者或群組…", "Search user or group…"),
        AccessNoGranteesOption => ("暂无可选对象", "尚無可選對象", "No grantees available"),
        AccessGrantByUser => ("按用户授权", "依使用者授權", "By User"),
        AccessGrantByGroup => ("按用户组授权", "依使用者群組授權", "By Group"),
        AccessQuickTemplateLabel => ("快速应用权限模板：", "快速套用權限範本：", "Quick Templates:"),
        AccessTemplateReadonly => ("只读查询", "唯讀查詢", "Read-Only"),
        AccessTemplateDev => ("开发读写", "開發讀寫", "Dev Read/Write"),
        AccessTemplateFull => ("完整管理", "完整管理", "Full Admin"),
    }
}

pub fn format_webhook_serialize_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("序列化测试负载失败：{err}"),
        Locale::ZhTw => format!("序列化測試酬載失敗：{err}"),
        Locale::En => format!("Failed to serialize test payload: {err}"),
    }
}

pub fn format_webhook_client_init_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("初始化 HTTP 客户端失败：{err}"),
        Locale::ZhTw => format!("初始化 HTTP 用戶端失敗：{err}"),
        Locale::En => format!("Failed to initialize HTTP client: {err}"),
    }
}

pub fn format_webhook_post_failed(err: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Webhook POST 请求失败：{err}"),
        Locale::ZhTw => format!("Webhook POST 請求失敗：{err}"),
        Locale::En => format!("Webhook POST request failed: {err}"),
    }
}

pub fn format_webhook_ping_ok(status: u16, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Webhook 测试 Ping 成功（HTTP {status}）"),
        Locale::ZhTw => format!("Webhook 測試 Ping 成功（HTTP {status}）"),
        Locale::En => format!("Webhook test ping succeeded (HTTP {status})"),
    }
}

pub fn format_webhook_ping_non_success(status: u16, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("Webhook 返回非成功状态码（HTTP {status}）"),
        Locale::ZhTw => format!("Webhook 回傳非成功狀態碼（HTTP {status}）"),
        Locale::En => format!("Webhook returned non-success status (HTTP {status})"),
    }
}

pub fn format_audit_csv_exported(path: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已导出审计 CSV（单次上限 10,000 行）→ {path}"),
        Locale::ZhTw => format!("已匯出稽核 CSV（單次上限 10,000 列）→ {path}"),
        Locale::En => format!("Audit CSV exported (max 10,000 rows per export) -> {path}"),
    }
}

pub fn format_audit_record_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 条记录"),
        Locale::ZhTw => format!("共 {count} 筆記錄"),
        Locale::En => format!("{count} {}", en_plural(count, "entry", "entries")),
    }
}

pub fn format_audit_verify_summary(
    checked: usize,
    unchained: usize,
    message: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("已验 {checked} 条 · 未入链 {unchained} 条 · {message}"),
        Locale::ZhTw => format!("已驗證 {checked} 筆 · 未入鏈 {unchained} 筆 · {message}"),
        Locale::En => format!("Verified {checked} · Unchained {unchained} · {message}"),
    }
}

pub fn format_audit_jump_invalid(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("定位异常 #{id}"),
        Locale::ZhTw => format!("定位異常 #{id}"),
        Locale::En => format!("Locate Anomaly #{id}"),
    }
}

pub fn format_audit_entry_meta(
    target: &str,
    conn_id: &str,
    remote_addr: &str,
    request_id: &str,
    detail: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!(
            "目标：{target} · 连接 ID：{conn_id} · 来源地址：{remote_addr} · RequestID：{request_id} · 详情：{detail}"
        ),
        Locale::ZhTw => format!(
            "目標：{target} · 連線 ID：{conn_id} · 來源位址：{remote_addr} · RequestID：{request_id} · 詳情：{detail}"
        ),
        Locale::En => format!(
            "Target: {target} · Conn ID: {conn_id} · Source: {remote_addr} · Request ID: {request_id} · Detail: {detail}"
        ),
    }
}

pub fn format_audit_target(target: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("目标：{target}"),
        Locale::ZhTw => format!("目標：{target}"),
        Locale::En => format!("Target: {target}"),
    }
}

pub fn format_user_created(username: &str, role: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已创建本地用户「{username}」({role})"),
        Locale::ZhTw => format!("已建立本機使用者「{username}」({role})"),
        Locale::En => format!("Created local user \"{username}\" ({role})"),
    }
}

pub fn format_user_total_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("共 {count} 位本地或 SSO 用户"),
        Locale::ZhTw => format!("共 {count} 位本機或 SSO 使用者"),
        Locale::En => format!("{count} local or SSO {}", en_plural(count, "user", "users")),
    }
}

pub fn format_user_list_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("用户列表 ({count})"),
        Locale::ZhTw => format!("使用者列表 ({count})"),
        Locale::En => format!("Users ({count})"),
    }
}

pub fn format_user_role_menu_label(role: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("角色: {role}"),
        Locale::ZhTw => format!("角色：{role}"),
        Locale::En => format!("Role: {role}"),
    }
}

pub fn format_user_password_reset(uid: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已重置用户 #{uid} 密码"),
        Locale::ZhTw => format!("已重設使用者 #{uid} 密碼"),
        Locale::En => format!("Password reset for user #{uid}"),
    }
}

pub fn format_pat_issued_list_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已签发令牌 ({count})"),
        Locale::ZhTw => format!("已簽發權杖 ({count})"),
        Locale::En => format!("Issued Tokens ({count})"),
    }
}

pub fn format_pat_scope_selected_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("指定 {count} 连接"),
        Locale::ZhTw => format!("指定 {count} 個連線"),
        Locale::En => format!("{count} {}", en_plural(count, "connection", "connections")),
    }
}

pub fn format_access_template_applied(tpl_label: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已应用权限模板「{tpl_label}」"),
        Locale::ZhTw => format!("已套用權限範本「{tpl_label}」"),
        Locale::En => format!("Applied permission template \"{tpl_label}\""),
    }
}

pub fn format_access_toolbar_summary(group_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{group_count} 个用户组 · 按连接配置 7 项细粒度权限矩阵"),
        Locale::ZhTw => format!("{group_count} 個使用者群組 · 依連線設定 7 項細粒度權限矩陣"),
        Locale::En => format!(
            "{group_count} {} · 7-permission access matrix per connection",
            en_plural(group_count, "user group", "user groups")
        ),
    }
}

pub fn format_group_section_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("用户组管理 ({count})"),
        Locale::ZhTw => format!("使用者群組管理 ({count})"),
        Locale::En => format!("User Groups ({count})"),
    }
}

pub fn format_group_member_header(name: &str, count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{name} ({count} 成员)"),
        Locale::ZhTw => format!("{name} ({count} 位成員)"),
        Locale::En => format!("{name} ({count} {})", en_plural(count, "member", "members")),
    }
}

pub fn format_access_mode_badge(mode: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("访问模式：{mode}"),
        Locale::ZhTw => format!("存取模式：{mode}"),
        Locale::En => format!("Access Mode: {mode}"),
    }
}

pub fn format_audit_page_range(offset: usize, count: usize, locale: Locale) -> String {
    if count == 0 {
        return match locale {
            Locale::ZhCn => "第 0 条".into(),
            Locale::ZhTw => "第 0 筆".into(),
            Locale::En => "0 entries".into(),
        };
    }
    let start = offset + 1;
    let end = offset + count;
    match locale {
        Locale::ZhCn => format!("第 {start}–{end} 条"),
        Locale::ZhTw => format!("第 {start}–{end} 筆"),
        Locale::En => format!("Entries {start}–{end}"),
    }
}

pub fn format_audit_csv_exported_capped(path: &str, row_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "审计日志 CSV 已导出至 {path}（共 {row_count} 行；结果已达单次导出上限并截断，建议缩小时间/条件范围分批导出）"
        ),
        Locale::ZhTw => format!(
            "稽核日誌 CSV 已匯出至 {path}（共 {row_count} 列；結果已達單次匯出上限並截斷，建議縮小時間/條件範圍分批匯出）"
        ),
        Locale::En => format!(
            "Audit CSV exported to {path} ({row_count} {}; export hit the single-file row cap and was truncated—narrow filters to export in batches)",
            en_plural(row_count, "row", "rows")
        ),
    }
}

pub fn format_audit_loaded_invalid_entry(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已加载并定位至异常审计记录 #{id}"),
        Locale::ZhTw => format!("已載入並定位至異常稽核記錄 #{id}"),
        Locale::En => format!("Loaded and focused tampered audit entry #{id}"),
    }
}

pub fn format_audit_invalid_entry_missing(id: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("未找到审计记录 #{id}"),
        Locale::ZhTw => format!("找不到稽核記錄 #{id}"),
        Locale::En => format!("Audit entry #{id} not found"),
    }
}

pub fn format_confirm_delete_group_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => {
            format!("确定要删除用户组「{name}」吗？该组关联的连接授权将一并清理并记录审计日志。")
        }
        Locale::ZhTw => format!(
            "確定要刪除使用者群組「{name}」嗎？該群組關聯的連線授權將一併清理並記錄稽核日誌。"
        ),
        Locale::En => format!(
            "Delete user group \"{name}\"? Associated connection grants will be cascaded and audited."
        ),
    }
}

pub fn format_group_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除用户组「{name}」"),
        Locale::ZhTw => format!("已刪除使用者群組「{name}」"),
        Locale::En => format!("Deleted user group \"{name}\""),
    }
}

pub fn format_user_role_updated(username: &str, role: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已将用户 {username} 的角色更新为 {role}（旧会话与 PAT 已失效）"),
        Locale::ZhTw => {
            format!("已將使用者 {username} 的角色更新為 {role}（舊工作階段與 PAT 已失效）")
        }
        Locale::En => {
            format!("Updated {username} role to {role} (existing sessions and PATs invalidated)")
        }
    }
}

pub fn format_user_enabled_updated(username: &str, enabled: bool, locale: Locale) -> String {
    match (enabled, locale) {
        (true, Locale::ZhCn) => format!("已启用用户 {username}"),
        (true, Locale::ZhTw) => format!("已啟用使用者 {username}"),
        (true, Locale::En) => format!("Enabled user {username}"),
        (false, Locale::ZhCn) => format!("已禁用用户 {username}（旧会话与 PAT 已失效）"),
        (false, Locale::ZhTw) => format!("已停用使用者 {username}（舊工作階段與 PAT 已失效）"),
        (false, Locale::En) => {
            format!("Disabled user {username} (existing sessions and PATs invalidated)")
        }
    }
}

pub fn format_access_mode_updated(mode: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已更新连接访问模式为 {mode}"),
        Locale::ZhTw => format!("已更新連線存取模式為 {mode}"),
        Locale::En => format!("Updated connection access mode to {mode}"),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(GovernanceMsg::ALL, GovernanceMsg::get);

    for &loc in Locale::ALL {
        let samples = [
            format_webhook_serialize_failed("invalid json", loc),
            format_webhook_client_init_failed("tls init", loc),
            format_webhook_post_failed("connection refused", loc),
            format_webhook_ping_ok(200, loc),
            format_webhook_ping_non_success(502, loc),
            format_audit_csv_exported("/tmp/zql-audit-log.csv", loc),
            format_audit_record_count(0, loc),
            format_audit_record_count(1, loc),
            format_audit_record_count(42, loc),
            format_audit_verify_summary(10, 0, "ok", loc),
            format_audit_verify_summary(10, 2, "partial", loc),
            format_audit_jump_invalid(99, loc),
            format_audit_entry_meta("table:users", "1", "127.0.0.1", "req-1", "SELECT 1", loc),
            format_audit_target("table:users", loc),
            format_user_created("alice", "OPERATOR", loc),
            format_user_total_count(0, loc),
            format_user_total_count(1, loc),
            format_user_total_count(5, loc),
            format_user_list_title(3, loc),
            format_user_role_menu_label("ADMIN", loc),
            format_user_password_reset(7, loc),
            format_pat_issued_list_title(4, loc),
            format_pat_scope_selected_count(1, loc),
            format_pat_scope_selected_count(3, loc),
            format_access_template_applied("Read-Only", loc),
            format_access_toolbar_summary(1, loc),
            format_access_toolbar_summary(3, loc),
            format_group_section_title(2, loc),
            format_group_member_header("dba-team", 1, loc),
            format_group_member_header("dba-team", 4, loc),
            format_access_mode_badge("RESTRICTED", loc),
            format_audit_page_range(0, 0, loc),
            format_audit_page_range(0, 200, loc),
            format_audit_page_range(200, 45, loc),
            format_audit_csv_exported_capped("/tmp/audit.csv", 10_000, loc),
            format_audit_loaded_invalid_entry(512, loc),
            format_audit_invalid_entry_missing(512, loc),
            format_confirm_delete_group_desc("ops", loc),
            format_group_deleted("ops", loc),
            format_user_role_updated("alice", "VIEWER", loc),
            format_user_enabled_updated("alice", true, loc),
            format_user_enabled_updated("alice", false, loc),
            format_access_mode_updated("RESTRICTED", loc),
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
    fn validate_governance_i18n() {
        assert_all_valid();
    }
}
