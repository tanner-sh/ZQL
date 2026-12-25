use crate::i18n::backup_restore as i18n;
use crate::i18n::backup_restore::BackupRestoreMsg;
use chrono::Utc;
use zql_core::{ConnectionProfile, SshTunnelConfig, ZqlError, ZqlResult};
use zql_engine::{SshTunnelGuard, SshTunnelManager};
use zql_store::ConnectionSecrets;
use serde::{Deserialize, Serialize};
use std::io::Write;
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
                        message: BackupRestoreMsg::NativeToolAvailable.text().into(),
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
            source: if override_path.is_some() { "override".into() } else { "PATH".into() },
            message: i18n::format_native_tool_not_found(&kind.file_names().join(" / ")),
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
        .map_err(|_| i18n::format_native_probe_timeout(NATIVE_PROBE_TIMEOUT_SECS))?
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = if stdout.trim().is_empty() { stderr.trim() } else { stdout.trim() };
    let first_line = combined.lines().next().unwrap_or("").trim();
    if output.status.success() || !first_line.is_empty() {
        Ok(first_line.chars().take(160).collect())
    } else {
        Err(i18n::format_native_probe_exit_code(output.status.code()))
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

        let userid = format_oracle_userid(username, password, connect_target);
        if let Err(e) = writeln!(file, "userid={userid}").and_then(|_| file.flush()) {
            let _ = std::fs::remove_file(&path);
            return Err(ZqlError::internal(i18n::format_oracle_parfile_write_failed(
                e,
            )));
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

fn format_oracle_userid(username: &str, password: &str, connect_target: &str) -> String {
    let clean = |s: &str| s.replace(['\r', '\n', '\0'], "");
    let u = clean(username);
    let p = clean(password);
    let t = clean(connect_target);
    if p.is_empty() {
        format!("{u}@{t}")
    } else if p.chars().any(|c| matches!(c, '@' | '/' | '"' | ' ' | '\t' | '\'' | ';')) {
        let escaped_p = p.replace('"', "\\\"");
        format!("{u}/\"{escaped_p}\"@{t}")
    } else {
        format!("{u}/{p}@{t}")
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
    for prefix in ["userid=", "USERID=", "PGPASSWORD=", "MYSQL_PWD=", "--password=", "-p="] {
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
            let par = OracleParfile::create(dir.path(), "scott", "t!ger@123", "//127.0.0.1:1521/ORCL")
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
        assert!(parse_and_validate_extra_args(
            NativeToolKind::PgDump,
            Some("--format=custom --no-owner --jobs 2")
        )
        .is_ok());
        assert!(parse_and_validate_extra_args(
            NativeToolKind::Mysqldump,
            Some("--hex-blob --set-gtid-purged=OFF")
        )
        .is_ok());
        assert!(parse_and_validate_extra_args(
            NativeToolKind::OracleExp,
            Some("consistent=y direct=y")
        )
        .is_ok());

        // Dangerous / disallowed
        assert!(parse_and_validate_extra_args(NativeToolKind::PgDump, Some("-f /etc/passwd")).is_err());
        assert!(parse_and_validate_extra_args(NativeToolKind::Mysql, Some("--init-command=DROP")).is_err());
        assert!(parse_and_validate_extra_args(NativeToolKind::Mysqldump, Some("--hex-blob; rm -rf /")).is_err());
        assert!(parse_and_validate_extra_args(NativeToolKind::OracleImp, Some("userid=sys/secret")).is_err());
        assert!(parse_and_validate_extra_args(NativeToolKind::OracleImp, Some("parfile=/tmp/x")).is_err());
    }

    #[test]
    fn redact_secrets_scrubs_passwords_and_kv_tokens() {
        let raw = "EXP-00056: failed userid=admin/SuperSecret123@//host:1521/ORCL with SuperSecret123";
        let cleaned = redact_secrets(raw, &["SuperSecret123"]);
        assert!(!cleaned.contains("SuperSecret123"));
        assert!(cleaned.contains("userid=***"));
    }
}
