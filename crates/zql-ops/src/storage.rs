use async_trait::async_trait;
use base64::Engine as _;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use zql_store::{StorageProfileRecord, StorageProfileSecrets};
use russh::client::{self, AuthResult, Config};
use russh::keys::{decode_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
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
        .map_err(|e| ZqlError::internal(format!("创建连接测试临时文件失败：{e}")))?;
    tokio::fs::write(src.path(), &payload)
        .await
        .map_err(|e| ZqlError::internal(format!("写入连接测试临时文件失败：{e}")))?;

    let remote_path = storage.upload_atomic(src.path(), &remote_name).await?;

    let dst = tempfile::NamedTempFile::new()
        .map_err(|e| ZqlError::internal(format!("创建连接测试回读文件失败：{e}")))?;
    let verify_res: ZqlResult<()> = async {
        let downloaded_len = storage.download(&remote_path, dst.path()).await?;
        let read_back = tokio::fs::read(dst.path())
            .await
            .map_err(|e| ZqlError::internal(format!("读取连接测试回读文件失败：{e}")))?;
        if downloaded_len != payload.len() as u64 || read_back != payload {
            return Err(ZqlError::new(
                502,
                ErrorCode::StorageConnectionFailed,
                "存储读写校验失败：回读内容与写入字节不一致。",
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
        probe_write_read_delete(self).await?;
        Ok(format!("本地存储读写与删除探测正常：{}", self.base_dir.display()))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        Self::validate_file_name(remote_name)?;
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(format!("创建目标目录失败：{e}")))?;
        let base = tokio::fs::canonicalize(&self.base_dir)
            .await
            .map_err(|e| ZqlError::internal(format!("解析目标目录失败：{e}")))?;
        let dest = base.join(remote_name);
        if self.reuses_staging(local_path, &dest.to_string_lossy()) {
            return Ok(dest.display().to_string());
        }
        let tmp = base.join(format!(".{remote_name}.{}.tmp", uuid::Uuid::new_v4()));
        let res: ZqlResult<String> = async {
            tokio::fs::copy(local_path, &tmp)
                .await
                .map_err(|e| ZqlError::internal(format!("复制备份暂存文件失败：{e}")))?;
            tokio::fs::rename(&tmp, &dest)
                .await
                .map_err(|e| ZqlError::internal(format!("原子重命名备份文件失败：{e}")))?;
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

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let p = self.resolve_existing(remote_path)?;
        let meta = tokio::fs::metadata(&p)
            .await
            .map_err(|e| ZqlError::bad_request(format!("获取本地备份文件大小失败：{e}")))?;
        Ok(meta.len())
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
        drop(sftp);
        probe_write_read_delete(self).await?;
        Ok(format!(
            "SFTP 读写与删除探测正常：{}:{}{}",
            self.profile.host,
            self.profile.port.unwrap_or(22),
            base
        ))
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

        let res: ZqlResult<String> = async {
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
            dst.shutdown()
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("刷新 SFTP 文件失败：{e}")))?;
            drop(dst);
            sftp.rename(&tmp_remote, &final_remote)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("SFTP 原子重命名失败：{e}")))?;
            Ok(final_remote)
        }
        .await;
        if res.is_err() {
            let _ = sftp.remove_file(&tmp_remote).await;
        }
        res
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

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let sftp = self.connect().await?;
        let meta = sftp
            .metadata(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("获取 SFTP 文件大小失败：{e}")))?;
        meta.size.ok_or_else(|| {
            ZqlError::new(502, ErrorCode::StorageConnectionFailed, "SFTP 服务端未返回文件字节大小。")
        })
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

// ── FTPS Custom ServerCertVerifier (skip / SHA-256 fingerprint pinning + hostname check) ──

#[derive(Debug)]
pub(crate) struct FtpsCertVerifier {
    skip_verification: bool,
    expected_fingerprint: Option<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    webpki: Option<Arc<dyn ServerCertVerifier>>,
}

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
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
                Arc::new(roots),
                provider.clone(),
            )
            .build()
            .map_err(|e| ZqlError::internal(format!("初始化 FTPS 证书校验器失败：{e}")))?;
            Some(verifier as Arc<dyn ServerCertVerifier>)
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

pub struct FtpBackupStorage {
    profile: StorageProfileRecord,
    secrets: StorageProfileSecrets,
}

