//! Trilingual message catalog (`zh-CN` / `zh-TW` / `en`) for `zql-client`.

use zql_core::i18n::{Locale, current_locale};

zql_core::define_messages! {
    pub enum ClientMsg {
        NativeHttpTransportNotEnabled => (
            "原生 HTTP 客户端传输层未启用（请启用 zql-client 的 http-native 特性或在浏览器 WASM 环境运行）。",
            "原生 HTTP 用戶端傳輸層未啟用（請啟用 zql-client 的 http-native 特性或在瀏覽器 WASM 環境執行）。",
            "Native HTTP transport is not enabled (enable the `http-native` feature on `zql-client` or run in WebAssembly)."
        ),
        BrowserWindowUnavailable => (
            "当前运行环境缺少浏览器 Window 或 Document 对象。",
            "目前執行環境缺少瀏覽器 Window 或 Document 物件。",
            "Browser Window or Document object is unavailable in the current runtime."
        ),
        BrowserApiUnavailable => (
            "当前非浏览器运行环境不支持 Web 平台桥接调用。",
            "目前非瀏覽器執行環境不支援 Web 平台橋接呼叫。",
            "Web platform bridge APIs are unavailable outside a browser WebAssembly runtime."
        ),
        WebDirectoryPickerUnsupported => (
            "浏览器环境不支持选择本机目录。",
            "瀏覽器環境不支援選擇本機目錄。",
            "Selecting a local directory is not supported in a web browser."
        ),
        DesktopOnlyJreDirectory => (
            "从本机目录导入 JRE 仅支持桌面端，浏览器请上传 JRE 压缩包。",
            "從本機目錄匯入 JRE 僅支援桌面端，瀏覽器請上傳 JRE 壓縮檔。",
            "Importing a local JRE directory is only supported on desktop; upload a JRE archive in the browser."
        ),
        FileBytesRequiredOnWeb => (
            "浏览器环境上传文件需要内存字节内容，不支持直接读取本机文件路径。",
            "瀏覽器環境上傳檔案需要記憶體位元組內容，不支援直接讀取本機檔案路徑。",
            "Browser uploads require in-memory file bytes rather than a local filesystem path."
        ),
        LocalExportUnsupportedOnWeb => (
            "浏览器环境不支持直接写入本机文件路径，请使用浏览器下载目标。",
            "瀏覽器環境不支援直接寫入本機檔案路徑，請使用瀏覽器下載目標。",
            "Direct local file export is not supported in a web browser; use browser download instead."
        ),
        LocalFileReadUnsupported => (
            "当前运行环境不支持直接读取本机文件路径。",
            "目前執行環境不支援直接讀取本機檔案路徑。",
            "Reading local filesystem paths directly is not supported in the current runtime."
        ),
        OperationNotSupported => (
            "当前客户端实现不支持该操作。",
            "目前用戶端實作不支援此操作。",
            "This operation is not supported by the current client implementation."
        ),
        ClipboardInsecureContext => (
            "当前页面非安全上下文（需 HTTPS 或 localhost），浏览器剪贴板 API 不可用。",
            "目前頁面非安全上下文（需 HTTPS 或 localhost），瀏覽器剪貼簿 API 不可用。",
            "Browser clipboard API requires a secure context (HTTPS or localhost)."
        ),
        BackupHistoryNotFound => (
            "未找到对应的备份历史记录。",
            "找不到對應的備份歷史記錄。",
            "Backup history record not found."
        ),
        ScheduledQueryRunNotFound => (
            "未找到对应的定时查询执行记录。",
            "找不到對應的排程查詢執行記錄。",
            "Scheduled query run record not found."
        ),
        RestorePlanMissing => (
            "恢复预检未返回有效计划令牌，请先完成恢复预检。",
            "還原預檢未傳回有效計畫權杖，請先完成還原預檢。",
            "Restore preflight did not yield a valid plan token; run preflight first."
        ),
        EmptyResponseBody => (
            "服务端返回空响应体，无法解析结果。",
            "伺服端傳回空回應內容，無法解析結果。",
            "Server returned an empty response body."
        ),
    }
}

#[cfg(any(target_family = "wasm", feature = "http-native", test))]
pub(crate) fn format_network_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("网络请求失败：{detail}"),
        Locale::ZhTw => format!("網路請求失敗：{detail}"),
        Locale::En => format!("Network request failed: {detail}"),
    }
}

pub(crate) fn format_http_status_error(status: u16, detail: &str) -> String {
    let trimmed = detail.trim();
    if trimmed.is_empty() {
        match current_locale() {
            Locale::ZhCn => format!("服务端返回异常状态码 HTTP {status}。"),
            Locale::ZhTw => format!("伺服端傳回異常狀態碼 HTTP {status}。"),
            Locale::En => format!("Server returned HTTP error status {status}."),
        }
    } else {
        match current_locale() {
            Locale::ZhCn => format!("服务端返回 HTTP {status}：{trimmed}"),
            Locale::ZhTw => format!("伺服端傳回 HTTP {status}：{trimmed}"),
            Locale::En => format!("Server returned HTTP {status}: {trimmed}"),
        }
    }
}

pub(crate) fn format_invalid_json_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("解析服务端响应 JSON 失败：{detail}"),
        Locale::ZhTw => format!("解析伺服端回應 JSON 失敗：{detail}"),
        Locale::En => format!("Failed to parse server JSON response: {detail}"),
    }
}

#[cfg(any(target_family = "wasm", test))]
pub(crate) fn format_clipboard_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取浏览器剪贴板失败：{detail}"),
        Locale::ZhTw => format!("讀取瀏覽器剪貼簿失敗：{detail}"),
        Locale::En => format!("Failed to read browser clipboard: {detail}"),
    }
}

#[cfg(any(target_family = "wasm", test))]
pub(crate) fn format_file_pick_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读取浏览器所选文件失败：{detail}"),
        Locale::ZhTw => format!("讀取瀏覽器所選檔案失敗：{detail}"),
        Locale::En => format!("Failed to read selected browser file: {detail}"),
    }
}

#[cfg(any(target_family = "wasm", test))]
pub(crate) fn format_browser_download_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("触发浏览器文件下载失败：{detail}"),
        Locale::ZhTw => format!("觸發瀏覽器檔案下載失敗：{detail}"),
        Locale::En => format!("Failed to trigger browser file download: {detail}"),
    }
}

#[cfg(any(not(target_family = "wasm"), test))]
pub(crate) fn format_local_file_io_error(detail: impl std::fmt::Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("读写本地文件失败：{detail}"),
        Locale::ZhTw => format!("讀寫本機檔案失敗：{detail}"),
        Locale::En => format!("Local file I/O failed: {detail}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::{assert_messages_valid, contains_cjk, with_locale};

    #[test]
    fn client_dictionary_is_valid_across_all_locales() {
        assert_messages_valid(ClientMsg::ALL, ClientMsg::get);
        with_locale(Locale::En, || {
            for sample in [
                format_network_error("timeout"),
                format_http_status_error(502, "bad gateway"),
                format_http_status_error(500, ""),
                format_invalid_json_error("eof"),
                format_clipboard_error("denied"),
                format_file_pick_error("aborted"),
                format_browser_download_error("blob"),
                format_local_file_io_error("permission denied"),
            ] {
                assert!(
                    !contains_cjk(&sample),
                    "English formatted message leaked CJK: {sample}"
                );
            }
        });
    }
}
