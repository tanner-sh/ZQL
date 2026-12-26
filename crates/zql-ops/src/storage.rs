use crate::i18n::storage as i18n;
use crate::i18n::storage::StorageMsg;
use async_trait::async_trait;
#[cfg(feature = "storage-ftp")]
use base64::Engine as _;
#[cfg(feature = "storage-sftp")]
use russh::client::{self, AuthResult, Config};
#[cfg(feature = "storage-sftp")]
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
#[cfg(feature = "storage-sftp")]
use russh_sftp::client::SftpSession;
#[cfg(feature = "storage-ftp")]
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
#[cfg(feature = "storage-ftp")]
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
#[cfg(feature = "storage-ftp")]
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
#[cfg(feature = "storage-ftp")]
use sha2::{Digest, Sha256};
#[cfg(feature = "storage-ftp")]
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(any(feature = "storage-sftp", feature = "storage-ftp"))]
use std::time::Duration;
#[cfg(any(feature = "storage-sftp", feature = "storage-ftp"))]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_store::{StorageProfileRecord, StorageProfileSecrets};

mod network;

#[cfg(not(all(
    feature = "storage-sftp",
    feature = "storage-ftp",
    feature = "storage-smb",
    feature = "storage-nfs"
)))]
pub(crate) fn storage_feature_disabled(protocol: &str, feature_name: &'static str) -> ZqlError {
    ZqlError::new(
        501,
        ErrorCode::StorageConnectionFailed,
        format!(
            "{protocol} direct backup storage is not enabled in this build (missing Cargo feature `{feature_name}`)."
        ),
    )
    .with_details(serde_json::json!({
        "protocol": protocol,
        "missingFeature": feature_name,
    }))
}

/// Returns `true` when a storage adapter error explicitly indicates the target file no longer exists.
pub(crate) fn is_storage_not_found(err: &ZqlError) -> bool {
    err.status == 404
        || matches!(
            err.code,
            ErrorCode::NotFound | ErrorCode::ArtifactFileMissing
        )
}

#[derive(Clone, Debug)]
pub struct RemoteFileMeta {
    pub name: String,
    pub size: u64,
}

/// Unified remote/local backup storage abstraction (Local / SFTP / FTP-FTPS / SMB / NFS).
#[async_trait]
pub trait BackupStorage: Send + Sync {
    async fn test_connection(&self) -> ZqlResult<String>;
    /// Upload a local staged file via temp file + atomic rename.
    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String>;
    /// Upload a local staged file atomically and return `(remote_path, uploaded_bytes)` without
    /// requiring callers to open a second remote session just to query `size()`.
    async fn upload_atomic_with_size(
        &self,
        local_path: &Path,
        remote_name: &str,
    ) -> ZqlResult<(String, u64)> {
        let local_len = tokio::fs::metadata(local_path)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_open_local_staging_failed(e)))?
            .len();
        let remote = self.upload_atomic(local_path, remote_name).await?;
        Ok((remote, local_len))
    }
    /// 上传目标是否实际复用了暂存文件。远端路径不能当作本机路径判断。
    fn reuses_staging(&self, _staged: &Path, _remote: &str) -> bool {
        false
    }
    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64>;
    async fn delete(&self, remote_path: &str) -> ZqlResult<()>;
    async fn size(&self, remote_path: &str) -> ZqlResult<u64>;
    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>>;
}

/// Write -> read back -> compare bytes -> delete probe verifying real write/read/delete permissions
/// and available storage capacity without leaving residue behind.
pub(crate) async fn probe_write_read_delete(storage: &dyn BackupStorage) -> ZqlResult<()> {
    let token = uuid::Uuid::new_v4();
    let payload = format!("zql-storage-probe:{token}").into_bytes();
    let remote_name = format!(".zql-probe-{token}.tmp");

    let src = tempfile::NamedTempFile::new()
        .map_err(|e| ZqlError::internal(i18n::format_probe_create_src_failed(e)))?;
    tokio::fs::write(src.path(), &payload)
        .await
        .map_err(|e| ZqlError::internal(i18n::format_probe_write_src_failed(e)))?;

    let remote_path = storage.upload_atomic(src.path(), &remote_name).await?;

    let dst = tempfile::NamedTempFile::new()
        .map_err(|e| ZqlError::internal(i18n::format_probe_create_dst_failed(e)))?;
    let verify_res: ZqlResult<()> = async {
        let downloaded_len = storage.download(&remote_path, dst.path()).await?;
        let read_back = tokio::fs::read(dst.path())
            .await
            .map_err(|e| ZqlError::internal(i18n::format_probe_read_dst_failed(e)))?;
        if downloaded_len != payload.len() as u64 || read_back != payload {
            return Err(ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                StorageMsg::ProbeByteMismatch.text(),
            ));
        }
        Ok(())
    }
    .await;

    let delete_res = storage.delete(&remote_path).await;
    verify_res?;
    delete_res?;
    Ok(())
}

pub struct LocalBackupStorage {
    base_dir: PathBuf,
}

impl LocalBackupStorage {
    pub fn new(base_dir: PathBuf) -> Self {
        Self { base_dir }
    }

    fn validate_file_name(name: &str) -> ZqlResult<()> {
        let path = Path::new(name);
        if name.trim().is_empty()
            || path.is_absolute()
            || path.components().count() != 1
            || path
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err(ZqlError::bad_request(
                StorageMsg::LocalInvalidFileName.text(),
            ));
        }
        Ok(())
    }

    fn resolve_existing(&self, raw: &str) -> ZqlResult<PathBuf> {
        let base = std::fs::canonicalize(&self.base_dir)
            .map_err(|e| ZqlError::bad_request(i18n::format_local_canonicalize_dir_failed(e)))?;
        let candidate = Path::new(raw);
        let candidate = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            base.join(candidate)
        };
        let resolved = std::fs::canonicalize(&candidate).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ZqlError::not_found(
                    ErrorCode::ArtifactFileMissing,
                    i18n::format_local_read_backup_failed(e),
                )
            } else {
                ZqlError::bad_request(i18n::format_local_read_backup_failed(e))
            }
        })?;
        if !resolved.starts_with(&base) {
            return Err(ZqlError::forbidden(
                ErrorCode::StorageConnectionFailed,
                StorageMsg::LocalPathOutsideDir.text(),
            ));
        }
        Ok(resolved)
    }

    fn resolve_for_delete(&self, raw: &str) -> ZqlResult<PathBuf> {
        let base = std::fs::canonicalize(&self.base_dir)
            .map_err(|e| ZqlError::internal(i18n::format_local_canonicalize_dir_failed(e)))?;
        let raw_path = Path::new(raw);
        if raw_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(ZqlError::forbidden(
                ErrorCode::StorageConnectionFailed,
                StorageMsg::LocalPathOutsideDir.text(),
            ));
        }
        let candidate = if raw_path.is_absolute() {
            raw_path.to_path_buf()
        } else {
            base.join(raw_path)
        };
        match std::fs::canonicalize(&candidate) {
            Ok(resolved) => {
                if !resolved.starts_with(&base) {
                    return Err(ZqlError::forbidden(
                        ErrorCode::StorageConnectionFailed,
                        StorageMsg::LocalPathOutsideDir.text(),
                    ));
                }
                Ok(resolved)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Verify the parent is inside `base` before reporting NotFound so out-of-scope
                // paths still return 403 rather than 404.
                let parent_in_scope = candidate
                    .parent()
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .is_some_and(|p| p.starts_with(&base));
                if !parent_in_scope {
                    return Err(ZqlError::forbidden(
                        ErrorCode::StorageConnectionFailed,
                        StorageMsg::LocalPathOutsideDir.text(),
                    ));
                }
                Err(ZqlError::not_found(
                    ErrorCode::ArtifactFileMissing,
                    i18n::format_local_delete_failed(e),
                ))
            }
            Err(e) => Err(ZqlError::internal(i18n::format_local_delete_failed(e))),
        }
    }
}

