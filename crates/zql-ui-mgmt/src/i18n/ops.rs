//! Trilingual i18n dictionary and typed formatters for `ops_panels.rs` and `pool_panel.rs`
//! (`SessionsPanelView`, `ServerInfoPanelView`, and `PoolOverviewPanelView`).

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

        // PoolOverviewPanelView
        PoolLoading => (
            "正在获取连接池实时状态...",
            "正在取得連線池即時狀態...",
            "Loading connection pool metrics..."
        ),
        PoolRefreshBtn => ("刷新", "重新整理", "Refresh"),
        PoolFilterAll => ("全部连接池", "全部連線池", "All Pools"),
        PoolFilterActiveOnly => ("仅活跃", "僅活躍", "Active Only"),
        PoolFilterTooltip => (
            "按连接池活跃状态筛选",
            "依連線池活躍狀態篩選",
            "Filter connection pools by activity"
        ),
        PoolAutoRefreshToggle => ("自动刷新 (5s)", "自動重新整理 (5s)", "Auto-refresh (5s)"),
        PoolReapIdleBtn => ("清理过期空闲", "清理過期閒置", "Reap Idle"),
        PoolReapIdleTooltip => (
            "回收已超过空闲超时的会话、隧道与外置驱动进程，不影响正在执行的查询",
            "回收已超過閒置逾時的工作階段、通道與外置驅動程序，不影響正在執行的查詢",
            "Reclaim expired idle sessions, tunnels, and driver agents without interrupting running queries"
        ),
        PoolOverviewTitle => ("连接池实时概览", "連線池即時概覽", "Connection Pool Overview"),
        PoolOverviewFootnote => (
            "连接池在首次浏览对象或执行查询时按需建立；超时空闲会话会自动回收，单池上限调整即时生效且不中断运行中的查询。",
            "連線池於首次瀏覽物件或執行查詢時依需求建立；逾時閒置工作階段會自動回收，單池上限調整即時生效且不中斷執行中的查詢。",
            "Pools are created on demand on first browse or query; expired idle sessions are reclaimed automatically, and pool size changes apply live without disrupting active queries."
        ),
        PoolMetricActivePools => ("活跃连接池", "活躍連線池", "Active Pools"),
        PoolMetricCheckedOut => ("已借出", "已借出", "Checked Out"),
        PoolMetricIdle => ("空闲复用", "閒置複用", "Idle"),
        PoolMetricTotal => ("总连接数", "總連線數", "Total Connections"),
        PoolMetricWaitingNone => ("0 等待", "0 等待", "0 waiting"),
        PoolGlobalMaxSizeLabel => ("全局单池上限", "全域單池上限", "Max Pool Size"),
        PoolGlobalMaxSizeTooltip => (
            "平滑调整所有连接池的单池最大连接数（1–100），不影响正在执行的查询",
            "平滑調整所有連線池的單池最大連線數（1–100），不影響正在執行的查詢",
            "Smoothly resize max connections per pool (1–100) without interrupting in-flight queries"
        ),
        PoolHealthWaiting => ("排队等待", "排隊等待", "Waiting"),
        PoolHealthFull => ("已达上限", "已達上限", "At Capacity"),
        PoolHealthActive => ("运行中", "執行中", "Active"),
        PoolHealthIdle => ("空闲复用", "閒置複用", "Idle"),
        PoolHealthStandby => ("待命", "待命", "Standby"),
        PoolEmptyTitle => ("当前无活跃连接池", "目前無活躍連線池", "No active connection pools"),
        PoolEmptySubtitle => (
            "打开数据库连接并浏览对象或执行 SQL 后，连接池将按需创建并在此实时展示。",
            "開啟資料庫連線並瀏覽物件或執行 SQL 後，連線池將依需求建立並在此即時顯示。",
            "Open a connection and browse objects or execute SQL; pools are created on demand and appear here."
        ),
        PoolFilteredEmptyTitle => (
            "当前无正在执行查询的活跃连接池",
            "目前無正在執行查詢的活躍連線池",
            "No actively executing connection pools"
        ),
        PoolFilteredEmptySubtitle => (
            "可切换为「全部连接池」查看处于空闲复用或待命状态的连接池。",
            "可切換為「全部連線池」檢視處於閒置複用或待命狀態的連線池。",
            "Switch filter to \"All Pools\" to view idle or standby connection pools."
        ),
        PoolShowAllBtn => ("显示全部连接池", "顯示全部連線池", "Show All Pools"),
        PoolRowMenuTooltip => ("连接池操作", "連線池操作", "Pool Actions"),
        PoolMenuOpenConnections => ("打开连接管理", "開啟連線管理", "Open Connections"),
        PoolMenuEvictPool => ("回收连接池", "回收連線池", "Evict Pool"),
        PoolEvictConfirmBtn => ("确认回收", "確認回收", "Evict Pool"),
        PoolLastUsedJustNow => ("刚刚", "剛剛", "Just now"),
        PoolSshActiveBadge => ("SSH 隧道", "SSH 通道", "SSH Tunnel"),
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

