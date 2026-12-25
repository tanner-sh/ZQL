//! Trilingual messages and formatters for the embedded MCP Streamable HTTP endpoint.
//!
//! Note: MCP tool definitions (`mcp_tool_definitions()`) remain stable English by contract;
//! only runtime error messages and `truncationReason` are localized.

use zql_core::McpAccessLevel;
use zql_core::i18n::{Locale, current_locale, en_plural};

zql_core::define_messages! {
    /// Static trilingual message keys for `mcp.rs`.
    pub enum McpMsg {
        ServiceDisabled => (
            "MCP 服务当前已禁用。",
            "MCP 服務目前已停用。",
            "MCP service is currently disabled."
        ),
        MissingApiKey => (
            "缺少 MCP Bearer API Key。",
            "缺少 MCP Bearer API Key。",
            "Missing MCP Bearer API key."
        ),
        InvalidApiKeyOrDisabled => (
            "MCP API Key 无效或对应代理已禁用。",
            "MCP API Key 無效或對應的代理程式已停用。",
            "Invalid MCP API key or the agent is disabled."
        ),
        MissingSessionHeader => (
            "缺少 Mcp-Session-Id 请求头，请先执行 initialize 建立会话。",
            "缺少 Mcp-Session-Id 請求標頭，請先執行 initialize 建立工作階段。",
            "Missing Mcp-Session-Id header. Call initialize first to establish a session."
        ),
        GetOnlySse => (
            "GET /mcp 仅支持 Accept: text/event-stream 的 SSE 会话流协商，普通 JSON-RPC 请求请使用 POST /mcp。",
            "GET /mcp 僅支援 Accept: text/event-stream 的 SSE 工作階段串流協商，一般 JSON-RPC 請求請使用 POST /mcp。",
            "GET /mcp only supports SSE stream negotiation with Accept: text/event-stream. Use POST /mcp for JSON-RPC requests."
        ),
        SelfMetadataForbidden => (
            "禁止通过 MCP 连接 ZQL 应用自身的内部元数据库或密钥目录。",
            "禁止透過 MCP 連線至 ZQL 應用程式自身的內部中繼資料庫或金鑰目錄。",
            "Connecting via MCP to ZQL's own internal metadata database or secrets directory is forbidden."
        ),
        StaleSchemaObjectSource => (
            "对象源码版本已发生变化，请重新读取后再操作。",
            "物件原始碼版本已變更，請重新讀取後再操作。",
            "Schema object source version has changed. Reload before retrying."
        ),
        ScriptPollCancelled => (
            "MCP 脚本状态轮询已被取消。",
            "MCP 指令碼狀態輪詢已取消。",
            "MCP script status polling was cancelled."
        ),
        ProdOperateDenied => (
            "当前 MCP 代理禁止操作生产环境连接。",
            "目前的 MCP 代理程式禁止操作正式環境連線。",
            "Current MCP agent is not allowed to operate on production connections."
        ),
        ProdCreateDenied => (
            "当前 MCP 代理禁止创建生产环境连接。",
            "目前的 MCP 代理程式禁止建立正式環境連線。",
            "Current MCP agent is not allowed to create production connections."
        ),
        ReadonlyDowngradeForbidden => (
            "MCP 禁止将只读连接修改为可写连接。",
            "MCP 禁止將唯讀連線修改為可寫入連線。",
            "MCP cannot change a read-only connection to writable."
        ),
        ProdDowngradeForbidden => (
            "MCP 禁止将生产环境连接降级为非生产环境。",
            "MCP 禁止將正式環境連線降級為非正式環境。",
            "MCP cannot downgrade a production connection to a non-production environment."
        ),
        PasswordRequiredOnUrlOrUserChange => (
            "通过 MCP 修改 jdbcUrl 或 username 时必须重新提供 password。",
            "透過 MCP 修改 jdbcUrl 或 username 時必須重新提供 password。",
            "Password must be provided again when changing jdbcUrl or username via MCP."
        ),
        ProdUpdateDenied => (
            "当前 MCP 代理禁止修改生产环境连接。",
            "目前的 MCP 代理程式禁止修改正式環境連線。",
            "Current MCP agent is not allowed to modify production connections."
        ),
    }
}

pub fn format_origin_not_allowed(origin: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("来源 Origin「{origin}」未在 MCP 允许列表中。"),
        Locale::ZhTw => format!("來源 Origin「{origin}」未在 MCP 允許清單中。"),
        Locale::En => format!("Origin \"{origin}\" is not in the MCP allowed list."),
    }
}

pub fn format_agent_conn_unauthorized(agent_id: &str, connection_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MCP 代理「{agent_id}」未获授权访问连接 #{connection_id}。"),
        Locale::ZhTw => format!("MCP 代理程式「{agent_id}」未獲授權存取連線 #{connection_id}。"),
        Locale::En => {
            format!("MCP agent \"{agent_id}\" is not authorized to access connection #{connection_id}.")
        }
    }
}

