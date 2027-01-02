//! Trilingual internationalization dictionary and typed formatters for `zql-ui-workbench`.
//!
//! Covers shared workbench chrome, tab titles, close/quit/logout confirmation guards,
//! welcome screen, and Web authentication login gate.

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum WorkbenchMsg {
        // ── Workbench chrome, tabs, confirmations & welcome view ──
        TabCommandWindow => ("命令窗口", "命令視窗", "Command Console"),
        VisualScriptTabTitle => ("视觉验收", "視覺驗收", "Visual Check"),
        StatusSqlDraftSaved => (
            "已保存当前 SQL 标签页草稿",
            "已儲存目前 SQL 分頁草稿",
            "Saved current SQL tab draft"
        ),
        CloseTabsSubmittingBusy => (
            "正在提交数据或切换事务状态，请在完成后关闭标签页",
            "正在提交資料或切換交易狀態，請在完成後關閉分頁",
            "Committing data or switching transaction state; please close tabs once finished"
        ),
        CloseTabsConfirmAction => ("放弃并关闭", "捨棄並關閉", "Discard & Close"),
        QuitConfirmTitle => ("确认退出 ZQL？", "確認結束 ZQL？", "Quit ZQL?"),
        QuitConfirmAction => ("确认退出", "確認結束", "Quit"),
        LogoutConfirmTitle => ("确认退出登录？", "確認登出目前帳號？", "Sign Out of ZQL?"),
        LogoutConfirmAction => ("放弃并退出登录", "捨棄並登出", "Discard & Sign Out"),

        ErrSourceBootConnections => ("启动加载连接", "啟動載入連線", "Load Connections on Startup"),
        ErrSourceMetadataLoad => ("元数据加载", "中繼資料載入", "Metadata Load"),
        ErrSourceGenerateDdl => ("生成 DDL", "產生 DDL", "Generate DDL"),

        WelcomeNoConnTitle => (
            "尚未配置数据库连接",
            "尚未設定資料庫連線",
            "No Database Connections"
        ),
        WelcomeNoConnSubtitle => (
            "新建或导入连接后，自动打开 SQL 工作台",
            "新增或匯入連線後，自動開啟 SQL 工作台",
            "Create or import a connection to open the SQL workbench"
        ),
        WelcomeNewConn => ("新建数据库连接", "新增資料庫連線", "New Database Connection"),
        WelcomeCmdPalette => ("命令面板", "命令面板", "Command Palette"),
        WelcomeToggleSidebar => ("显示或隐藏侧栏", "顯示或隱藏側邊欄", "Toggle Sidebar"),
        WelcomeQuickConns => ("常用连接", "常用連線", "Your Connections"),
        WelcomeSubtitle => ("数据库工作台", "資料庫工作台", "Database Workbench"),
        WelcomeNewSql => ("新建 SQL 查询", "新增 SQL 查詢", "New SQL Query"),
        WelcomeJumpToObject => ("跳转到对象", "跳至物件", "Go to Object"),
        WelcomeConnMgmt => ("连接管理", "連線管理", "Manage Connections"),

        // ── Web Authentication Login Gate ──
        LoginSubtitle => (
            "登录以访问数据库工作台",
            "登入以存取資料庫工作台",
            "Sign in to access your database workbench"
        ),
        LoginUsernameLabel => ("用户名", "使用者名稱", "Username"),
        LoginUsernamePlaceholder => ("输入用户名", "輸入使用者名稱", "Enter username"),
        LoginPasswordLabel => ("密码", "密碼", "Password"),
        LoginPasswordPlaceholder => ("输入密码", "輸入密碼", "Enter password"),
        LoginSubmitButton => ("登录", "登入", "Sign In"),
        LoginSubmittingButton => ("正在登录…", "正在登入…", "Signing in…"),
        LoginCheckingSession => ("正在校验会话…", "正在驗證工作階段…", "Verifying session…"),
        LoginEmptyCredentials => (
            "请输入用户名和密码",
            "請輸入使用者名稱與密碼",
            "Please enter both username and password"
        ),
        LoginInvalidCredentials => (
            "用户名或密码错误，请重试",
            "使用者名稱或密碼錯誤，請重試",
            "Invalid username or password. Please try again."
        ),
        LoginRateLimited => (
            "登录尝试过于频繁，请稍后重试",
            "登入嘗試過於頻繁，請稍後重試",
            "Too many sign-in attempts. Please wait and try again."
        ),
        LoginSessionExpired => (
            "登录会话已过期，请重新登录",
            "登入工作階段已過期，請重新登入",
            "Your session has expired. Please sign in again."
        ),
        LoginSwitchToLight => ("切换为浅色模式", "切換為淺色模式", "Switch to Light Mode"),
        LoginSwitchToDark => ("切换为深色模式", "切換為深色模式", "Switch to Dark Mode"),
        LoginLanguageTooltip => ("切换界面语言", "切換介面語言", "Switch display language"),
    }
}

