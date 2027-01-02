//! Trilingual i18n dictionary and typed formatters for `governance_panels.rs`
//! (`AuditLogPanelView`) and `rbac_panels.rs` (`PersonalTokensPanelView`, `UsersAccessPanelView`).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum GovernanceMsg {
        // AuditLogPanelView — filter input placeholders
        AuditFilterActorPlaceholder => ("操作人", "操作者", "Actor"),
        AuditFilterActionPlaceholder => ("动作码", "動作碼", "Action"),
        AuditFilterConnIdPlaceholder => ("连接 ID", "連線 ID", "Conn ID"),
        AuditFilterKeywordPlaceholder => ("关键字检索...", "關鍵字搜尋...", "Search keywords..."),
        AuditFilterFromDatePlaceholder => ("起始 YYYY-MM-DD", "起始 YYYY-MM-DD", "From YYYY-MM-DD"),
        AuditFilterToDatePlaceholder => ("截止 YYYY-MM-DD", "截止 YYYY-MM-DD", "To YYYY-MM-DD"),

        // AuditLogPanelView — toolbar, server alert status & notifications
        AuditExportNotifTitle => ("导出审计日志", "匯出稽核日誌", "Export Audit Log"),
        AuditVerifyChainButton => ("SHA-256 哈希链校验", "SHA-256 雜湊鏈驗證", "Verify SHA-256 Chain"),
        AuditChainProtectedBadge => (
            "11 字段 SHA-256 链式防篡改保护中",
            "11 欄位 SHA-256 鏈式防竄改保護中",
            "11-field SHA-256 chain active"
        ),
        AuditWebhookToggleButton => ("告警通道状态", "警示通道狀態", "Alert Status"),
        AuditExportCsvButton => ("导出 CSV", "匯出 CSV", "Export CSV"),
        AuditExportCsvTooltip => (
            "按当前筛选条件导出 CSV（单次上限 10,000 行）",
            "依目前篩選條件匯出 CSV（單次上限 10,000 列）",
            "Export filtered audit logs to CSV (up to 10,000 rows)"
        ),
        AuditSearchButton => ("查询日志", "查詢日誌", "Search"),
        AuditAlertSendTestButton => ("发送测试告警", "傳送測試警示", "Send Test Alert"),
        AuditAlertRefreshButton => ("刷新状态", "重新整理狀態", "Refresh"),
        AuditAlertServerManagedNotice => (
            "为防止 SSRF，审计告警由服务端统一通过环境变量 ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET 下发；此处可查看当前告警配置并触发服务端测试告警事件。",
            "為防止 SSRF，稽核警示由伺服器端統一透過環境變數 ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET 派送；此處可檢視目前警示設定並觸發伺服器端測試警示事件。",
            "To prevent SSRF, audit alerts are managed server-side via ZQL_AUDIT_WEBHOOK_URL / ZQL_AUDIT_WEBHOOK_SECRET. Inspect the active status and trigger a server-side test alert below."
        ),
        AuditAlertTestSent => (
            "已向服务端提交审计告警测试事件（AUDIT_ALERT_TEST）",
            "已向伺服器端提交稽核警示測試事件（AUDIT_ALERT_TEST）",
            "Server-side audit test alert event (AUDIT_ALERT_TEST) dispatched"
        ),
        AuditAlertEnabledBadge => ("告警已启用", "警示已啟用", "Alerts Enabled"),
        AuditAlertDisabledBadge => ("告警未启用", "警示未啟用", "Alerts Disabled"),
        AuditAlertWebhookConfigured => ("Webhook 已配置", "Webhook 已設定", "Webhook Configured"),
        AuditAlertWebhookMissing => ("未配置 Webhook", "未設定 Webhook", "No Webhook Configured"),
        AuditAlertSignedBadge => ("HMAC 签名已开启", "HMAC 簽章已開啟", "HMAC Signed"),
        AuditAlertUnsignedBadge => ("未签名", "未簽章", "Unsigned"),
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

        // Personal Access Tokens (PAT) panel
        PatCreateGroupTitle => ("创建个人访问令牌 (PAT)", "建立個人存取權杖 (PAT)", "Create Personal Access Token (PAT)"),
        PatCreateGroupSubtitle => (
            "令牌可用于 zql CLI 与外部脚本调用；PAT 严禁访问管理员与令牌管理接口。",
            "權杖可用於 zql CLI 與外部腳本呼叫；PAT 嚴禁存取管理員與權杖管理介面。",
            "Tokens authenticate zql CLI and scripts; PATs are strictly blocked from admin and token-management APIs."
        ),
        PatNameLabel => ("令牌名称", "權杖名稱", "Token Name"),
        PatNamePlaceholder => ("例如 ci-readonly-runner", "例如 ci-readonly-runner", "e.g. ci-readonly-runner"),
        PatScopeLabel => ("连接访问范围", "連線存取範圍", "Connection Scope"),
        PatScopeAll => ("全部可见连接", "全部可見連線", "All accessible connections"),
        PatScopeSelected => ("仅指定连接", "僅指定連線", "Selected connections only"),
        PatExpiresLabel => ("有效期（天，留空永不过期）", "有效期（天，留空永不過期）", "Expires in days (empty = never)"),
        PatExpiresPlaceholder => ("30", "30", "30"),
        PatSelectConnsLabel => ("授权连接列表", "授權連線清單", "Allowed Connections"),
        PatCreateButton => ("生成令牌", "產生權杖", "Create Token"),
        PatRefreshButton => ("刷新", "重新整理", "Refresh"),
        PatRevealedTitle => (
            "请立即复制并妥善保存此令牌（关闭后将无法再次查看明文）",
            "請立即複製並妥善保存此權杖（關閉後將無法再次檢視明文）",
            "Copy and store this token now — the plaintext secret will not be shown again"
        ),
        PatCopyTokenButton => ("复制令牌", "複製權杖", "Copy Token"),
        PatDismissButton => ("已保存，关闭", "已保存，關閉", "Dismiss"),
        PatMyTokensTab => ("我的令牌", "我的權杖", "My Tokens"),
        PatAllTokensTab => ("全部用户令牌（管理员）", "全部使用者權杖（管理員）", "All User Tokens (Admin)"),
        PatEmptyTitle => ("暂无个人访问令牌", "暫無個人存取權杖", "No personal access tokens"),
        PatEmptySubtitle => (
            "在上方创建一个 PAT 即可供 zql CLI 或自动化任务安全认证",
            "在上方建立一個 PAT 即可供 zql CLI 或自動化任務安全認證",
            "Create a token above to authenticate zql CLI or automated workflows"
        ),
        PatStatusActive => ("有效", "有效", "Active"),
        PatStatusRevoked => ("已吊销/失效", "已撤銷/失效", "Revoked / Inactive"),
        PatRevokeButton => ("吊销", "撤銷", "Revoke"),
        PatConfirmRevokeTitle => ("确认吊销访问令牌", "確認撤銷存取權杖", "Revoke Access Token"),
        PatConfirmRevokeBtn => ("确认吊销", "確認撤銷", "Revoke Token"),
        PatErrNameRequired => ("请输入令牌名称。", "請輸入權杖名稱。", "Token name is required."),
        PatErrExpiresPositive => (
            "有效期天数必须为正整数。",
            "有效期天數必須為正整數。",
            "Expiration days must be a positive integer."
        ),
        PatErrSelectAtLeastOneConn => (
            "选择「仅指定连接」时，请至少勾选一个连接。",
            "選擇「僅指定連線」時，請至少勾選一個連線。",
            "Select at least one connection when using Selected scope."
        ),
        PatRevokedOk => ("访问令牌已吊销。", "存取權杖已撤銷。", "Access token revoked."),
        PatTitle => ("个人访问令牌 (PAT)", "個人存取權杖 (PAT)", "Personal Tokens"),
        PatSubtitle => (
            "创建与吊销 CLI / API 个人访问令牌（密钥仅在创建时展示一次）",
            "建立與撤銷 CLI / API 個人存取權杖（金鑰僅於建立時顯示一次）",
            "Create and revoke Personal Access Tokens for CLI and API access (shown once at creation)"
        ),
        RbacTitle => ("用户与访问控制", "使用者與存取控制", "Users & Access"),
        RbacSubtitle => (
            "管理本地用户、用户组与按连接的 RBAC 细粒度权限策略",
            "管理本機使用者、使用者群組與依連線的 RBAC 細粒度權限策略",
            "Manage local users, groups, and per-connection RBAC access policies"
        ),

        // Users, Groups & Connection Access RBAC panel
        RbacTabUsers => ("用户管理", "使用者管理", "Users"),
        RbacTabGroups => ("用户组", "使用者群組", "Groups"),
        RbacTabAccess => ("连接权限策略", "連線權限策略", "Connection Access"),
        RbacUserFormTitleCreate => ("新建本地用户", "新建本機使用者", "Create Local User"),
        RbacUserFormTitleEdit => ("编辑本地用户", "編輯本機使用者", "Edit Local User"),
        RbacUsernameLabel => ("用户名", "使用者名稱", "Username"),
        RbacUsernamePlaceholder => ("例如 alice", "例如 alice", "e.g. alice"),
        RbacDisplayNameLabel => ("显示名称", "顯示名稱", "Display Name"),
        RbacDisplayNamePlaceholder => ("例如 Alice Chen", "例如 Alice Chen", "e.g. Alice Chen"),
        RbacRoleLabel => ("系统角色", "系統角色", "System Role"),
        RbacRoleAdmin => ("管理员 (ADMIN)", "管理員 (ADMIN)", "Administrator (ADMIN)"),
        RbacRoleOperator => ("操作员 (OPERATOR)", "操作員 (OPERATOR)", "Operator (OPERATOR)"),
        RbacRoleViewer => ("只读访客 (VIEWER)", "唯讀訪客 (VIEWER)", "Viewer (VIEWER)"),
        RbacPasswordLabel => ("登录密码", "登入密碼", "Password"),
        RbacPasswordPlaceholderCreate => ("输入初始登录密码", "輸入初始登入密碼", "Initial password"),
        RbacPasswordPlaceholderEdit => ("留空保持原密码不变", "留空保持原密碼不變", "Leave blank to keep unchanged"),
        RbacUserEnabledLabel => ("启用账号", "啟用帳號", "Account Enabled"),
        RbacSaveUserBtn => ("保存用户", "儲存使用者", "Save User"),
        RbacCancelEditBtn => ("取消编辑", "取消編輯", "Cancel"),
        RbacEditBtn => ("编辑", "編輯", "Edit"),
        RbacDeleteBtn => ("删除", "刪除", "Delete"),
        RbacEnabledBadge => ("已启用", "已啟用", "Enabled"),
        RbacDisabledBadge => ("已禁用", "已停用", "Disabled"),
        RbacUsersEmptyTitle => ("暂无本地用户", "暫無本機使用者", "No local users"),
        RbacUsersEmptySubtitle => (
            "在上方创建本地账号并分配角色与连接权限",
            "在上方建立本機帳號並分配角色與連線權限",
            "Create local accounts above and assign roles and connection access"
        ),
        RbacErrUsernameRequired => ("用户名不能为空。", "使用者名稱不可為空。", "Username is required."),
        RbacErrPasswordRequired => (
            "新建用户必须设置初始登录密码。",
            "新建使用者必須設定初始登入密碼。",
            "An initial password is required for new users."
        ),
        RbacConfirmDeleteUserTitle => ("确认删除用户", "確認刪除使用者", "Delete User"),
        RbacGroupFormTitleCreate => ("新建用户组", "新建使用者群組", "Create User Group"),
        RbacGroupFormTitleEdit => ("编辑用户组", "編輯使用者群組", "Edit User Group"),
        RbacGroupNameLabel => ("用户组名称", "使用者群組名稱", "Group Name"),
        RbacGroupNamePlaceholder => ("例如 dba-team", "例如 dba-team", "e.g. dba-team"),
        RbacGroupDescLabel => ("说明（可选）", "說明（選填）", "Description (Optional)"),
        RbacGroupDescPlaceholder => ("职责与授权说明", "職責與授權說明", "Team purpose and access scope"),
        RbacGroupMembersLabel => ("组成员", "群組成員", "Group Members"),
        RbacSaveGroupBtn => ("保存用户组", "儲存使用者群組", "Save Group"),
        RbacGroupsEmptyTitle => ("暂无用户组", "暫無使用者群組", "No user groups"),
        RbacGroupsEmptySubtitle => (
            "创建用户组以便按团队批量授予数据库连接权限",
            "建立使用者群組以便依團隊批次授予資料庫連線權限",
            "Create groups to grant database connection permissions by team"
        ),
        RbacErrGroupNameRequired => ("用户组名称不能为空。", "使用者群組名稱不可為空。", "Group name is required."),
        RbacConfirmDeleteGroupTitle => ("确认删除用户组", "確認刪除使用者群組", "Delete Group"),
        RbacConfirmDeleteBtn => ("确认删除", "確認刪除", "Delete"),
        RbacPolicyConnectionLabel => ("目标数据库连接", "目標資料庫連線", "Target Connection"),
        RbacPolicyModeLabel => ("访问模式", "存取模式", "Access Mode"),
        RbacPolicyModeOpen => ("开放访问 (OPEN)", "開放存取 (OPEN)", "Open Access (OPEN)"),
        RbacPolicyModeRestricted => ("受限访问 (RESTRICTED)", "受限存取 (RESTRICTED)", "Restricted (RESTRICTED)"),
        RbacPolicyGranteeTypeLabel => ("授权对象类型", "授權對象類型", "Grantee Type"),
        RbacPolicyGranteeUser => ("用户 (USER)", "使用者 (USER)", "User (USER)"),
        RbacPolicyGranteeGroup => ("用户组 (GROUP)", "使用者群組 (GROUP)", "Group (GROUP)"),
        RbacPolicyGranteeTargetLabel => ("选择授权对象", "選擇授權對象", "Select Grantee"),
        RbacPolicyTemplateLabel => ("权限模板", "權限範本", "Permission Template"),
        RbacPolicyAddGrantBtn => ("添加授权", "新增授權", "Add Grant"),
        RbacPolicyRemoveGrantBtn => ("移除", "移除", "Remove"),
        RbacPolicySaveBtn => ("保存连接权限策略", "儲存連線權限策略", "Save Access Policy"),
        RbacPolicySavedOk => ("连接权限策略已保存。", "連線權限策略已儲存。", "Connection access policy saved."),
        RbacPolicyNoGrants => (
            "当前连接尚未配置显式授权条目（OPEN 模式下按角色访问，RESTRICTED 模式下仅所有者与显式授权对象可访问）。",
            "目前連線尚未設定明確授權項目（OPEN 模式下依角色存取，RESTRICTED 模式下僅擁有者與明確授權對象可存取）。",
            "No explicit grants configured (OPEN allows role-based access; RESTRICTED limits access to owner and explicit grants)."
        ),
        RbacPolicyNoConns => ("请先在「连接管理」中创建至少一个数据库连接。", "請先在「連線管理」中建立至少一個資料庫連線。", "Create at least one database connection first."),
        RbacPolicyErrSelectGrantee => ("请先选择授权对象与权限模板。", "請先選擇授權對象與權限範本。", "Select a grantee and permission template first."),
    }
}

