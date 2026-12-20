use async_trait::async_trait;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_store::{StorageProfileRecord, StorageProfileSecrets};
use russh::client::{self, AuthResult, Config};
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod network;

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
    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64>;
    async fn delete(&self, remote_path: &str) -> ZqlResult<()>;
    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>>;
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
            || path.components().any(|component| {
                !matches!(component, std::path::Component::Normal(_))
            })
        {
            return Err(ZqlError::bad_request(
                "备份文件名只能是当前目录下的普通文件名。",
            ));
        }
        Ok(())
    }

    fn resolve_existing(&self, raw: &str) -> ZqlResult<PathBuf> {
        let base = std::fs::canonicalize(&self.base_dir)
            .map_err(|e| ZqlError::bad_request(format!("无法解析本地存储目录：{e}")))?;
        let candidate = Path::new(raw);
        let candidate = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            base.join(candidate)
        };
        let resolved = std::fs::canonicalize(&candidate)
            .map_err(|e| ZqlError::bad_request(format!("无法读取本地备份文件：{e}")))?;
        if !resolved.starts_with(&base) {
            return Err(ZqlError::forbidden(
                ErrorCode::StorageConnectionFailed,
                "本地备份文件路径必须位于配置的存储目录内。",
            ));
        }
        Ok(resolved)
    }
}

#[async_trait]
impl BackupStorage for LocalBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .map_err(|e| ZqlError::new(500, ErrorCode::StorageConnectionFailed, format!("无法访问本地目录：{e}")))?;
        Ok(format!("本地存储可用：{}", self.base_dir.display()))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        Self::validate_file_name(remote_name)?;
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(format!("创建目标目录失败：{e}")))?;
        let dest = self.base_dir.join(remote_name);
        let tmp = self.base_dir.join(format!(".{remote_name}.tmp"));
        tokio::fs::copy(local_path, &tmp)
            .await
            .map_err(|e| ZqlError::internal(format!("复制备份暂存文件失败：{e}")))?;
        tokio::fs::rename(&tmp, &dest)
            .await
            .map_err(|e| ZqlError::internal(format!("原子重命名备份文件失败：{e}")))?;
        Ok(dest.display().to_string())
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let source = self.resolve_existing(remote_path)?;
        let bytes = tokio::fs::copy(source, local_dest)
            .await
            .map_err(|e| ZqlError::bad_request(format!("读取备份文件失败：{e}")))?;
        Ok(bytes)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let p = self.resolve_existing(remote_path)?;
        if p.exists() {
            tokio::fs::remove_file(p)
                .await
                .map_err(|e| ZqlError::internal(format!("删除备份文件失败：{e}")))?;
        }
        Ok(())
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut out = Vec::new();
        if !self.base_dir.exists() {
            return Ok(out);
        }
        let mut rd = tokio::fs::read_dir(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(format!("遍历目录失败：{e}")))?;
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

struct SftpHandler {
    expected_fp: Option<String>,
    skip_verify: bool,
}

impl client::Handler for SftpHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if self.skip_verify {
            return Ok(true);
        }
        let Some(expected) = self.expected_fp.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(false);
        };
        let actual = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        fn norm(s: &str) -> &str {
            s.trim().trim_start_matches("SHA256:").trim_end_matches('=')
        }
        Ok(norm(&actual).eq_ignore_ascii_case(norm(expected)))
    }
}

pub struct SftpBackupStorage {
    profile: StorageProfileRecord,
    secrets: StorageProfileSecrets,
}

impl SftpBackupStorage {
    async fn connect(&self) -> ZqlResult<SftpSession> {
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
                "SFTP 默认要求配置主机密钥 SHA256 指纹，或显式开启跳过服务端校验。",
            ));
        }

        let cfg = Arc::new(Config::default());
        let port = self.profile.port.unwrap_or(22).clamp(1, 65535) as u16;
        let handler = SftpHandler {
            expected_fp: self.profile.server_fingerprint.clone(),
            skip_verify: self.profile.skip_server_verification,
        };
        let mut handle = tokio::time::timeout(
            Duration::from_secs(10),
            client::connect(cfg, (self.profile.host.as_str(), port), handler),
        )
        .await
        .map_err(|_| ZqlError::new(504, ErrorCode::StorageConnectionFailed, "SFTP 连接超时。"))?
        .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("SFTP 握手失败：{e}")))?;

        let user = self.profile.username.as_deref().unwrap_or("");
        let auth_mode = self
            .profile
            .sftp_auth_mode
            .as_deref()
            .unwrap_or("PASSWORD");

        let auth = if auth_mode.eq_ignore_ascii_case("PRIVATE_KEY") {
            let pem = self.secrets.private_key.as_deref().ok_or_else(|| {
                ZqlError::new(400, ErrorCode::StorageConnectionFailed, "SFTP 私钥不能为空。")
            })?;
            let key = decode_secret_key(
                pem,
                self.secrets
                    .private_key_passphrase
                    .as_deref()
                    .filter(|s| !s.is_empty()),
            )
            .map_err(|e| ZqlError::new(400, ErrorCode::StorageConnectionFailed, format!("解析 SFTP 私钥失败：{e}")))?;
            let hash_alg = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("SFTP 协商算法失败：{e}")))?
                .flatten();
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg))
                .await
                .map_err(|e| ZqlError::new(401, ErrorCode::StorageConnectionFailed, format!("SFTP 私钥认证失败：{e}")))?
        } else {
            let pwd = self.secrets.password.as_deref().unwrap_or("");
            handle
                .authenticate_password(user, pwd)
                .await
                .map_err(|e| ZqlError::new(401, ErrorCode::StorageConnectionFailed, format!("SFTP 口令认证失败：{e}")))?
        };
        if !matches!(auth, AuthResult::Success) {
            return Err(ZqlError::new(401, ErrorCode::StorageConnectionFailed, "SFTP 认证被拒绝。"));
        }

        let channel = handle
            .channel_open_session()
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("打开 SFTP 通道失败：{e}")))?;
        channel
            .request_subsystem(true, "sftp")
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("请求 SFTP 子系统失败：{e}")))?;
        SftpSession::new(channel.into_stream())
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("初始化 SFTP 会话失败：{e}")))
    }

    fn remote_join(&self, name: &str) -> String {
        let base = self
            .profile
            .base_path
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .trim_end_matches('/');
        if base.is_empty() {
            name.to_string()
        } else {
            format!("{base}/{name}")
        }
    }
}

