//! Trilingual i18n dictionary and typed formatters for `ops_panels.rs`
//! (`SessionsPanelView` and `ServerInfoPanelView`).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum OpsMsg {
        // SessionsPanelView
        SessionsToolbarHint => (
            "按当前连接实时采集活动会话、长耗时语句与锁等待拓扑",
            "依目前連線即時擷取活動工作階段、長耗時陳述式與鎖等待拓撲",
            "Live active sessions, long-running queries, and lock-wait topology for the active connection"
        ),
        SessionsRefreshBtn => ("刷新会话", "重新整理工作階段", "Refresh Sessions"),
        SessionsActiveOnlyToggle => ("只看执行中", "僅看執行中", "Active Only"),
        SessionsAutoRefreshToggle => ("自动刷新 (5s)", "自動重新整理 (5s)", "Auto-refresh (5s)"),
        SessionsFilteredEmpty => (
            "当前无执行中会话（可关闭「只看执行中」查看全部空闲连接）",
            "目前無執行中工作階段（可關閉「僅看執行中」檢視全部閒置連線）",
            "No running sessions right now (disable \"Active Only\" to see idle connections)"
        ),
        SessionsLoading => (
            "正在采集活动会话与锁等待图...",
            "正在擷取活動工作階段與鎖等待圖...",
            "Collecting active sessions and lock-wait graph..."
        ),
        SessionsUnsupported => (
            "当前方言不支持会话监控",
            "目前方言不支援工作階段監控",
            "Session monitoring is not supported for this dialect"
        ),
        SessionsNoBlockingChains => (
            "当前未检测到锁阻塞链。",
            "目前未偵測到鎖阻塞鏈。",
            "No lock blocking chains detected."
        ),
        SessionsLongRunning => ("长耗时", "長耗時", "Long-running"),
        SessionsKillBtn => ("终止会话", "終止工作階段", "Kill Session"),
        SessionsEmpty => ("当前无活动会话", "目前無活動工作階段", "No active sessions"),
        SessionsSelectConnEmpty => (
            "请选择连接查看会话",
            "請選擇連線檢視工作階段",
            "Select a connection to inspect sessions"
        ),

        // ServerInfoPanelView
        ServerInfoToolbarHint => (
            "实时探测当前活动连接的实例版本、驱动运行时与方言能力矩阵",
            "即時探測目前活動連線的執行個體版本、驅動執行階段與方言能力矩陣",
            "Inspect live instance version, driver runtime, and dialect capability matrix"
        ),
        ServerInfoRefreshBtn => ("刷新", "重新整理", "Refresh"),
        ServerInfoLoading => (
            "正在探测服务器版本与能力矩阵...",
            "正在探測伺服器版本與能力矩陣...",
            "Probing server version and capability matrix..."
        ),
        ServerInfoOverviewTitle => ("实例与驱动概览", "執行個體與驅動概覽", "Instance & Driver Overview"),
        ServerInfoDialectLabel => ("数据库方言", "資料庫方言", "Database Dialect"),
        ServerInfoProductName => ("产品名称", "產品名稱", "Product Name"),
        ServerInfoVersion => ("服务器版本", "伺服器版本", "Server Version"),
        ServerInfoDriverRuntime => ("驱动运行时", "驅動執行階段", "Driver Runtime"),
        ServerInfoCoreCaps => ("核心工作区能力", "核心工作區能力", "Core Workbench Capabilities"),
        ServerInfoCapBrowse => ("表数据浏览", "資料表資料瀏覽", "Table Browse"),
        ServerInfoCapEdit => ("行内数据编辑", "列內資料編輯", "Inline Edit"),
        ServerInfoCapDesign => ("可视化表设计", "視覺化資料表設計", "Visual Designer"),
        ServerInfoCapExplain => ("EXPLAIN 执行计划", "EXPLAIN 執行計畫", "EXPLAIN Plan"),
        ServerInfoNoProgrammable => (
            "当前数据库方言未声明可编程对象能力。",
            "目前資料庫方言未宣告可程式化物件能力。",
            "No programmable object capabilities declared for this dialect."
        ),
        ServerInfoSelectConnEmpty => (
            "请选择连接查看服务器信息",
            "請選擇連線檢視伺服器資訊",
            "Select a connection to inspect server info"
        ),

        // Schema object operation badges
        OpList => ("列表", "清單", "List"),
        OpDetail => ("详情", "詳情", "Detail"),
        OpSource => ("源码", "原始碼", "Source"),
        OpCreate => ("新建", "新增", "Create"),
        OpAlter => ("修改", "修改", "Alter"),
        OpInvoke => ("调用", "呼叫", "Invoke"),
        OpDrop => ("删除", "刪除", "Drop"),
    }
}

pub fn format_kill_session_title(session_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("终止数据库会话 #{session_id}"),
        Locale::ZhTw => format!("終止資料庫工作階段 #{session_id}"),
        Locale::En => format!("Terminate Database Session #{session_id}"),
    }
}

pub fn format_kill_session_desc(session_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("确认强制终止会话 {session_id}？未提交事务将被回滚。"),
        Locale::ZhTw => format!("確認強制終止工作階段 {session_id}？未提交交易將會回滾。"),
        Locale::En => format!(
            "Force-terminate session {session_id}? Any uncommitted transaction will be rolled back."
        ),
    }
}