pub fn format_alert_status_detail(cooldown_secs: u64, actions: &[String], locale: Locale) -> String {
    let actions_str = if actions.is_empty() {
        "-".to_string()
    } else {
        actions.join(", ")
    };
    match locale {
        Locale::ZhCn => format!("冷却间隔：{cooldown_secs}s · 监听动作：{actions_str}"),
        Locale::ZhTw => format!("冷卻間隔：{cooldown_secs}s · 監聽動作：{actions_str}"),
        Locale::En => format!("Cooldown: {cooldown_secs}s · Trigger actions: {actions_str}"),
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

pub fn format_pat_created(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已创建个人访问令牌「{name}」"),
        Locale::ZhTw => format!("已建立個人存取權杖「{name}」"),
        Locale::En => format!("Created personal access token \"{name}\""),
    }
}

pub fn format_pat_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("访问令牌列表（{count}）"),
        Locale::ZhTw => format!("存取權杖清單（{count}）"),
        Locale::En => format!("Access Tokens ({count})"),
    }
}

pub fn format_pat_scope_summary(scope: &str, conn_count: usize, locale: Locale) -> String {
    if scope.eq_ignore_ascii_case("ALL") {
        GovernanceMsg::PatScopeAll.get(locale).to_string()
    } else {
        match locale {
            Locale::ZhCn => format!("指定 {conn_count} 个连接"),
            Locale::ZhTw => format!("指定 {conn_count} 個連線"),
            Locale::En => format!(
                "{conn_count} selected {}",
                en_plural(conn_count, "connection", "connections")
            ),
        }
    }
}

