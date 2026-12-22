//! MCP 客户端生态扩展、本机安装状态自动探测与安全合并一键配置引擎。
//!
//! 覆盖 Codex CLI、Antigravity (Desktop / CLI)、DeepSeek Harness (DSH)、
//! Claude Code、Claude Desktop、Cursor、Windsurf、VS Code、Gemini CLI 与通用 Streamable HTTP。
//! 所有写盘操作均严格遵循「合并更新 zql 节点 → 备份 .zql.bak → 临时文件原子替换」，
//! 绝不覆盖用户既有的其他 MCP Server 或无关配置项。

use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const DSH_BEGIN_MARKER: &str = "# BEGIN ZQL MCP";
const DSH_END_MARKER: &str = "# END ZQL MCP";

/// 支持的 MCP 客户端接入类型（覆盖主流 CLI / IDE Agent 与通用 Streamable HTTP）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum McpClientGuideKind {
    CodexCli,
    AntigravityDesktop,
    AntigravityCli,
    Dsh,
    ClaudeCode,
    ClaudeDesktop,
    Cursor,
    Windsurf,
    VsCode,
    GeminiCli,
    GenericHttp,
}

impl McpClientGuideKind {
    /// 全部客户端（含通用 HTTP 模板）。
    pub const ALL: &'static [Self] = &[
        Self::CodexCli,
        Self::AntigravityDesktop,
        Self::AntigravityCli,
        Self::Dsh,
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Cursor,
        Self::Windsurf,
        Self::VsCode,
        Self::GeminiCli,
        Self::GenericHttp,
    ];

    /// 支持本机自动检测与一键写入配置文件的 Agent 客户端。
    pub const AUTO_CONFIGURABLE: &'static [Self] = &[
        Self::CodexCli,
        Self::AntigravityDesktop,
        Self::AntigravityCli,
        Self::Dsh,
        Self::ClaudeCode,
        Self::ClaudeDesktop,
        Self::Cursor,
        Self::Windsurf,
        Self::VsCode,
        Self::GeminiCli,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::CodexCli => "Codex CLI",
            Self::AntigravityDesktop => "Antigravity (AGY Desktop)",
            Self::AntigravityCli => "Antigravity CLI (agy)",
            Self::Dsh => "DeepSeek Harness (dsh)",
            Self::ClaudeCode => "Claude Code",
            Self::ClaudeDesktop => "Claude Desktop",
            Self::Cursor => "Cursor",
            Self::Windsurf => "Windsurf",
            Self::VsCode => "VS Code / Copilot",
            Self::GeminiCli => "Gemini CLI",
            Self::GenericHttp => "通用 Streamable HTTP",
        }
    }

    pub fn default_agent_id(self) -> &'static str {
        match self {
            Self::CodexCli => "codex",
            Self::AntigravityDesktop => "antigravity",
            Self::AntigravityCli => "agy-cli",
            Self::Dsh => "dsh",
            Self::ClaudeCode => "claude-code",
            Self::ClaudeDesktop => "claude-desktop",
            Self::Cursor => "cursor",
            Self::Windsurf => "windsurf",
            Self::VsCode => "vscode",
            Self::GeminiCli => "gemini-cli",
            Self::GenericHttp => "http-client",
        }
    }

    pub fn format_badge(self) -> &'static str {
        match self {
            Self::CodexCli => "TOML",
            Self::Dsh => "YAML",
            Self::GenericHttp => "HTTP",
            _ => "JSON",
        }
    }

    pub fn editor_language(self) -> &'static str {
        match self {
            Self::CodexCli | Self::Dsh | Self::GenericHttp => "text",
            _ => "json",
        }
    }

    pub fn supports_auto_config(self) -> bool {
        !matches!(self, Self::GenericHttp)
    }

    fn json_root_key(self) -> &'static str {
        match self {
            Self::VsCode => "servers",
            _ => "mcpServers",
        }
    }
}

/// 配置文件中的 ZQL MCP 接入状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpClientConfigStatus {
    NotConfigured,
    ConfiguredCurrent,
    ConfiguredStale(String),
    InvalidConfig(String),
}

/// 单个 Agent 客户端的本机探测结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedMcpClient {
    pub kind: McpClientGuideKind,
    pub installed: bool,
    pub detected_via: Option<String>,
    pub config_path: PathBuf,
    pub status: McpClientConfigStatus,
}

