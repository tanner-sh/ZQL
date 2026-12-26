//! Standalone trilingual (`zh-CN` / `zh-TW` / `en`) localization for `zql-native-agent`.
//!
//! Zero extra external dependencies. Uses `tokio::task_local!` for concurrent request isolation
//! and falls back to `ZQL_LANG` environment variable -> `Locale::En`.

use std::future::Future;

tokio::task_local! {
    static REQUEST_LOCALE: Locale;
}

/// Supported user-facing locales for ZQL native driver agents.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum Locale {
    ZhCn,
    ZhTw,
    #[default]
    En,
}

impl Locale {
    pub const ALL: [Self; 3] = [Self::ZhCn, Self::ZhTw, Self::En];

    /// Canonical BCP-47 code (`"zh-CN"`, `"zh-TW"`, `"en"`).
    pub const fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::En => "en",
        }
    }

    /// Select a static string for this locale.
    pub const fn text(self, zh_cn: &'static str, zh_tw: &'static str, en: &'static str) -> &'static str {
        match self {
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            Self::En => en,
        }
    }

    /// Parse a BCP-47 / POSIX locale tag into a supported `Locale`.
    ///
    /// - Strips `.UTF-8` encoding suffixes and `@variant` modifiers.
    /// - Case-insensitive; treats `_` and `-` identically; tolerates JVM `#Hans`/`#Hant` prefixes.
    /// - Maps `zh-TW` / `zh-HK` / `zh-MO` / `zh-Hant` -> `ZhTw`.
    /// - Maps `zh` / `zh-CN` / `zh-SG` / `zh-Hans` -> `ZhCn`.
    /// - Maps `en` / `en-*` -> `En`.
    /// - Returns `None` for blank, `C`/`POSIX`, or non-Chinese/English tags.
    pub fn from_bcp47_tag(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let no_encoding = trimmed.split('.').next().unwrap_or(trimmed);
        let no_modifier = no_encoding.split('@').next().unwrap_or(no_encoding).trim();
        if no_modifier.is_empty() {
            return None;
        }

        let normalized = no_modifier.replace('_', "-").to_ascii_lowercase();
        let mut parts = normalized
            .split('-')
            .map(|p| p.trim_start_matches('#'))
            .filter(|p| !p.is_empty());

        let lang = parts.next()?;
        match lang {
            "en" => Some(Self::En),
            "zh" => {
                for subtag in parts {
                    match subtag {
                        "hant" | "tw" | "hk" | "mo" => return Some(Self::ZhTw),
                        "hans" | "cn" | "sg" => return Some(Self::ZhCn),
                        _ => {}
                    }
                }
                Some(Self::ZhCn)
            }
            _ => None,
        }
    }

    /// Resolve a non-empty locale tag, falling back to `Locale::En` for unsupported languages.
    pub fn resolve_tag(raw: &str) -> Self {
        Self::from_bcp47_tag(raw).unwrap_or(Self::En)
    }

    /// Parse an optional request-level `locale` value.
    ///
    /// Returns `None` when omitted or blank so callers can fall through to session/env defaults.
    /// Accepts `"system"` (resolving from OS env -> `En`), or any BCP-47 tag (unknown -> `En`).
    pub fn parse_optional(raw: Option<&str>) -> Option<Self> {
        let trimmed = raw?.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.eq_ignore_ascii_case("system") {
            return Some(Self::from_system_env());
        }
        Some(Self::resolve_tag(trimmed))
    }

    /// Resolve startup default locale from `ZQL_LANG`, falling back to `Locale::En`.
    pub fn from_env() -> Self {
        Self::from_env_with(|key| std::env::var(key).ok())
    }

    /// Resolve system locale from POSIX env (`LC_ALL` -> `LC_MESSAGES` -> `LANG`), fallback `En`.
    pub fn from_system_env() -> Self {
        Self::from_system_env_with(|key| std::env::var(key).ok())
    }

    /// Pure testable version of `from_env()`.
    pub fn from_env_with<F>(get_env: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some(raw) = get_env("ZQL_LANG") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                if trimmed.eq_ignore_ascii_case("system") {
                    return Self::from_system_env_with(get_env);
                }
                return Self::resolve_tag(trimmed);
            }
        }
        Self::En
    }

    /// Pure testable version of `from_system_env()`.
    pub fn from_system_env_with<F>(get_env: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(val) = get_env(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    if let Some(loc) = Self::from_bcp47_tag(trimmed) {
                        return loc;
                    }
                    // Explicit non-C/POSIX unsupported OS locale falls back to English.
                    if !trimmed.eq_ignore_ascii_case("c")
                        && !trimmed.eq_ignore_ascii_case("posix")
                        && !trimmed.to_ascii_lowercase().starts_with("c.")
                    {
                        return Self::En;
                    }
                }
            }
        }
        Self::En
    }
}

/// Return the task-local locale for the active async request, or fallback to `Locale::from_env()`.
pub fn current_locale() -> Locale {
    REQUEST_LOCALE
        .try_with(|loc| *loc)
        .unwrap_or_else(|_| Locale::from_env())
}

/// Execute an async future with `locale` bound as the task-local locale.
pub async fn with_locale<F: Future>(locale: Locale, fut: F) -> F::Output {
    REQUEST_LOCALE.scope(locale, fut).await
}

// =============================================================================
// Localized message builders (covering all 74 user-facing error/diagnostic sites)
// =============================================================================

pub fn method_not_found(locale: Locale, method: &str) -> String {
    match locale {
        Locale::ZhCn => format!("未知的驱动代理方法：{method}"),
        Locale::ZhTw => format!("未知的驅動程式代理方法：{method}"),
        Locale::En => format!("Unknown driver agent method: {method}"),
    }
}

pub fn rpc_parse_error(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("无法解析 JSON-RPC 2.0 请求：{err}"),
        Locale::ZhTw => format!("無法解析 JSON-RPC 2.0 請求：{err}"),
        Locale::En => format!("Failed to parse JSON-RPC 2.0 request: {err}"),
    }
}