pub fn format_pat_confirm_revoke_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确定要吊销令牌「{name}」吗？使用该令牌的 CLI 与脚本将立即失效。"),
        Locale::ZhTw => format!("確定要撤銷權杖「{name}」嗎？使用該權杖的 CLI 與腳本將立即失效。"),
        Locale::En => format!(
            "Revoke token \"{name}\"? Any CLI or script using it will immediately lose access."
        ),
    }
}

pub fn format_rbac_user_saved(username: &str, is_edit: bool, locale: Locale) -> String {
    match (locale, is_edit) {
        (Locale::ZhCn, true) => format!("已更新用户「{username}」"),
        (Locale::ZhCn, false) => format!("已创建用户「{username}」"),
        (Locale::ZhTw, true) => format!("已更新使用者「{username}」"),
        (Locale::ZhTw, false) => format!("已建立使用者「{username}」"),
        (Locale::En, true) => format!("Updated user \"{username}\""),
        (Locale::En, false) => format!("Created user \"{username}\""),
    }
}

pub fn format_rbac_user_deleted(username: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除用户「{username}」"),
        Locale::ZhTw => format!("已刪除使用者「{username}」"),
        Locale::En => format!("Deleted user \"{username}\""),
    }
}

pub fn format_rbac_confirm_delete_user_desc(username: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("将永久删除本地用户「{username}」及其会话与 PAT，请输入用户名确认。"),
        Locale::ZhTw => format!("將永久刪除本機使用者「{username}」及其工作階段與 PAT，請輸入使用者名稱確認。"),
        Locale::En => format!(
            "Permanently delete local user \"{username}\", active sessions, and PATs. Type the username to confirm."
        ),
    }
}