/// 一键写入配置的结果回执。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpInstallReport {
    pub config_path: PathBuf,
    pub backup_path: Option<PathBuf>,
}

fn user_home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn dsh_home_dir(home: &Path) -> PathBuf {
    std::env::var_os("DSH_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"))
}

/// 解析 DeepSeek Harness (`dsh`) 目标 profile 的 `cordis.patch.yml` 路径。
/// 优先选用本机已存在的 `desktop` / `web` / `acp` profile，默认回退至 `desktop`。
pub fn resolve_dsh_patch_path(home: &Path) -> PathBuf {
    let profiles_dir = dsh_home_dir(home).join("profiles");
    for candidate in ["desktop", "web", "acp"] {
        let dir = profiles_dir.join(candidate);
        if dir.is_dir() {
            return dir.join("cordis.patch.yml");
        }
    }
    if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
        let mut names: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        names.sort();
        if let Some(first) = names.into_iter().next() {
            return first.join("cordis.patch.yml");
        }
    }
    profiles_dir.join("desktop").join("cordis.patch.yml")
}

/// 返回指定客户端在本机默认读取的 MCP 配置文件路径。
pub fn default_config_path_for_client(kind: McpClientGuideKind, home: &Path) -> PathBuf {
    match kind {
        McpClientGuideKind::CodexCli => home.join(".codex").join("config.toml"),
        McpClientGuideKind::AntigravityDesktop => {
            home.join(".gemini").join("antigravity").join("mcp_config.json")
        }
        McpClientGuideKind::AntigravityCli => {
            home.join(".gemini").join("config").join("mcp_config.json")
        }
        McpClientGuideKind::Dsh => resolve_dsh_patch_path(home),
        McpClientGuideKind::ClaudeCode => home.join(".claude.json"),
        McpClientGuideKind::ClaudeDesktop => {
            #[cfg(target_os = "macos")]
            {
                home.join("Library")
                    .join("Application Support")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            }
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                    .join("Claude")
                    .join("claude_desktop_config.json")
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                home.join(".config")
                    .join("Claude")
                    .join("claude_desktop_config.json")
            }
        }
        McpClientGuideKind::Cursor => home.join(".cursor").join("mcp.json"),
        McpClientGuideKind::Windsurf => {
            home.join(".codeium").join("windsurf").join("mcp_config.json")
        }
        McpClientGuideKind::VsCode => {
            #[cfg(target_os = "macos")]
            {
                home.join("Library")
                    .join("Application Support")
                    .join("Code")
                    .join("User")
                    .join("mcp.json")
            }
            #[cfg(target_os = "windows")]
            {
                std::env::var_os("APPDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join("AppData").join("Roaming"))
                    .join("Code")
                    .join("User")
                    .join("mcp.json")
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                home.join(".config").join("Code").join("User").join("mcp.json")
            }
        }
        McpClientGuideKind::GeminiCli => home.join(".gemini").join("settings.json"),
        McpClientGuideKind::GenericHttp => PathBuf::new(),
    }
}