pub fn format_agent_conn_level_insufficient(
    agent_id: &str,
    connection_id: i64,
    granted: McpAccessLevel,
    required: McpAccessLevel,
) -> String {
    match current_locale() {
        Locale::ZhCn => format!(
            "MCP 代理「{agent_id}」对连接 #{connection_id} 的权限为 {granted:?}，需要 {required:?}。"
        ),
        Locale::ZhTw => format!(
            "MCP 代理程式「{agent_id}」對連線 #{connection_id} 的權限為 {granted:?}，需要 {required:?}。"
        ),
        Locale::En => format!(
            "MCP agent \"{agent_id}\" has {granted:?} access on connection #{connection_id}, but {required:?} is required."
        ),
    }
}

pub fn format_agent_prod_denied(agent_id: &str, connection_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MCP 代理「{agent_id}」禁止访问生产环境连接「{connection_name}」。"),
        Locale::ZhTw => format!("MCP 代理程式「{agent_id}」禁止存取正式環境連線「{connection_name}」。"),
        Locale::En => format!(
            "MCP agent \"{agent_id}\" is not allowed to access production connection \"{connection_name}\"."
        ),
    }
}

pub fn format_agent_conn_mgmt_denied(agent_id: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MCP 代理「{agent_id}」未开启连接管理权限。"),
        Locale::ZhTw => format!("MCP 代理程式「{agent_id}」未開啟連線管理權限。"),
        Locale::En => {
            format!("MCP agent \"{agent_id}\" does not have connection management permission enabled.")
        }
    }
}

pub fn format_sql_too_long(max_chars: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("SQL 长度超过 MCP 限制（上限 {max_chars} 字符）。"),
        Locale::ZhTw => format!("SQL 長度超過 MCP 限制（上限 {max_chars} 個字元）。"),
        Locale::En => {
            let unit = en_plural(max_chars, "character", "characters");
            format!("SQL length exceeds the MCP limit ({max_chars} {unit} max).")
        }
    }
}

pub fn format_missing_required_int(key: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("缺少必填整数字段 `{key}`。"),
        Locale::ZhTw => format!("缺少必填整數欄位 `{key}`。"),
        Locale::En => format!("Missing required integer field `{key}`."),
    }
}

pub fn format_missing_required_str(key: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("缺少必填字符串字段 `{key}`。"),
        Locale::ZhTw => format!("缺少必填字串欄位 `{key}`。"),
        Locale::En => format!("Missing required string field `{key}`."),
    }
}

pub fn format_truncation_max_cells(max_cells: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("达到 MCP 单元格上限 ({max_cells})"),
        Locale::ZhTw => format!("已達 MCP 儲存格上限 ({max_cells})"),
        Locale::En => {
            let unit = en_plural(max_cells, "cell", "cells");
            format!("Reached MCP cell limit ({max_cells} {unit})")
        }
    }
}

pub fn format_truncation_max_cell_chars(max_cell_chars: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("部分单元格超过上限 ({max_cell_chars} 字符) 已截断"),
        Locale::ZhTw => format!("部分儲存格超過上限 ({max_cell_chars} 個字元) 已截斷"),
        Locale::En => {
            let unit = en_plural(max_cell_chars, "character", "characters");
            format!("Some cells exceeded the limit ({max_cell_chars} {unit}) and were truncated")
        }
    }
}

pub fn format_truncation_max_text_chars(max_text_chars: usize) -> String {
    match current_locale() {
        Locale::ZhCn => format!("达到 MCP 结果文本上限 ({max_text_chars} 字符)"),
        Locale::ZhTw => format!("已達 MCP 結果文字上限 ({max_text_chars} 個字元)"),
        Locale::En => {
            let unit = en_plural(max_text_chars, "character", "characters");
            format!("Reached MCP result text limit ({max_text_chars} {unit})")
        }
    }
}

pub fn format_export_size_exceeded(bytes: usize, max_kb: i32) -> String {
    match current_locale() {
        Locale::ZhCn => format!("导出结果大小（{bytes} 字节）超过 MCP 上限（{max_kb} KB）。"),
        Locale::ZhTw => format!("匯出結果大小（{bytes} 位元組）超過 MCP 上限（{max_kb} KB）。"),
        Locale::En => {
            let unit = en_plural(bytes, "byte", "bytes");
            format!("Export size ({bytes} {unit}) exceeds the MCP limit ({max_kb} KB).")
        }
    }
}