pub fn missing_session_id(locale: Locale) -> &'static str {
    locale.text(
        "缺少 sessionId 参数",
        "缺少 sessionId 參數",
        "Missing sessionId parameter",
    )
}

pub fn session_not_found(locale: Locale, session_id: &str) -> String {
    match locale {
        Locale::ZhCn => format!("外部驱动会话不存在或已关闭：{session_id}"),
        Locale::ZhTw => format!("外部驅動程式工作階段不存在或已關閉：{session_id}"),
        Locale::En => format!("External driver session does not exist or has been closed: {session_id}"),
    }
}

pub fn invalid_open_params(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("session.open 参数无效：{err}"),
        Locale::ZhTw => format!("session.open 參數無效：{err}"),
        Locale::En => format!("Invalid session.open parameters: {err}"),
    }
}

pub fn empty_jdbc_url(locale: Locale) -> &'static str {
    locale.text(
        "jdbcUrl 不能为空",
        "jdbcUrl 不可為空",
        "jdbcUrl must not be empty",
    )
}

pub fn invalid_bind_params(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("params 参数格式无效：{err}"),
        Locale::ZhTw => format!("params 參數格式無效：{err}"),
        Locale::En => format!("Invalid params format: {err}"),
    }
}

pub fn invalid_invoke_routine_params(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("invokeRoutine 参数无效：{err}"),
        Locale::ZhTw => format!("invokeRoutine 參數無效：{err}"),
        Locale::En => format!("Invalid invokeRoutine parameters: {err}"),
    }
}

pub fn empty_routine_name(locale: Locale) -> &'static str {
    locale.text(
        "例程名称 name 不能为空",
        "常式名稱 name 不可為空",
        "Routine name must not be empty",
    )
}

pub fn invalid_routine_name(locale: Locale, detail: &str) -> String {
    match locale {
        Locale::ZhCn => format!("例程名称包含非法字符或格式无效：{detail}"),
        Locale::ZhTw => format!("常式名稱包含無效字元或格式不正確：{detail}"),
        Locale::En => format!("Routine name contains invalid characters or syntax: {detail}"),
    }
}

pub fn sql_cancelled(locale: Locale) -> &'static str {
    locale.text(
        "SQL 执行已被取消",
        "SQL 執行已取消",
        "SQL execution was cancelled",
    )
}

pub fn sql_timeout(locale: Locale, timeout_secs: u64) -> String {
    match locale {
        Locale::ZhCn => format!("SQL 执行超时（超过 {timeout_secs} 秒）"),
        Locale::ZhTw => format!("SQL 執行逾時（超過 {timeout_secs} 秒）"),
        Locale::En => format!("SQL execution timed out (exceeded {timeout_secs}s)"),
    }
}

pub fn routine_cancelled(locale: Locale) -> &'static str {
    locale.text(
        "例程调用已被取消",
        "常式呼叫已取消",
        "Routine invocation was cancelled",
    )
}

// --- URL parsing ---

pub fn oracle_url_empty(locale: Locale) -> &'static str {
    locale.text(
        "Oracle / OceanBase-Oracle 连接 URL 不能为空",
        "Oracle / OceanBase-Oracle 連線 URL 不可為空",
        "Oracle / OceanBase-Oracle connection URL must not be empty",
    )
}

pub fn oracle_url_unrecognized(locale: Locale, raw_url: &str) -> String {
    match locale {
        Locale::ZhCn => format!("无法识别的 Oracle / OceanBase-Oracle 连接串：{raw_url}"),
        Locale::ZhTw => format!("無法識別的 Oracle / OceanBase-Oracle 連線字串：{raw_url}"),
        Locale::En => format!("Unrecognized Oracle / OceanBase-Oracle connection URL: {raw_url}"),
    }
}

pub fn dm_url_empty(locale: Locale) -> &'static str {
    locale.text(
        "达梦 DM8 连接 URL 不能为空",
        "達夢 DM8 連線 URL 不可為空",
        "Dameng DM8 connection URL must not be empty",
    )
}

pub fn dm_url_unrecognized(locale: Locale, raw_url: &str) -> String {
    match locale {
        Locale::ZhCn => format!("无法识别的达梦 DM8 连接串：{raw_url}"),
        Locale::ZhTw => format!("無法識別的達夢 DM8 連線字串：{raw_url}"),
        Locale::En => format!("Unrecognized Dameng DM8 connection URL: {raw_url}"),
    }
}

pub fn h2_url_empty(locale: Locale) -> &'static str {
    locale.text(
        "H2 连接 URL 不能为空",
        "H2 連線 URL 不可為空",
        "H2 connection URL must not be empty",
    )
}

pub fn h2_url_unrecognized(locale: Locale, raw_url: &str) -> String {
    match locale {
        Locale::ZhCn => format!("无法识别的 H2 连接串：{raw_url}"),
        Locale::ZhTw => format!("無法識別的 H2 連線字串：{raw_url}"),
        Locale::En => format!("Unrecognized H2 connection URL: {raw_url}"),
    }
}

// --- TNS handshake ---

pub fn tns_connect_timeout(locale: Locale, addr: &str, secs: u64) -> String {
    match locale {
        Locale::ZhCn => format!("连接 {addr} 超时（{secs} 秒）"),
        Locale::ZhTw => format!("連線 {addr} 逾時（{secs} 秒）"),
        Locale::En => format!("Connection to {addr} timed out ({secs}s)"),
    }
}

pub fn tns_tcp_connect_failed(locale: Locale, addr: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("无法连接 TCP 端点 {addr}：{err}"),
        Locale::ZhTw => format!("無法連線 TCP 端點 {addr}：{err}"),
        Locale::En => format!("Unable to connect to TCP endpoint {addr}: {err}"),
    }
}

pub fn tns_handshake_timeout(locale: Locale, addr: &str) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle TNS 握手等待 {addr} 响应超时"),
        Locale::ZhTw => format!("Oracle TNS 交握等待 {addr} 回應逾時"),
        Locale::En => format!("Timed out waiting for Oracle TNS handshake response from {addr}"),
    }
}

