//! Bottom status bar and Notification Center trilingual messages and formatters.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum StatusBarMsg {
        // Task kind short badges
        TaskBackup => ("备份", "備份", "Backup"),
        TaskRestore => ("恢复", "還原", "Restore"),
        TaskMigration => ("迁移", "遷移", "Migration"),
        TaskTransfer => ("传输", "傳輸", "Transfer"),
        TaskExport => ("导出", "匯出", "Export"),
        TaskDriver => ("驱动", "驅動", "Driver"),
        TaskScript => ("脚本", "指令碼", "Script"),
        TaskCommandWindow => ("命令台", "命令視窗", "Console"),
        TaskGeneric => ("任务", "任務", "Task"),

        // Environment badge tooltips
        EnvProdTooltip => (
            "当前为生产环境连接 — 点击管理连接",
            "目前為正式環境連線 — 點擊管理連線",
            "Production connection — click to manage connections"
        ),
        EnvStagingTooltip => (
            "预发布环境连接 (STAGING) — 点击管理连接",
            "預發布環境連線 (STAGING) — 點擊管理連線",
            "Staging connection (STAGING) — click to manage connections"
        ),
        EnvTestTooltip => (
            "测试环境连接 (TEST) — 点击管理连接",
            "測試環境連線 (TEST) — 點擊管理連線",
            "Test connection (TEST) — click to manage connections"
        ),
        EnvDevTooltip => (
            "开发环境连接已就绪 (DEV) — 点击管理连接",
            "開發環境連線已就緒 (DEV) — 點擊管理連線",
            "Development connection ready (DEV) — click to manage connections"
        ),

        // Transaction dropdown

        // Running / status / theme / settings tooltips
        TaskRunning => ("运行中", "執行中", "Running"),
        TaskInProgress => ("进行中", "進行中", "Running"),
        SwitchToLightTheme => ("切换为浅色模式", "切換為淺色模式", "Switch to Light Mode"),
        SwitchToDarkTheme => ("切换为深色模式", "切換為深色模式", "Switch to Dark Mode"),
        LogoutTooltip => ("退出登录", "登出", "Sign Out"),
        AuthRoleAdmin => ("管理员", "管理員", "Admin"),
        AuthRoleUser => ("用户", "使用者", "User"),

        // Notification Center popover
        NotifTitle => ("通知中心", "通知中心", "Notifications"),
        NotifTabAll => ("全部", "全部", "All"),
        NotifTabTasks => ("任务", "任務", "Tasks"),
        NotifTabErrors => ("错误", "錯誤", "Errors"),
        NotifTabSystem => ("系统", "系統", "System"),
        NotifTaskDetails => ("详情", "詳細資訊", "Details"),
        NotifTaskCancel => ("取消", "取消", "Cancel"),
        NotifRevealDir => ("打开所在目录", "開啟所在目錄", "Reveal in Folder"),
        NotifCopyPath => ("复制路径", "複製路徑", "Copy Path"),
        NotifCopyItemTooltip => ("复制内容", "複製內容", "Copy message"),
        NotifNoTasks => ("当前无运行中的后台任务", "目前無執行中的背景任務", "No active background tasks"),
        NotifNoErrors => ("暂无错误记录", "暫無錯誤記錄", "No errors recorded"),
        NotifNoSystemTitle => (
            "暂无操作回执与系统消息",
            "暫無操作回執與系統訊息",
            "No system messages or receipts"
        ),
        NotifNoSystemSubtitle => (
            "导出完成、提交结果与服务通知将汇总于此",
            "匯出完成、提交結果與服務通知將彙整於此",
            "Export receipts, commit summaries, and service notices appear here"
        ),
        NotifAllEmptyTitle => ("暂无新通知", "暫無新通知", "No notifications"),
        NotifAllEmptySubtitle => (
            "后台任务进度、错误日志与导出回执均会在此集中展示",
            "背景任務進度、錯誤日誌與匯出回執均會在此集中顯示",
            "Background tasks, error logs, and export receipts are shown here"
        ),
        NotifCopyMcpUrlTooltip => ("复制服务地址", "複製服務位址", "Copy endpoint URL"),
        NotifCopyAllErrorsTooltip => ("复制全部错误", "複製全部錯誤", "Copy all errors"),
        NotifClearListTooltip => ("清空当前列表", "清除目前清單", "Clear current list"),
        NotifCloseTooltip => ("关闭", "關閉", "Close"),
    }
}

pub fn format_cursor_position(
    line: usize,
    column: usize,
    selected_chars: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            if selected_chars > 0 {
                format!("行 {line}, 列 {column} (已选 {selected_chars})")
            } else {
                format!("行 {line}, 列 {column}")
            }
        }
        Locale::ZhTw => {
            if selected_chars > 0 {
                format!("行 {line}, 欄 {column} (已選 {selected_chars})")
            } else {
                format!("行 {line}, 欄 {column}")
            }
        }
        Locale::En => {
            if selected_chars > 0 {
                format!("Ln {line}, Col {column} (Sel {selected_chars})")
            } else {
                format!("Ln {line}, Col {column}")
            }
        }
    }
}