/// Static endonym labels for the 3 concrete UI languages on the login gate selector.
pub fn login_language_endonym(locale: Locale) -> &'static str {
    match locale {
        Locale::ZhCn => "简体中文",
        Locale::ZhTw => "繁體中文",
        Locale::En => "English",
    }
}

pub fn format_close_guard_dirty(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个标签页包含未保存的修改，关闭将放弃这些修改"),
        Locale::ZhTw => format!("{count} 個分頁包含未儲存的修改，關閉將捨棄這些修改"),
        Locale::En => format!(
            "{count} {} unsaved changes; closing will discard them",
            en_plural(count, "tab has", "tabs have")
        ),
    }
}

pub fn format_close_guard_running(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个 SQL 查询正在执行，关闭将请求取消"),
        Locale::ZhTw => format!("{count} 個 SQL 查詢正在執行，關閉將請求取消"),
        Locale::En => format!(
            "{count} SQL {} running; closing will request cancellation",
            en_plural(count, "query is", "queries are")
        ),
    }
}

pub fn format_close_guard_transactions(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个未结束的手动 SQL 事务，关闭将回滚"),
        Locale::ZhTw => format!("{count} 個未結束的手動 SQL 交易，關閉將回滾"),
        Locale::En => format!(
            "{count} open manual SQL {}; closing will roll back",
            en_plural(count, "transaction", "transactions")
        ),
    }
}

pub fn format_close_guard_submitting(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{count} 个标签页正在提交数据或切换事务状态"),
        Locale::ZhTw => format!("{count} 個分頁正在提交資料或切換交易狀態"),
        Locale::En => format!(
            "{count} {} committing data or switching transaction state",
            en_plural(count, "tab is", "tabs are")
        ),
    }
}

pub fn format_quit_guard_active_ops(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("仍有 {count} 个后台任务正在运行"),
        Locale::ZhTw => format!("仍有 {count} 個背景任務正在執行"),
        Locale::En => format!(
            "{count} background {} still running",
            en_plural(count, "task is", "tasks are")
        ),
    }
}

pub fn format_quit_confirm_description(reasons: &[String], locale: Locale) -> String {
    let bullets = reasons.join("\n• ");
    match locale {
        Locale::ZhCn => format!(
            "检测到以下未完成操作：\n• {bullets}\n\n退出将中断正在运行的任务并回滚未提交事务。"
        ),
        Locale::ZhTw => format!(
            "偵測到以下未完成操作：\n• {bullets}\n\n結束將中斷正在執行的任務並回滾未提交交易。"
        ),
        Locale::En => format!(
            "The following unfinished operations were detected:\n• {bullets}\n\nQuitting will cancel running tasks and roll back uncommitted transactions."
        ),
    }
}

pub fn format_logout_confirm_description(reasons: &[String], locale: Locale) -> String {
    let bullets = reasons.join("\n• ");
    match locale {
        Locale::ZhCn => format!(
            "检测到以下未完成操作：\n• {bullets}\n\n退出登录将放弃未保存修改、取消运行中的查询并清空当前工作区会话。"
        ),
        Locale::ZhTw => format!(
            "偵測到以下未完成操作：\n• {bullets}\n\n登出將捨棄未儲存修改、取消執行中的查詢並清除目前工作區工作階段。"
        ),
        Locale::En => format!(
            "The following unfinished operations were detected:\n• {bullets}\n\nSigning out will discard unsaved edits, cancel running queries, and clear the active workspace session."
        ),
    }
}

pub fn format_close_tabs_title(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("关闭 {count} 个标签页？"),
        Locale::ZhTw => format!("關閉 {count} 個分頁？"),
        Locale::En => format!("Close {count} {}?", en_plural(count, "tab", "tabs")),
    }
}