pub fn tns_handshake_io_failed(locale: Locale, addr: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle TNS 握手通信失败（{addr}）：{err}"),
        Locale::ZhTw => format!("Oracle TNS 交握通訊失敗（{addr}）：{err}"),
        Locale::En => format!("Oracle TNS handshake communication failed ({addr}): {err}"),
    }
}

pub fn tns_descriptor_too_long(locale: Locale, len: usize, max: usize) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle TNS 连接描述符过长（{len} 字节，最大允许 {max} 字节）"),
        Locale::ZhTw => format!("Oracle TNS 連線描述元過長（{len} 位元組，最大允許 {max} 位元組）"),
        Locale::En => format!("Oracle TNS connect descriptor is too long ({len} bytes, maximum {max} bytes)"),
    }
}

// --- Oracle backend ---

pub fn tns_accepted(locale: Locale, host: &str, port: u16, protocol_version: u16, sdu_size: u16) -> String {
    match locale {
        Locale::ZhCn => format!(
            "TNS 握手成功（{host}:{port}，协议版本 {protocol_version}，SDU={sdu_size}）"
        ),
        Locale::ZhTw => format!(
            "TNS 交握成功（{host}:{port}，通訊協定版本 {protocol_version}，SDU={sdu_size}）"
        ),
        Locale::En => format!(
            "TNS handshake succeeded ({host}:{port}, protocol version {protocol_version}, SDU={sdu_size})"
        ),
    }
}

pub fn tns_refused(locale: Locale, host: &str, port: u16, reason: &str) -> String {
    match locale {
        Locale::ZhCn => format!("TNS 监听器拒绝连接（{host}:{port}）：{reason}"),
        Locale::ZhTw => format!("TNS 監聽程式拒絕連線（{host}:{port}）：{reason}"),
        Locale::En => format!("TNS listener refused connection ({host}:{port}): {reason}"),
    }
}

pub fn tns_redirected(locale: Locale, host: &str, port: u16, redir: &str) -> String {
    match locale {
        Locale::ZhCn => format!("TNS 监听器返回重定向（{host}:{port} -> {redir}）"),
        Locale::ZhTw => format!("TNS 監聽程式回傳重新導向（{host}:{port} -> {redir}）"),
        Locale::En => format!("TNS listener returned redirect ({host}:{port} -> {redir})"),
    }
}

pub fn tns_other_response(locale: Locale, host: &str, port: u16, other: &dyn std::fmt::Debug) -> String {
    match locale {
        Locale::ZhCn => format!("TNS 握手收到响应（{host}:{port}）：{other:?}"),
        Locale::ZhTw => format!("TNS 交握收到回應（{host}:{port}）：{other:?}"),
        Locale::En => format!("TNS handshake received response ({host}:{port}): {other:?}"),
    }
}

pub fn tns_probe_failed(locale: Locale, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("TNS 探测未连通：{err}"),
        Locale::ZhTw => format!("TNS 探測未連通：{err}"),
        Locale::En => format!("TNS probe failed to connect: {err}"),
    }
}

pub fn tns_probe_skipped_no_host(locale: Locale) -> &'static str {
    locale.text(
        "未从 TNS 描述符中提取到主机端口，跳过 TNS 预探测",
        "未從 TNS 描述元中擷取到主機與連接埠，略過 TNS 預先探測",
        "No host/port extracted from TNS descriptor; skipped TNS pre-probe",
    )
}

pub fn oracle_db_label(locale: Locale, is_oceanbase: bool) -> &'static str {
    if is_oceanbase {
        locale.text(
            "OceanBase（Oracle 模式）",
            "OceanBase（Oracle 模式）",
            "OceanBase (Oracle Mode)",
        )
    } else {
        "Oracle"
    }
}

pub fn oracle_diagnostic_no_oci_feature(locale: Locale, db_label: &str, tns_summary: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "{db_label} 原生代理当前以纯 Rust 模式编译（未启用 `--features oci`）。{tns_summary}。如需零 JVM 原生执行，请安装 Oracle Instant Client 并使用 `cargo build --release --features oci`（或 `--no-default-features --features oci`）重新编译，或在 ZQL 中使用通用 JDBC Agent（放入 ojdbc11.jar / oceanbase-client-*.jar）。"
        ),
        Locale::ZhTw => format!(
            "{db_label} 原生代理程式目前以純 Rust 模式編譯（未啟用 `--features oci`）。{tns_summary}。如需零 JVM 原生執行，請安裝 Oracle Instant Client 並使用 `cargo build --release --features oci`（或 `--no-default-features --features oci`）重新編譯，或在 ZQL 中使用通用 JDBC Agent（放入 ojdbc11.jar / oceanbase-client-*.jar）。"
        ),
        Locale::En => format!(
            "{db_label} native agent is currently compiled in pure-Rust mode (without `--features oci`). {tns_summary}. For zero-JVM native execution, install Oracle Instant Client and rebuild with `cargo build --release --features oci` (or `--no-default-features --features oci`), or use the generic JDBC agent in ZQL (place ojdbc11.jar / oceanbase-client-*.jar)."
        ),
    }
}

pub fn oracle_diagnostic_missing_libclntsh(locale: Locale, db_label: &str, tns_summary: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "{db_label} 原生代理已启用 OCI 支持，但未在系统路径中找到 Oracle Instant Client（libclntsh）。{tns_summary}。请安装 Oracle Instant Client 并设置 `OCI_LIB_DIR` / `ORACLE_HOME`（或 `ZQL_OCI_LIB_PATH`），或切换通用 JDBC Agent。"
        ),
        Locale::ZhTw => format!(
            "{db_label} 原生代理程式已啟用 OCI 支援，但未在系統路徑中找到 Oracle Instant Client（libclntsh）。{tns_summary}。請安裝 Oracle Instant Client 並設定 `OCI_LIB_DIR` / `ORACLE_HOME`（或 `ZQL_OCI_LIB_PATH`），或切換至通用 JDBC Agent。"
        ),
        Locale::En => format!(
            "{db_label} native agent has OCI support enabled, but Oracle Instant Client (libclntsh) was not found in system paths. {tns_summary}. Install Oracle Instant Client and set `OCI_LIB_DIR` / `ORACLE_HOME` (or `ZQL_OCI_LIB_PATH`), or switch to the generic JDBC agent."
        ),
    }
}