#[async_trait]
impl BackupStorage for LocalBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_local_access_dir_failed(e),
                )
            })?;
        probe_write_read_delete(self).await?;
        Ok(i18n::format_local_probe_ok(self.base_dir.display()))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        Self::validate_file_name(remote_name)?;
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_local_create_dir_failed(e)))?;
        let base = tokio::fs::canonicalize(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_local_resolve_dir_failed(e)))?;
        let dest = base.join(remote_name);
        if self.reuses_staging(local_path, &dest.to_string_lossy()) {
            return Ok(dest.display().to_string());
        }
        let tmp = base.join(format!(".{remote_name}.{}.tmp", uuid::Uuid::new_v4()));
        let res: ZqlResult<String> = async {
            tokio::fs::copy(local_path, &tmp)
                .await
                .map_err(|e| ZqlError::internal(i18n::format_local_copy_staging_failed(e)))?;
            tokio::fs::rename(&tmp, &dest)
                .await
                .map_err(|e| ZqlError::internal(i18n::format_local_rename_failed(e)))?;
            Ok(dest.display().to_string())
        }
        .await;
        if res.is_err() {
            let _ = tokio::fs::remove_file(&tmp).await;
        }
        res
    }

    fn reuses_staging(&self, staged: &Path, remote: &str) -> bool {
        matches!(
            (std::fs::canonicalize(staged), self.resolve_existing(remote)),
            (Ok(a), Ok(b)) if a == b
        )
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let source = self.resolve_existing(remote_path)?;
        let bytes = tokio::fs::copy(source, local_dest)
            .await
            .map_err(|e| ZqlError::bad_request(i18n::format_local_download_failed(e)))?;
        Ok(bytes)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let p = self.resolve_for_delete(remote_path)?;
        tokio::fs::remove_file(p).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ZqlError::not_found(
                    ErrorCode::ArtifactFileMissing,
                    i18n::format_local_delete_failed(e),
                )
            } else {
                ZqlError::internal(i18n::format_local_delete_failed(e))
            }
        })?;
        Ok(())
    }

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let p = self.resolve_existing(remote_path)?;
        let meta = tokio::fs::metadata(&p)
            .await
            .map_err(|e| ZqlError::bad_request(i18n::format_local_size_failed(e)))?;
        Ok(meta.len())
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut out = Vec::new();
        if !self.base_dir.exists() {
            return Ok(out);
        }
        let mut rd = tokio::fs::read_dir(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_local_list_failed(e)))?;
        while let Ok(Some(entry)) = rd.next_entry().await {
            if let Ok(meta) = entry.metadata().await
                && meta.is_file()
            {
                out.push(RemoteFileMeta {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    size: meta.len(),
                });
            }
        }
        Ok(out)
    }
}

// ── SFTP Backup Storage (`russh` + `russh-sftp`) ─────────────────────────────

#[cfg(feature = "storage-sftp")]
const SFTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "storage-sftp")]
const SFTP_IO_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(feature = "storage-ftp")]
const FTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(feature = "storage-ftp")]
const FTP_IO_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(feature = "storage-ftp")]
const FTP_QUIT_TIMEOUT: Duration = Duration::from_secs(2);

/// Compare SSH SHA-256 Base64 fingerprints with case-insensitive `SHA256:` prefix stripping
/// and exact case-sensitive constant-time Base64 comparison (P1-4).
#[cfg(any(feature = "storage-sftp", test))]
pub(crate) fn sftp_host_key_fingerprint_matches(actual: &str, expected: &str) -> bool {
    fn normalize(raw: &str) -> &str {
        let trimmed = raw.trim();
        let without_prefix = if trimmed
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case("sha256:"))
        {
            &trimmed[7..]
        } else {
            trimmed
        };
        without_prefix.trim().trim_end_matches('=')
    }
    let a = normalize(actual).as_bytes();
    let b = normalize(expected).as_bytes();
    if a.is_empty() || a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Strictly validate a single remote file name for SFTP/FTP (`remote_name` in `upload_atomic`):
/// forbids empty names, `.` / `..`, path separators (`/` / `\`), and control characters (`\0`/`\r`/`\n`) (P1-3).
pub(crate) fn validate_remote_file_name(name: &str) -> ZqlResult<()> {
    if name.is_empty()
        || name.trim() != name
        || matches!(name, "." | "..")
        || name.contains("..")
        || name.contains(['/', '\\', '\0', '\r', '\n'])
        || name.chars().any(char::is_control)
    {
        return Err(ZqlError::bad_request(
            StorageMsg::RemoteFileNameInvalid.text(),
        ));
    }
    Ok(())
}

/// Validate and normalize an optional SFTP/FTP `base_path`, rejecting `..`, `\`, and control chars (P1-3).
#[cfg(any(feature = "storage-sftp", feature = "storage-ftp", test))]
fn validate_remote_base_path(raw: Option<&str>) -> ZqlResult<String> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(String::new());
    };
    if trimmed == "." {
        return Ok(String::new());
    }
    if trimmed.contains(['\\', '\0', '\r', '\n']) || trimmed.chars().any(char::is_control) {
        return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
    }
    let is_abs = trimmed.starts_with('/');
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            continue;
        }
        if matches!(seg, "." | "..") || seg.contains("..") {
            return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        return Ok(if is_abs { "/".into() } else { String::new() });
    }
    if is_abs {
        Ok(format!("/{}", segments.join("/")))
    } else {
        Ok(segments.join("/"))
    }
}

#[cfg(any(feature = "storage-sftp", feature = "storage-ftp", test))]
fn join_remote_base(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base == "/" {
        format!("/{name}")
    } else {
        format!("{base}/{name}")
    }
}

/// Validate a remote path for `download` / `delete` / `size` against configured `base_path`,
/// returning `(normalized_full_path, bare_file_name)`. Forbids `..`, out-of-scope absolute paths,
/// subdirectories, backslashes, and control characters (P1-3).
#[cfg(any(feature = "storage-sftp", feature = "storage-ftp", test))]
fn resolve_remote_scoped_path(base_raw: Option<&str>, raw: &str) -> ZqlResult<(String, String)> {
    let base = validate_remote_base_path(base_raw)?;
    if raw.is_empty()
        || raw.trim() != raw
        || raw.contains(['\\', '\0', '\r', '\n'])
        || raw.contains("..")
        || raw.chars().any(char::is_control)
    {
        return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
    }
    if !raw.contains('/') {
        validate_remote_file_name(raw)?;
        return Ok((join_remote_base(&base, raw), raw.to_string()));
    }
    // Reject absolute or multi-segment paths unless they explicitly match the configured `base_path/<file_name>`.
    let is_abs = raw.starts_with('/');
    let mut segs = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() {
            continue;
        }
        if matches!(seg, "." | "..") || seg.contains("..") {
            return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
        }
        segs.push(seg);
    }
    let normalized = if is_abs {
        format!("/{}", segs.join("/"))
    } else {
        segs.join("/")
    };
    if base.is_empty() {
        return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
    }
    let prefix = if base == "/" {
        "/".to_string()
    } else {
        format!("{base}/")
    };
    let Some(file_name) = normalized.strip_prefix(&prefix) else {
        return Err(ZqlError::bad_request(StorageMsg::RemotePathInvalid.text()));
    };
    validate_remote_file_name(file_name)?;
    Ok((join_remote_base(&base, file_name), file_name.to_string()))
}

#[cfg(feature = "storage-sftp")]
struct SftpHandler {
    expected_fp: Option<String>,
    skip_verify: bool,
}

#[cfg(feature = "storage-sftp")]
impl client::Handler for SftpHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if self.skip_verify {
            return Ok(true);
        }
        let Some(expected) = self
            .expected_fp
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(false);
        };
        let actual = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        Ok(sftp_host_key_fingerprint_matches(&actual, expected))
    }
}

#[cfg(feature = "storage-sftp")]
pub struct SftpBackupStorage {
    profile: StorageProfileRecord,
    secrets: StorageProfileSecrets,
}

#[cfg(not(feature = "storage-sftp"))]
pub struct SftpBackupStorage {
    _private: (),
}

#[cfg(not(feature = "storage-sftp"))]
#[async_trait]
impl BackupStorage for SftpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
    async fn upload_atomic(&self, _local_path: &Path, _remote_name: &str) -> ZqlResult<String> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
    async fn download(&self, _remote_path: &str, _local_dest: &Path) -> ZqlResult<u64> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
    async fn delete(&self, _remote_path: &str) -> ZqlResult<()> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
    async fn size(&self, _remote_path: &str) -> ZqlResult<u64> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        Err(storage_feature_disabled("SFTP", "storage-sftp"))
    }
}

#[cfg(feature = "storage-sftp")]
impl SftpBackupStorage {
    async fn with_connect_timeout<T, F: std::future::Future<Output = T>>(fut: F) -> ZqlResult<T> {
        tokio::time::timeout(SFTP_CONNECT_TIMEOUT, fut)
            .await
            .map_err(|_| {
                ZqlError::new(
                    504,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::SftpConnectTimeout.text(),
                )
            })
    }

    async fn with_io_timeout<T, F: std::future::Future<Output = T>>(fut: F) -> ZqlResult<T> {
        tokio::time::timeout(SFTP_IO_TIMEOUT, fut)
            .await
            .map_err(|_| {
                ZqlError::new(
                    504,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::SftpIoTimeout.text(),
                )
            })
    }