impl FtpBackupStorage {
    fn build_tls_config(&self) -> ZqlResult<rustls::ClientConfig> {
        let verifier = Arc::new(FtpsCertVerifier::new(
            self.profile.skip_server_verification,
            self.profile.server_fingerprint.clone(),
        )?);
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| ZqlError::internal(format!("初始化 FTPS TLS 失败：{e}")))?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth();
        Ok(tls_cfg)
    }

    async fn connect(&self) -> ZqlResult<suppaftp::tokio::AsyncRustlsFtpStream> {
        let port = self.profile.port.unwrap_or(21).clamp(1, 65535) as u16;
        let addr = format!("{}:{port}", self.profile.host);
        let mut ftp = suppaftp::tokio::AsyncRustlsFtpStream::connect(&addr)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 连接失败：{e}")))?;

        let tls_mode = self.profile.ftp_tls_mode.as_deref().unwrap_or("NONE");
        let use_ftps = tls_mode.eq_ignore_ascii_case("EXPLICIT")
            || tls_mode.eq_ignore_ascii_case("FTPS")
            || self.profile.storage_type.eq_ignore_ascii_case("FTPS");
        if use_ftps {
            let tls_cfg = self.build_tls_config()?;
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
        probe_write_read_delete(self).await?;
        Ok(format!(
            "FTP/FTPS 读写与删除探测正常：{}:{} ({pwd})",
            self.profile.host,
            self.profile.port.unwrap_or(21)
        ))
    }

    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        let mut ftp = self.connect().await?;
        let file = tokio::fs::File::open(local_path)
            .await
            .map_err(|e| ZqlError::internal(format!("打开本地暂存文件失败：{e}")))?;
        let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, file);
        let tmp_name = format!(".{remote_name}.tmp");
        let res: ZqlResult<String> = async {
            ftp.put_file(&tmp_name, &mut reader)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 上传失败：{e}")))?;
            ftp.rename(tmp_name.as_str(), remote_name)
                .await
                .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("FTP 原子改名失败：{e}")))?;
            Ok(remote_name.to_string())
        }
        .await;
        if res.is_err() {
            let _ = ftp.rm(&tmp_name).await;
        }
        let _ = ftp.quit().await;
        res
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

    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        let mut ftp = self.connect().await?;
        let sz = ftp
            .size(remote_path)
            .await
            .map_err(|e| ZqlError::new(502, ErrorCode::StorageConnectionFailed, format!("获取 FTP 文件大小失败：{e}")))?;
        let _ = ftp.quit().await;
        Ok(sz as u64)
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
            format!(
                "{} 请填写 {} 以直连，或将 basePath 设为已挂载的本机绝对目录。",
                self.protocol,
                if self.protocol.eq_ignore_ascii_case("SMB") {
                    "smbShare"
                } else {
                    "nfsExportPath"
                }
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
        let dir = tempfile::tempdir().unwrap();
        let storage = LocalBackupStorage::new(dir.path().to_path_buf());
        let msg = storage.test_connection().await.unwrap();
        assert!(msg.contains("探测正常"));
        // Probe file must be cleaned up
        assert!(storage.list().await.unwrap().is_empty());

        let src = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(src.path(), b"hello-backup-bytes").unwrap();
        let remote = storage.upload_atomic(src.path(), "b1.sql").await.unwrap();
        assert_eq!(storage.size(&remote).await.unwrap(), 18);
        storage.delete(&remote).await.unwrap();
    }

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

    fn synthetic_cert_der(cn: &str, san_dns: Option<&str>) -> Vec<u8> {
        // Minimal X.509 DER structure with subject CN and optional SAN dNSName
        let version = der_tlv(0xA0, &der_tlv(0x02, &[2]));
        let serial = der_tlv(0x02, &[1]);
        let sig_alg = der_tlv(0x30, &[]);
        let issuer = der_tlv(0x30, &[]);
        let validity = der_tlv(0x30, &[]);
        let cn_atv = der_tlv(
            0x30,
            &[der_tlv(0x06, &[0x55, 0x04, 0x03]), der_tlv(0x0C, cn.as_bytes())].concat(),
        );
        let subject = der_tlv(0x30, &der_tlv(0x31, &cn_atv));
        let spki = der_tlv(0x30, &[]);
        let mut tbs_body = [version, serial, sig_alg, issuer, validity, subject, spki].concat();
        if let Some(dns) = san_dns {
            let gnames = der_tlv(0x30, &der_tlv(0x82, dns.as_bytes()));
            let ext = der_tlv(
                0x30,
                &[
                    der_tlv(0x06, &[0x55, 0x1D, 0x11]),
                    der_tlv(0x04, &gnames),
                ]
                .concat(),
            );
            let exts = der_tlv(0xA3, &der_tlv(0x30, &ext));
            tbs_body.extend_from_slice(&exts);
        }
        let tbs = der_tlv(0x30, &tbs_body);
        der_tlv(0x30, &tbs)
    }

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
        assert!(skip_v
            .verify_server_cert(&cert, &[], &wrong_host, &[], now)
            .is_ok());

        // 2. Pinned fingerprint + matching wildcard SAN succeeds
        let pin_v = FtpsCertVerifier::new(false, Some(format!("SHA256:{fp_hex}"))).unwrap();
        assert!(pin_v
            .verify_server_cert(&cert, &[], &matching_host, &[], now)
            .is_ok());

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
        assert!(bad_pin
            .verify_server_cert(&cert, &[], &matching_host, &[], now)
            .is_err());
    }
}
