//! Trilingual messages, formatters, and `--lang`/`ZQL_LANG` resolution for `zql-web`,
//! static hosting fallback, and scheduler bootstrap validation.

use std::ffi::OsString;
use std::fmt::Display;
use zql_core::i18n::{Locale, current_locale};

use super::ZQL_LANG_ENV;

zql_core::define_messages! {
    /// Static trilingual message keys for `web_static.rs`, `scheduler.rs`, and `bin/zql-web.rs`.
    pub enum WebMsg {
        ApiPathNotFound => (
            "接口路径不存在。",
            "介面路徑不存在。",
            "API endpoint not found."
        ),
        StaticDirNotFound => (
            "配置的静态前端目录不存在。",
            "設定的靜態前端目錄不存在。",
            "Configured static frontend directory does not exist."
        ),
        AdminPasswordTooShort => (
            "ZQL_ADMIN_PASSWORD 长度不能少于 12 个字符。",
            "ZQL_ADMIN_PASSWORD 長度不能少於 12 個字元。",
            "ZQL_ADMIN_PASSWORD must be at least 12 characters long."
        ),
        AdminUsernameInvalid => (
            "ZQL_ADMIN_USERNAME 仅允许字母、数字及 `._-`，长度 1-120。",
            "ZQL_ADMIN_USERNAME 僅允許字母、數字及 `._-`，長度 1-120。",
            "ZQL_ADMIN_USERNAME must be 1-120 characters and contain only letters, digits, or `._-`."
        ),
        MasterKeyEmpty => (
            "主密钥不能为空，请通过 --key、--key-env 或标准输入提供。",
            "主金鑰不能為空，請透過 --key、--key-env 或標準輸入提供。",
            "Master key cannot be empty. Provide it via --key, --key-env, or stdin."
        ),

        // ── `zql-web` CLI help descriptions ─────────────────────────────────
        CliAbout => (
            "ZQL 独立 Web 服务端与离线密钥治理工具",
            "ZQL 獨立 Web 伺服器與離線金鑰治理工具",
            "ZQL standalone Web server and offline key governance tool"
        ),
        ArgHostHelp => (
            "监听主机地址（默认读 ZQL_SERVER_HOST 或 127.0.0.1）",
            "監聽主機位址（預設讀取 ZQL_SERVER_HOST 或 127.0.0.1）",
            "Listen host address (defaults to ZQL_SERVER_HOST or 127.0.0.1)"
        ),
        ArgPortHelp => (
            "监听端口（默认读 ZQL_SERVER_PORT 或 8080）",
            "監聽連接埠（預設讀取 ZQL_SERVER_PORT 或 8080）",
            "Listen port (defaults to ZQL_SERVER_PORT or 8080)"
        ),
        ArgHomeHelp => (
            "ZQL 数据目录（默认读 ZQL_HOME）",
            "ZQL 資料目錄（預設讀取 ZQL_HOME）",
            "ZQL data directory (defaults to ZQL_HOME)"
        ),
        ArgStaticDirHelp => (
            "自定义静态前端目录（默认读 ZQL_WEB_STATIC_DIR）",
            "自訂靜態前端目錄（預設讀取 ZQL_WEB_STATIC_DIR）",
            "Custom static frontend directory (defaults to ZQL_WEB_STATIC_DIR)"
        ),
        ArgWriteCliEndpointHelp => (
            "启动时写入 cli-endpoint.json（独立 Web 模式默认关闭）",
            "啟動時寫入 cli-endpoint.json（獨立 Web 模式預設關閉）",
            "Write cli-endpoint.json on startup (disabled by default in standalone Web mode)"
        ),
        ArgLangHelp => (
            "显示语言：zh-CN | zh-TW | en | system（默认读 ZQL_LANG，兜底 en）",
            "顯示語言：zh-CN | zh-TW | en | system（預設讀取 ZQL_LANG，備援為 en）",
            "Display language: zh-CN | zh-TW | en | system (defaults to ZQL_LANG, fallback en)"
        ),
        CmdServeAbout => (
            "启动独立 Web 服务端（默认命令）",
            "啟動獨立 Web 伺服器（預設命令）",
            "Start the standalone Web server (default command)"
        ),
        ServeArgHostHelp => (
            "覆盖监听主机地址",
            "覆寫監聽主機位址",
            "Override listen host address"
        ),
        ServeArgPortHelp => (
            "覆盖监听端口",
            "覆寫監聽連接埠",
            "Override listen port"
        ),
        ServeArgHomeHelp => (
            "覆盖 ZQL 数据目录",
            "覆寫 ZQL 資料目錄",
            "Override ZQL data directory"
        ),
        ServeArgStaticDirHelp => (
            "覆盖自定义静态前端目录",
            "覆寫自訂靜態前端目錄",
            "Override custom static frontend directory"
        ),
        ServeArgWriteCliEndpointHelp => (
            "启动时写入 cli-endpoint.json",
            "啟動時寫入 cli-endpoint.json",
            "Write cli-endpoint.json on startup"
        ),
        CmdCryptoKeyAbout => (
            "主密钥离线运维命令",
            "主金鑰離線維運命令",
            "Offline master key operations"
        ),
        CmdCryptoKeyAdoptAbout => (
            "接管并验证外部主密钥，写入本地密钥文件与系统钥匙串",
            "接管並驗證外部主金鑰，寫入本機金鑰檔案與系統鑰匙圈",
            "Adopt and verify an external master key, saving it to the local key file and system keychain"
        ),
        AdoptArgKeyHelp => (
            "直接传入主密钥材料（生产环境建议优先使用 --key-env 或 stdin）",
            "直接傳入主金鑰材料（正式環境建議優先使用 --key-env 或 stdin）",
            "Pass master key material directly (prefer --key-env or stdin in production)"
        ),
        AdoptArgKeyEnvHelp => (
            "从指定环境变量读取主密钥材料（例如 ZQL_MASTER_KEY）",
            "從指定環境變數讀取主金鑰材料（例如 ZQL_MASTER_KEY）",
            "Read master key material from an environment variable (e.g. ZQL_MASTER_KEY)"
        ),
        AdoptArgKeyFileHelp => (
            "目标密钥文件路径（默认 <ZQL_HOME>/secrets/zql-master.key）",
            "目標金鑰檔案路徑（預設 <ZQL_HOME>/secrets/zql-master.key）",
            "Target key file path (defaults to <ZQL_HOME>/secrets/zql-master.key)"
        ),
        AdoptArgHomeHelp => (
            "指定 ZQL 数据目录（默认读 ZQL_HOME）",
            "指定 ZQL 資料目錄（預設讀取 ZQL_HOME）",
            "ZQL data directory (defaults to ZQL_HOME)"
        ),
        AdoptArgNoVerifyHelp => (
            "跳过现有数据库密文解密验证",
            "略過現有資料庫密文解密驗證",
            "Skip decryption verification against existing database ciphertexts"
        ),
    }
}

