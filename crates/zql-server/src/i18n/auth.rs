//! Trilingual messages and formatters for authentication, RBAC, and CORS/security validation.

use zql_core::ConnectionPermission;
use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    /// Static trilingual message keys for `auth.rs` and `security.rs`.
    pub enum AuthMsg {
        McpSessionMissingOrExpired => (
            "MCP 会话不存在或已过期，请重新执行 initialize。",
            "MCP 工作階段不存在或已過期，請重新執行 initialize。",
            "MCP session does not exist or has expired. Please run initialize again."
        ),
        McpSessionOwnerMismatch => (
            "MCP 会话不属于当前代理身份。",
            "MCP 工作階段不屬於目前的代理程式身分。",
            "MCP session does not belong to the current agent identity."
        ),
        AuthRequiredLoginOrPat => (
            "请先登录或提供有效的 Personal Access Token。",
            "請先登入或提供有效的個人存取權杖（PAT）。",
            "Please sign in or provide a valid Personal Access Token."
        ),
        PatAdminForbidden => (
            "个人访问令牌（PAT）禁止访问管理员或令牌管理接口。",
            "個人存取權杖（PAT）禁止存取管理員或權杖管理介面。",
            "Personal Access Tokens (PAT) cannot access admin or token management endpoints."
        ),
        AdminRequired => (
            "该操作需要管理员权限。",
            "此操作需要管理員權限。",
            "Administrator privileges are required for this operation."
        ),
        AccessTokenInvalid => (
            "访问令牌无效、已过期或已吊销。",
            "存取權杖無效、已過期或已撤銷。",
            "Access token is invalid, expired, or revoked."
        ),
        CsrfTokenInvalid => (
            "缺少或无效的 CSRF 令牌。",
            "缺少或無效的 CSRF 權杖。",
            "Missing or invalid CSRF token."
        ),
        CorsWildcardForbiddenStrict => (
            "Web/Local 认证模式下禁止在 ZQL_CORS_ALLOWED_ORIGINS 中配置通配符 `*`。",
            "Web/Local 驗證模式下禁止在 ZQL_CORS_ALLOWED_ORIGINS 中設定萬用字元 `*`。",
            "Wildcard `*` is forbidden in ZQL_CORS_ALLOWED_ORIGINS under Web or Local authentication mode."
        ),
        CorsWildcardForbidden => (
            "ZQL_CORS_ALLOWED_ORIGINS 不允许通配符 `*`，请指定明确的 Origin 白名单。",
            "ZQL_CORS_ALLOWED_ORIGINS 不允許萬用字元 `*`，請指定明確的 Origin 白名單。",
            "Wildcard `*` is not allowed in ZQL_CORS_ALLOWED_ORIGINS. Specify explicit allowed origins."
        ),
        HostNotAllowedLoopback => (
            "当前服务仅允许通过本地回环 Host（127.0.0.1 / localhost / [::1]）访问。",
            "目前服務僅允許透過本機迴路 Host（127.0.0.1 / localhost / [::1]）存取。",
            "This loopback server only accepts requests targeting localhost, 127.0.0.1, or [::1]."
        ),
        CrossOriginRequestForbidden => (
            "已拒绝未在允许白名单内的跨站写请求（Origin / Sec-Fetch-Site 校验失败）。",
            "已拒絕未在允許白名單內的跨站寫入請求（Origin / Sec-Fetch-Site 驗證失敗）。",
            "Cross-origin write request rejected (Origin / Sec-Fetch-Site not allowed)."
        ),
    }
}

pub fn format_connection_admin_denied(connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前账号无权管理连接 #{connection_id}。"),
        Locale::ZhTw => format!("目前帳號無權管理連線 #{connection_id}。"),
        Locale::En => {
            format!(
                "Current account does not have permission to administer connection #{connection_id}."
            )
        }
    }
}

pub fn format_pat_connection_denied(connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前访问令牌无权访问连接 #{connection_id}。"),
        Locale::ZhTw => format!("目前存取權杖無權存取連線 #{connection_id}。"),
        Locale::En => {
            format!("Current access token is not authorized to access connection #{connection_id}.")
        }
    }
}

pub fn format_connection_operation_denied(connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前账号无权对连接 #{connection_id} 执行此操作。"),
        Locale::ZhTw => format!("目前帳號無權對連線 #{connection_id} 執行此操作。"),
        Locale::En => {
            format!(
                "Current account is not authorized to perform this operation on connection #{connection_id}."
            )
        }
    }
}

pub fn format_connection_access_denied(connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前用户无权访问连接 #{connection_id}。"),
        Locale::ZhTw => format!("目前使用者無權存取連線 #{connection_id}。"),
        Locale::En => format!("Current user does not have access to connection #{connection_id}."),
    }
}

pub fn format_connection_missing_permission(
    connection_id: i64,
    required: ConnectionPermission,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前用户对连接 #{connection_id} 缺少所需权限 {required:?}。"),
        Locale::ZhTw => format!("目前使用者對連線 #{connection_id} 缺少所需權限 {required:?}。"),
        Locale::En => format!(
            "Current user lacks required permission {required:?} on connection #{connection_id}."
        ),
    }
}

pub fn format_connection_missing_any_permission(connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("当前用户对连接 #{connection_id} 缺少所需访问权限。"),
        Locale::ZhTw => format!("目前使用者對連線 #{connection_id} 缺少所需存取權限。"),
        Locale::En => {
            format!(
                "Current user lacks the required access permissions for connection #{connection_id}."
            )
        }
    }
}

pub fn format_cors_invalid_origin(origin: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 CORS Origin「{origin}」。"),
        Locale::ZhTw => format!("無效的 CORS Origin「{origin}」。"),
        Locale::En => format!("Invalid CORS origin \"{origin}\"."),
    }
}

pub fn format_cors_origin_components_only(origin: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("CORS Origin「{origin}」仅允许包含 scheme、host 和可选端口。"),
        Locale::ZhTw => format!("CORS Origin「{origin}」僅允許包含 scheme、host 與選用連接埠。"),
        Locale::En => {
            format!("CORS origin \"{origin}\" must contain only scheme, host, and optional port.")
        }
    }
}

pub fn format_cors_invalid_header_value(origin: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 CORS Origin Header 值「{origin}」。"),
        Locale::ZhTw => format!("無效的 CORS Origin 標頭值「{origin}」。"),
        Locale::En => format!("Invalid CORS Origin header value \"{origin}\"."),
    }
}