    async fn connect(&self) -> ZqlResult<SftpSession> {
        let _ = validate_remote_base_path(self.profile.base_path.as_deref())?;
        if !self.profile.skip_server_verification
            && self
                .profile
                .server_fingerprint
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
        {
            return Err(ZqlError::new(
                400,
                ErrorCode::StorageConnectionFailed,
                StorageMsg::SftpFingerprintRequired.text(),
            ));
        }

        let cfg = Arc::new(Config::default());
        let port = self.profile.port.unwrap_or(22).clamp(1, 65535) as u16;
        let handler = SftpHandler {
            expected_fp: self.profile.server_fingerprint.clone(),
            skip_verify: self.profile.skip_server_verification,
        };
        let mut handle = Self::with_connect_timeout(client::connect(
            cfg,
            (self.profile.host.as_str(), port),
            handler,
        ))
        .await?
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                i18n::format_sftp_handshake_failed(e),
            )
        })?;

        let user = self.profile.username.as_deref().unwrap_or("");
        let auth_mode = self.profile.sftp_auth_mode.as_deref().unwrap_or("PASSWORD");

        let auth =
            if auth_mode.eq_ignore_ascii_case("PRIVATE_KEY") {
                let pem = self.secrets.private_key.as_deref().ok_or_else(|| {
                    ZqlError::new(
                        400,
                        ErrorCode::StorageConnectionFailed,
                        StorageMsg::SftpPrivateKeyEmpty.text(),
                    )
                })?;
                let key = decode_secret_key(
                    pem,
                    self.secrets
                        .private_key_passphrase
                        .as_deref()
                        .filter(|s| !s.is_empty()),
                )
                .map_err(|e| {
                    ZqlError::new(
                        400,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_parse_key_failed(e),
                    )
                })?;
                let hash_alg = Self::with_connect_timeout(handle.best_supported_rsa_hash())
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            502,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_sftp_negotiate_failed(e),
                        )
                    })?
                    .flatten();
                Self::with_connect_timeout(handle.authenticate_publickey(
                    user,
                    PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg),
                ))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        401,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_key_auth_failed(e),
                    )
                })?
            } else {
                let pwd = self.secrets.password.as_deref().unwrap_or("");
                Self::with_connect_timeout(handle.authenticate_password(user, pwd))
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            401,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_sftp_pwd_auth_failed(e),
                        )
                    })?
            };
        if !matches!(auth, AuthResult::Success) {
            return Err(ZqlError::new(
                401,
                ErrorCode::StorageConnectionFailed,
                StorageMsg::SftpAuthRejected.text(),
            ));
        }

        let channel = Self::with_connect_timeout(handle.channel_open_session())
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_open_channel_failed(e),
                )
            })?;
        Self::with_connect_timeout(channel.request_subsystem(true, "sftp"))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_request_subsystem_failed(e),
                )
            })?;
        let sftp_cfg = russh_sftp::client::Config {
            max_packet_len: 262_144,
            max_concurrent_reads: 16,
            max_concurrent_writes: 16,
            max_write_packet_len: 32_768,
            request_timeout_secs: 30,
        };
        Self::with_connect_timeout(SftpSession::new_with_config(
            channel.into_stream(),
            sftp_cfg,
        ))
        .await?
        .map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                i18n::format_sftp_init_session_failed(e),
            )
        })
    }

    /// Recursively create missing `base_path` directories on the SFTP server before uploading (P-09).
    async fn ensure_base_dir(&self, sftp: &SftpSession) -> ZqlResult<String> {
        let base = validate_remote_base_path(self.profile.base_path.as_deref())?;
        if base.is_empty() || base == "/" {
            return Ok(base);
        }
        let is_abs = base.starts_with('/');
        let mut current = String::new();
        for seg in base.split('/').filter(|s| !s.is_empty()) {
            if current.is_empty() {
                if is_abs {
                    current.push('/');
                }
                current.push_str(seg);
            } else {
                current.push('/');
                current.push_str(seg);
            }
            let exists = Self::with_io_timeout(sftp.try_exists(&current))
                .await?
                .unwrap_or(false);
            if !exists && let Err(err) = Self::with_io_timeout(sftp.create_dir(&current)).await? {
                // Handle benign concurrent creation race before failing
                let now_exists = Self::with_io_timeout(sftp.try_exists(&current))
                    .await?
                    .unwrap_or(false);
                if !now_exists {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_mkdir_failed(&current, err),
                    ));
                }
            }
        }
        Ok(base)
    }

    fn remote_join(&self, name: &str) -> ZqlResult<String> {
        validate_remote_file_name(name)?;
        let base = validate_remote_base_path(self.profile.base_path.as_deref())?;
        Ok(join_remote_base(&base, name))
    }

    fn resolve_remote_path(&self, raw: &str) -> ZqlResult<String> {
        resolve_remote_scoped_path(self.profile.base_path.as_deref(), raw).map(|(full, _)| full)
    }
}

/// 512 KiB SFTP I/O buffer saturates `russh-sftp`'s 16-request × 32 KiB concurrent pipeline.
#[cfg(feature = "storage-sftp")]
const SFTP_PIPELINE_BUF_BYTES: usize = 512 * 1024;

#[cfg(feature = "storage-sftp")]
#[async_trait]
impl BackupStorage for SftpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        // Reuse a single SSH/SFTP session for dir check + write -> rename -> read -> delete probe
        // instead of performing 4 separate SSH handshakes.
        let sftp = self.connect().await?;
        let base = self.ensure_base_dir(&sftp).await?;
        let dir_to_read = if base.is_empty() { "." } else { base.as_str() };
        let _ = Self::with_io_timeout(sftp.read_dir(dir_to_read))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_read_dir_failed(dir_to_read, e),
                )
            })?;

        let token = uuid::Uuid::new_v4();
        let payload = format!("zql-storage-probe:{token}").into_bytes();
        let tmp_remote = self.remote_join(&format!(".zql-probe-{token}.tmp.part"))?;
        let final_remote = self.remote_join(&format!(".zql-probe-{token}.tmp"))?;

        let mut dst = Self::with_io_timeout(sftp.create(&tmp_remote))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_create_temp_failed(e),
                )
            })?;
        let write_res: ZqlResult<()> = async {
            Self::with_io_timeout(dst.write_all(&payload))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_write_failed(e),
                    )
                })?;
            Self::with_io_timeout(dst.shutdown()).await?.map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_flush_failed(e),
                )
            })?;
            drop(dst);
            Self::with_io_timeout(sftp.rename(&tmp_remote, &final_remote))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_rename_failed(e),
                    )
                })
        }
        .await;
        if let Err(err) = write_res {
            let _ = Self::with_io_timeout(sftp.remove_file(&tmp_remote)).await;
            return Err(err);
        }

        let verify_res: ZqlResult<()> = async {
            let mut src = Self::with_io_timeout(sftp.open(&final_remote))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_open_failed(e),
                    )
                })?;
            let mut read_back = Vec::with_capacity(payload.len());
            Self::with_io_timeout(src.read_to_end(&mut read_back))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_read_failed(e),
                    )
                })?;
            if read_back != payload {
                return Err(ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::ProbeByteMismatch.text(),
                ));
            }
            Ok(())
        }
        .await;
        let delete_res = Self::with_io_timeout(sftp.remove_file(&final_remote))
            .await
            .and_then(|r| {
                r.map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_delete_failed(e),
                    )
                })
            });
        verify_res?;
        delete_res?;
        Ok(i18n::format_sftp_probe_ok(
            &self.profile.host,
            self.profile.port.unwrap_or(22),
            dir_to_read,
        ))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        let (remote, _) = self
            .upload_atomic_with_size(local_path, remote_name)
            .await?;
        Ok(remote)
    }

    async fn upload_atomic_with_size(
        &self,
        local_path: &Path,
        remote_name: &str,
    ) -> ZqlResult<(String, u64)> {
        validate_remote_file_name(remote_name)?;
        let final_remote = self.remote_join(remote_name)?;
        let tmp_remote =
            self.remote_join(&format!(".{remote_name}.{}.tmp", uuid::Uuid::new_v4()))?;
        let sftp = self.connect().await?;
        let _ = self.ensure_base_dir(&sftp).await?;

        let mut src = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_open_local_staging_failed(e)))?;
        let mut dst = Self::with_io_timeout(sftp.create(&tmp_remote))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_create_temp_failed(e),
                )
            })?;

        let res: ZqlResult<(String, u64)> = async {
            let mut buf = vec![0u8; SFTP_PIPELINE_BUF_BYTES];
            let mut total_written = 0u64;
            loop {
                let n = src
                    .read(&mut buf)
                    .await
                    .map_err(|e| ZqlError::internal(e.to_string()))?;
                if n == 0 {
                    break;
                }
                Self::with_io_timeout(dst.write_all(&buf[..n]))
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            502,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_sftp_write_failed(e),
                        )
                    })?;
                total_written += n as u64;
            }
            Self::with_io_timeout(dst.shutdown()).await?.map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_flush_failed(e),
                )
            })?;
            drop(dst);
            // SFTP v3 `SSH_FXP_RENAME` rejects overwriting an existing target; remove old target
            // and retry once if the first rename fails because the target already exists (P-09).
            if let Err(first_err) =
                Self::with_io_timeout(sftp.rename(&tmp_remote, &final_remote)).await?
            {
                let target_exists = Self::with_io_timeout(sftp.try_exists(&final_remote))
                    .await?
                    .unwrap_or(false);
                if target_exists {
                    let _ = Self::with_io_timeout(sftp.remove_file(&final_remote)).await?;
                    Self::with_io_timeout(sftp.rename(&tmp_remote, &final_remote))
                        .await?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_sftp_rename_failed(e),
                            )
                        })?;
                } else {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_rename_failed(first_err),
                    ));
                }
            }
            Ok((final_remote, total_written))
        }
        .await;
        if res.is_err() {
            let _ = Self::with_io_timeout(sftp.remove_file(&tmp_remote)).await;
        }
        res
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let resolved = self.resolve_remote_path(remote_path)?;
        let sftp = self.connect().await?;
        let mut src = Self::with_io_timeout(sftp.open(&resolved))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_open_failed(e),
                )
            })?;
        let mut dst = tokio::fs::File::create(local_dest)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_create_local_cache_failed(e)))?;
        let mut total = 0u64;
        let mut buf = vec![0u8; SFTP_PIPELINE_BUF_BYTES];
        loop {
            let n = Self::with_io_timeout(src.read(&mut buf))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_read_failed(e),
                    )
                })?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])
                .await
                .map_err(|e| ZqlError::internal(e.to_string()))?;
            total += n as u64;
        }
        Ok(total)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let resolved = self.resolve_remote_path(remote_path)?;
        let sftp = self.connect().await?;
        Self::with_io_timeout(sftp.remove_file(&resolved))
            .await?
            .map_err(|e| match &e {
                russh_sftp::client::error::Error::Status(st)
                    if st.status_code == russh_sftp::protocol::StatusCode::NoSuchFile =>
                {
                    ZqlError::not_found(
                        ErrorCode::ArtifactFileMissing,
                        i18n::format_sftp_delete_failed(e),
                    )
                }
                russh_sftp::client::error::Error::Status(st)
                    if st.status_code == russh_sftp::protocol::StatusCode::PermissionDenied =>
                {
                    ZqlError::new(
                        403,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_sftp_delete_failed(e),
                    )
                }
                _ => ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_delete_failed(e),
                ),
            })
    }

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let resolved = self.resolve_remote_path(remote_path)?;
        let sftp = self.connect().await?;
        let meta = Self::with_io_timeout(sftp.metadata(&resolved))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_size_failed(e),
                )
            })?;
        meta.size.ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                StorageMsg::SftpMissingFileSize.text(),
            )
        })
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let base = validate_remote_base_path(self.profile.base_path.as_deref())?;
        let dir_to_read = if base.is_empty() { "." } else { base.as_str() };
        let sftp = self.connect().await?;
        let rd = Self::with_io_timeout(sftp.read_dir(dir_to_read))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_sftp_list_failed(e),
                )
            })?;
        Ok(rd
            .map(|entry| RemoteFileMeta {
                name: entry.file_name(),
                size: entry.metadata().size.unwrap_or(0),
            })
            .collect())
    }
}