pub fn format_pool_list_header(
    visible: usize,
    total: usize,
    filtered: bool,
    locale: Locale,
) -> String {
    if filtered && visible != total {
        match locale {
            Locale::ZhCn => format!("连接池明细 ({visible} / {total})"),
            Locale::ZhTw => format!("連線池明細 ({visible} / {total})"),
            Locale::En => format!("Connection Pools ({visible} / {total})"),
        }
    } else {
        match locale {
            Locale::ZhCn => format!("连接池明细 ({total})"),
            Locale::ZhTw => format!("連線池明細 ({total})"),
            Locale::En => format!("Connection Pools ({total})"),
        }
    }
}

pub fn format_pool_max_size_option(size: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{size} 连接"),
        Locale::ZhTw => format!("{size} 連線"),
        Locale::En => format!("{size} {}", en_plural(size, "conn", "conns")),
    }
}

pub fn format_pool_waiting_count(waiting: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{waiting} 等待"),
        Locale::ZhTw => format!("{waiting} 等待"),
        Locale::En => format!("{waiting} waiting"),
    }
}

pub fn format_pool_dock_waiting(waiting: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("连接池等待 {waiting}"),
        Locale::ZhTw => format!("連線池等待 {waiting}"),
        Locale::En => format!("{waiting} waiting"),
    }
}

pub fn format_pool_row_metrics(
    active: usize,
    idle: usize,
    total: usize,
    max_pool_size: usize,
    waiting: usize,
    locale: Locale,
) -> String {
    match locale {
        Locale::ZhCn => {
            if waiting > 0 {
                format!("已借出 {active} · 空闲 {idle} · 合计 {total} / {max_pool_size} · 等待 {waiting}")
            } else {
                format!("已借出 {active} · 空闲 {idle} · 合计 {total} / {max_pool_size}")
            }
        }
        Locale::ZhTw => {
            if waiting > 0 {
                format!("已借出 {active} · 閒置 {idle} · 合計 {total} / {max_pool_size} · 等待 {waiting}")
            } else {
                format!("已借出 {active} · 閒置 {idle} · 合計 {total} / {max_pool_size}")
            }
        }
        Locale::En => {
            if waiting > 0 {
                format!(
                    "Active {active} · Idle {idle} · Total {total} / {max_pool_size} · Waiting {waiting}"
                )
            } else {
                format!("Active {active} · Idle {idle} · Total {total} / {max_pool_size}")
            }
        }
    }
}

pub fn format_pool_seconds_ago(secs: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{secs} 秒前"),
        Locale::ZhTw => format!("{secs} 秒前"),
        Locale::En => format!("{secs}s ago"),
    }
}

pub fn format_pool_minutes_ago(mins: i64, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("{mins} 分钟前"),
        Locale::ZhTw => format!("{mins} 分鐘前"),
        Locale::En => format!("{mins}m ago"),
    }
}

pub fn format_pool_last_used_label(when: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("最近活跃：{when}"),
        Locale::ZhTw => format!("最近活躍：{when}"),
        Locale::En => format!("Last used: {when}"),
    }
}

pub fn format_pool_evict_title(conn_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("回收连接池「{conn_name}」"),
        Locale::ZhTw => format!("回收連線池「{conn_name}」"),
        Locale::En => format!("Evict Connection Pool \"{conn_name}\""),
    }
}