pub fn format_close_tabs_description(reasons: &[String], locale: Locale) -> String {
    let bullets = reasons.join("\n• ");
    match locale {
        Locale::ZhCn => format!("• {bullets}\n\n若要先提交修改，请取消并返回标签页提交。"),
        Locale::ZhTw => format!("• {bullets}\n\n若要先提交修改，請取消並返回分頁提交。"),
        Locale::En => {
            format!("• {bullets}\n\nTo commit changes first, cancel and return to the tab.")
        }
    }
}

pub fn format_duplicate_tab_title(title: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{title} (副本)"),
        Locale::ZhTw => format!("{title} (複本)"),
        Locale::En => format!("{title} (Copy)"),
    }
}

pub fn format_copied_to_clipboard(text: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已复制「{text}」到剪贴板"),
        Locale::ZhTw => format!("已複製「{text}」至剪貼簿"),
        Locale::En => format!("Copied \"{text}\" to clipboard"),
    }
}

pub fn format_cmd_window_routine_title(name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("命令窗口: {name}"),
        Locale::ZhTw => format!("命令視窗: {name}"),
        Locale::En => format!("Console: {name}"),
    }
}

pub fn strip_cmd_window_routine_prefix(title: &str) -> Option<&str> {
    title
        .strip_prefix("命令窗口: ")
        .or_else(|| title.strip_prefix("命令視窗: "))
        .or_else(|| title.strip_prefix("Console: "))
}

pub fn format_object_detail_parens_title(table: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{table}（结构）"),
        Locale::ZhTw => format!("{table}（結構）"),
        Locale::En => format!("{table} (Structure)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    #[test]
    fn workbench_dictionary_passes_trilingual_validation() {
        assert_messages_valid(WorkbenchMsg::ALL, WorkbenchMsg::get);
    }

    #[test]
    fn all_workbench_formatters_produce_clean_trilingual_output() {
        for &loc in Locale::ALL {
            let sample_reasons = vec![
                format_close_guard_dirty(1, loc),
                format_close_guard_running(2, loc),
            ];
            let samples = vec![
                format_close_guard_dirty(1, loc),
                format_close_guard_dirty(3, loc),
                format_close_guard_running(1, loc),
                format_close_guard_running(2, loc),
                format_close_guard_transactions(1, loc),
                format_close_guard_transactions(4, loc),
                format_close_guard_submitting(1, loc),
                format_close_guard_submitting(2, loc),
                format_quit_guard_active_ops(1, loc),
                format_quit_guard_active_ops(5, loc),
                format_quit_confirm_description(&sample_reasons, loc),
                format_logout_confirm_description(&sample_reasons, loc),
                format_close_tabs_title(1, loc),
                format_close_tabs_title(3, loc),
                format_close_tabs_description(&sample_reasons, loc),
                format_duplicate_tab_title("Query 1", loc),
                format_copied_to_clipboard("orders", loc),
                format_cmd_window_routine_title("sp_sync", loc),
                format_object_detail_parens_title("orders", loc),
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

        // Verify English singular/plural grammar
        assert!(format_close_guard_dirty(1, Locale::En).contains("1 tab has"));
        assert!(format_close_guard_dirty(2, Locale::En).contains("2 tabs have"));
        assert!(format_close_guard_running(1, Locale::En).contains("1 SQL query is"));
        assert!(format_close_guard_running(3, Locale::En).contains("3 SQL queries are"));
        assert!(
            format_close_guard_transactions(1, Locale::En)
                .contains("1 open manual SQL transaction;")
        );
        assert!(
            format_close_guard_transactions(2, Locale::En)
                .contains("2 open manual SQL transactions;")
        );
        assert!(format_close_guard_submitting(1, Locale::En).contains("1 tab is"));
        assert!(format_close_guard_submitting(2, Locale::En).contains("2 tabs are"));
        assert!(format_quit_guard_active_ops(1, Locale::En).contains("1 background task is"));
        assert!(format_quit_guard_active_ops(2, Locale::En).contains("2 background tasks are"));
        assert_eq!(format_close_tabs_title(1, Locale::En), "Close 1 tab?");
        assert_eq!(format_close_tabs_title(3, Locale::En), "Close 3 tabs?");

        for &loc in Locale::ALL {
            let formatted = format_cmd_window_routine_title("sp_demo", loc);
            assert_eq!(strip_cmd_window_routine_prefix(&formatted), Some("sp_demo"));
        }
    }
}