// ── FTPS Custom ServerCertVerifier (skip / SHA-256 fingerprint pinning + hostname check) ──

#[cfg(feature = "storage-ftp")]
#[derive(Debug)]
pub(crate) struct FtpsCertVerifier {
    skip_verification: bool,
    expected_fingerprint: Option<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    webpki: Option<Arc<dyn ServerCertVerifier>>,
}

#[cfg(feature = "storage-ftp")]
static FTPS_WEBPKI_VERIFIER: std::sync::OnceLock<Result<Arc<dyn ServerCertVerifier>, String>> =
    std::sync::OnceLock::new();

#[cfg(feature = "storage-ftp")]
fn cached_ftps_webpki_verifier(
    provider: &Arc<rustls::crypto::CryptoProvider>,
) -> ZqlResult<Arc<dyn ServerCertVerifier>> {
    let entry = FTPS_WEBPKI_VERIFIER.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        rustls::client::WebPkiServerVerifier::builder_with_provider(
            Arc::new(roots),
            provider.clone(),
        )
        .build()
        .map(|v| v as Arc<dyn ServerCertVerifier>)
        .map_err(|e| e.to_string())
    });
    match entry {
        Ok(verifier) => Ok(verifier.clone()),
        Err(msg) => Err(ZqlError::internal(i18n::format_ftps_cert_verifier_failed(
            msg,
        ))),
    }
}

#[cfg(feature = "storage-ftp")]
impl FtpsCertVerifier {
    pub(crate) fn new(
        skip_verification: bool,
        expected_fingerprint: Option<String>,
    ) -> ZqlResult<Self> {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let expected_fingerprint = expected_fingerprint
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let webpki = if !skip_verification && expected_fingerprint.is_none() {
            Some(cached_ftps_webpki_verifier(&provider)?)
        } else {
            None
        };
        Ok(Self {
            skip_verification,
            expected_fingerprint,
            provider,
            webpki,
        })
    }

    fn fingerprint_matches(cert_der: &[u8], expected: &str) -> bool {
        let digest = Sha256::digest(cert_der);
        let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let actual_b64 = base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest);

        let cleaned = expected
            .trim()
            .strip_prefix("SHA256:")
            .or_else(|| expected.trim().strip_prefix("sha256:"))
            .unwrap_or(expected.trim())
            .trim();
        let hex_norm: String = cleaned
            .chars()
            .filter(|c| !matches!(c, ':' | '-' | ' '))
            .collect::<String>()
            .to_ascii_lowercase();
        if hex_norm == actual_hex {
            return true;
        }
        let b64_norm = cleaned.trim_end_matches('=');
        b64_norm == actual_b64
    }
}

#[cfg(feature = "storage-ftp")]
impl ServerCertVerifier for FtpsCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if self.skip_verification {
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(expected_fp) = self.expected_fingerprint.as_deref() {
            if !Self::fingerprint_matches(end_entity.as_ref(), expected_fp) {
                return Err(rustls::Error::InvalidCertificate(
                    CertificateError::ApplicationVerificationFailure,
                ));
            }
            if !cert_matches_server_name(end_entity.as_ref(), server_name) {
                return Err(rustls::Error::InvalidCertificate(
                    CertificateError::NotValidForName,
                ));
            }
            return Ok(ServerCertVerified::assertion());
        }
        if let Some(verifier) = &self.webpki {
            return verifier.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            );
        }
        Err(rustls::Error::InvalidCertificate(
            CertificateError::UnknownIssuer,
        ))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Pure-Rust DER X.509 SAN (dNSName / iPAddress) and CommonName hostname matcher for pinned FTPS certs.
#[cfg(feature = "storage-ftp")]
fn cert_matches_server_name(der: &[u8], server_name: &ServerName<'_>) -> bool {
    let (dns_sans, ip_sans, common_names) = extract_x509_names(der);
    match server_name {
        ServerName::DnsName(dns) => {
            let host = dns.as_ref().trim_end_matches('.');
            if !dns_sans.is_empty() {
                dns_sans.iter().any(|pat| dns_name_matches(pat, host))
            } else {
                common_names.iter().any(|cn| dns_name_matches(cn, host))
            }
        }
        ServerName::IpAddress(ip) => {
            let target = IpAddr::from(*ip);
            if !ip_sans.is_empty() {
                ip_sans.contains(&target)
            } else {
                let ip_str = target.to_string();
                common_names.iter().any(|cn| cn.trim() == ip_str)
            }
        }
        _ => false,
    }
}

#[cfg(feature = "storage-ftp")]
fn dns_name_matches(pattern: &str, host: &str) -> bool {
    let pat = pattern.trim().trim_end_matches('.').to_ascii_lowercase();
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if pat == host {
        return true;
    }
    if let Some(suffix) = pat.strip_prefix("*.") {
        // RFC 6125: wildcard matches exactly one leftmost label
        if let Some((label, rest)) = host.split_once('.') {
            return !label.is_empty() && !label.contains('.') && rest == suffix;
        }
    }
    false
}

#[cfg(feature = "storage-ftp")]
fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let &tag = input.first()?;
    let &b1 = input.get(1)?;
    let (len, header_len) = if b1 & 0x80 == 0 {
        (b1 as usize, 2usize)
    } else {
        let count = (b1 & 0x7F) as usize;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return None;
        }
        let mut len = 0usize;
        for &b in &input[2..2 + count] {
            len = (len << 8) | (b as usize);
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(len)?;
    if end > input.len() {
        return None;
    }
    Some((tag, &input[header_len..end], &input[end..]))
}