fn find_executable_in_path(bin_name: &str, home: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(bin_name));
            #[cfg(windows)]
            {
                candidates.push(dir.join(format!("{bin_name}.exe")));
                candidates.push(dir.join(format!("{bin_name}.cmd")));
            }
        }
    }
    for extra in [
        home.join(".local").join("bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ] {
        candidates.push(extra.join(bin_name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn find_macos_app(app_names: &[&str], home: &Path) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let app_dirs = [PathBuf::from("/Applications"), home.join("Applications")];
        for dir in app_dirs {
            for name in app_names {
                let path = dir.join(name);
                if path.exists() {
                    return Some(path);
                }
            }
        }
    }
    let _ = (app_names, home);
    None
}

fn detect_installation(kind: McpClientGuideKind, home: &Path, config_path: &Path) -> Option<String> {
    match kind {
        McpClientGuideKind::CodexCli => find_executable_in_path("codex", home)
            .map(|p| format!("CLI: {}", p.display()))
            .or_else(|| {
                let dir = home.join(".codex");
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            }),
        McpClientGuideKind::AntigravityDesktop => {
            find_macos_app(&["Antigravity.app"], home)
                .map(|p| format!("应用: {}", p.display()))
                .or_else(|| {
                    let dir = home.join(".gemini").join("antigravity");
                    dir.is_dir().then(|| format!("目录: {}", dir.display()))
                })
        }
        McpClientGuideKind::AntigravityCli => find_executable_in_path("agy", home)
            .map(|p| format!("CLI: {}", p.display()))
            .or_else(|| {
                let dir = home.join(".gemini").join("antigravity-cli");
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            })
            .or_else(|| {
                config_path
                    .is_file()
                    .then(|| format!("配置: {}", config_path.display()))
            }),
        McpClientGuideKind::Dsh => find_executable_in_path("dsh", home)
            .map(|p| format!("CLI: {}", p.display()))
            .or_else(|| {
                find_macos_app(&["DeepSeek Harness.app"], home)
                    .map(|p| format!("应用: {}", p.display()))
            })
            .or_else(|| {
                let dir = dsh_home_dir(home);
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            }),
        McpClientGuideKind::ClaudeCode => find_executable_in_path("claude", home)
            .map(|p| format!("CLI: {}", p.display()))
            .or_else(|| {
                let dir = home.join(".claude");
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            })
            .or_else(|| {
                config_path
                    .is_file()
                    .then(|| format!("配置: {}", config_path.display()))
            }),
        McpClientGuideKind::ClaudeDesktop => find_macos_app(&["Claude.app"], home)
            .map(|p| format!("应用: {}", p.display()))
            .or_else(|| {
                config_path
                    .parent()
                    .filter(|p| p.is_dir())
                    .map(|p| format!("目录: {}", p.display()))
            }),
        McpClientGuideKind::Cursor => find_macos_app(&["Cursor.app"], home)
            .map(|p| format!("应用: {}", p.display()))
            .or_else(|| find_executable_in_path("cursor", home).map(|p| format!("CLI: {}", p.display())))
            .or_else(|| {
                let dir = home.join(".cursor");
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            }),
        McpClientGuideKind::Windsurf => find_macos_app(&["Windsurf.app"], home)
            .map(|p| format!("应用: {}", p.display()))
            .or_else(|| find_executable_in_path("windsurf", home).map(|p| format!("CLI: {}", p.display())))
            .or_else(|| {
                let dir = home.join(".codeium").join("windsurf");
                dir.is_dir().then(|| format!("目录: {}", dir.display()))
            }),
        McpClientGuideKind::VsCode => find_macos_app(&["Visual Studio Code.app"], home)
            .map(|p| format!("应用: {}", p.display()))
            .or_else(|| find_executable_in_path("code", home).map(|p| format!("CLI: {}", p.display())))
            .or_else(|| {
                config_path
                    .parent()
                    .filter(|p| p.is_dir())
                    .map(|p| format!("目录: {}", p.display()))
            }),
        McpClientGuideKind::GeminiCli => find_executable_in_path("gemini", home)
            .map(|p| format!("CLI: {}", p.display()))
            .or_else(|| {
                config_path
                    .is_file()
                    .then(|| format!("配置: {}", config_path.display()))
            }),
        McpClientGuideKind::GenericHttp => None,
    }
}

/// 构建 JSON 客户端的 `zql` MCP Server 对象值。
fn build_json_zql_entry(kind: McpClientGuideKind, endpoint_url: &str, api_key: &str) -> Value {
    let auth = format!("Bearer {api_key}");
    match kind {
        McpClientGuideKind::ClaudeDesktop
        | McpClientGuideKind::ClaudeCode
        | McpClientGuideKind::VsCode => json!({
            "type": "http",
            "url": endpoint_url,
            "headers": {
                "Authorization": auth
            }
        }),
        McpClientGuideKind::GeminiCli => json!({
            "httpUrl": endpoint_url,
            "headers": {
                "Authorization": auth
            }
        }),
        _ => json!({
            "url": endpoint_url,
            "headers": {
                "Authorization": auth
            }
        }),
    }
}

fn toml_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn yaml_double_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// 生成可直接复制的客户端接入配置片段（JSON / TOML / YAML / HTTP）。
pub fn build_mcp_client_guide_json(
    kind: McpClientGuideKind,
    endpoint_url: &str,
    api_key_placeholder: &str,
) -> String {
    let key = if api_key_placeholder.trim().is_empty() {
        "zql_mcp_YOUR_AGENT_KEY"
    } else {
        api_key_placeholder.trim()
    };
    match kind {
        McpClientGuideKind::CodexCli => format!(
            "[mcp_servers.zql]\nurl = \"{}\"\nhttp_headers = {{ Authorization = \"Bearer {}\" }}\n",
            toml_escape(endpoint_url),
            toml_escape(key)
        ),
        McpClientGuideKind::Dsh => format!(
            "- insert:\n    - id: mcp-zql\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        serverName: zql\n        transport: streamable-http\n        url: {}\n        headers:\n          Authorization: {}\n",
            yaml_double_quote(endpoint_url),
            yaml_double_quote(&format!("Bearer {key}"))
        ),
        McpClientGuideKind::GenericHttp => format!(
            "POST {endpoint_url}\nContent-Type: application/json\nAccept: application/json, text/event-stream\nAuthorization: Bearer {key}\n\n{{\n  \"jsonrpc\": \"2.0\",\n  \"id\": 1,\n  \"method\": \"initialize\",\n  \"params\": {{\n    \"protocolVersion\": \"2025-03-26\",\n    \"capabilities\": {{}},\n    \"clientInfo\": {{ \"name\": \"my-client\", \"version\": \"1.0.0\" }}\n  }}\n}}"
        ),
        _ => {
            let root_key = kind.json_root_key();
            let entry = build_json_zql_entry(kind, endpoint_url, key);
            let mut servers = Map::new();
            servers.insert("zql".to_string(), entry);
            let mut root = Map::new();
            root.insert(root_key.to_string(), Value::Object(servers));
            serde_json::to_string_pretty(&Value::Object(root)).unwrap_or_default()
        }
    }
}

/// 解析配置文件中已有的 `zql` MCP 端点状态。
pub fn inspect_client_config_status(
    kind: McpClientGuideKind,
    config_path: &Path,
    expected_endpoint_url: &str,
) -> McpClientConfigStatus {
    if !config_path.is_file() {
        return McpClientConfigStatus::NotConfigured;
    }
    let Ok(raw) = std::fs::read_to_string(config_path) else {
        return McpClientConfigStatus::InvalidConfig("无法读取配置文件".into());
    };
    if raw.trim().is_empty() {
        return McpClientConfigStatus::NotConfigured;
    }
    match kind {
        McpClientGuideKind::CodexCli => inspect_codex_toml_status(&raw, expected_endpoint_url),
        McpClientGuideKind::Dsh => inspect_dsh_yaml_status(&raw, expected_endpoint_url),
        McpClientGuideKind::GenericHttp => McpClientConfigStatus::NotConfigured,
        _ => inspect_json_status(&raw, kind.json_root_key(), expected_endpoint_url),
    }
}

fn compare_url(found_url: Option<&str>, expected: &str) -> McpClientConfigStatus {
    match found_url.map(str::trim).filter(|s| !s.is_empty()) {
        Some(u) if u.trim_end_matches('/') == expected.trim_end_matches('/') => {
            McpClientConfigStatus::ConfiguredCurrent
        }
        Some(u) => McpClientConfigStatus::ConfiguredStale(u.to_string()),
        None => McpClientConfigStatus::ConfiguredStale(String::new()),
    }
}

fn inspect_json_status(raw: &str, root_key: &str, expected: &str) -> McpClientConfigStatus {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => return McpClientConfigStatus::InvalidConfig(format!("JSON 解析失败：{e}")),
    };
    let Some(zql) = parsed
        .get(root_key)
        .and_then(Value::as_object)
        .and_then(|m| m.get("zql"))
        .and_then(Value::as_object)
    else {
        return McpClientConfigStatus::NotConfigured;
    };
    let found_url = zql
        .get("url")
        .or_else(|| zql.get("httpUrl"))
        .or_else(|| zql.get("serverUrl"))
        .and_then(Value::as_str);
    compare_url(found_url, expected)
}

fn is_toml_zql_header(trimmed: &str) -> bool {
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return false;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    inner == "mcp_servers.zql"
        || inner.starts_with("mcp_servers.zql.")
        || inner == "mcp_servers.\"zql\""
        || inner.starts_with("mcp_servers.\"zql\".")
}

fn inspect_codex_toml_status(raw: &str, expected: &str) -> McpClientConfigStatus {
    let mut in_zql = false;
    let mut found_section = false;
    let mut found_url: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_zql = is_toml_zql_header(trimmed);
            if in_zql {
                found_section = true;
            }
            continue;
        }
        if in_zql
            && let Some((k, v)) = trimmed.split_once('=')
            && k.trim() == "url"
        {
            let val = v.trim().trim_matches('"').trim_matches('\'');
            found_url = Some(val.to_string());
        }
    }
    if !found_section {
        return McpClientConfigStatus::NotConfigured;
    }
    compare_url(found_url.as_deref(), expected)
}