pub fn format_rbac_users_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("本地用户列表（{count}）"),
        Locale::ZhTw => format!("本機使用者清單（{count}）"),
        Locale::En => format!("Local Users ({count})"),
    }
}

pub fn format_rbac_group_saved(name: &str, is_edit: bool, locale: Locale) -> String {
    match (locale, is_edit) {
        (Locale::ZhCn, true) => format!("已更新用户组「{name}」"),
        (Locale::ZhCn, false) => format!("已创建用户组「{name}」"),
        (Locale::ZhTw, true) => format!("已更新使用者群組「{name}」"),
        (Locale::ZhTw, false) => format!("已建立使用者群組「{name}」"),
        (Locale::En, true) => format!("Updated group \"{name}\""),
        (Locale::En, false) => format!("Created group \"{name}\""),
    }
}

pub fn format_rbac_group_deleted(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已删除用户组「{name}」"),
        Locale::ZhTw => format!("已刪除使用者群組「{name}」"),
        Locale::En => format!("Deleted group \"{name}\""),
    }
}

pub fn format_rbac_confirm_delete_group_desc(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确定要删除用户组「{name}」吗？关联的连接授权将被移除。"),
        Locale::ZhTw => format!("確定要刪除使用者群組「{name}」嗎？關聯的連線授權將被移除。"),
        Locale::En => format!(
            "Delete group \"{name}\"? Associated connection grants will also be removed."
        ),
    }
}