/// Extract `(dns_sans, ip_sans, common_names)` from a DER-encoded X.509 certificate.
#[cfg(feature = "storage-ftp")]
fn extract_x509_names(der: &[u8]) -> (Vec<String>, Vec<IpAddr>, Vec<String>) {
    // OID 2.5.4.3 (commonName)
    const OID_CN: &[u8] = &[0x55, 0x04, 0x03];
    // OID 2.5.29.17 (subjectAltName)
    const OID_SAN: &[u8] = &[0x55, 0x1D, 0x11];

    let mut dns_sans = Vec::new();
    let mut ip_sans = Vec::new();
    let mut cns = Vec::new();

    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE, ... }
    let Some((0x30, cert_body, _)) = read_der_tlv(der) else {
        return (dns_sans, ip_sans, cns);
    };
    let Some((0x30, mut tbs, _)) = read_der_tlv(cert_body) else {
        return (dns_sans, ip_sans, cns);
    };

    // Optional [0] EXPLICIT version
    if let Some((0xA0, _, rest)) = read_der_tlv(tbs) {
        tbs = rest;
    }
    // Skip serialNumber, signature, issuer, validity (4 TLVs)
    for _ in 0..4 {
        let Some((_, _, rest)) = read_der_tlv(tbs) else {
            return (dns_sans, ip_sans, cns);
        };
        tbs = rest;
    }
    // subject Name (SEQUENCE of RDNs)
    if let Some((0x30, mut subject, rest)) = read_der_tlv(tbs) {
        tbs = rest;
        while let Some((0x31, mut rdn, rem)) = read_der_tlv(subject) {
            subject = rem;
            while let Some((0x30, atv, rdn_rem)) = read_der_tlv(rdn) {
                rdn = rdn_rem;
                if let Some((0x06, oid, val_rem)) = read_der_tlv(atv)
                    && oid == OID_CN
                    && let Some((_, val_bytes, _)) = read_der_tlv(val_rem)
                    && let Ok(s) = std::str::from_utf8(val_bytes)
                {
                    cns.push(s.to_string());
                }
            }
        }
    }
    // Scan remaining TBS fields for [3] EXPLICIT extensions
    while let Some((tag, val, rest)) = read_der_tlv(tbs) {
        tbs = rest;
        if tag == 0xA3
            && let Some((0x30, mut exts, _)) = read_der_tlv(val)
        {
            while let Some((0x30, ext_body, exts_rem)) = read_der_tlv(exts) {
                exts = exts_rem;
                let Some((0x06, oid, mut ext_rest)) = read_der_tlv(ext_body) else {
                    continue;
                };
                if oid != OID_SAN {
                    continue;
                }
                // Optional critical BOOLEAN (tag 0x01)
                if let Some((0x01, _, after_bool)) = read_der_tlv(ext_rest) {
                    ext_rest = after_bool;
                }
                // extnValue OCTET STRING (tag 0x04) containing GeneralNames SEQUENCE
                if let Some((0x04, octets, _)) = read_der_tlv(ext_rest)
                    && let Some((0x30, mut gnames, _)) = read_der_tlv(octets)
                {
                    while let Some((gtag, gval, grem)) = read_der_tlv(gnames) {
                        gnames = grem;
                        match gtag {
                            // dNSName [2] IMPLICIT IA5String
                            0x82 => {
                                if let Ok(s) = std::str::from_utf8(gval) {
                                    dns_sans.push(s.to_string());
                                }
                            }
                            // iPAddress [7] IMPLICIT OCTET STRING
                            0x87 => {
                                if gval.len() == 4 {
                                    let arr: [u8; 4] = [gval[0], gval[1], gval[2], gval[3]];
                                    ip_sans.push(IpAddr::from(arr));
                                } else if gval.len() == 16 {
                                    let mut arr = [0u8; 16];
                                    arr.copy_from_slice(gval);
                                    ip_sans.push(IpAddr::from(arr));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    (dns_sans, ip_sans, cns)
}

// ── FTP / Explicit FTPS Backup Storage (`suppaftp`) ──────────────────────────

#[cfg(feature = "storage-ftp")]
pub struct FtpBackupStorage {
    profile: StorageProfileRecord,
    secrets: StorageProfileSecrets,
}

#[cfg(not(feature = "storage-ftp"))]
pub struct FtpBackupStorage {
    _private: (),
}

#[cfg(not(feature = "storage-ftp"))]
#[async_trait]
impl BackupStorage for FtpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
    async fn upload_atomic(&self, _local_path: &Path, _remote_name: &str) -> ZqlResult<String> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
    async fn download(&self, _remote_path: &str, _local_dest: &Path) -> ZqlResult<u64> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
    async fn delete(&self, _remote_path: &str) -> ZqlResult<()> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
    async fn size(&self, _remote_path: &str) -> ZqlResult<u64> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
    }
}

#[cfg(feature = "storage-ftp")]
fn is_epsv_unsupported_err(err: &suppaftp::FtpError) -> bool {
    matches!(
        err,
        suppaftp::FtpError::UnexpectedResponse(resp)
            if matches!(
                resp.status,
                suppaftp::Status::BadCommand
                    | suppaftp::Status::NotImplemented
                    | suppaftp::Status::NotImplementedParameter
                    | suppaftp::Status::CommandNotImplemented
                    | suppaftp::Status::NotAvailable
            )
    )
}

#[cfg(feature = "storage-ftp")]
fn classify_ftp_delete_error(err: suppaftp::FtpError) -> ZqlError {
    if let suppaftp::FtpError::UnexpectedResponse(ref resp) = err
        && resp.status == suppaftp::Status::FileUnavailable
    {
        let body = String::from_utf8_lossy(&resp.body).to_ascii_lowercase();
        if body.contains("permission")
            || body.contains("denied")
            || body.contains("access")
            || body.contains("forbidden")
        {
            return ZqlError::new(
                403,
                ErrorCode::StorageConnectionFailed,
                i18n::format_ftp_delete_failed(err),
            );
        }
        if body.contains("no such file")
            || body.contains("not found")
            || body.contains("does not exist")
            || body.contains("doesn't exist")
            || body.contains("cannot find")
        {
            return ZqlError::not_found(
                ErrorCode::ArtifactFileMissing,
                i18n::format_ftp_delete_failed(err),
            );
        }
    }
    ZqlError::new(
        502,
        ErrorCode::StorageConnectionFailed,
        i18n::format_ftp_delete_failed(err),
    )
}

#[cfg(feature = "storage-ftp")]
impl FtpBackupStorage {
    async fn with_connect_timeout<T, F: std::future::Future<Output = T>>(fut: F) -> ZqlResult<T> {
        tokio::time::timeout(FTP_CONNECT_TIMEOUT, fut)
            .await
            .map_err(|_| {
                ZqlError::new(
                    504,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::FtpConnectTimeout.text(),
                )
            })
    }

    async fn with_io_timeout<T, F: std::future::Future<Output = T>>(fut: F) -> ZqlResult<T> {
        tokio::time::timeout(FTP_IO_TIMEOUT, fut)
            .await
            .map_err(|_| {
                ZqlError::new(
                    504,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::FtpIoTimeout.text(),
                )
            })
    }

    async fn best_effort_quit(ftp: &mut suppaftp::tokio::AsyncRustlsFtpStream) {
        let _ = tokio::time::timeout(FTP_QUIT_TIMEOUT, ftp.quit()).await;
    }

    fn build_tls_config(&self) -> ZqlResult<rustls::ClientConfig> {
        let verifier = Arc::new(FtpsCertVerifier::new(
            self.profile.skip_server_verification,
            self.profile.server_fingerprint.clone(),
        )?);
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| ZqlError::internal(i18n::format_ftps_tls_init_failed(e)))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Ok(tls_cfg)
    }

    async fn ensure_base_dir(
        ftp: &mut suppaftp::tokio::AsyncRustlsFtpStream,
        base: &str,
    ) -> ZqlResult<()> {
        if base.is_empty() {
            return Ok(());
        }
        if Self::with_connect_timeout(ftp.cwd(base)).await?.is_ok() {
            return Ok(());
        }
        if base.starts_with('/') {
            Self::with_connect_timeout(ftp.cwd("/"))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_cwd_failed(e),
                    )
                })?;
        }
        for seg in base.split('/').filter(|s| !s.is_empty()) {
            if Self::with_connect_timeout(ftp.cwd(seg)).await?.is_ok() {
                continue;
            }
            if let Err(mk_err) = Self::with_connect_timeout(ftp.mkdir(seg)).await? {
                // Re-try cwd in case another task created the directory concurrently
                if Self::with_connect_timeout(ftp.cwd(seg)).await?.is_ok() {
                    continue;
                }
                return Err(ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_mkdir_failed(seg, mk_err),
                ));
            }
            Self::with_connect_timeout(ftp.cwd(seg))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_cwd_failed(e),
                    )
                })?;
        }
        Ok(())
    }

    async fn connect(
        &self,
        create_missing_base: bool,
    ) -> ZqlResult<suppaftp::tokio::AsyncRustlsFtpStream> {
        let base = validate_remote_base_path(self.profile.base_path.as_deref())?;
        let port = self.profile.port.unwrap_or(21).clamp(1, 65535) as u16;
        let addr = format!("{}:{port}", self.profile.host);
        let mut ftp =
            Self::with_connect_timeout(suppaftp::tokio::AsyncRustlsFtpStream::connect(&addr))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_connect_failed(e),
                    )
                })?;

        // Enable Extended Passive Mode (EPSV) by default with NAT workaround for PASV fallback (P-09)
        ftp.set_mode(suppaftp::Mode::ExtendedPassive);
        ftp.set_passive_nat_workaround(true);

        let tls_mode = self.profile.ftp_tls_mode.as_deref().unwrap_or("NONE");
        let use_ftps = tls_mode.eq_ignore_ascii_case("EXPLICIT")
            || tls_mode.eq_ignore_ascii_case("FTPS")
            || self.profile.storage_type.eq_ignore_ascii_case("FTPS");
        if use_ftps {
            let tls_cfg = self.build_tls_config()?;
            let ctx = suppaftp::tokio::AsyncRustlsConnector::from(
                suppaftp::tokio_rustls::TlsConnector::from(Arc::new(tls_cfg)),
            );
            ftp = Self::with_connect_timeout(ftp.into_secure(ctx, &self.profile.host))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftps_handshake_failed(e),
                    )
                })?;
        }

        let user = self.profile.username.as_deref().unwrap_or("anonymous");
        let pass = self.secrets.password.as_deref().unwrap_or("");
        Self::with_connect_timeout(ftp.login(user, pass))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    401,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_login_failed(e),
                )
            })?;
        Self::with_connect_timeout(ftp.transfer_type(suppaftp::types::FileType::Binary))
            .await?
            .map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_binary_mode_failed(e),
                )
            })?;
        if !base.is_empty() {
            if create_missing_base {
                Self::ensure_base_dir(&mut ftp, &base).await?;
            } else {
                Self::with_connect_timeout(ftp.cwd(&base))
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            502,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_ftp_cwd_failed(e),
                        )
                    })?;
            }
        }
        Ok(ftp)
    }

    fn resolve_remote_name(&self, raw: &str) -> ZqlResult<String> {
        resolve_remote_scoped_path(self.profile.base_path.as_deref(), raw).map(|(_, name)| name)
    }
}

