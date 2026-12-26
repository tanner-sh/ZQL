use crate::i18n::backup_restore as i18n;
use crate::i18n::backup_restore::BackupRestoreMsg;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use zql_core::{ConnectionProfile, SshTunnelConfig, ZqlError, ZqlResult};
use zql_engine::{SshTunnelGuard, SshTunnelManager};
use zql_store::ConnectionSecrets;

pub const NATIVE_PROBE_TIMEOUT_SECS: u64 = 3;
/// Hard ceiling on retained stderr bytes per native tool invocation (full pipe is still drained to EOF).
pub(crate) const MAX_NATIVE_STDERR_BYTES: usize = 256 * 1024;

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
    ) -> ZqlResult<PathBuf> {
        let status = self.probe_tool(kind, override_path).await;
        if status.available
            && let Some(p) = status.resolved_path
        {
            return Ok(PathBuf::from(p));
        }
        Err(ZqlError::bad_request(i18n::format_native_tool_unavailable(
            kind.display_name(),
            &status.message,
        )))
    }

    pub async fn probe_tool(
        &self,
        kind: NativeToolKind,
        override_path: Option<&str>,
    ) -> NativeToolStatus {
        let trimmed_override = override_path.map(str::trim).filter(|s| !s.is_empty());
        if let Some(ov) = trimmed_override {
            let path = PathBuf::from(ov);
            if !is_allowed_tool_basename(kind, &path) {
                let actual_name = path.file_name().and_then(|n| n.to_str()).unwrap_or(ov);
                return NativeToolStatus {
                    tool: kind,
                    display_name: kind.display_name().into(),
                    available: false,
                    resolved_path: Some(path.display().to_string()),
                    version: None,
                    source: "override".into(),
                    message: i18n::format_native_tool_name_not_allowed(
                        kind.display_name(),
                        actual_name,
                        &kind.file_names().join(" / "),
                    ),
                };
            }
        }

        let candidates = self.collect_candidates(kind, trimmed_override);
        for (path, source) in candidates {
            if !is_executable_regular_file(&path) || !is_allowed_tool_basename(kind, &path) {
                continue;
            }
            match run_version_probe(&path, kind).await {
                Ok(version) => {
                    return NativeToolStatus {
                        tool: kind,
                        display_name: kind.display_name().into(),
                        available: true,
                        resolved_path: Some(path.display().to_string()),
                        version: Some(version),
                        source,
                        message: BackupRestoreMsg::NativeToolAvailable.text().into(),
                    };
                }
                Err(msg) if trimmed_override.is_some() => {
                    return NativeToolStatus {
                        tool: kind,
                        display_name: kind.display_name().into(),
                        available: false,
                        resolved_path: Some(path.display().to_string()),
                        version: None,
                        source,
                        message: i18n::format_native_tool_override_failed(&msg),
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
            source: if trimmed_override.is_some() {
                "override".into()
            } else {
                "PATH".into()
            },
            message: i18n::format_native_tool_not_found(&kind.file_names().join(" / ")),
        }
    }

    fn collect_candidates(
        &self,
        kind: NativeToolKind,
        override_path: Option<&str>,
    ) -> Vec<(PathBuf, String)> {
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

/// Verify `path`'s basename (ignoring optional `.exe` suffix and ASCII case) is in the
/// allowlist for `kind` (P1-14).
pub(crate) fn is_allowed_tool_basename(kind: NativeToolKind, path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let stem = file_name
        .len()
        .checked_sub(4)
        .filter(|&idx| idx > 0)
        .and_then(|idx| {
            file_name
                .get(idx..)
                .filter(|ext| ext.eq_ignore_ascii_case(".exe"))
                .and_then(|_| file_name.get(..idx))
        })
        .unwrap_or(file_name);
    kind.file_names()
        .iter()
        .any(|allowed| stem.eq_ignore_ascii_case(allowed))
}

fn is_executable_regular_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn matches_controlled_version_signature(kind: NativeToolKind, combined: &str) -> bool {
    let lower = combined.to_ascii_lowercase();
    match kind {
        NativeToolKind::OracleExp => lower.contains("export: release"),
        NativeToolKind::OracleImp => lower.contains("import: release"),
        NativeToolKind::Mysqldump => {
            (lower.contains("mysqldump") || lower.contains("mariadb-dump"))
                && (lower.contains("ver ") || lower.contains("distrib "))
        }
        NativeToolKind::Mysql => {
            (lower.contains("mysql") || lower.contains("mariadb"))
                && (lower.contains("ver ") || lower.contains("distrib "))
        }
        NativeToolKind::PgDump => lower.contains("pg_dump") && lower.contains("postgresql"),
        NativeToolKind::PgRestore => lower.contains("pg_restore") && lower.contains("postgresql"),
    }
}

async fn run_version_probe(path: &Path, kind: NativeToolKind) -> Result<String, String> {
    let mut cmd = Command::new(path);
    cmd.arg(kind.probe_arg())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(Duration::from_secs(NATIVE_PROBE_TIMEOUT_SECS), cmd.output())
        .await
        .map_err(|_| i18n::format_native_probe_timeout(NATIVE_PROBE_TIMEOUT_SECS))?
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = if stdout.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    let first_line = combined.lines().next().unwrap_or("").trim();
    if output.status.success()
        || (!first_line.is_empty() && matches_controlled_version_signature(kind, combined))
    {
        Ok(first_line.chars().take(160).collect())
    } else if first_line.is_empty() {
        Err(i18n::format_native_probe_exit_code(output.status.code()))
    } else {
        Err(i18n::format_native_probe_unrecognized_output(
            kind.display_name(),
            output.status.code(),
        ))
    }
}

/// Reject CLI positional arguments starting with `-` or containing control characters (P1-2).
pub(crate) fn validate_native_positional_arg(label: &str, value: &str) -> ZqlResult<()> {
    if value.trim().is_empty() || value.starts_with('-') || value.chars().any(char::is_control) {
        return Err(ZqlError::bad_request(i18n::format_native_arg_invalid(
            label, value,
        )));
    }
    Ok(())
}

/// Reject Oracle `exp`/`imp` parameter tokens containing whitespace, `=`, quotes, parens, or
/// control characters to prevent parfile/argv option smuggling (P1-2).
pub(crate) fn validate_oracle_parfile_token(label: &str, value: &str) -> ZqlResult<()> {
    if value.is_empty()
        || value.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '=' | '"' | '\'' | '(' | ')' | ';')
        })
    {
        return Err(ZqlError::bad_request(i18n::format_native_arg_invalid(
            label, value,
        )));
    }
    Ok(())
}

/// Spawn a concurrent async task that drains a child's piped `stderr` all the way to EOF so the
/// child process can never deadlock on a full OS pipe buffer, while capping retained memory to
/// the trailing `max_bytes` (P1-5).
pub(crate) fn spawn_bounded_stderr_drain(
    stderr: Option<tokio::process::ChildStderr>,
    max_bytes: usize,
) -> tokio::task::JoinHandle<String> {
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let Some(mut se) = stderr else {
            return String::new();
        };
        let cap = max_bytes.max(1024);
        let compact_threshold = cap.saturating_mul(2);
        let mut retained = Vec::<u8>::with_capacity(cap.min(16 * 1024));
        let mut chunk = [0u8; 8192];
        loop {
            match se.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => {
                    retained.extend_from_slice(&chunk[..n]);
                    if retained.len() > compact_threshold {
                        let excess = retained.len() - cap;
                        retained.drain(..excess);
                    }
                }
                Err(_) => break,
            }
        }
        if retained.len() > cap {
            let excess = retained.len() - cap;
            retained.drain(..excess);
        }
        String::from_utf8_lossy(&retained).into_owned()
    })
}