pub fn format_active_tx_badge(
    statement_count: usize,
    schema_name: Option<&str>,
    locale: Locale,
) -> String {
    match (locale, schema_name) {
        (Locale::ZhCn, Some(sc)) => format!("事务中 · {statement_count} 条 ({sc})"),
        (Locale::ZhCn, None) => format!("事务中 · {statement_count} 条"),
        (Locale::ZhTw, Some(sc)) => format!("交易中 · {statement_count} 筆 ({sc})"),
        (Locale::ZhTw, None) => format!("交易中 · {statement_count} 筆"),
        (Locale::En, Some(sc)) => format!("Tx · {statement_count} ({sc})"),
        (Locale::En, None) => format!("Tx · {statement_count}"),
    }
}

pub fn format_status_schema_tooltip(schema: &str, is_sql_tab: bool, locale: Locale) -> String {
    match (locale, is_sql_tab) {
        (Locale::ZhCn, true) => {
            format!("当前执行 Schema：{schema}（可在 SQL 编辑器顶部面包屑中切换）")
        }
        (Locale::ZhCn, false) => format!("当前 Schema：{schema}"),
        (Locale::ZhTw, true) => {
            format!("目前執行 Schema：{schema}（可在 SQL 編輯器頂部麵包屑中切換）")
        }
        (Locale::ZhTw, false) => format!("目前 Schema：{schema}"),
        (Locale::En, true) => {
            format!("Execution schema: {schema} (switch via the SQL editor breadcrumb)")
        }
        (Locale::En, false) => format!("Current schema: {schema}"),
    }
}

pub fn format_bell_tooltip(error_count: usize, unread_count: usize, locale: Locale) -> String {
    if error_count > 0 {
        match locale {
            Locale::ZhCn => format!("通知中心（{error_count} 条错误）"),
            Locale::ZhTw => format!("通知中心（{error_count} 筆錯誤）"),
            Locale::En => format!(
                "Notifications ({error_count} {})",
                en_plural(error_count, "error", "errors")
            ),
        }
    } else if unread_count > 0 {
        match locale {
            Locale::ZhCn => format!("通知中心（{unread_count} 条未读）"),
            Locale::ZhTw => format!("通知中心（{unread_count} 筆未讀）"),
            Locale::En => format!("Notifications ({unread_count} unread)"),
        }
    } else {
        match locale {
            Locale::ZhCn => "通知中心（任务、错误与系统服务）",
            Locale::ZhTw => "通知中心（任務、錯誤與系統服務）",
            Locale::En => "Notifications (tasks, errors & services)",
        }
        .to_string()
    }
}

pub fn format_notif_tab_label(base: &str, count: usize) -> String {
    if count > 0 {
        format!("{base} ({count})")
    } else {
        base.to_string()
    }
}

pub fn format_notif_error_badge(error_count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{error_count} 错误"),
        Locale::ZhTw => format!("{error_count} 錯誤"),
        Locale::En => format!(
            "{error_count} {}",
            en_plural(error_count, "error", "errors")
        ),
    }
}

pub fn format_update_available_tooltip(tag: &str, ready_to_install: bool, locale: Locale) -> String {
    match (locale, ready_to_install) {
        (Locale::ZhCn, true) => format!("新版本 {tag} 已下载就绪 — 点击前往「关于」安装升级"),
        (Locale::ZhCn, false) => format!("发现新版本 {tag} — 点击前往「关于」查看并升级"),
        (Locale::ZhTw, true) => format!("新版本 {tag} 已下載就緒 — 點擊前往「關於」安裝升級"),
        (Locale::ZhTw, false) => format!("發現新版本 {tag} — 點擊前往「關於」檢視並升級"),
        (Locale::En, true) => format!("ZQL {tag} is ready to install — click to open About"),
        (Locale::En, false) => format!("Update available: {tag} — click to open About"),
    }
}

pub fn format_auth_user_tooltip(user: &str, role: Option<&str>, locale: Locale) -> String {
    let role_label = role.map(|r| {
        if r.eq_ignore_ascii_case("ADMIN") {
            StatusBarMsg::AuthRoleAdmin.get(locale)
        } else {
            StatusBarMsg::AuthRoleUser.get(locale)
        }
    });
    match (locale, role_label) {
        (Locale::ZhCn, Some(r)) => format!("当前账号：{user}（{r}）"),
        (Locale::ZhCn, None) => format!("当前账号：{user}"),
        (Locale::ZhTw, Some(r)) => format!("目前帳號：{user}（{r}）"),
        (Locale::ZhTw, None) => format!("目前帳號：{user}"),
        (Locale::En, Some(r)) => format!("Signed in as {user} ({r})"),
        (Locale::En, None) => format!("Signed in as {user}"),
    }
}