#[cfg(feature = "storage-ftp")]
#[async_trait]
impl BackupStorage for FtpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        // Reuse a single FTP/FTPS control connection for PWD + write -> rename -> read -> delete
        // probe instead of opening 4 separate TLS/FTP handshakes, with EPSV->PASV fallback & timeouts.
        let mut ftp = self.connect(true).await?;
        let pwd = Self::with_io_timeout(ftp.pwd())
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_else(|| "/".into());

        let token = uuid::Uuid::new_v4();
        let payload = format!("zql-storage-probe:{token}").into_bytes();
        let tmp_name = format!(".zql-probe-{token}.tmp.part");
        let final_name = format!(".zql-probe-{token}.tmp");

        let upload_res: ZqlResult<()> = async {
            let mut cursor = std::io::Cursor::new(payload.as_slice());
            match Self::with_io_timeout(ftp.put_file(&tmp_name, &mut cursor)).await? {
                Ok(_) => {}
                Err(err) if is_epsv_unsupported_err(&err) => {
                    ftp.set_mode(suppaftp::Mode::Passive);
                    let mut retry_cursor = std::io::Cursor::new(payload.as_slice());
                    Self::with_io_timeout(ftp.put_file(&tmp_name, &mut retry_cursor))
                        .await?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_ftp_upload_failed(e),
                            )
                        })?;
                }
                Err(err) => {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_upload_failed(err),
                    ));
                }
            }
            Self::with_io_timeout(ftp.rename(tmp_name.as_str(), final_name.as_str()))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_rename_failed(e),
                    )
                })
        }
        .await;
        if let Err(err) = upload_res {
            let _ = Self::with_io_timeout(ftp.rm(&tmp_name)).await;
            Self::best_effort_quit(&mut ftp).await;
            return Err(err);
        }

        let verify_res: ZqlResult<()> = async {
            let mut stream = match Self::with_io_timeout(ftp.retr_as_stream(&final_name)).await? {
                Ok(s) => s,
                Err(err) if is_epsv_unsupported_err(&err) => {
                    ftp.set_mode(suppaftp::Mode::Passive);
                    Self::with_io_timeout(ftp.retr_as_stream(&final_name))
                        .await?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_ftp_download_failed(e),
                            )
                        })?
                }
                Err(err) => {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_download_failed(err),
                    ));
                }
            };
            let mut read_back = Vec::with_capacity(payload.len());
            Self::with_io_timeout(stream.read_to_end(&mut read_back))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_stream_cache_failed(e),
                    )
                })?;
            Self::with_io_timeout(stream.finish()).await?.map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_finish_stream_failed(e),
                )
            })?;
            if read_back != payload {
                return Err(ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    StorageMsg::ProbeByteMismatch.text(),
                ));
            }
            Ok(())
        }
        .await;
        let delete_res = Self::with_io_timeout(ftp.rm(&final_name))
            .await
            .and_then(|r| {
                r.map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_delete_failed(e),
                    )
                })
            });
        Self::best_effort_quit(&mut ftp).await;
        verify_res?;
        delete_res?;
        Ok(i18n::format_ftp_probe_ok(
            &self.profile.host,
            self.profile.port.unwrap_or(21),
            &pwd,
        ))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        validate_remote_file_name(remote_name)?;
        let mut ftp = self.connect(true).await?;
        let mut file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_open_local_staging_failed(e)))?;
        let tmp_name = format!(".{remote_name}.{}.tmp", uuid::Uuid::new_v4());
        let res: ZqlResult<String> = async {
            let mut stream = match Self::with_io_timeout(ftp.put_with_stream(&tmp_name)).await? {
                Ok(s) => s,
                Err(err) if is_epsv_unsupported_err(&err) => {
                    ftp.set_mode(suppaftp::Mode::Passive);
                    Self::with_io_timeout(ftp.put_with_stream(&tmp_name))
                        .await?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_ftp_upload_failed(e),
                            )
                        })?
                }
                Err(err) => {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_upload_failed(err),
                    ));
                }
            };
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = file
                    .read(&mut buf)
                    .await
                    .map_err(|e| ZqlError::internal(e.to_string()))?;
                if n == 0 {
                    break;
                }
                Self::with_io_timeout(stream.write_all(&buf[..n]))
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            502,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_ftp_upload_failed(e),
                        )
                    })?;
            }
            Self::with_io_timeout(stream.finish()).await?.map_err(|e| {
                ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_upload_failed(e),
                )
            })?;

            if let Err(first_err) =
                Self::with_io_timeout(ftp.rename(tmp_name.as_str(), remote_name)).await?
            {
                // Some strict FTP servers refuse RNTO if destination already exists; delete & retry once.
                if Self::with_io_timeout(ftp.rm(remote_name)).await?.is_ok() {
                    Self::with_io_timeout(ftp.rename(tmp_name.as_str(), remote_name))
                        .await?
                        .map_err(|e| {
                            ZqlError::new(
                                502,
                                ErrorCode::StorageConnectionFailed,
                                i18n::format_ftp_rename_failed(e),
                            )
                        })?;
                } else {
                    return Err(ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_rename_failed(first_err),
                    ));
                }
            }
            Ok(remote_name.to_string())
        }
        .await;
        if res.is_err() {
            let _ = Self::with_io_timeout(ftp.rm(&tmp_name)).await;
        }
        Self::best_effort_quit(&mut ftp).await;
        res
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let name = self.resolve_remote_name(remote_path)?;
        let mut ftp = self.connect(false).await?;
        let mut stream = match Self::with_io_timeout(ftp.retr_as_stream(&name)).await? {
            Ok(s) => s,
            Err(err) if is_epsv_unsupported_err(&err) => {
                ftp.set_mode(suppaftp::Mode::Passive);
                Self::with_io_timeout(ftp.retr_as_stream(&name))
                    .await?
                    .map_err(|e| {
                        ZqlError::new(
                            502,
                            ErrorCode::StorageConnectionFailed,
                            i18n::format_ftp_download_failed(e),
                        )
                    })?
            }
            Err(err) => {
                return Err(ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_download_failed(err),
                ));
            }
        };
        let mut file = tokio::fs::File::create(local_dest)
            .await
            .map_err(|e| ZqlError::internal(i18n::format_create_download_cache_failed(e)))?;
        let mut len = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = Self::with_io_timeout(stream.read(&mut buf))
                .await?
                .map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_stream_cache_failed(e),
                    )
                })?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .await
                .map_err(|e| ZqlError::internal(i18n::format_ftp_stream_cache_failed(e)))?;
            len += n as u64;
        }
        Self::with_io_timeout(stream.finish()).await?.map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                i18n::format_ftp_finish_stream_failed(e),
            )
        })?;
        Self::best_effort_quit(&mut ftp).await;
        Ok(len)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let name = self.resolve_remote_name(remote_path)?;
        let mut ftp = self.connect(false).await?;
        Self::with_io_timeout(ftp.rm(&name))
            .await?
            .map_err(classify_ftp_delete_error)?;
        Self::best_effort_quit(&mut ftp).await;
        Ok(())
    }

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let name = self.resolve_remote_name(remote_path)?;
        let mut ftp = self.connect(false).await?;
        let sz = Self::with_io_timeout(ftp.size(&name)).await?.map_err(|e| {
            ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                i18n::format_ftp_size_failed(e),
            )
        })?;
        Self::best_effort_quit(&mut ftp).await;
        Ok(sz as u64)
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut ftp = self.connect(false).await?;
        let names = match Self::with_io_timeout(ftp.nlst(None)).await? {
            Ok(n) => n,
            Err(err) if is_epsv_unsupported_err(&err) => {
                ftp.set_mode(suppaftp::Mode::Passive);
                Self::with_io_timeout(ftp.nlst(None)).await?.map_err(|e| {
                    ZqlError::new(
                        502,
                        ErrorCode::StorageConnectionFailed,
                        i18n::format_ftp_list_failed(e),
                    )
                })?
            }
            Err(err) => {
                return Err(ZqlError::new(
                    502,
                    ErrorCode::StorageConnectionFailed,
                    i18n::format_ftp_list_failed(err),
                ));
            }
        };
        Self::best_effort_quit(&mut ftp).await;
        Ok(names
            .into_iter()
            .map(|name| RemoteFileMeta { name, size: 0 })
            .collect())
    }
}