pub fn format_invalid_transaction_mode(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 transactionMode「{other}」（支持 AUTOCOMMIT | BATCH | SCRIPT）。"),
        Locale::ZhTw => format!("無效的 transactionMode「{other}」（支援 AUTOCOMMIT | BATCH | SCRIPT）。"),
        Locale::En => format!("Invalid transactionMode \"{other}\" (expected AUTOCOMMIT | BATCH | SCRIPT)."),
    }
}

pub fn format_invalid_eof_action(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 endOfFileAction「{other}」（支持 COMMIT | ROLLBACK）。"),
        Locale::ZhTw => format!("無效的 endOfFileAction「{other}」（支援 COMMIT | ROLLBACK）。"),
        Locale::En => format!("Invalid endOfFileAction \"{other}\" (expected COMMIT | ROLLBACK)."),
    }
}

pub fn format_agent_script_query_denied(agent_id: &str, task_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MCP 代理「{agent_id}」无权查询非本代理提交的脚本任务 #{task_id}。"),
        Locale::ZhTw => format!("MCP 代理程式「{agent_id}」無權查詢非本代理程式提交的指令碼任務 #{task_id}。"),
        Locale::En => format!(
            "MCP agent \"{agent_id}\" is not allowed to query script task #{task_id} submitted by another agent."
        ),
    }
}

pub fn format_agent_script_cancel_denied(agent_id: &str, task_id: i64) -> String {
    match current_locale() {
        Locale::ZhCn => format!("MCP 代理「{agent_id}」无权取消非本代理提交的脚本任务 #{task_id}。"),
        Locale::ZhTw => format!("MCP 代理程式「{agent_id}」無權取消非本代理程式提交的指令碼任務 #{task_id}。"),
        Locale::En => format!(
            "MCP agent \"{agent_id}\" is not allowed to cancel script task #{task_id} submitted by another agent."
        ),
    }
}

pub fn format_unsupported_db_type(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的 dbType「{raw}」。"),
        Locale::ZhTw => format!("不支援的 dbType「{raw}」。"),
        Locale::En => format!("Unsupported dbType \"{raw}\"."),
    }
}

pub fn format_unsupported_driver_mode(raw: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的 driverMode「{raw}」。"),
        Locale::ZhTw => format!("不支援的 driverMode「{raw}」。"),
        Locale::En => format!("Unsupported driverMode \"{raw}\"."),
    }
}

pub fn format_create_prod_confirm_required(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("创建生产连接「{name}」需要传入 productionConfirmation=\"{name}\"。")
        }
        Locale::ZhTw => {
            format!("建立正式環境連線「{name}」需要傳入 productionConfirmation=\"{name}\"。")
        }
        Locale::En => format!(
            "Creating production connection \"{name}\" requires productionConfirmation=\"{name}\"."
        ),
    }
}

pub fn format_update_prod_confirm_required(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("修改或提升为生产连接「{name}」需要传入 productionConfirmation=\"{name}\"。")
        }
        Locale::ZhTw => {
            format!("修改或提升為正式環境連線「{name}」需要傳入 productionConfirmation=\"{name}\"。")
        }
        Locale::En => format!(
            "Modifying or promoting production connection \"{name}\" requires productionConfirmation=\"{name}\"."
        ),
    }
}

pub fn format_delete_confirm_mismatch(name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("删除连接需要 confirmName 与连接名「{name}」完全一致。"),
        Locale::ZhTw => format!("刪除連線需要 confirmName 與連線名稱「{name}」完全一致。"),
        Locale::En => {
            format!("Deleting the connection requires confirmName to exactly match \"{name}\".")
        }
    }
}

pub fn format_unknown_tool(unknown: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("未知的 MCP 工具「{unknown}」。"),
        Locale::ZhTw => format!("未知的 MCP 工具「{unknown}」。"),
        Locale::En => format!("Unknown MCP tool \"{unknown}\"."),
    }
}

pub fn format_unsupported_object_kind(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("不支持的对象类型「{other}」。"),
        Locale::ZhTw => format!("不支援的物件類型「{other}」。"),
        Locale::En => format!("Unsupported object kind \"{other}\"."),
    }
}

pub fn format_invalid_object_key(key: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的 objectKey「{key}」（格式应为 KIND:SCHEMA:NAME）。"),
        Locale::ZhTw => format!("無效的 objectKey「{key}」（格式應為 KIND:SCHEMA:NAME）。"),
        Locale::En => format!("Invalid objectKey \"{key}\" (expected format KIND:SCHEMA:NAME)."),
    }
}

pub fn format_invalid_environment(other: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("无效的环境名称「{other}」（支持 dev | test | prod）。"),
        Locale::ZhTw => format!("無效的環境名稱「{other}」（支援 dev | test | prod）。"),
        Locale::En => format!("Invalid environment \"{other}\" (expected dev | test | prod)."),
    }
}
