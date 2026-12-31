//! Trilingual i18n dictionary and typed formatters for `governance_panels.rs`
//! (`AuditLogPanelView`).

use zql_core::i18n::{Locale, en_plural};

zql_core::define_messages! {
    pub enum GovernanceMsg {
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
            format_audit_page_range(0, 0, loc),
            format_audit_page_range(0, 200, loc),
            format_audit_page_range(200, 45, loc),
            format_audit_csv_exported_capped("/tmp/audit.csv", 10_000, loc),
            format_audit_loaded_invalid_entry(512, loc),
            format_audit_invalid_entry_missing(512, loc),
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