pub fn oci_load_lib_failed(locale: Locale, path: &dyn std::fmt::Display, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("加载 Oracle Instant Client ({path}) 失败：{err}"),
        Locale::ZhTw => format!("載入 Oracle Instant Client ({path}) 失敗：{err}"),
        Locale::En => format!("Failed to load Oracle Instant Client ({path}): {err}"),
    }
}

pub fn oci_missing_symbol(locale: Locale, sym: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle OCI 动态库缺少符号 {sym}：{err}"),
        Locale::ZhTw => format!("Oracle OCI 動態函式庫缺少符號 {sym}：{err}"),
        Locale::En => format!("Oracle OCI shared library is missing symbol {sym}: {err}"),
    }
}

pub fn oci_error_code(locale: Locale, err_code: i32) -> String {
    match locale {
        Locale::ZhCn => format!("OCI 错误码 {err_code}"),
        Locale::ZhTw => format!("OCI 錯誤碼 {err_code}"),
        Locale::En => format!("OCI error code {err_code}"),
    }
}

pub fn oci_with_context(locale: Locale, ctx: &str, detail: &str) -> String {
    match locale {
        Locale::ZhCn | Locale::ZhTw => format!("{ctx}：{detail}"),
        Locale::En => format!("{ctx}: {detail}"),
    }
}

pub fn oci_prepare_failed(locale: Locale) -> &'static str {
    locale.text(
        "OCI 准备语句失败",
        "OCI 準備陳述式失敗",
        "OCI statement prepare failed",
    )
}

pub fn oci_bind_failed(locale: Locale, pos: u32, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("OCI 参数绑定失败（位置 {pos}）：{err}"),
        Locale::ZhTw => format!("OCI 參數繫結失敗（位置 {pos}）：{err}"),
        Locale::En => format!("OCI parameter binding failed (position {pos}): {err}"),
    }
}

pub fn oci_define_column_failed(locale: Locale, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("OCI 定义输出列失败：{err}"),
        Locale::ZhTw => format!("OCI 定義輸出欄位失敗：{err}"),
        Locale::En => format!("OCI output column define failed: {err}"),
    }
}

pub fn oci_env_create_failed(locale: Locale, rc: i32) -> String {
    match locale {
        Locale::ZhCn => format!("OCIEnvCreate 失败（rc={rc}）"),
        Locale::ZhTw => format!("OCIEnvCreate 失敗（rc={rc}）"),
        Locale::En => format!("OCIEnvCreate failed (rc={rc})"),
    }
}

pub fn oci_alloc_error_handle_failed(locale: Locale) -> &'static str {
    locale.text(
        "OCI 分配错误句柄失败",
        "OCI 配置錯誤控制代碼失敗",
        "OCI failed to allocate error handle",
    )
}

pub fn oci_login_failed(locale: Locale, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle OCI 登录失败：{err}"),
        Locale::ZhTw => format!("Oracle OCI 登入失敗：{err}"),
        Locale::En => format!("Oracle OCI login failed: {err}"),
    }
}

pub fn oci_connect_task_failed(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("OCI 连接任务异常：{err}"),
        Locale::ZhTw => format!("OCI 連線工作異常：{err}"),
        Locale::En => format!("OCI connection task failed: {err}"),
    }
}

pub fn oci_commit_failed(locale: Locale) -> &'static str {
    locale.text(
        "OCI 提交事务失败",
        "OCI 提交交易失敗",
        "OCI transaction commit failed",
    )
}

pub fn oci_rollback_failed(locale: Locale) -> &'static str {
    locale.text(
        "OCI 回滚事务失败",
        "OCI 回溯交易失敗",
        "OCI transaction rollback failed",
    )
}

pub fn oci_column_truncated(locale: Locale, column: &str) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle OCI 读取列「{column}」时数据超过缓冲区上限被截断，请改用通用 JDBC Agent 读取超长字段"),
        Locale::ZhTw => format!("Oracle OCI 讀取欄位「{column}」時資料超過緩衝區上限而被截斷，請改用通用 JDBC Agent 讀取超長欄位"),
        Locale::En => format!("Oracle OCI value in column \"{column}\" exceeded fetch buffer limit and would be truncated; use the generic JDBC agent for oversized values"),
    }
}

pub fn oci_default_schema_failed(locale: Locale, schema: &str, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle OCI 建连切换到默认 Schema「{schema}」失败：{err}"),
        Locale::ZhTw => format!("Oracle OCI 連線切換至預設 Schema「{schema}」失敗：{err}"),
        Locale::En => format!("Oracle OCI failed to switch to default schema \"{schema}\" during connect: {err}"),
    }
}

pub fn oci_task_failed(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("Oracle OCI 执行任务异常：{err}"),
        Locale::ZhTw => format!("Oracle OCI 執行工作異常：{err}"),
        Locale::En => format!("Oracle OCI execution task failed: {err}"),
    }
}

// --- Dameng DM8 backend ---

pub fn tcp_port_reachable(locale: Locale, addr: &str) -> String {
    match locale {
        Locale::ZhCn => format!("TCP 端口 {addr} 可达"),
        Locale::ZhTw => format!("TCP 連接埠 {addr} 可連線"),
        Locale::En => format!("TCP port {addr} is reachable"),
    }
}

pub fn tcp_port_unreachable(locale: Locale, addr: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("TCP 端口 {addr} 不可达：{err}"),
        Locale::ZhTw => format!("TCP 連接埠 {addr} 無法連線：{err}"),
        Locale::En => format!("TCP port {addr} is unreachable: {err}"),
    }
}

pub fn tcp_probe_timeout(locale: Locale, addr: &str) -> String {
    match locale {
        Locale::ZhCn => format!("TCP 探测 {addr} 超时"),
        Locale::ZhTw => format!("TCP 探測 {addr} 逾時"),
        Locale::En => format!("TCP probe to {addr} timed out"),
    }
}