fn inspect_dsh_yaml_status(raw: &str, expected: &str) -> McpClientConfigStatus {
    let has_zql = raw.contains(DSH_BEGIN_MARKER)
        || raw
            .lines()
            .any(|l| l.trim() == "- id: mcp-zql" || l.trim() == "id: mcp-zql");
    if !has_zql {
        return McpClientConfigStatus::NotConfigured;
    }
    let mut in_zql = false;
    let mut found_url: Option<String> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == DSH_BEGIN_MARKER || trimmed == "- id: mcp-zql" || trimmed == "id: mcp-zql" {
            in_zql = true;
            continue;
        }
        if trimmed == DSH_END_MARKER {
            break;
        }
        if in_zql {
            if let Some(rest) = trimmed.strip_prefix("url:") {
                let val = rest.trim().trim_matches('"').trim_matches('\'');
                found_url = Some(val.to_string());
                break;
            }
            if trimmed.starts_with("- id:") && trimmed != "- id: mcp-zql" {
                break;
            }
        }
    }
    compare_url(found_url.as_deref(), expected)
}

/// 探测本机全部可自动配置的 MCP Agent 客户端。
pub fn detect_installed_clients(endpoint_url: &str) -> Vec<DetectedMcpClient> {
    let home = user_home_dir();
    detect_installed_clients_in_home(&home, endpoint_url)
}