/// 允许使用已经由操作系统挂载的本机目录。
pub struct MountBackedStorage {
    protocol: String,
    mount_path: Option<PathBuf>,
}

impl MountBackedStorage {
    fn require_mount_dir(&self) -> ZqlResult<PathBuf> {
        if let Some(p) = &self.mount_path
            && p.is_dir()
        {
            return Ok(p.clone());
        }
        Err(ZqlError::new(
            501,
            ErrorCode::StorageConnectionFailed,
            i18n::format_mount_require_dir(
                &self.protocol,
                if self.protocol.eq_ignore_ascii_case("SMB") {
                    "smbShare"
                } else {
                    "nfsExportPath"
                },
            ),
        ))
    }
}

#[async_trait]
impl BackupStorage for MountBackedStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir).test_connection().await
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir)
            .upload_atomic(local_path, remote_name)
            .await
    }

    fn reuses_staging(&self, staged: &Path, remote: &str) -> bool {
        self.mount_path
            .as_ref()
            .filter(|p| p.is_dir())
            .is_some_and(|dir| LocalBackupStorage::new(dir.clone()).reuses_staging(staged, remote))
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir)
            .download(remote_path, local_dest)
            .await
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir).delete(remote_path).await
    }

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir).size(remote_path).await
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let dir = self.require_mount_dir()?;
        LocalBackupStorage::new(dir).list().await
    }
}

/// Registry constructing the right `BackupStorage` adapter for a `StorageProfileRecord`.
pub struct BackupStorageRegistry;