pub fn dm_diagnostic_no_dpi_feature(locale: Locale, tcp_status: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "达梦 DM8 独立原生 Agent 当前以纯 Rust 诊断模式编译（未启用 `--features dpi`）。{tcp_status}。如需原生 DPI 进程外直连，请安装达梦客户端并运行 `cargo build --release --features dpi`（或 `--no-default-features --features dpi`）且设置 `DM_HOME` / `ZQL_DM_LIB_DIR`；或直接将 `DmJdbcDriver18.jar` 放入 `<ZQL_HOME>/drivers/jdbc/` 并切换至 `jdbc-agent` 模式。"
        ),
        Locale::ZhTw => format!(
            "達夢 DM8 獨立原生代理程式目前以純 Rust 診斷模式編譯（未啟用 `--features dpi`）。{tcp_status}。如需原生 DPI 跨行程直連，請安裝達夢用戶端並執行 `cargo build --release --features dpi`（或 `--no-default-features --features dpi`）且設定 `DM_HOME` / `ZQL_DM_LIB_DIR`；或直接將 `DmJdbcDriver18.jar` 放入 `<ZQL_HOME>/drivers/jdbc/` 並切換至 `jdbc-agent` 模式。"
        ),
        Locale::En => format!(
            "Dameng DM8 standalone native agent is currently compiled in pure-Rust diagnostic mode (without `--features dpi`). {tcp_status}. For out-of-process native DPI connections, install the Dameng client, rebuild with `cargo build --release --features dpi` (or `--no-default-features --features dpi`), and set `DM_HOME` / `ZQL_DM_LIB_DIR`; or place `DmJdbcDriver18.jar` in `<ZQL_HOME>/drivers/jdbc/` and switch to `jdbc-agent` mode."
        ),
    }
}

pub fn dm_diagnostic_missing_libdmdpi(locale: Locale, tcp_status: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "达梦 DM8 独立原生 Agent 已启用 DPI 支持，但未在本机检测到 `libdmdpi` 动态库。{tcp_status}。请设置 `DM_HOME` / `ZQL_DM_LIB_DIR`（或 `ZQL_DM_LIB_PATH`），或切换至通用 JDBC Agent（放入 `DmJdbcDriver18.jar`）。"
        ),
        Locale::ZhTw => format!(
            "達夢 DM8 獨立原生代理程式已啟用 DPI 支援，但未在本機偵測到 `libdmdpi` 動態函式庫。{tcp_status}。請設定 `DM_HOME` / `ZQL_DM_LIB_DIR`（或 `ZQL_DM_LIB_PATH`），或切換至通用 JDBC Agent（放入 `DmJdbcDriver18.jar`）。"
        ),
        Locale::En => format!(
            "Dameng DM8 standalone native agent has DPI support enabled, but the `libdmdpi` shared library was not found on this machine. {tcp_status}. Set `DM_HOME` / `ZQL_DM_LIB_DIR` (or `ZQL_DM_LIB_PATH`), or switch to the generic JDBC agent (place `DmJdbcDriver18.jar`)."
        ),
    }
}

pub fn dm_load_lib_failed(locale: Locale, path: &dyn std::fmt::Display, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("加载达梦 DPI 动态库（{path}）失败：{err}"),
        Locale::ZhTw => format!("載入達夢 DPI 動態函式庫（{path}）失敗：{err}"),
        Locale::En => format!("Failed to load Dameng DPI shared library ({path}): {err}"),
    }
}

pub fn dm_missing_symbol(locale: Locale, sym: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 动态库缺少符号 {sym}：{err}"),
        Locale::ZhTw => format!("達夢 DPI 動態函式庫缺少符號 {sym}：{err}"),
        Locale::En => format!("Dameng DPI shared library is missing symbol {sym}: {err}"),
    }
}

pub fn dm_sql_invalid_bytes(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("SQL 包含非法字节：{err}"),
        Locale::ZhTw => format!("SQL 包含無效位元組：{err}"),
        Locale::En => format!("SQL contains invalid bytes: {err}"),
    }
}

pub fn dm_alloc_stmt_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 分配语句句柄失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 配置陳述式控制代碼失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to allocate statement handle (rc={rc})"),
    }
}

pub fn dm_exec_sql_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 执行 SQL 失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 執行 SQL 失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to execute SQL (rc={rc})"),
    }
}

pub fn dm_fetch_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 读取结果集失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 讀取結果集失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to fetch result set (rc={rc})"),
    }
}

pub fn dm_alloc_env_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("dpi_alloc_env 失败（rc={rc}）"),
        Locale::ZhTw => format!("dpi_alloc_env 失敗（rc={rc}）"),
        Locale::En => format!("dpi_alloc_env failed (rc={rc})"),
    }
}

pub fn dm_alloc_con_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("dpi_alloc_con 失败（rc={rc}）"),
        Locale::ZhTw => format!("dpi_alloc_con 失敗（rc={rc}）"),
        Locale::En => format!("dpi_alloc_con failed (rc={rc})"),
    }
}

pub fn dm_login_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DM8 DPI 登录失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DM8 DPI 登入失敗（rc={rc}）"),
        Locale::En => format!("Dameng DM8 DPI login failed (rc={rc})"),
    }
}

pub fn dm_connect_task_failed(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 连接任务异常：{err}"),
        Locale::ZhTw => format!("達夢 DPI 連線工作異常：{err}"),
        Locale::En => format!("Dameng DPI connection task failed: {err}"),
    }
}

pub fn dm_commit_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 提交事务失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 提交交易失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to commit transaction (rc={rc})"),
    }
}

pub fn dm_rollback_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 回滚事务失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 回溯交易失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to roll back transaction (rc={rc})"),
    }
}

pub fn dm_autocommit_failed(locale: Locale, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 切换自动提交模式失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 切換自動提交模式失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to toggle autocommit mode (rc={rc})"),
    }
}

pub fn dm_default_schema_failed(locale: Locale, schema: &str, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 建连切换到默认 Schema「{schema}」失败：{err}"),
        Locale::ZhTw => format!("達夢 DPI 連線切換至預設 Schema「{schema}」失敗：{err}"),
        Locale::En => format!("Dameng DPI failed to switch to default schema \"{schema}\" during connect: {err}"),
    }
}