pub fn format_env_var_unreadable(env_name: &str) -> String {
    match current_locale() {
        Locale::ZhCn => format!("环境变量 `{env_name}` 未设置或不可读取。"),
        Locale::ZhTw => format!("環境變數 `{env_name}` 未設定或無法讀取。"),
        Locale::En => format!("Environment variable `{env_name}` is not set or unreadable."),
    }
}

pub fn format_read_master_key_stdin_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("从标准输入读取主密钥失败：{err}"),
        Locale::ZhTw => format!("從標準輸入讀取主金鑰失敗：{err}"),
        Locale::En => format!("Failed to read master key from stdin: {err}"),
    }
}

pub fn format_serialize_adopt_report_failed(err: impl Display) -> String {
    match current_locale() {
        Locale::ZhCn => format!("序列化主密钥接管结果失败：{err}"),
        Locale::ZhTw => format!("序列化主金鑰接管結果失敗：{err}"),
        Locale::En => format!("Failed to serialize master key adoption report: {err}"),
    }
}

pub fn format_invalid_listen_host(host: &str) -> String {
    match current_locale() {
        Locale::ZhCn => {
            format!("无效的监听地址「{host}」，请使用 IPv4/IPv6 地址（如 0.0.0.0 或 127.0.0.1）。")
        }
        Locale::ZhTw => {
            format!(
                "無效的監聽位址「{host}」，請使用 IPv4/IPv6 位址（例如 0.0.0.0 或 127.0.0.1）。"
            )
        }
        Locale::En => {
            format!(
                "Invalid listen host \"{host}\". Use an IPv4 or IPv6 address (e.g. 0.0.0.0 or 127.0.0.1)."
            )
        }
    }
}