pub fn detect_installed_clients_in_home(home: &Path, endpoint_url: &str) -> Vec<DetectedMcpClient> {
    let mut list: Vec<DetectedMcpClient> = McpClientGuideKind::AUTO_CONFIGURABLE
        .iter()
        .copied()
        .map(|kind| {
            let config_path = default_config_path_for_client(kind, home);
            let detected_via = detect_installation(kind, home, &config_path);
            let status = inspect_client_config_status(kind, &config_path, endpoint_url);
            let installed = detected_via.is_some()
                || !matches!(status, McpClientConfigStatus::NotConfigured);
            DetectedMcpClient {
                kind,
                installed,
                detected_via,
                config_path,
                status,
            }
        })
        .collect();

    // 已配置 / 已安装优先置顶展示，未检测到排在后面
    list.sort_by_key(|c| match (&c.status, c.installed) {
        (McpClientConfigStatus::ConfiguredCurrent, _) => 0,
        (McpClientConfigStatus::ConfiguredStale(_), _) => 1,
        (_, true) => 2,
        (_, false) => 3,
    });
    list
}

/// 安全合并 JSON 配置文件（仅写入/更新 `<root_key>.zql`，保留所有其他字段）。
pub fn merge_json_mcp_config(
    existing: &str,
    root_key: &str,
    entry: Value,
) -> Result<String, String> {
    let mut root: Value = if existing.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        serde_json::from_str(existing).map_err(|e| format!("现有 JSON 格式无效，已取消写入：{e}"))?
    };
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "现有 JSON 根节点不是对象，已取消写入".to_string())?;
    let servers = obj
        .entry(root_key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers_obj = servers
        .as_object_mut()
        .ok_or_else(|| format!("现有配置中的 `{root_key}` 不是 JSON 对象，已取消写入"))?;
    servers_obj.insert("zql".to_string(), entry);
    let mut out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

/// 安全移除 JSON 配置文件中的 `<root_key>.zql`（保留其他全部配置）。
pub fn remove_json_mcp_config(existing: &str, root_key: &str) -> Result<String, String> {
    if existing.trim().is_empty() {
        return Ok(String::new());
    }
    let mut root: Value =
        serde_json::from_str(existing).map_err(|e| format!("现有 JSON 格式无效：{e}"))?;
    if let Some(servers) = root
        .as_object_mut()
        .and_then(|o| o.get_mut(root_key))
        .and_then(Value::as_object_mut)
    {
        servers.remove("zql");
    }
    let mut out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    out.push('\n');
    Ok(out)
}

/// 安全合并 Codex `~/.codex/config.toml` 的 `[mcp_servers.zql]` 段落，保留所有注释与其他配置。
pub fn merge_codex_toml_mcp_config(existing: &str, endpoint_url: &str, api_key: &str) -> String {
    let stripped = remove_codex_toml_mcp_config(existing);
    let block = build_mcp_client_guide_json(McpClientGuideKind::CodexCli, endpoint_url, api_key);
    if stripped.trim().is_empty() {
        block
    } else {
        let mut out = stripped.trim_end().to_string();
        out.push_str("\n\n");
        out.push_str(&block);
        out
    }
}

/// 从 Codex `config.toml` 中移除 `[mcp_servers.zql]`（及 `[mcp_servers.zql.*]` 子表）。
pub fn remove_codex_toml_mcp_config(existing: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            skipping = is_toml_zql_header(trimmed);
            if skipping {
                continue;
            }
        }
        if !skipping {
            out.push(line);
        }
    }
    let mut joined = out.join("\n").trim_end().to_string();
    if !joined.is_empty() {
        joined.push('\n');
    }
    joined
}