/// Collect drained stderr text with a bounded wait so a lingering grandchild holding stderr open
/// cannot stall error reporting.
pub(crate) async fn finish_stderr_drain(mut handle: tokio::task::JoinHandle<String>) -> String {
    match tokio::time::timeout(Duration::from_secs(2), &mut handle).await {
        Ok(Ok(text)) => text,
        Ok(Err(_)) => String::new(),
        Err(_) => {
            handle.abort();
            String::new()
        }
    }
}

/// If the connection enables SSH tunneling, spin up an ephemeral loopback forward via `SshTunnelManager`
/// and return `("127.0.0.1", local_port, Some(guard))`; otherwise return the direct `(host, port, None)`.
pub(crate) async fn open_native_ssh_tunnel(
    profile: &ConnectionProfile,
    secrets: &ConnectionSecrets,
    target_host: &str,
    target_port: u16,
) -> ZqlResult<(String, u16, Option<SshTunnelGuard>)> {
    if !profile.ssh.enabled {
        return Ok((target_host.to_string(), target_port, None));
    }
    let ssh_cfg = SshTunnelConfig {
        enabled: true,
        host: profile.ssh.host.clone(),
        port: profile.ssh.port,
        username: profile.ssh.username.clone(),
        auth_mode: profile.ssh.auth_mode,
        password: secrets.ssh_password.clone(),
        private_key: secrets.ssh_private_key.clone(),
        passphrase: secrets.ssh_passphrase.clone(),
        server_fingerprint: profile.ssh.server_fingerprint.clone(),
        skip_host_key_check: profile.ssh.skip_host_key_check,
    };
    let guard = SshTunnelManager::open_tunnel(&ssh_cfg, target_host, target_port).await?;
    let local_port = guard.local_port();
    Ok(("127.0.0.1".to_string(), local_port, Some(guard)))
}