pub fn format_rbac_groups_list_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("用户组列表（{count}）"),
        Locale::ZhTw => format!("使用者群組清單（{count}）"),
        Locale::En => format!("User Groups ({count})"),
    }
}

pub fn format_rbac_member_count(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 名成员"),
        Locale::ZhTw => format!("{count} 名成員"),
        Locale::En => format!("{count} {}", en_plural(count, "member", "members")),
    }
}

pub fn format_rbac_grants_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("显式授权条目（{count}）"),
        Locale::ZhTw => format!("明確授權項目（{count}）"),
        Locale::En => format!("Explicit Grants ({count})"),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(GovernanceMsg::ALL, GovernanceMsg::get);

    for &loc in Locale::ALL {
        let samples = [
            format_alert_status_detail(60, &["SQL_GUARD_BLOCKED".into()], loc),
            format_alert_status_detail(30, &[], loc),
            format_audit_csv_exported("/tmp/zql-audit-log.csv", loc),
            format_audit_record_count(0, loc),
            format_audit_record_count(1, loc),
            format_audit_record_count(42, loc),
            format_audit_verify_summary(10, 0, "ok", loc),
            format_audit_verify_summary(10, 2, "partial", loc),
            format_audit_jump_invalid(99, loc),
            format_audit_entry_meta("table:users", "1", "127.0.0.1", "req-1", "SELECT 1", loc),
            format_audit_target("table:users", loc),
            format_audit_page_range(0, 0, loc),
            format_audit_page_range(0, 200, loc),
            format_audit_page_range(200, 45, loc),
            format_audit_csv_exported_capped("/tmp/audit.csv", 10_000, loc),
            format_audit_loaded_invalid_entry(512, loc),
            format_audit_invalid_entry_missing(512, loc),
            format_pat_created("ci-token", loc),
            format_pat_list_header(2, loc),
            format_pat_scope_summary("ALL", 0, loc),
            format_pat_scope_summary("SELECTED", 1, loc),
            format_pat_scope_summary("SELECTED", 3, loc),
            format_pat_confirm_revoke_desc("ci-token", loc),
            format_rbac_user_saved("alice", false, loc),
            format_rbac_user_saved("alice", true, loc),
            format_rbac_user_deleted("alice", loc),
            format_rbac_confirm_delete_user_desc("alice", loc),
            format_rbac_users_list_header(3, loc),
            format_rbac_group_saved("dba", false, loc),
            format_rbac_group_saved("dba", true, loc),
            format_rbac_group_deleted("dba", loc),
            format_rbac_confirm_delete_group_desc("dba", loc),
            format_rbac_groups_list_header(2, loc),
            format_rbac_member_count(1, loc),
            format_rbac_member_count(4, loc),
            format_rbac_grants_header(2, loc),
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
