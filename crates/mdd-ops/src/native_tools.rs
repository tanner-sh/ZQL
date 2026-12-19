use chrono::Utc;
use mdd_core::{MddError, MddResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const NATIVE_PROBE_TIMEOUT_SECS: u64 = 3;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NativeToolKind {
    Mysqldump,
    Mysql,
    PgDump,
    PgRestore,
    OracleExp,
    OracleImp,
}

impl NativeToolKind {
    pub const ALL: &'static [NativeToolKind] = &[
        Self::Mysqldump,
        Self::Mysql,
        Self::PgDump,
        Self::PgRestore,
        Self::OracleExp,
        Self::OracleImp,
    ];

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Mysqldump => "MySQL/MariaDB mysqldump",
            Self::Mysql => "MySQL/MariaDB mysql",
            Self::PgDump => "PostgreSQL pg_dump",
            Self::PgRestore => "PostgreSQL pg_restore",
            Self::OracleExp => "Oracle exp",
            Self::OracleImp => "Oracle imp",
        }
    }

    pub fn file_names(&self) -> &'static [&'static str] {
        match self {
            Self::Mysqldump => &["mysqldump", "mariadb-dump"],
            Self::Mysql => &["mysql", "mariadb"],
            Self::PgDump => &["pg_dump"],
            Self::PgRestore => &["pg_restore"],
            Self::OracleExp => &["exp"],
            Self::OracleImp => &["imp"],
        }
    }

    pub fn probe_arg(&self) -> &'static str {
        match self {
            Self::OracleExp | Self::OracleImp => "help=y",
            _ => "--version",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NativeToolStatus {
    pub tool: NativeToolKind,
    pub display_name: String,
    pub available: bool,
    pub resolved_path: Option<String>,
    pub version: Option<String>,
    pub source: String,
    pub message: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct NativeToolsResponse {
    pub detected_at: String,
    pub tools: Vec<NativeToolStatus>,
}

/// Probes native database backup/restore CLI binaries on `PATH` and common Homebrew/system directories.
pub struct NativeToolLocator {
    extra_paths: Vec<PathBuf>,
}

impl Default for NativeToolLocator {
    fn default() -> Self {
        Self::new(vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
        ])
    }
}

impl NativeToolLocator {
    pub fn new(extra_paths: Vec<PathBuf>) -> Self {
        Self { extra_paths }
    }

    pub async fn detect_all(&self) -> NativeToolsResponse {
        let mut tools = Vec::with_capacity(NativeToolKind::ALL.len());
        for &kind in NativeToolKind::ALL {
            tools.push(self.probe_tool(kind, None).await);
        }
        NativeToolsResponse {
            detected_at: Utc::now().to_rfc3339(),
            tools,
        }
    }

    pub async fn resolve_or_err(
        &self,
        kind: NativeToolKind,
        override_path: Option<&str>,
    ) -> MddResult<PathBuf> {
        let status = self.probe_tool(kind, override_path).await;
        if status.available
            && let Some(p) = status.resolved_path
        {
            return Ok(PathBuf::from(p));
        }
        Err(MddError::bad_request(format!(
            "{} 不可用：{}",
            kind.display_name(),
            status.message
        )))
    }

    pub async fn probe_tool(
        &self,
        kind: NativeToolKind,
        override_path: Option<&str>,
    ) -> NativeToolStatus {
        let candidates = self.collect_candidates(kind, override_path);
        for (path, source) in candidates {
            if !path.is_file() {
                continue;
            }
            match run_version_probe(&path, kind.probe_arg()).await {
                Ok(version) => {
                    return NativeToolStatus {
                        tool: kind,
                        display_name: kind.display_name().into(),
                        available: true,
                        resolved_path: Some(path.display().to_string()),
                        version: Some(version),
                        source,
                        message: "可用".into(),
                    };
                }
                Err(msg) if override_path.is_some() => {
                    return NativeToolStatus {
                        tool: kind,
                        display_name: kind.display_name().into(),
                        available: false,
                        resolved_path: Some(path.display().to_string()),
                        version: None,
                        source,
                        message: format!("指定路径无法执行：{msg}"),
                    };
                }
                Err(_) => continue,
            }
        }
        NativeToolStatus {
            tool: kind,
            display_name: kind.display_name().into(),
            available: false,
            resolved_path: None,
            version: None,
            source: if override_path.is_some() { "override".into() } else { "PATH".into() },
            message: format!("未找到可执行文件（已搜索 {}）", kind.file_names().join(" / ")),
        }
    }

    fn collect_candidates(&self, kind: NativeToolKind, override_path: Option<&str>) -> Vec<(PathBuf, String)> {
        if let Some(ov) = override_path.map(str::trim).filter(|s| !s.is_empty()) {
            return vec![(PathBuf::from(ov), "override".into())];
        }
        let mut out = Vec::new();
        let mut dirs: Vec<(PathBuf, String)> = Vec::new();
        if let Ok(path_env) = std::env::var("PATH") {
            for p in std::env::split_paths(&path_env) {
                dirs.push((p, "PATH".into()));
            }
        }
        for extra in &self.extra_paths {
            if !dirs.iter().any(|(d, _)| d == extra) {
                dirs.push((extra.clone(), "search-path".into()));
            }
        }
        for (dir, source) in dirs {
            for name in kind.file_names() {
                let candidate = if cfg!(windows) {
                    dir.join(format!("{name}.exe"))
                } else {
                    dir.join(name)
                };
                out.push((candidate, source.clone()));
            }
        }
        out
    }
}

async fn run_version_probe(path: &Path, arg: &str) -> Result<String, String> {
    let mut cmd = Command::new(path);
    cmd.arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(Duration::from_secs(NATIVE_PROBE_TIMEOUT_SECS), cmd.output())
        .await
        .map_err(|_| format!("探测超时（>{NATIVE_PROBE_TIMEOUT_SECS}s）"))?
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = if stdout.trim().is_empty() { stderr.trim() } else { stdout.trim() };
    let first_line = combined.lines().next().unwrap_or("").trim();
    if output.status.success() || !first_line.is_empty() {
        Ok(first_line.chars().take(160).collect())
    } else {
        Err(format!("退出码 {:?}", output.status.code()))
    }
}