/// 安全合并 DeepSeek Harness (`dsh`) `cordis.patch.yml` 中的 ZQL `@deepseek-ai/dsh-mcp-client` 段落，
/// 保留所有其他 Cordis patch 与 `!!js` 标签。
pub fn merge_dsh_yaml_mcp_config(existing: &str, endpoint_url: &str, api_key: &str) -> String {
    let stripped = remove_dsh_yaml_mcp_config(existing);
    let snippet = build_mcp_client_guide_json(McpClientGuideKind::Dsh, endpoint_url, api_key);
    let block = format!("{DSH_BEGIN_MARKER}\n{snippet}{DSH_END_MARKER}\n");
    if stripped.trim().is_empty() {
        block
    } else {
        let mut out = stripped.trim_end().to_string();
        out.push_str("\n\n");
        out.push_str(&block);
        out
    }
}

/// 从 DSH `cordis.patch.yml` 移除 ZQL MCP 区块（支持移除带标记块或手写 `mcp-zql` 条目）。
pub fn remove_dsh_yaml_mcp_config(existing: &str) -> String {
    let mut out = Vec::new();
    let mut in_marker = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed == DSH_BEGIN_MARKER {
            in_marker = true;
            continue;
        }
        if trimmed == DSH_END_MARKER {
            in_marker = false;
            continue;
        }
        if !in_marker {
            out.push(line);
        }
    }
    let mut joined = out.join("\n").trim_end().to_string();
    if !joined.is_empty() {
        joined.push('\n');
    }
    joined
}

/// 带自动备份（`<file>.zql.bak`）的原子写盘（同目录临时文件 + rename）。
pub fn write_config_atomically_with_backup(
    path: &Path,
    content: &str,
) -> Result<Option<PathBuf>, String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建配置目录 {}：{e}", parent.display()))?;
    }
    let backup_path = if path.is_file() {
        let bak = PathBuf::from(format!("{}.zql.bak", path.display()));
        std::fs::copy(path, &bak)
            .map_err(|e| format!("备份原配置文件失败（{}）：{e}", bak.display()))?;
        Some(bak)
    } else {
        None
    };

    let tmp = PathBuf::from(format!(
        "{}.zql.tmp.{}",
        path.display(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::write(&tmp, content.as_bytes())
        .map_err(|e| format!("写入临时配置文件失败：{e}"))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("替换目标配置文件失败（{}）：{e}", path.display()));
    }
    Ok(backup_path)
}

