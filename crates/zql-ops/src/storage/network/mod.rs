//! 每次操作只连接配置的共享目录，历史记录中只保存文件名。
#[cfg(feature = "storage-nfs")]
mod nfs;
#[cfg(feature = "storage-smb")]
mod smb;

use super::BackupStorage;
use std::sync::Arc;
use zql_core::ZqlResult;
use zql_store::{StorageProfileRecord, StorageProfileSecrets};

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use super::RemoteFileMeta;
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use crate::i18n::storage as i18n;
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use crate::i18n::storage::StorageMsg;
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use async_trait::async_trait;
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use std::{path::Path, time::Duration};
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use tokio::{fs::File, io::AsyncWriteExt};
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
use zql_core::{ErrorCode, ZqlError};

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
const IO_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
const CHUNK: usize = 64 * 1024;

pub(super) fn configured(field: &Option<String>) -> bool {
    field.as_deref().is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn smb(
    p: StorageProfileRecord,
    secrets: StorageProfileSecrets,
) -> ZqlResult<Arc<dyn BackupStorage>> {
    #[cfg(feature = "storage-smb")]
    {
        Ok(Arc::new(NetworkStorage::Smb(smb::Config::new(p, secrets)?)))
    }
    #[cfg(not(feature = "storage-smb"))]
    {
        let _ = (p, secrets);
        Err(super::storage_feature_disabled("SMB", "storage-smb"))
    }
}

pub(super) fn nfs(p: StorageProfileRecord) -> ZqlResult<Arc<dyn BackupStorage>> {
    #[cfg(feature = "storage-nfs")]
    {
        Ok(Arc::new(NetworkStorage::Nfs(nfs::Config::new(p)?)))
    }
    #[cfg(not(feature = "storage-nfs"))]
    {
        let _ = p;
        Err(super::storage_feature_disabled("NFSv3", "storage-nfs"))
    }
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn failure(status: u16, message: impl Into<String>) -> ZqlError {
    ZqlError::new(status, ErrorCode::StorageConnectionFailed, message)
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn local_error(err: std::io::Error) -> ZqlError {
    ZqlError::internal(i18n::format_network_local_staging_io(err))
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn endpoint(p: &StorageProfileRecord, default: u16) -> ZqlResult<(String, u16)> {
    let port = u16::try_from(p.port.unwrap_or(default.into()))
        .ok()
        .filter(|v| *v != 0)
        .ok_or_else(|| failure(400, StorageMsg::NetworkInvalidPort.text()))?;
    let host = p.host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty()
        || host.contains(['/', '\\', '@', '\0'])
        || host.chars().any(char::is_whitespace)
        || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err())
    {
        return Err(failure(400, StorageMsg::NetworkInvalidHost.text()));
    }
    Ok((host.to_owned(), port))
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
        && !name.ends_with(['.', ' '])
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn check_name(name: &str) -> ZqlResult<()> {
    if valid_name(name) {
        Ok(())
    } else {
        Err(failure(400, StorageMsg::NetworkInvalidFileName.text()))
    }
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
fn directory(path: &str) -> ZqlResult<&str> {
    let path = path.trim().trim_matches('/');
    if !path.is_empty() && path.split('/').any(|s| !valid_name(s)) {
        return Err(failure(400, StorageMsg::NetworkInvalidDirPath.text()));
    }
    Ok(path)
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
enum NetworkStorage {
    #[cfg(feature = "storage-smb")]
    Smb(smb::Config),
    #[cfg(feature = "storage-nfs")]
    Nfs(nfs::Config),
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
#[async_trait]
trait Session: Send {
    async fn probe(&mut self) -> ZqlResult<()>;
    async fn upload(&mut self, src: File, name: &str, tmp: &str) -> ZqlResult<()>;
    async fn download(&mut self, name: &str, dst: &mut File) -> ZqlResult<u64>;
    async fn delete(&mut self, name: &str) -> ZqlResult<()>;
    async fn size(&mut self, name: &str) -> ZqlResult<u64>;
    async fn list(&mut self) -> ZqlResult<Vec<RemoteFileMeta>>;
    async fn close(self: Box<Self>) {}
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
impl NetworkStorage {
    fn protocol(&self) -> &'static str {
        match self {
            #[cfg(feature = "storage-smb")]
            Self::Smb(_) => "SMB",
            #[cfg(feature = "storage-nfs")]
            Self::Nfs(_) => "NFSv3",
        }
    }
    async fn connect(&self) -> ZqlResult<Box<dyn Session>> {
        tokio::time::timeout(CONNECT_TIMEOUT, async {
            match self {
                #[cfg(feature = "storage-smb")]
                Self::Smb(cfg) => cfg.connect().await,
                #[cfg(feature = "storage-nfs")]
                Self::Nfs(cfg) => cfg.connect().await,
            }
        })
        .await
        .map_err(|_| failure(504, i18n::format_network_connect_timeout(self.protocol())))?
    }
}

#[cfg(any(feature = "storage-smb", feature = "storage-nfs"))]
#[async_trait]
impl BackupStorage for NetworkStorage {
    async fn test_connection(&self) -> ZqlResult<String> {
        let mut session = self.connect().await?;
        let result = session.probe().await;
        session.close().await;
        result?;
        super::probe_write_read_delete(self).await?;
        Ok(i18n::format_network_probe_ok(self.protocol()))
    }
    async fn upload_atomic(&self, local_path: &Path, remote_name: &str) -> ZqlResult<String> {
        check_name(remote_name)?;
        let src = File::open(local_path).await.map_err(local_error)?;
        let tmp = format!(".zql-{}.tmp", uuid::Uuid::new_v4());
        let mut session = self.connect().await?;
        let result = session.upload(src, remote_name, &tmp).await;
        session.close().await;
        result.map(|()| remote_name.to_owned())
    }
    async fn download(&self, remote_path: &str, local_dest: &Path) -> ZqlResult<u64> {
        check_name(remote_path)?;
        let parent = local_dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let (file, tmp) = tempfile::NamedTempFile::new_in(parent)
            .map_err(local_error)?
            .into_parts();
        let mut dst = File::from_std(file);
        let mut session = self.connect().await?;
        let result = session.download(remote_path, &mut dst).await;
        session.close().await;
        let bytes = result?;
        dst.flush().await.map_err(local_error)?;
        drop(dst);
        tmp.persist(local_dest).map_err(|e| local_error(e.error))?;
        Ok(bytes)
    }
    async fn delete(&self, remote_path: &str) -> ZqlResult<()> {
        check_name(remote_path)?;
        let mut session = self.connect().await?;
        let result = session.delete(remote_path).await;
        session.close().await;
        result
    }
    async fn size(&self, remote_path: &str) -> ZqlResult<u64> {
        check_name(remote_path)?;
        let mut session = self.connect().await?;
        let result = session.size(remote_path).await;
        session.close().await;
        result
    }
    async fn list(&self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut session = self.connect().await?;
        let result = session.list().await;
        session.close().await;
        result
    }
}