/// Prescan raw CLI arguments for `--lang <VAL>` or `--lang=<VAL>` before clap parses `--help`.
pub fn prescan_lang_arg(args: &[OsString]) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        let Some(text) = arg.to_str() else {
            continue;
        };
        if text == "--" {
            break;
        }
        if text == "--lang" {
            return iter.next().and_then(|v| v.to_str()).map(ToOwned::to_owned);
        }
        if let Some(val) = text.strip_prefix("--lang=") {
            return Some(val.to_owned());
        }
    }
    None
}

/// Resolve `zql-web` CLI locale from `--lang` and `ZQL_LANG`, defaulting to `Locale::En`.
pub fn resolve_web_cli_locale_with(lang_arg: Option<&str>, env_lang: Option<&str>) -> Locale {
    let parse_one = |raw: &str| -> Option<Locale> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("system")
            || trimmed.eq_ignore_ascii_case("auto")
        {
            return None;
        }
        Some(Locale::from_bcp47_tag(trimmed).unwrap_or(Locale::En))
    };

    if let Some(raw) = lang_arg
        && let Some(loc) = parse_one(raw)
    {
        return loc;
    }
    if let Some(raw) = env_lang
        && let Some(loc) = parse_one(raw)
    {
        return loc;
    }
    Locale::En
}

/// Resolve `zql-web` CLI locale from raw `args_os()` and `ZQL_LANG`, defaulting to `Locale::En`.
pub fn resolve_web_cli_locale(args: &[OsString]) -> Locale {
    let cli_lang = prescan_lang_arg(args);
    let env_lang = std::env::var(ZQL_LANG_ENV).ok();
    resolve_web_cli_locale_with(cli_lang.as_deref(), env_lang.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_cli_locale_resolution_defaults_to_english_and_honors_priority() {
        assert_eq!(resolve_web_cli_locale_with(None, None), Locale::En);
        assert_eq!(
            resolve_web_cli_locale_with(None, Some("zh-CN")),
            Locale::ZhCn
        );
        assert_eq!(
            resolve_web_cli_locale_with(None, Some("zh-TW")),
            Locale::ZhTw
        );
        assert_eq!(resolve_web_cli_locale_with(None, Some("fr-FR")), Locale::En);
        assert_eq!(
            resolve_web_cli_locale_with(Some("zh-TW"), Some("zh-CN")),
            Locale::ZhTw
        );
        assert_eq!(
            resolve_web_cli_locale_with(Some("system"), Some("zh-CN")),
            Locale::ZhCn
        );
        assert_eq!(
            resolve_web_cli_locale_with(Some("ja-JP"), Some("zh-CN")),
            Locale::En
        );

        let args1: Vec<OsString> = vec![
            "zql-web".into(),
            "--lang".into(),
            "zh-TW".into(),
            "--help".into(),
        ];
        assert_eq!(prescan_lang_arg(&args1).as_deref(), Some("zh-TW"));
        let args2: Vec<OsString> = vec!["zql-web".into(), "--lang=zh-CN".into()];
        assert_eq!(prescan_lang_arg(&args2).as_deref(), Some("zh-CN"));
    }
}