/// 一键安装/更新指定客户端的 ZQL MCP 配置。
pub fn install_mcp_client_config(
    kind: McpClientGuideKind,
    config_path: &Path,
    endpoint_url: &str,
    api_key: &str,
) -> Result<McpInstallReport, String> {
    if !kind.supports_auto_config() {
        return Err("通用 HTTP 模板不支持自动写入，请使用复制配置片段。".into());
    }
    if api_key.trim().is_empty() {
        return Err("缺少有效的 Agent 访问密钥。".into());
    }
    let existing = if config_path.is_file() {
        std::fs::read_to_string(config_path)
            .map_err(|e| format!("读取现有配置失败（{}）：{e}", config_path.display()))?
    } else {
        String::new()
    };

    let updated = match kind {
        McpClientGuideKind::CodexCli => {
            merge_codex_toml_mcp_config(&existing, endpoint_url, api_key)
        }
        McpClientGuideKind::Dsh => merge_dsh_yaml_mcp_config(&existing, endpoint_url, api_key),
        _ => {
            let entry = build_json_zql_entry(kind, endpoint_url, api_key);
            merge_json_mcp_config(&existing, kind.json_root_key(), entry)?
        }
    };

    let backup_path = write_config_atomically_with_backup(config_path, &updated)?;
    Ok(McpInstallReport {
        config_path: config_path.to_path_buf(),
        backup_path,
    })
}