/// Temporary `0600` Oracle parameter file (`parfile`) holding `userid=...` so passwords never appear
/// in process argv. Automatically zeroed and deleted on `Drop` (including error/cancellation paths).
pub(crate) struct OracleParfile {
    path: PathBuf,
}

impl OracleParfile {
    pub(crate) fn create(
        dir: &Path,
        username: &str,
        password: &str,
        connect_target: &str,
    ) -> ZqlResult<Self> {
        let userid = format_oracle_userid(username, password, connect_target)?;
        std::fs::create_dir_all(dir)
            .map_err(|e| ZqlError::internal(i18n::format_oracle_parfile_dir_failed(e)))?;
        let path = dir.join(format!(".oracle-{}.par", uuid::Uuid::new_v4()));

        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .map_err(|e| ZqlError::internal(i18n::format_oracle_parfile_create_failed(e)))?;

        if let Err(e) = writeln!(file, "userid={userid}").and_then(|_| file.flush()) {
            let _ = std::fs::remove_file(&path);
            return Err(ZqlError::internal(
                i18n::format_oracle_parfile_write_failed(e),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }

        Ok(Self { path })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for OracleParfile {
    fn drop(&mut self) {
        if let Ok(meta) = std::fs::metadata(&self.path) {
            let zeros = vec![0u8; meta.len().min(4096) as usize];
            let _ = std::fs::write(&self.path, zeros);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn format_oracle_userid(username: &str, password: &str, connect_target: &str) -> ZqlResult<String> {
    let invalid_username = |s: &str| {
        s.is_empty()
            || s.chars().any(|c| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(c, '=' | '"' | '\'' | '/' | '@' | '(' | ')' | ';')
            })
    };
    let invalid_target = |s: &str| {
        s.is_empty()
            || s.chars()
                .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '=' | '"' | '\''))
    };
    if invalid_username(username) {
        return Err(ZqlError::bad_request(i18n::format_native_arg_invalid(
            "username", username,
        )));
    }
    if invalid_target(connect_target) {
        return Err(ZqlError::bad_request(i18n::format_native_arg_invalid(
            "connectTarget",
            connect_target,
        )));
    }
    // Oracle exp/imp parfile does NOT support C-style backslash escaping inside double quotes;
    // reject `"`, `\`, and all control characters (including `\t`, `\r`, `\n`, `\0`) to prevent
    // parfile quote breakout and parameter smuggling.
    if password
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        return Err(ZqlError::bad_request(i18n::format_native_arg_invalid(
            "password", "***",
        )));
    }
    if password.is_empty() {
        Ok(format!("{username}@{connect_target}"))
    } else if password
        .chars()
        .any(|c| matches!(c, '@' | '/' | ' ' | '\'' | ';' | '='))
    {
        Ok(format!("{username}/\"{password}\"@{connect_target}"))
    } else {
        Ok(format!("{username}/{password}@{connect_target}"))
    }
}

/// Validate and split optional `extra_args` against a per-tool security allowlist so callers
/// cannot smuggle shell metacharacters, arbitrary output/file overrides, or credential flags.
pub fn parse_and_validate_extra_args(
    kind: NativeToolKind,
    raw: Option<&str>,
) -> ZqlResult<Vec<String>> {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    if text
        .chars()
        .any(|c| matches!(c, '\0' | '\r' | '\n' | ';' | '|' | '&' | '`' | '>' | '<'))
        || text.contains("$(")
    {
        return Err(ZqlError::bad_request(
            BackupRestoreMsg::NativeExtraArgsIllegalChars.text(),
        ));
    }

    let tokens: Vec<String> = text.split_whitespace().map(ToString::to_string).collect();
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        if !is_allowed_extra_arg(kind, tok) {
            return Err(ZqlError::bad_request(
                i18n::format_native_extra_arg_not_allowed(kind.display_name(), tok),
            ));
        }
        // Check flags that accept a separate value token (e.g. `--format custom` or `-F c`)
        if expects_separate_value(kind, tok) {
            let Some(val) = tokens.get(i + 1) else {
                return Err(ZqlError::bad_request(
                    i18n::format_native_extra_arg_missing_value(tok),
                ));
            };
            if val.starts_with('-') || !is_safe_arg_value(val) {
                return Err(ZqlError::bad_request(
                    i18n::format_native_extra_arg_invalid_value(tok, val),
                ));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    Ok(tokens)
}

fn is_safe_arg_value(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 256
        && !v.contains("..")
        && !v.contains('/')
        && !v.contains('\\')
        && !v.chars().any(char::is_control)
}

fn expects_separate_value(kind: NativeToolKind, tok: &str) -> bool {
    match kind {
        NativeToolKind::PgDump => matches!(
            tok,
            "-F" | "--format"
                | "-Z"
                | "--compress"
                | "-j"
                | "--jobs"
                | "-E"
                | "--encoding"
                | "--section"
                | "--exclude-table"
                | "--exclude-table-data"
                | "--lock-wait-timeout"
        ),
        NativeToolKind::PgRestore => matches!(
            tok,
            "-j" | "--jobs" | "--section" | "-t" | "--table" | "-n" | "--schema" | "--role"
        ),
        NativeToolKind::Mysqldump => matches!(
            tok,
            "--default-character-set"
                | "--max-allowed-packet"
                | "--set-gtid-purged"
                | "--ignore-table"
                | "--compatible"
        ),
        NativeToolKind::Mysql => matches!(tok, "--default-character-set" | "--max-allowed-packet"),
        NativeToolKind::OracleExp | NativeToolKind::OracleImp => false,
    }
}

fn is_allowed_extra_arg(kind: NativeToolKind, tok: &str) -> bool {
    let (flag, val_opt) = match tok.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (tok, None),
    };
    if let Some(v) = val_opt
        && !is_safe_arg_value(v)
    {
        return false;
    }

    match kind {
        NativeToolKind::Mysqldump => match flag {
            "--single-transaction"
            | "--routines"
            | "--triggers"
            | "--events"
            | "--no-data"
            | "--no-create-info"
            | "--no-create-db"
            | "--add-drop-table"
            | "--add-drop-database"
            | "--complete-insert"
            | "--extended-insert"
            | "--skip-extended-insert"
            | "--hex-blob"
            | "--skip-lock-tables"
            | "--quick"
            | "--compress"
            | "--skip-triggers"
            | "--skip-routines"
            | "--opt"
            | "--compact"
            | "--tz-utc"
            | "--skip-tz-utc"
            | "--skip-comments"
            | "--skip-add-locks"
            | "--skip-disable-keys"
            | "--no-tablespaces" => val_opt.is_none(),
            "--set-gtid-purged"
            | "--column-statistics"
            | "--default-character-set"
            | "--max-allowed-packet"
            | "--ignore-table"
            | "--compatible" => true,
            _ => false,
        },
        NativeToolKind::Mysql => match flag {
            "--force"
            | "--compress"
            | "--binary-mode"
            | "--show-warnings"
            | "--verbose"
            | "--quick"
            | "--reconnect"
            | "--skip-column-names" => val_opt.is_none(),
            "--default-character-set" | "--max-allowed-packet" => true,
            _ => false,
        },
        NativeToolKind::PgDump => match flag {
            "-Fc"
            | "-Fp"
            | "-Ft"
            | "--no-owner"
            | "--no-privileges"
            | "--no-acl"
            | "--clean"
            | "--if-exists"
            | "--inserts"
            | "--column-inserts"
            | "--data-only"
            | "--schema-only"
            | "--blobs"
            | "--no-blobs"
            | "--verbose"
            | "--oids"
            | "--no-tablespaces"
            | "--no-comments"
            | "--create"
            | "--quote-all-identifiers" => val_opt.is_none(),
            "-F"
            | "--format"
            | "-Z"
            | "--compress"
            | "-j"
            | "--jobs"
            | "-E"
            | "--encoding"
            | "--section"
            | "--exclude-table"
            | "--exclude-table-data"
            | "--lock-wait-timeout" => true,
            _ => false,
        },
        NativeToolKind::PgRestore => match flag {
            "--clean"
            | "--if-exists"
            | "--data-only"
            | "--schema-only"
            | "--no-owner"
            | "--no-privileges"
            | "--no-acl"
            | "--single-transaction"
            | "--exit-on-error"
            | "--verbose"
            | "--no-tablespaces"
            | "--no-comments"
            | "--create"
            | "--disable-triggers"
            | "--use-set-session-authorization" => val_opt.is_none(),
            "-j" | "--jobs" | "--section" | "-t" | "--table" | "-n" | "--schema" | "--role" => true,
            _ => false,
        },
        NativeToolKind::OracleExp => {
            if val_opt.is_none() {
                return false;
            }
            matches!(
                flag.to_ascii_lowercase().as_str(),
                "compress"
                    | "consistent"
                    | "direct"
                    | "rows"
                    | "indexes"
                    | "constraints"
                    | "grants"
                    | "triggers"
                    | "statistics"
                    | "buffer"
                    | "feedback"
                    | "full"
                    | "recordlength"
            )
        }
        NativeToolKind::OracleImp => {
            if val_opt.is_none() {
                return false;
            }
            matches!(
                flag.to_ascii_lowercase().as_str(),
                "ignore"
                    | "rows"
                    | "indexes"
                    | "constraints"
                    | "grants"
                    | "commit"
                    | "buffer"
                    | "feedback"
                    | "full"
                    | "fromuser"
                    | "touser"
                    | "tables"
                    | "destroy"
                    | "analyze"
                    | "statistics"
                    | "skip_unusable_indexes"
            )
        }
    }
}

/// Redact literal secrets and common credential patterns from native tool stderr/logs.
pub fn redact_secrets(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for &secret in secrets {
        if !secret.is_empty() {
            out = out.replace(secret, "***");
        }
    }
    for prefix in [
        "userid=",
        "USERID=",
        "PGPASSWORD=",
        "MYSQL_PWD=",
        "--password=",
        "-p=",
    ] {
        let mut rebuilt = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(pos) = rest.find(prefix) {
            rebuilt.push_str(&rest[..pos]);
            rebuilt.push_str(prefix);
            rebuilt.push_str("***");
            let after = &rest[pos + prefix.len()..];
            let end = after
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | '\'' | '"'))
                .unwrap_or(after.len());
            rest = &after[end..];
        }
        rebuilt.push_str(rest);
        out = rebuilt;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_parfile_uses_0600_and_cleans_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = {
            let par =
                OracleParfile::create(dir.path(), "scott", "t!ger@123", "//127.0.0.1:1521/ORCL")
                    .expect("create parfile");
            let p = par.path().to_path_buf();
            assert!(p.is_file());
            let content = std::fs::read_to_string(&p).unwrap();
            assert!(content.starts_with("userid=scott/\"t!ger@123\"@//127.0.0.1:1521/ORCL"));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
            p
        };
        assert!(!path.exists(), "parfile must be removed on Drop");
    }

    #[test]
    fn extra_args_whitelist_blocks_dangerous_flags_and_shell_chars() {
        assert!(
            parse_and_validate_extra_args(
                NativeToolKind::PgDump,
                Some("--format=custom --no-owner --jobs 2")
            )
            .is_ok()
        );
        assert!(
            parse_and_validate_extra_args(
                NativeToolKind::Mysqldump,
                Some("--hex-blob --set-gtid-purged=OFF")
            )
            .is_ok()
        );
        assert!(
            parse_and_validate_extra_args(NativeToolKind::OracleExp, Some("consistent=y direct=y"))
                .is_ok()
        );

        // Dangerous / disallowed
        assert!(
            parse_and_validate_extra_args(NativeToolKind::PgDump, Some("-f /etc/passwd")).is_err()
        );
        assert!(
            parse_and_validate_extra_args(NativeToolKind::Mysql, Some("--init-command=DROP"))
                .is_err()
        );
        assert!(
            parse_and_validate_extra_args(NativeToolKind::Mysqldump, Some("--hex-blob; rm -rf /"))
                .is_err()
        );
        assert!(
            parse_and_validate_extra_args(NativeToolKind::OracleImp, Some("userid=sys/secret"))
                .is_err()
        );
        assert!(
            parse_and_validate_extra_args(NativeToolKind::OracleImp, Some("parfile=/tmp/x"))
                .is_err()
        );
    }

    #[test]
    fn redact_secrets_scrubs_passwords_and_kv_tokens() {
        let raw =
            "EXP-00056: failed userid=admin/SuperSecret123@//host:1521/ORCL with SuperSecret123";
        let cleaned = redact_secrets(raw, &["SuperSecret123"]);
        assert!(!cleaned.contains("SuperSecret123"));
        assert!(cleaned.contains("userid=***"));
    }

    #[test]
    fn positional_and_oracle_parfile_injection_validators_reject_unsafe_inputs() {
        // P1-2: CLI positional arguments cannot start with `-` or contain control chars
        assert!(validate_native_positional_arg("schemaName", "app_db").is_ok());
        assert!(validate_native_positional_arg("schemaName", "--result-file=/tmp/pwn").is_err());
        assert!(validate_native_positional_arg("tableName", "-e").is_err());
        assert!(validate_native_positional_arg("tableName", "t\n--all-databases").is_err());
        assert!(validate_native_positional_arg("tableName", "   ").is_err());

        // P1-2: Oracle userid / parfile tokens reject whitespace, =, quotes, separators, CR/LF, NUL
        assert!(
            format_oracle_userid("scott", "p=ss!1", "//127.0.0.1:1521/ORCL")
                .unwrap()
                .contains("\"p=ss!1\"")
        );
        assert!(format_oracle_userid("scott full=y", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott\tbar", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott=1", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott/tiger@evil", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott(1)", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott;drop", "pw", "//127.0.0.1:1521/ORCL").is_err());
        assert!(
            format_oracle_userid("scott", "pw\nfile=/tmp/pwn", "//127.0.0.1:1521/ORCL").is_err()
        );
        assert!(format_oracle_userid("scott", "pw\0x", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott", "x\" full=y", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott", "abc\\", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott", "pw\tfull=y", "//127.0.0.1:1521/ORCL").is_err());
        assert!(format_oracle_userid("scott", "pw", "//host:1521/ORCL full=y").is_err());
        assert!(validate_oracle_parfile_token("schemaName", "HR").is_ok());
        assert!(validate_oracle_parfile_token("schemaName", "HR full=y").is_err());
        assert!(validate_oracle_parfile_token("tableName", "T1\nFULL=Y").is_err());
    }

    #[tokio::test]
    async fn native_tool_locator_enforces_basename_allowlist_and_strict_version_probe() {
        let locator = NativeToolLocator::new(vec![]);
        assert!(is_allowed_tool_basename(
            NativeToolKind::PgRestore,
            Path::new("/usr/bin/pg_restore")
        ));
        assert!(is_allowed_tool_basename(
            NativeToolKind::PgRestore,
            Path::new("/usr/bin/pg_restore.EXE")
        ));
        assert!(is_allowed_tool_basename(
            NativeToolKind::Mysqldump,
            Path::new("/opt/bin/mariadb-dump")
        ));
        assert!(!is_allowed_tool_basename(
            NativeToolKind::PgRestore,
            Path::new("/bin/sh")
        ));
        assert!(!is_allowed_tool_basename(
            NativeToolKind::PgRestore,
            Path::new("/tmp/mock_pg_restore.sh")
        ));
        // Non-ASCII UTF-8 filename where `len - 4` falls mid-character must return false without panicking
        assert!(!is_allowed_tool_basename(
            NativeToolKind::PgRestore,
            Path::new("/tmp/备份工具")
        ));
        assert!(!is_allowed_tool_basename(
            NativeToolKind::Mysqldump,
            Path::new("/tmp/工具.exe")
        ));

        // P1-14: Arbitrary executable override is rejected before spawning
        let res = locator
            .resolve_or_err(NativeToolKind::PgRestore, Some("/bin/sh"))
            .await;
        assert!(res.is_err());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();

            // Non-zero exit with arbitrary stderr must fail probe
            let bad_bin = dir.path().join("pg_restore");
            std::fs::write(
                &bad_bin,
                "#!/bin/sh\necho 'usage: unrelated error' >&2\nexit 1\n",
            )
            .unwrap();
            std::fs::set_permissions(&bad_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(
                run_version_probe(&bad_bin, NativeToolKind::PgRestore)
                    .await
                    .is_err()
            );

            // Non-zero exit with controlled Oracle `Export: Release` banner succeeds
            let exp_bin = dir.path().join("exp");
            std::fs::write(
                &exp_bin,
                "#!/bin/sh\necho 'Export: Release 19.0.0.0.0' >&2\nexit 1\n",
            )
            .unwrap();
            std::fs::set_permissions(&exp_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            let ver = run_version_probe(&exp_bin, NativeToolKind::OracleExp)
                .await
                .unwrap();
            assert!(ver.contains("Export: Release 19"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bounded_stderr_drain_prevents_pipe_deadlock_above_256kib() {
        use std::process::Stdio;
        // Write 512 KiB to stderr (far exceeding macOS/Linux 16-64 KiB pipe buffers)
        let mut child = tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("dd if=/dev/zero bs=1024 count=512 2>/dev/null | tr '\\0' 'E' >&2")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn sh");

        let drain = spawn_bounded_stderr_drain(child.stderr.take(), MAX_NATIVE_STDERR_BYTES);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("child must not deadlock on large stderr")
            .expect("wait status");
        assert!(status.success());

        let captured = finish_stderr_drain(drain).await;
        assert!(
            captured.len() <= MAX_NATIVE_STDERR_BYTES,
            "captured stderr len {} must not exceed cap {}",
            captured.len(),
            MAX_NATIVE_STDERR_BYTES
        );
        assert_eq!(captured.len(), MAX_NATIVE_STDERR_BYTES);
        assert!(captured.bytes().all(|b| b == b'E'));
    }
}