pub fn dm_task_failed(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 执行任务异常：{err}"),
        Locale::ZhTw => format!("達夢 DPI 執行工作異常：{err}"),
        Locale::En => format!("Dameng DPI execution task failed: {err}"),
    }
}

pub fn dm_bind_failed(locale: Locale, pos: u16, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 绑定第 {pos} 个参数失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 繫結第 {pos} 個參數失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to bind parameter #{pos} (rc={rc})"),
    }
}

pub fn dm_get_data_failed(locale: Locale, col: i16, rc: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 读取第 {col} 列数据失败（rc={rc}）"),
        Locale::ZhTw => format!("達夢 DPI 讀取第 {col} 欄資料失敗（rc={rc}）"),
        Locale::En => format!("Dameng DPI failed to read column #{col} (rc={rc})"),
    }
}

pub fn dm_cell_too_large(locale: Locale, col: i16) -> String {
    match locale {
        Locale::ZhCn => format!("达梦 DPI 第 {col} 列数据超过 16 MiB 上限"),
        Locale::ZhTw => format!("達夢 DPI 第 {col} 欄資料超過 16 MiB 上限"),
        Locale::En => format!("Dameng DPI column #{col} value exceeds the 16 MiB limit"),
    }
}

// --- H2 backend ---

pub fn h2_tcp_reachable(locale: Locale, addr: &str) -> String {
    match locale {
        Locale::ZhCn => format!("H2 TCP 端口 {addr} 可达"),
        Locale::ZhTw => format!("H2 TCP 連接埠 {addr} 可連線"),
        Locale::En => format!("H2 TCP port {addr} is reachable"),
    }
}

pub fn h2_tcp_unreachable(locale: Locale, addr: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("H2 TCP 端口 {addr} 不可达：{err}"),
        Locale::ZhTw => format!("H2 TCP 連接埠 {addr} 無法連線：{err}"),
        Locale::En => format!("H2 TCP port {addr} is unreachable: {err}"),
    }
}

pub fn h2_tcp_timeout(locale: Locale, addr: &str) -> String {
    match locale {
        Locale::ZhCn => format!("H2 TCP 端口 {addr} 连接超时"),
        Locale::ZhTw => format!("H2 TCP 連接埠 {addr} 連線逾時"),
        Locale::En => format!("Connection to H2 TCP port {addr} timed out"),
    }
}

pub fn h2_tcp_guidance(locale: Locale, addr: &str, host: &str, path: &str, tcp_note: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "H2 原生 TCP 协议（{addr}/{path}）需通过 PG 兼容协议或 JDBC 驱动访问（{tcp_note}）。请在 H2 服务端开启 PostgreSQL 兼容端口（`java -cp h2.jar org.h2.tools.Server -pg`，默认 5435）并将连接串改为 `jdbc:postgresql://{host}:5435/{path}` 实现零 JVM 直连，或在 ZQL 中切换至 `jdbc-agent`（放入 `h2-*.jar`）。"
        ),
        Locale::ZhTw => format!(
            "H2 原生 TCP 通訊協定（{addr}/{path}）需透過 PG 相容通訊協定或 JDBC 驅動程式存取（{tcp_note}）。請在 H2 伺服器端開啟 PostgreSQL 相容連接埠（`java -cp h2.jar org.h2.tools.Server -pg`，預設 5435）並將連線字串改為 `jdbc:postgresql://{host}:5435/{path}` 以實現零 JVM 直連，或在 ZQL 中切換至 `jdbc-agent`（放入 `h2-*.jar`）。"
        ),
        Locale::En => format!(
            "H2 native TCP protocol ({addr}/{path}) requires either the PostgreSQL wire protocol or a JDBC driver ({tcp_note}). Enable the PostgreSQL-compatible server on H2 (`java -cp h2.jar org.h2.tools.Server -pg`, default port 5435) and change the URL to `jdbc:postgresql://{host}:5435/{path}` for zero-JVM direct connections, or switch to `jdbc-agent` in ZQL (place `h2-*.jar`)."
        ),
    }
}

pub fn h2_embedded_guidance(locale: Locale, mode: &str, target: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "检测到 H2 嵌入式 URL（`jdbc:h2:{target}`，模式：{mode}）。嵌入式 H2 引擎运行在 JVM 内，无独立网络端口；如需原生零 JVM 连接，请启动 H2 PostgreSQL 兼容服务端（`org.h2.tools.Server -pg`）并改用 `jdbc:postgresql://localhost:5435/<db>`；如需直开本地嵌入式 H2 文件/内存库，请将连接驱动模式设为 `auto` 或 `jdbc-agent` 并将 `h2-*.jar` 放入 `<ZQL_HOME>/drivers/jdbc/`。"
        ),
        Locale::ZhTw => format!(
            "偵測到 H2 內嵌式 URL（`jdbc:h2:{target}`，模式：{mode}）。內嵌式 H2 引擎執行於 JVM 內，無獨立網路連接埠；如需原生零 JVM 連線，請啟動 H2 PostgreSQL 相容伺服器（`org.h2.tools.Server -pg`）並改用 `jdbc:postgresql://localhost:5435/<db>`；如需直接開啟本機內嵌式 H2 檔案/記憶體資料庫，請將連線驅動程式模式設為 `auto` 或 `jdbc-agent` 並將 `h2-*.jar` 放入 `<ZQL_HOME>/drivers/jdbc/`。"
        ),
        Locale::En => format!(
            "Detected an embedded H2 URL (`jdbc:h2:{target}`, mode: {mode}). The embedded H2 engine runs inside a JVM without a standalone network port. For native zero-JVM connections, start the H2 PostgreSQL-compatible server (`org.h2.tools.Server -pg`) and use `jdbc:postgresql://localhost:5435/<db>`; to open a local embedded H2 file/in-memory database directly, set the connection driver mode to `auto` or `jdbc-agent` and place `h2-*.jar` in `<ZQL_HOME>/drivers/jdbc/`."
        ),
    }
}