/// 一键从指定客户端配置文件安全移除 ZQL MCP 配置。
pub fn uninstall_mcp_client_config(
    kind: McpClientGuideKind,
    config_path: &Path,
) -> Result<Option<PathBuf>, String> {
    if !config_path.is_file() {
        return Ok(None);
    }
    let existing = std::fs::read_to_string(config_path)
        .map_err(|e| format!("读取现有配置失败（{}）：{e}", config_path.display()))?;
    let updated = match kind {
        McpClientGuideKind::CodexCli => remove_codex_toml_mcp_config(&existing),
        McpClientGuideKind::Dsh => remove_dsh_yaml_mcp_config(&existing),
        McpClientGuideKind::GenericHttp => return Ok(None),
        _ => remove_json_mcp_config(&existing, kind.json_root_key())?,
    };
    write_config_atomically_with_backup(config_path, &updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_snippets_for_all_11_clients() {
        for &kind in McpClientGuideKind::ALL {
            let txt = build_mcp_client_guide_json(
                kind,
                "http://127.0.0.1:15173/mcp",
                "zql_mcp_test_secret",
            );
            assert!(
                txt.contains("http://127.0.0.1:15173/mcp"),
                "{kind:?} missing endpoint url"
            );
            assert!(
                txt.contains("Bearer zql_mcp_test_secret"),
                "{kind:?} missing bearer token"
            );
        }
        let dsh = build_mcp_client_guide_json(
            McpClientGuideKind::Dsh,
            "http://127.0.0.1:15173/mcp",
            "k1",
        );
        assert!(dsh.contains("@deepseek-ai/dsh-mcp-client"));
        assert!(dsh.contains("transport: streamable-http"));

        let codex = build_mcp_client_guide_json(
            McpClientGuideKind::CodexCli,
            "http://127.0.0.1:15173/mcp",
            "k1",
        );
        assert!(codex.contains("[mcp_servers.zql]"));
        assert!(codex.contains("http_headers"));
    }

    #[test]
    fn json_merge_and_remove_preserve_existing_servers_and_keys() {
        let existing = r#"{
  "theme": "dark",
  "mcpServers": {
    "other": { "command": "npx", "args": ["foo"] }
  }
}"#;
        let merged = merge_json_mcp_config(
            existing,
            "mcpServers",
            build_json_zql_entry(
                McpClientGuideKind::Cursor,
                "http://127.0.0.1:15173/mcp",
                "zql_mcp_abc",
            ),
        )
        .expect("merge json");
        let parsed: Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(parsed["theme"], "dark");
        assert_eq!(parsed["mcpServers"]["other"]["command"], "npx");
        assert_eq!(
            parsed["mcpServers"]["zql"]["url"],
            "http://127.0.0.1:15173/mcp"
        );

        let removed = remove_json_mcp_config(&merged, "mcpServers").expect("remove json");
        let parsed2: Value = serde_json::from_str(&removed).unwrap();
        assert_eq!(parsed2["theme"], "dark");
        assert_eq!(parsed2["mcpServers"]["other"]["command"], "npx");
        assert!(parsed2["mcpServers"].get("zql").is_none());
    }

    #[test]
    fn codex_toml_merge_update_and_remove_preserve_comments_and_other_tables() {
        let existing = r#"# User Codex config
model = "gpt-5"

[mcp_servers.other]
command = "npx"

[mcp_servers.zql]
url = "http://127.0.0.1:9999/mcp"
http_headers = { Authorization = "Bearer old" }

[profiles.fast]
model = "o4-mini"
"#;
        let updated = merge_codex_toml_mcp_config(
            existing,
            "http://127.0.0.1:15173/mcp",
            "zql_mcp_new",
        );
        assert!(updated.contains("# User Codex config"));
        assert!(updated.contains("[mcp_servers.other]"));
        assert!(updated.contains("[profiles.fast]"));
        assert!(updated.contains("http://127.0.0.1:15173/mcp"));
        assert!(!updated.contains("9999"));
        assert_eq!(
            inspect_codex_toml_status(&updated, "http://127.0.0.1:15173/mcp"),
            McpClientConfigStatus::ConfiguredCurrent
        );

        let removed = remove_codex_toml_mcp_config(&updated);
        assert!(removed.contains("[mcp_servers.other]"));
        assert!(removed.contains("[profiles.fast]"));
        assert!(!removed.contains("[mcp_servers.zql]"));
        assert_eq!(
            inspect_codex_toml_status(&removed, "http://127.0.0.1:15173/mcp"),
            McpClientConfigStatus::NotConfigured
        );
    }

    #[test]
    fn dsh_yaml_merge_update_and_remove_preserve_cordis_patches_and_js_tags() {
        let existing = r#"- id: agent-default-model
  config:
    token: !!js process.env.MY_TOKEN
"#;
        let updated =
            merge_dsh_yaml_mcp_config(existing, "http://127.0.0.1:15173/mcp", "zql_mcp_dsh1");
        assert!(updated.contains("!!js process.env.MY_TOKEN"));
        assert!(updated.contains("@deepseek-ai/dsh-mcp-client"));
        assert_eq!(
            inspect_dsh_yaml_status(&updated, "http://127.0.0.1:15173/mcp"),
            McpClientConfigStatus::ConfiguredCurrent
        );

        let updated2 =
            merge_dsh_yaml_mcp_config(&updated, "http://127.0.0.1:16000/mcp", "zql_mcp_dsh2");
        assert_eq!(updated2.matches(DSH_BEGIN_MARKER).count(), 1);
        assert!(updated2.contains("http://127.0.0.1:16000/mcp"));
        assert!(!updated2.contains("zql_mcp_dsh1"));

        let removed = remove_dsh_yaml_mcp_config(&updated2);
        assert!(removed.contains("!!js process.env.MY_TOKEN"));
        assert!(!removed.contains("mcp-zql"));
        assert_eq!(
            inspect_dsh_yaml_status(&removed, "http://127.0.0.1:16000/mcp"),
            McpClientConfigStatus::NotConfigured
        );
    }

    #[test]
    fn atomic_install_and_uninstall_create_backup_in_isolated_temp_dir() {
        let dir = std::env::temp_dir().join(format!(
            "zql-mcp-clients-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create tempdir");
        let cfg = dir.join("mcp_config.json");
        std::fs::write(&cfg, r#"{"mcpServers":{"keep":{"url":"https://a.test"}}}"#).unwrap();

        let report = install_mcp_client_config(
            McpClientGuideKind::AntigravityDesktop,
            &cfg,
            "http://127.0.0.1:15173/mcp",
            "zql_mcp_k1",
        )
        .expect("install");
        assert!(report.backup_path.as_ref().is_some_and(|p| p.is_file()));
        assert_eq!(
            inspect_client_config_status(
                McpClientGuideKind::AntigravityDesktop,
                &cfg,
                "http://127.0.0.1:15173/mcp"
            ),
            McpClientConfigStatus::ConfiguredCurrent
        );
        assert_eq!(
            inspect_client_config_status(
                McpClientGuideKind::AntigravityDesktop,
                &cfg,
                "http://127.0.0.1:19999/mcp"
            ),
            McpClientConfigStatus::ConfiguredStale("http://127.0.0.1:15173/mcp".into())
        );

        uninstall_mcp_client_config(McpClientGuideKind::AntigravityDesktop, &cfg)
            .expect("uninstall");
        assert_eq!(
            inspect_client_config_status(
                McpClientGuideKind::AntigravityDesktop,
                &cfg,
                "http://127.0.0.1:15173/mcp"
            ),
            McpClientConfigStatus::NotConfigured
        );
        let final_txt = std::fs::read_to_string(&cfg).unwrap();
        assert!(final_txt.contains("\"keep\""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