#[async_trait]
impl BackupStorage for SftpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        let sftp = self.connect().await?;
        let base = self.profile.base_path.as_deref().unwrap_or(".");
        let _ = sftp.read_dir(base).await.map_err(|e| {
            ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("无法读取 SFTP 目录「{base}」：{e}"))
        })?;
        Ok(format!("SFTP 连接正常：{}:{}{}", self.profile.host, self.profile.port.unwrap_or(22), base))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        let sftp = self.connect().await?;
        let tmp_remote = self.remote_join(&format!(".{remote_name}.tmp"));
        let final_remote = self.remote_join(remote_name);

        let mut src = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ZqlError::internal(format!("打开本地暂存文件失败：{e}")))?;
        let mut dst = sftp
            .create(&tmp_remote)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("创建 SFTP 暂存文件失败：{e}")))?;

        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = src.read(&mut buf).await.map_err(|e| ZqlError::internal(e.to_string()))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n])
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("写入 SFTP 失败：{e}")))?;
        }
        dst.shutdown().await.ok();
        sftp.rename(&tmp_remote, &final_remote)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("SFTP 原子重命名失败：{e}")))?;
        Ok(final_remote)
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let sftp = self.connect().await?;
        let mut src = sftp
            .open(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("打开 SFTP 文件失败：{e}")))?;
        let mut dst = tokio::fs::File::create(local_dest)
            .await
            .map_err(|e| ZqlError::internal(format!("创建本地缓存文件失败：{e}")))?;
        let mut total = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = src
                .read(&mut buf)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("读取 SFTP 失败：{e}")))?;
            if n == 0 {
                break;
            }
            dst.write_all(&buf[..n]).await.map_err(|e| ZqlError::internal(e.to_string()))?;
            total += n as u64;
        }
        Ok(total)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let sftp = self.connect().await?;
        sftp.remove_file(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("删除 SFTP 文件失败：{e}")))
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let sftp = self.connect().await?;
        let base = self.profile.base_path.as_deref().unwrap_or(".");
        let rd = sftp
            .read_dir(base)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("列出 SFTP 目录失败：{e}")))?;
        Ok(rd
            .map(|entry| RemoteFileMeta {
                name: entry.file_name(),
                size: entry.metadata().size.unwrap_or(0),
            })
            .collect())
    }
}

// ── FTP / Explicit FTPS Backup Storage (`suppaftp`) ──────────────────────────

pub struct FtpBackupStorage {
    profile: StorageProfileRecord,
    secrets: StorageProfileSecrets,
}

impl FtpBackupStorage {
    async fn connect(&self) -> ZqlResult<suppaftp::tokio::AsyncRustlsFtpStream> {
        let port = self.profile.port.unwrap_or(21).clamp(1, 65535) as u16;
        let addr = format!("{}:{port}", self.profile.host);
        let mut ftp = suppaftp::tokio::AsyncRustlsFtpStream::connect(&addr)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 连接失败：{e}")))?;

        let tls_mode = self.profile.ftp_tls_mode.as_deref().unwrap_or("NONE");
        if tls_mode.eq_ignore_ascii_case("EXPLICIT") || tls_mode.eq_ignore_ascii_case("FTPS") {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[allow(deprecated)]
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .map_err(|e| ZqlError::internal(format!("初始化 FTPS TLS 失败：{e}")))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            let ctx = suppaftp::tokio::AsyncRustlsConnector::from(
                suppaftp::tokio_rustls::TlsConnector::from(Arc::new(tls_cfg)),
            );
            ftp = ftp
                .into_secure(ctx, &self.profile.host)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTPS 显式 TLS 握手失败：{e}")))?;
        }

        let user = self.profile.username.as_deref().unwrap_or("anonymous");
        let pass = self.secrets.password.as_deref().unwrap_or("");
        ftp.login(user, pass)
            .await
            .map_err(|e| ZqlError::new(401, ErrorCode::StorageConnectionFailed, format!("FTP 登录失败：{e}")))?;
        ftp.transfer_type(suppaftp::types::FileType::Binary)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("切换 FTP 二进制模式失败：{e}")))?;
        if let Some(base) = self.profile.base_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            ftp.cwd(base)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("切换 FTP 目录失败：{e}")))?;
        }
        Ok(ftp)
    }
}