pub fn h2_diagnostic_no_h2_feature(locale: Locale, host: &str, port: u16, database: &str) -> String {
    match locale {
        Locale::ZhCn => format!(
            "H2 原生代理当前未启用 `h2`（PostgreSQL Wire）特性，无法直连 `{host}:{port}/{database}`。请使用默认特性或 `--features h2` 重新编译 `zql-native-agent`，或在 ZQL 中切换至 `jdbc-agent`（放入 `h2-*.jar`）。"
        ),
        Locale::ZhTw => format!(
            "H2 原生代理程式目前未啟用 `h2`（PostgreSQL Wire）特性，無法直連 `{host}:{port}/{database}`。請使用預設特性或 `--features h2` 重新編譯 `zql-native-agent`，或在 ZQL 中切換至 `jdbc-agent`（放入 `h2-*.jar`）。"
        ),
        Locale::En => format!(
            "H2 native agent was built without the `h2` (PostgreSQL Wire) feature and cannot connect directly to `{host}:{port}/{database}`. Rebuild `zql-native-agent` with default features or `--features h2`, or switch to `jdbc-agent` in ZQL (place `h2-*.jar`)."
        ),
    }
}

pub fn h2_pg_connect_failed(locale: Locale, host: &str, port: u16, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("连接 H2 PostgreSQL Wire 服务失败（{host}:{port}）：{err}"),
        Locale::ZhTw => format!("連線 H2 PostgreSQL Wire 服務失敗（{host}:{port}）：{err}"),
        Locale::En => format!("Failed to connect to H2 PostgreSQL Wire server ({host}:{port}): {err}"),
    }
}

pub fn h2_pg_ping_failed(locale: Locale, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("H2 PG Ping 失败：{err}"),
        Locale::ZhTw => format!("H2 PG Ping 失敗：{err}"),
        Locale::En => format!("H2 PG ping failed: {err}"),
    }
}

pub fn h2_tls_unsupported(locale: Locale, sslmode: &str) -> String {
    match locale {
        Locale::ZhCn => format!("H2 原生 PG Wire 代理暂不支持 TLS 加密模式（{sslmode}），请改用通用 JDBC Agent 或关闭 TLS 后直连"),
        Locale::ZhTw => format!("H2 原生 PG Wire 代理程式暫不支援 TLS 加密模式（{sslmode}），請改用通用 JDBC Agent 或關閉 TLS 後直連"),
        Locale::En => format!("H2 native PG Wire agent does not support TLS mode ({sslmode}); use the generic JDBC agent or connect without TLS"),
    }
}

pub fn h2_default_schema_failed(locale: Locale, schema: &str, err: &str) -> String {
    match locale {
        Locale::ZhCn => format!("H2 建连切换到默认 Schema「{schema}」失败：{err}"),
        Locale::ZhTw => format!("H2 連線切換至預設 Schema「{schema}」失敗：{err}"),
        Locale::En => format!("H2 failed to switch to default schema \"{schema}\" during connect: {err}"),
    }
}