pub fn format_pool_evict_desc(conn_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!(
            "确认关闭并回收「{conn_name}」的空闲连接池及关联空闲隧道？正在执行的查询不受中断，下次操作将按需自动重连；存在未提交手动事务时后端将自动拦截。"
        ),
        Locale::ZhTw => format!(
            "確認關閉並回收「{conn_name}」的閒置連線池及關聯閒置通道？正在執行的查詢不受中斷，下次操作將依需求自動重連；存在未提交手動交易時後端將自動攔截。"
        ),
        Locale::En => format!(
            "Evict the pooled connections and idle SSH tunnel for \"{conn_name}\"? In-flight queries finish safely and future operations reconnect on demand. Blocked automatically if a manual transaction is open."
        ),
    }
}

pub fn format_pool_evict_action(conn_name: &str, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("回收连接池「{conn_name}」"),
        Locale::ZhTw => format!("回收連線池「{conn_name}」"),
        Locale::En => format!("Evict pool \"{conn_name}\""),
    }
}

pub fn format_pool_evicted_ok(conn_name: &str, evicted: bool, locale: Locale) -> String {
    match (locale, evicted) {
        (Locale::ZhCn, true) => format!("已安全回收连接池「{conn_name}」并记录审计日志。"),
        (Locale::ZhCn, false) => format!("连接池「{conn_name}」当前已关闭或无需回收。"),
        (Locale::ZhTw, true) => format!("已安全回收連線池「{conn_name}」並記錄稽核日誌。"),
        (Locale::ZhTw, false) => format!("連線池「{conn_name}」目前已關閉或無須回收。"),
        (Locale::En, true) => {
            format!("Safely evicted connection pool \"{conn_name}\" and recorded audit entry.")
        }
        (Locale::En, false) => {
            format!("Connection pool \"{conn_name}\" was already closed.")
        }
    }
}

pub fn format_pool_size_updated(size: usize, locale: Locale) -> String {
    match locale {
        Locale::ZhCn => format!("全局单池连接上限已调整为 {size}，所有活跃连接池已平滑生效。"),
        Locale::ZhTw => format!("全域單池連線上限已調整為 {size}，所有活躍連線池已平滑生效。"),
        Locale::En => {
            format!("Global max pool size updated to {size} and applied smoothly to active pools.")
        }
    }
}

pub fn format_pool_reaped_summary(
    sessions: usize,
    pools: usize,
    agents: usize,
    locale: Locale,
) -> String {
    if sessions == 0 && pools == 0 && agents == 0 {
        return match locale {
            Locale::ZhCn => "未发现已超过空闲超时的会话或连接池。".into(),
            Locale::ZhTw => "未發現已超過閒置逾時的工作階段或連線池。".into(),
            Locale::En => "No expired idle sessions, pools, or external agents found.".into(),
        };
    }
    match locale {
        Locale::ZhCn => format!(
            "已清理过期空闲资源：{sessions} 个会话、{pools} 个连接池、{agents} 个外置驱动进程。"
        ),
        Locale::ZhTw => format!(
            "已清理過期閒置資源：{sessions} 個工作階段、{pools} 個連線池、{agents} 個外置驅動程序。"
        ),
        Locale::En => format!(
            "Reclaimed {sessions} idle {}, {pools} {}, and {agents} {}.",
            en_plural(sessions, "session", "sessions"),
            en_plural(pools, "pool", "pools"),
            en_plural(agents, "agent", "agents")
        ),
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
            format_pool_list_header(2, 5, true, loc),
            format_pool_list_header(5, 5, false, loc),
            format_pool_max_size_option(1, loc),
            format_pool_max_size_option(10, loc),
            format_pool_waiting_count(2, loc),
            format_pool_dock_waiting(2, loc),
            format_pool_row_metrics(1, 2, 3, 10, 0, loc),
            format_pool_row_metrics(10, 0, 10, 10, 3, loc),
            format_pool_seconds_ago(12, loc),
            format_pool_minutes_ago(4, loc),
            format_pool_last_used_label("12s ago", loc),
            format_pool_evict_title("prod-pg", loc),
            format_pool_evict_desc("prod-pg", loc),
            format_pool_evict_action("prod-pg", loc),
            format_pool_evicted_ok("prod-pg", true, loc),
            format_pool_evicted_ok("prod-pg", false, loc),
            format_pool_size_updated(20, loc),
            format_pool_reaped_summary(0, 0, 0, loc),
            format_pool_reaped_summary(1, 1, 1, loc),
            format_pool_reaped_summary(3, 2, 1, loc),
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