#[async_trait]
impl BackupStorage for FtpBackupStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        let mut ftp = self.connect().await?;
        let pwd = ftp.pwd().await.unwrap_or_else(|_| "/".into());
        let _ = ftp.quit().await;
        Ok(format!("FTP/FTPS 连接正常：{}:{} ({pwd})", self.profile.host, self.profile.port.unwrap_or(21)))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        let mut ftp = self.connect().await?;
        let file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ZqlError::internal(format!("打开本地暂存文件失败：{e}")))?;
        let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, file);
        let tmp_name = format!(".{remote_name}.tmp");
        ftp.put_file(&tmp_name, &mut reader)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 上传失败：{e}")))?;
        ftp.rename(tmp_name.as_str(), remote_name)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 原子改名失败：{e}")))?;
        let _ = ftp.quit().await;
        Ok(remote_name.to_string())
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        let mut ftp = self.connect().await?;
        let mut stream = ftp
            .retr_as_stream(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 下载失败：{e}")))?;
        let mut file = tokio::fs::File::create(local_dest)
            .await
            .map_err(|e| ZqlError::internal(format!("创建下载缓存文件失败：{e}")))?;
        let len = tokio::io::copy(&mut stream, &mut file)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("流式写入 FTP 下载缓存失败：{e}")))?;
        stream
            .finish()
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("完成 FTP 下载流失败：{e}")))?;
        let _ = ftp.quit().await;
        Ok(len)
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        let mut ftp = self.connect().await?;
        ftp.rm(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 删除失败：{e}")))?;
        let _ = ftp.quit().await;
        Ok(())
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut ftp = self.connect().await?;
        let names = ftp
            .nlst(None)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 列举目录失败：{e}")))?;
        let _ = ftp.quit().await;
        Ok(names
            .into_iter()
            .map(|name| RemoteFileMeta { name, size: 0 })
            .collect())
    }
}

/// 兼容未指定共享名或导出路径的旧挂载配置。
pub struct MountBackedStorage {
    protocol: String,
    mount_path: Option<PathBuf>,
}

#[async_trait]
impl BackupStorage for MountBackedStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        if let Some(p) = &self.mount_path
            && p.is_dir()
        {
            return LocalBackupStorage::new(p.clone()).test_connection().await;
        }
        Err(ZqlError::new(
            501,
            ErrorCode::StorageConnectionFailed,
            format!(
                "{} 请填写 {} 以直连，或将 basePath 设为已挂载的本机绝对目录。",
                self.protocol, if self.protocol.eq_ignore_ascii_case("SMB") { "smbShare" } else { "nfsExportPath" }
            ),
        ))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        self.test_connection().await?;
        LocalBackupStorage::new(self.mount_path.clone().unwrap())
            .upload_atomic(local_path, remote_name)
            .await
    }

    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        self.test_connection().await?;
        LocalBackupStorage::new(self.mount_path.clone().unwrap())
            .download(remote_path, local_dest)
            .await
    }

    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        self.test_connection().await?;
        LocalBackupStorage::new(self.mount_path.clone().unwrap())
            .delete(remote_path)
            .await
    }

    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        self.test_connection().await?;
        LocalBackupStorage::new(self.mount_path.clone().unwrap())
            .list()
            .await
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
            return Err(ZqlError::bad_request(format!(
                "文件服务「{}」已停用。",
                profile.name
            ))
            .with_details(serde_json::json!({ "code": ErrorCode::StorageProfileDisabled })));
        }
        match profile.storage_type.to_ascii_uppercase().as_str() {
            "SFTP" => Ok(Arc::new(SftpBackupStorage { profile, secrets })),
            "FTP" | "FTPS" => Ok(Arc::new(FtpBackupStorage { profile, secrets })),
            "SMB" if network::configured(&profile.smb_share) => {
                Ok(Arc::new(network::NetworkStorage::smb(profile, secrets)?))
            }
            "NFS" if network::configured(&profile.nfs_export_path) => {
                Ok(Arc::new(network::NetworkStorage::nfs(profile)?))
            }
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
            other => Err(ZqlError::bad_request(format!("不支持的存储类型：{other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LocalBackupStorage;

    #[test]
    fn local_storage_rejects_path_traversal_names() {
        assert!(LocalBackupStorage::validate_file_name("backup.zqlpkg").is_ok());
        assert!(LocalBackupStorage::validate_file_name("../backup.zqlpkg").is_err());
        assert!(LocalBackupStorage::validate_file_name("nested/backup.zqlpkg").is_err());
        assert!(LocalBackupStorage::validate_file_name("/tmp/backup.zqlpkg").is_err());
    }
}