pub fn h2_cell_decode_failed(locale: Locale, col: &str, err: &dyn std::fmt::Display) -> String {
    match locale {
        Locale::ZhCn => format!("H2 解码列「{col}」失败：{err}"),
        Locale::ZhTw => format!("H2 解碼欄位「{col}」失敗：{err}"),
        Locale::En => format!("H2 failed to decode column \"{col}\": {err}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contains_cjk(s: &str) -> bool {
        s.chars().any(|c| {
            ('\u{4E00}'..='\u{9FFF}').contains(&c)
                || ('\u{3400}'..='\u{4DBF}').contains(&c)
                || ('\u{3000}'..='\u{303F}').contains(&c)
                || ('\u{FF00}'..='\u{FFEF}').contains(&c)
        })
    }

    #[test]
    fn bcp47_normalization_and_fallback_rules() {
        assert_eq!(Locale::from_bcp47_tag("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_bcp47_tag("zh_CN.UTF-8"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_bcp47_tag("zh-Hans"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_bcp47_tag("zh-SG"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_bcp47_tag("zh"), Some(Locale::ZhCn));
        assert_eq!(Locale::from_bcp47_tag("zh_CN_#Hans"), Some(Locale::ZhCn));

        assert_eq!(Locale::from_bcp47_tag("zh-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh_TW.UTF-8"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh-Hant"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh-Hant-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh-HK"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh-MO"), Some(Locale::ZhTw));
        assert_eq!(Locale::from_bcp47_tag("zh_TW_#Hant"), Some(Locale::ZhTw));

        assert_eq!(Locale::from_bcp47_tag("en"), Some(Locale::En));
        assert_eq!(Locale::from_bcp47_tag("en-US"), Some(Locale::En));
        assert_eq!(Locale::from_bcp47_tag("en_GB.UTF-8@euro"), Some(Locale::En));

        // Unsupported languages and POSIX C return None -> resolve_tag falls back to En
        assert_eq!(Locale::from_bcp47_tag("ja-JP"), None);
        assert_eq!(Locale::from_bcp47_tag("fr-FR"), None);
        assert_eq!(Locale::from_bcp47_tag("C.UTF-8"), None);
        assert_eq!(Locale::from_bcp47_tag("POSIX"), None);
        assert_eq!(Locale::from_bcp47_tag(""), None);
        assert_eq!(Locale::resolve_tag("ja-JP"), Locale::En);
        assert_eq!(Locale::resolve_tag("de-DE"), Locale::En);
    }

    #[test]
    fn env_resolution_prioritizes_zql_lang_and_falls_back_to_en() {
        assert_eq!(Locale::from_env_with(|_| None), Locale::En);
        assert_eq!(
            Locale::from_env_with(|k| (k == "ZQL_LANG").then(|| "zh-CN".to_string())),
            Locale::ZhCn
        );
        assert_eq!(
            Locale::from_env_with(|k| (k == "ZQL_LANG").then(|| "zh-Hant-HK".to_string())),
            Locale::ZhTw
        );
        assert_eq!(
            Locale::from_env_with(|k| (k == "ZQL_LANG").then(|| "fr-FR".to_string())),
            Locale::En
        );
        assert_eq!(
            Locale::from_env_with(|k| match k {
                "ZQL_LANG" => Some("system".to_string()),
                "LC_ALL" => Some("zh_TW.UTF-8".to_string()),
                _ => None,
            }),
            Locale::ZhTw
        );
        assert_eq!(
            Locale::from_env_with(|k| match k {
                "ZQL_LANG" => Some("system".to_string()),
                "LANG" => Some("ja_JP.UTF-8".to_string()),
                _ => None,
            }),
            Locale::En
        );
    }

    #[test]
    fn all_messages_are_non_empty_and_english_has_no_cjk() {
        for loc in Locale::ALL {
            let samples = vec![
                method_not_found(loc, "foo"),
                rpc_parse_error(loc, &"eof"),
                missing_session_id(loc).to_string(),
                session_not_found(loc, "s-1"),
                invalid_open_params(loc, &"bad"),
                empty_jdbc_url(loc).to_string(),
                invalid_bind_params(loc, &"bad"),
                invalid_invoke_routine_params(loc, &"bad"),
                empty_routine_name(loc).to_string(),
                invalid_routine_name(loc, "bad"),
                sql_cancelled(loc).to_string(),
                sql_timeout(loc, 30),
                routine_cancelled(loc).to_string(),
                oracle_url_empty(loc).to_string(),
                oracle_url_unrecognized(loc, "bad://x"),
                dm_url_empty(loc).to_string(),
                dm_url_unrecognized(loc, "bad://x"),
                h2_url_empty(loc).to_string(),
                h2_url_unrecognized(loc, "bad://x"),
                tns_connect_timeout(loc, "127.0.0.1:1521", 5),
                tns_tcp_connect_failed(loc, "127.0.0.1:1521", &"refused"),
                tns_handshake_timeout(loc, "127.0.0.1:1521"),
                tns_handshake_io_failed(loc, "127.0.0.1:1521", &"reset"),
                tns_descriptor_too_long(loc, 70000, 65477),
                tns_accepted(loc, "127.0.0.1", 1521, 315, 8192),
                tns_refused(loc, "127.0.0.1", 1521, "ORA-12514"),
                tns_redirected(loc, "127.0.0.1", 1521, "host2:1521"),
                tns_other_response(loc, "127.0.0.1", 1521, &"Data"),
                tns_probe_failed(loc, "err"),
                tns_probe_skipped_no_host(loc).to_string(),
                oracle_db_label(loc, true).to_string(),
                oracle_diagnostic_no_oci_feature(loc, "Oracle", "summary"),
                oracle_diagnostic_missing_libclntsh(loc, "Oracle", "summary"),
                oci_load_lib_failed(loc, &"/lib/x", &"err"),
                oci_missing_symbol(loc, "OCILogon2", &"err"),
                oci_error_code(loc, 1017),
                oci_with_context(loc, "ctx", "detail"),
                oci_prepare_failed(loc).to_string(),
                oci_bind_failed(loc, 1, "err"),
                oci_define_column_failed(loc, "err"),
                oci_env_create_failed(loc, -1),
                oci_alloc_error_handle_failed(loc).to_string(),
                oci_login_failed(loc, "err"),
                oci_connect_task_failed(loc, &"panic"),
                oci_commit_failed(loc).to_string(),
                oci_rollback_failed(loc).to_string(),
                oci_column_truncated(loc, "BODY"),
                oci_default_schema_failed(loc, "HR", "ORA-01435"),
                oci_task_failed(loc, &"panic"),
                tcp_port_reachable(loc, "127.0.0.1:5236"),
                tcp_port_unreachable(loc, "127.0.0.1:5236", &"refused"),
                tcp_probe_timeout(loc, "127.0.0.1:5236"),
                dm_diagnostic_no_dpi_feature(loc, "ok"),
                dm_diagnostic_missing_libdmdpi(loc, "ok"),
                dm_load_lib_failed(loc, &"/lib/dm", &"err"),
                dm_missing_symbol(loc, "dpi_login", &"err"),
                dm_sql_invalid_bytes(loc, &"nul"),
                dm_alloc_stmt_failed(loc, -1),
                dm_exec_sql_failed(loc, -1),
                dm_fetch_failed(loc, -1),
                dm_alloc_env_failed(loc, -1),
                dm_alloc_con_failed(loc, -1),
                dm_login_failed(loc, -1),
                dm_connect_task_failed(loc, &"err"),
                dm_commit_failed(loc, -1),
                dm_rollback_failed(loc, -1),
                dm_autocommit_failed(loc, -1),
                dm_default_schema_failed(loc, "SYSDBA", "err"),
                dm_task_failed(loc, &"panic"),
                dm_bind_failed(loc, 1, -1),
                dm_get_data_failed(loc, 1, -1),
                dm_cell_too_large(loc, 1),
                h2_tcp_reachable(loc, "127.0.0.1:9092"),
                h2_tcp_unreachable(loc, "127.0.0.1:9092", &"refused"),
                h2_tcp_timeout(loc, "127.0.0.1:9092"),
                h2_tcp_guidance(loc, "127.0.0.1:9092", "127.0.0.1", "test", "ok"),
                h2_embedded_guidance(loc, "mem", "mem:test"),
                h2_diagnostic_no_h2_feature(loc, "127.0.0.1", 5435, "test"),
                h2_pg_connect_failed(loc, "127.0.0.1", 5435, &"refused"),
                h2_pg_ping_failed(loc, &"closed"),
                h2_tls_unsupported(loc, "require"),
                h2_default_schema_failed(loc, "APP", "err"),
                h2_cell_decode_failed(loc, "AMOUNT", &"bad wire"),
            ];
            for msg in samples {
                assert!(!msg.trim().is_empty(), "Empty message for locale {loc:?}");
                if loc == Locale::En {
                    assert!(
                        !contains_cjk(&msg),
                        "English message unexpectedly contains CJK/fullwidth chars: {msg}"
                    );
                }
            }
        }
    }
}