impl BackupStorageRegistry {
    pub fn for_profile(
        profile: StorageProfileRecord,
        secrets: StorageProfileSecrets,
    ) -> ZqlResult<Arc<dyn BackupStorage>> {
        if !profile.enabled {
            return Err(ZqlError::bad_request(i18n::format_storage_profile_disabled(
                &profile.name,
            ))
            .with_details(serde_json::json!({ "code": ErrorCode::StorageProfileDisabled })));
        }
        match profile.storage_type.to_ascii_uppercase().as_str() {
            "SFTP" => {
                #[cfg(feature = "storage-sftp")]
                {
                    Ok(Arc::new(SftpBackupStorage { profile, secrets }))
                }
                #[cfg(not(feature = "storage-sftp"))]
                {
                    let _ = secrets;
                    Err(storage_feature_disabled("SFTP", "storage-sftp"))
                }
            }
            "FTP" | "FTPS" => {
                #[cfg(feature = "storage-ftp")]
                {
                    Ok(Arc::new(FtpBackupStorage { profile, secrets }))
                }
                #[cfg(not(feature = "storage-ftp"))]
                {
                    let _ = secrets;
                    Err(storage_feature_disabled("FTP/FTPS", "storage-ftp"))
                }
            }
            "SMB" if network::configured(&profile.smb_share) => network::smb(profile, secrets),
            "NFS" if network::configured(&profile.nfs_export_path) => network::nfs(profile),
            "SMB" | "NFS" => {
                let mount_path = profile
                    .base_path
                    .as_deref()
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute() && p.is_dir());
                Ok(Arc::new(MountBackedStorage {
                    protocol: profile.storage_type.clone(),
                    mount_path,
                }))
            }
            "LOCAL" => {
                let dir = PathBuf::from(profile.base_path.unwrap_or_else(|| ".".into()));
                Ok(Arc::new(LocalBackupStorage::new(dir)))
            }
            other => Err(ZqlError::bad_request(
                i18n::format_unsupported_storage_type(other),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_storage_rejects_path_traversal_names() {
        assert!(LocalBackupStorage::validate_file_name("backup.zqlpkg").is_ok());
        assert!(LocalBackupStorage::validate_file_name("../backup.zqlpkg").is_err());
        assert!(LocalBackupStorage::validate_file_name("nested/backup.zqlpkg").is_err());
        assert!(LocalBackupStorage::validate_file_name("/tmp/backup.zqlpkg").is_err());
    }

    #[tokio::test]
    async fn local_storage_test_connection_roundtrip_and_size() {
        use zql_core::i18n::{Locale, contains_cjk, with_locale};

        let dir = tempfile::tempdir().unwrap();
        let storage = LocalBackupStorage::new(dir.path().to_path_buf());
        for &locale in Locale::ALL {
            let msg = crate::i18n::with_locale_async(locale, storage.test_connection())
                .await
                .unwrap();
            let expected =
                with_locale(locale, || i18n::format_local_probe_ok(dir.path().display()));
            assert_eq!(msg, expected);
            if locale == Locale::En {
                assert!(!contains_cjk(&msg), "en probe message leaked CJK: {msg}");
            }
        }
        // Probe file must be cleaned up
        assert!(storage.list().await.unwrap().is_empty());

        let src = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(src.path(), b"hello-backup-bytes").unwrap();
        let remote = storage.upload_atomic(src.path(), "b1.sql").await.unwrap();
        assert_eq!(storage.size(&remote).await.unwrap(), 18);
        storage.delete(&remote).await.unwrap();
    }

    #[cfg(feature = "storage-ftp")]
    fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if content.len() < 128 {
            out.push(content.len() as u8);
        } else if content.len() < 256 {
            out.push(0x81);
            out.push(content.len() as u8);
        } else {
            out.push(0x82);
            out.push((content.len() >> 8) as u8);
            out.push((content.len() & 0xFF) as u8);
        }
        out.extend_from_slice(content);
        out
    }

    #[cfg(feature = "storage-ftp")]
    fn synthetic_cert_der(cn: &str, san_dns: Option<&str>) -> Vec<u8> {
        // Minimal X.509 DER structure with subject CN and optional SAN dNSName
        let version = der_tlv(0xA0, &der_tlv(0x02, &[2]));
        let serial = der_tlv(0x02, &[1]);
        let sig_alg = der_tlv(0x30, &[]);
        let issuer = der_tlv(0x30, &[]);
        let validity = der_tlv(0x30, &[]);
        let cn_atv = der_tlv(
            0x30,
            &[
                der_tlv(0x06, &[0x55, 0x04, 0x03]),
                der_tlv(0x0C, cn.as_bytes()),
            ]
            .concat(),
        );
        let subject = der_tlv(0x30, &der_tlv(0x31, &cn_atv));
        let spki = der_tlv(0x30, &[]);
        let mut tbs_body = [version, serial, sig_alg, issuer, validity, subject, spki].concat();
        if let Some(dns) = san_dns {
            let gnames = der_tlv(0x30, &der_tlv(0x82, dns.as_bytes()));
            let ext = der_tlv(
                0x30,
                &[der_tlv(0x06, &[0x55, 0x1D, 0x11]), der_tlv(0x04, &gnames)].concat(),
            );
            let exts = der_tlv(0xA3, &der_tlv(0x30, &ext));
            tbs_body.extend_from_slice(&exts);
        }
        let tbs = der_tlv(0x30, &tbs_body);
        der_tlv(0x30, &tbs)
    }

    #[cfg(feature = "storage-ftp")]
    #[test]
    fn ftps_cert_verifier_enforces_skip_pinning_and_hostname() {
        let cert_bytes = synthetic_cert_der("ftps.internal", Some("*.backup.local"));
        let cert = CertificateDer::from(cert_bytes.clone());
        let fp_hex: String = Sha256::digest(&cert_bytes)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(":");
        let matching_host = ServerName::try_from("node1.backup.local").unwrap();
        let wrong_host = ServerName::try_from("evil.example.com").unwrap();
        let now = UnixTime::now();

        // 1. skip_server_verification accepts any cert & host
        let skip_v = FtpsCertVerifier::new(true, None).unwrap();
        assert!(
            skip_v
                .verify_server_cert(&cert, &[], &wrong_host, &[], now)
                .is_ok()
        );

        // 2. Pinned fingerprint + matching wildcard SAN succeeds
        let pin_v = FtpsCertVerifier::new(false, Some(format!("SHA256:{fp_hex}"))).unwrap();
        assert!(
            pin_v
                .verify_server_cert(&cert, &[], &matching_host, &[], now)
                .is_ok()
        );

        // 3. Pinned fingerprint + wrong hostname fails with NotValidForName
        let host_err = pin_v
            .verify_server_cert(&cert, &[], &wrong_host, &[], now)
            .unwrap_err();
        assert!(matches!(
            host_err,
            rustls::Error::InvalidCertificate(CertificateError::NotValidForName)
        ));

        // 4. Wrong fingerprint fails
        let bad_pin = FtpsCertVerifier::new(false, Some("00".repeat(32))).unwrap();
        assert!(
            bad_pin
                .verify_server_cert(&cert, &[], &matching_host, &[], now)
                .is_err()
        );
    }

    #[cfg(not(all(
        feature = "storage-sftp",
        feature = "storage-ftp",
        feature = "storage-smb",
        feature = "storage-nfs"
    )))]
    #[tokio::test]
    async fn minimal_feature_build_keeps_local_and_mount_and_returns_501_for_disabled_protocols() {
        use zql_store::{StorageProfileRequest, Store};

        fn sample_record(
            store: &Store,
            storage_type: &str,
            mutate: impl FnOnce(&mut StorageProfileRequest),
        ) -> StorageProfileRecord {
            let mut req = StorageProfileRequest {
                name: format!("test-{storage_type}-{}", uuid::Uuid::new_v4()),
                storage_type: storage_type.into(),
                host: "127.0.0.1".into(),
                enabled: true,
                ..Default::default()
            };
            mutate(&mut req);
            store.create_storage_profile(&req).unwrap()
        }

        let store = Store::open_in_memory("minimal-storage-test-key").unwrap();

        // Local and mount-backed SMB/NFS remain functional without direct network protocol features.
        let dir = tempfile::tempdir().unwrap();
        let local_p = sample_record(&store, "LOCAL", |r| {
            r.base_path = Some(dir.path().display().to_string());
        });
        let local =
            BackupStorageRegistry::for_profile(local_p, StorageProfileSecrets::default()).unwrap();
        assert!(local.test_connection().await.is_ok());

        let mount_smb = sample_record(&store, "SMB", |r| {
            r.base_path = Some(dir.path().display().to_string());
        });
        let mount = BackupStorageRegistry::for_profile(mount_smb, StorageProfileSecrets::default())
            .unwrap();
        assert!(mount.test_connection().await.is_ok());

        let direct_smb = sample_record(&store, "SMB", |r| {
            r.smb_share = Some("backups".into());
        });
        let direct_nfs = sample_record(&store, "NFS", |r| {
            r.nfs_export_path = Some("/exports/backups".into());
        });

        for (enabled, profile, expected_feature) in [
            (
                cfg!(feature = "storage-sftp"),
                sample_record(&store, "SFTP", |_| {}),
                "storage-sftp",
            ),
            (
                cfg!(feature = "storage-ftp"),
                sample_record(&store, "FTPS", |_| {}),
                "storage-ftp",
            ),
            (cfg!(feature = "storage-smb"), direct_smb, "storage-smb"),
            (cfg!(feature = "storage-nfs"), direct_nfs, "storage-nfs"),
        ] {
            if enabled {
                continue;
            }
            let err =
                match BackupStorageRegistry::for_profile(profile, StorageProfileSecrets::default())
                {
                    Ok(_) => panic!("expected 501 for disabled {expected_feature}"),
                    Err(err) => err,
                };
            assert_eq!(err.status, 501, "{expected_feature}");
            assert!(
                err.message.contains(expected_feature),
                "{expected_feature}: {}",
                err.message
            );
            assert_eq!(
                err.details
                    .as_ref()
                    .and_then(|d| d.get("missingFeature"))
                    .and_then(|v| v.as_str()),
                Some(expected_feature)
            );
        }
    }

    #[test]
    fn sftp_fingerprint_matching_is_case_sensitive_and_accepts_lowercase_prefix() {
        let actual = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789+/AbCdE";
        assert!(sftp_host_key_fingerprint_matches(actual, actual));
        assert!(sftp_host_key_fingerprint_matches(
            actual,
            &format!("SHA256:{actual}")
        ));
        assert!(sftp_host_key_fingerprint_matches(
            actual,
            &format!("sha256:{actual}")
        ));
        assert!(sftp_host_key_fingerprint_matches(
            actual,
            &format!("sha256:{actual}=")
        ));
        // Base64 is case-sensitive: flipping a single letter's case MUST fail (P1-4)
        let flipped = "abCdEfGhIjKlMnOpQrStUvWxYz0123456789+/AbCdE";
        assert!(!sftp_host_key_fingerprint_matches(actual, flipped));
        assert!(!sftp_host_key_fingerprint_matches(
            actual,
            &format!("SHA256:{flipped}")
        ));
        assert!(!sftp_host_key_fingerprint_matches(actual, ""));
        // Non-ASCII multi-byte UTF-8 input whose byte index 7 is mid-character must NOT panic
        assert!(!sftp_host_key_fingerprint_matches(actual, "指纹测试123"));
        assert!(!sftp_host_key_fingerprint_matches("指纹测试123", actual));
    }

    #[test]
    fn remote_path_and_file_name_validators_block_traversal_and_control_chars() {
        // P1-3: File names must be single safe segments
        assert!(validate_remote_file_name("backup_2026.sql").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "../evil.sql",
            "sub/backup.sql",
            "sub\\backup.sql",
            "/etc/passwd",
            "a\0b.sql",
            "a\r\nb.sql",
            "a\nb.sql",
        ] {
            assert!(
                validate_remote_file_name(bad).is_err(),
                "expected invalid remote file name: {bad:?}"
            );
        }

        // Base path validation
        assert_eq!(
            validate_remote_base_path(Some("/backups/prod/")).unwrap(),
            "/backups/prod"
        );
        assert_eq!(
            validate_remote_base_path(Some("backups/prod")).unwrap(),
            "backups/prod"
        );
        assert_eq!(validate_remote_base_path(Some("")).unwrap(), "");
        assert!(validate_remote_base_path(Some("/backups/../etc")).is_err());
        assert!(validate_remote_base_path(Some("..\\etc")).is_err());
        assert!(validate_remote_base_path(Some("/bak\r\nCWD /")).is_err());

        // Scoped remote path resolution allows either bare filename or exact `{base}/{name}`
        assert_eq!(
            resolve_remote_scoped_path(Some("/backups"), "b1.sql").unwrap(),
            ("/backups/b1.sql".to_string(), "b1.sql".to_string())
        );
        assert_eq!(
            resolve_remote_scoped_path(Some("/backups"), "/backups/b1.sql").unwrap(),
            ("/backups/b1.sql".to_string(), "b1.sql".to_string())
        );
        assert!(resolve_remote_scoped_path(Some("/backups"), "/etc/passwd").is_err());
        assert!(resolve_remote_scoped_path(Some("/backups"), "/backups/../etc/passwd").is_err());
        assert!(resolve_remote_scoped_path(Some("/backups"), "nested/b1.sql").is_err());
        assert!(resolve_remote_scoped_path(Some(""), "/etc/passwd").is_err());
    }

    #[test]
    fn mount_backed_storage_delegates_reuses_staging_when_dir_overlaps() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("snap.sql");
        std::fs::write(&file, b"SELECT 1;").unwrap();

        let profile = StorageProfileRecord {
            id: 1,
            name: "mount-same-dir".into(),
            storage_type: "SMB".into(),
            host: String::new(),
            port: None,
            base_path: Some(dir.path().display().to_string()),
            username: None,
            has_password: false,
            smb_share: None,
            smb_domain: None,
            nfs_export_path: None,
            nfs_uid: None,
            nfs_gid: None,
            nfs_groups: None,
            ftp_tls_mode: None,
            sftp_auth_mode: None,
            has_private_key: false,
            has_private_key_passphrase: false,
            server_fingerprint: None,
            skip_server_verification: false,
            enabled: true,
            last_test_status: None,
            last_test_message: None,
            last_tested_at: None,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let storage = BackupStorageRegistry::for_profile(profile, StorageProfileSecrets::default())
            .expect("mount-backed storage");
        // P2-7: Must return true when staging file is already the final file in mount_path
        assert!(storage.reuses_staging(&file, &file.display().to_string()));
    }

    #[cfg(feature = "storage-ftp")]
    #[test]
    fn ftp_epsv_unsupported_classifier_matches_rfc_error_codes() {
        let make = |status| {
            suppaftp::FtpError::UnexpectedResponse(suppaftp::types::Response::new(status, vec![]))
        };
        assert!(is_epsv_unsupported_err(&make(suppaftp::Status::BadCommand)));
        assert!(is_epsv_unsupported_err(&make(
            suppaftp::Status::NotImplemented
        )));
        assert!(is_epsv_unsupported_err(&make(
            suppaftp::Status::NotImplementedParameter
        )));
        assert!(!is_epsv_unsupported_err(&make(
            suppaftp::Status::FileUnavailable
        )));
    }
}