pub fn format_kill_session_action(session_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("终止会话 #{session_id}"),
        Locale::ZhTw => format!("終止工作階段 #{session_id}"),
        Locale::En => format!("Kill session #{session_id}"),
    }
}

pub fn format_session_killed(session_id: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("已终止会话 {session_id}"),
        Locale::ZhTw => format!("已終止工作階段 {session_id}"),
        Locale::En => format!("Terminated session {session_id}"),
    }
}

pub fn format_blocking_downstream(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("阻塞下游 {count} 个会话"),
        Locale::ZhTw => format!("阻塞下游 {count} 個工作階段"),
        Locale::En => format!(
            "Blocking {count} {}",
            en_plural(count, "session", "sessions")
        ),
    }
}

pub fn format_blocking_node_meta(
    user: &str,
    wait_seconds: i64,
    wait_object: &str,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => format!("用户: {user} · 等待: {wait_seconds}s · 对象: {wait_object}"),
        Locale::ZhTw => format!("使用者: {user} · 等待: {wait_seconds}s · 物件: {wait_object}"),
        Locale::En => format!("User: {user} · Wait: {wait_seconds}s · Object: {wait_object}"),
    }
}

pub fn format_active_sessions_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("活动会话 {count}"),
        Locale::ZhTw => format!("活動工作階段 {count}"),
        Locale::En => format!("{count} Active"),
    }
}

pub fn format_blocking_roots_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("阻塞根 {count}"),
        Locale::ZhTw => format!("阻塞根 {count}"),
        Locale::En => format!(
            "{count} {}",
            en_plural(count, "Blocking Root", "Blocking Roots")
        ),
    }
}

pub fn format_blocked_sessions_pill(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("被阻塞 {count}"),
        Locale::ZhTw => format!("被阻塞 {count}"),
        Locale::En => format!("{count} Blocked"),
    }
}

pub fn format_deadlock_cycle_alert(ids_csv: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("检测到相互等待死锁环（涉及会话：{ids_csv}）"),
        Locale::ZhTw => format!("偵測到相互等待死鎖環（涉及工作階段：{ids_csv}）"),
        Locale::En => format!("Mutual deadlock cycle detected (sessions: {ids_csv})"),
    }
}

pub fn format_blocking_chain_header(roots: usize, blocked: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("锁阻塞链（根节点 {roots} · 被阻塞会话 {blocked}）"),
        Locale::ZhTw => format!("鎖阻塞鏈（根節點 {roots} · 被阻塞工作階段 {blocked}）"),
        Locale::En => format!(
            "Lock Blocking Chains ({roots} {} · {blocked} blocked)",
            en_plural(roots, "root", "roots")
        ),
    }
}

pub fn format_active_sessions_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("活动会话列表 ({count})"),
        Locale::ZhTw => format!("活動工作階段清單 ({count})"),
        Locale::En => format!("Active Sessions ({count})"),
    }
}

pub fn format_capability_pill(label: &str, supported: bool, locale: Locale) -> String {
    match (locale, supported) {
        (Locale::ZhCn, true) => format!("{label} · 支持"),
        (Locale::ZhCn, false) => format!("{label} · 不支持"),
        (Locale::ZhTw, true) => format!("{label} · 支援"),
        (Locale::ZhTw, false) => format!("{label} · 不支援"),
        (Locale::En, true) => format!("{label} · Supported"),
        (Locale::En, false) => format!("{label} · Unsupported"),
    }
}

pub fn format_programmable_matrix_header(count: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("可编程对象能力矩阵 ({count})"),
        Locale::ZhTw => format!("可程式化物件能力矩陣 ({count})"),
        Locale::En => format!("Programmable Object Capabilities ({count})"),
    }
}

#[cfg(test)]
pub fn assert_all_valid() {
    use zql_core::i18n::{assert_messages_valid, contains_cjk};

    assert_messages_valid(OpsMsg::ALL, OpsMsg::get);
    for &loc in Locale::ALL {
        let samples = vec![
            format_kill_session_title("42", loc),
            format_kill_session_desc("42", loc),
            format_kill_session_action("42", loc),
            format_session_killed("42", loc),
            format_blocking_downstream(1, loc),
            format_blocking_downstream(4, loc),
            format_blocking_node_meta("postgres", 15, "orders", loc),
            format_active_sessions_pill(8, loc),
            format_blocking_roots_pill(1, loc),
            format_blocking_roots_pill(2, loc),
            format_blocked_sessions_pill(3, loc),
            format_deadlock_cycle_alert("11, 22", loc),
            format_blocking_chain_header(1, 3, loc),
            format_blocking_chain_header(2, 5, loc),
            format_active_sessions_header(12, loc),
            format_capability_pill("Table Browse", true, loc),
            format_capability_pill("Table Browse", false, loc),
            format_programmable_matrix_header(6, loc),
        ];
        for s in samples {
            assert!(
                !s.trim().is_empty(),
                "empty ops formatter output for {loc:?}"
            );
            if loc == Locale::En {
                assert!(
                    !contains_cjk(&s),
                    "English ops formatter output contains CJK: {s:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_ops_i18n() {
        assert_all_valid();
    }
}
