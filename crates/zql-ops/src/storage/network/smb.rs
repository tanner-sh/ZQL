use super::*;
use smb2::{ClientConfig, ErrorKind, RenameOptions, SmbClient, Tree};
use tokio::io::AsyncReadExt;

pub(in crate::storage) struct Config {
    client: ClientConfig,
    share: String,
    base: String,
}

fn smb_error(err: smb2::Error) -> ZqlError {
    let (status, reason) = match err.kind() {
        ErrorKind::AuthRequired | ErrorKind::GuestSessionRefused => {
            (401, StorageMsg::SmbErrAuthFailed)
        }
        ErrorKind::AccessDenied => (403, StorageMsg::SmbErrAccessDenied),
        ErrorKind::NotFound => (404, StorageMsg::SmbErrNotFound),
        ErrorKind::TimedOut => (504, StorageMsg::SmbErrTimedOut),
        ErrorKind::DiskFull => (507, StorageMsg::SmbErrDiskFull),
        ErrorKind::SharingViolation => (409, StorageMsg::SmbErrSharingViolation),
        ErrorKind::NotADirectory | ErrorKind::IsADirectory => {
            (400, StorageMsg::SmbErrPathTypeMismatch)
        }
        _ => (502, StorageMsg::SmbErrRequestFailed),
    };
    failure(status, i18n::format_smb_error(reason, err.kind()))
}

impl Config {
    pub(super) fn new(p: StorageProfileRecord, secrets: StorageProfileSecrets) -> ZqlResult<Self> {
        let (host, port) = endpoint(&p, 445)?;
        let share = p.smb_share.as_deref().unwrap_or_default().trim();
        if !valid_name(share) {
            return Err(failure(400, StorageMsg::SmbInvalidShare.text()));
        }
        let base = directory(p.base_path.as_deref().unwrap_or_default())?.to_owned();
        let addr = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let client = ClientConfig {
            addr,
            username: p.username.unwrap_or_default(),
            password: secrets.password.unwrap_or_default(),
            domain: p.smb_domain.unwrap_or_default(),
            timeout: CONNECT_TIMEOUT,
            response_timeout: Some(IO_TIMEOUT),
            dfs_enabled: false,
            auto_reconnect: false,
            ..Default::default()
        };
        Ok(Self {
            client,
            share: share.to_owned(),
            base,
        })
    }
    pub(super) async fn connect(&self) -> ZqlResult<Box<dyn Session>> {
        let mut client = SmbClient::connect(self.client.clone())
            .await
            .map_err(smb_error)?;
        let mut tree = client.connect_share(&self.share).await.map_err(smb_error)?;
        let mut base = String::new();
        for part in self.base.split('/').filter(|s| !s.is_empty()) {
            if !base.is_empty() {
                base.push('/');
            }
            base.push_str(part);
            let info = client.stat(&mut tree, &base).await.map_err(|e| {
                let mut mapped = smb_error(e);
                // Missing configured base directory is a misconfigured/unreachable mount,
                // never a confirmed missing backup file (404).
                if mapped.status == 404 {
                    mapped.status = 502;
                }
                mapped
            })?;
            if !info.is_directory || info.is_link() {
                return Err(failure(400, StorageMsg::SmbBasePathNotDir.text()));
            }
        }
        Ok(Box::new(Smb { client, tree, base }))
    }
}

struct Smb {
    client: SmbClient,
    tree: Tree,
    base: String,
}

impl Smb {
    fn path(&self, name: &str) -> String {
        if self.base.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", self.base)
        }
    }
    async fn file(&mut self, name: &str) -> ZqlResult<String> {
        let path = self.path(name);
        let info = self
            .client
            .stat(&mut self.tree, &path)
            .await
            .map_err(smb_error)?;
        if info.is_link() || info.is_directory {
            return Err(failure(400, StorageMsg::SmbOnlyRegularFile.text()));
        }
        Ok(path)
    }
}

#[async_trait]
impl Session for Smb {
    async fn probe(&mut self) -> ZqlResult<()> {
        let mut reader = self
            .client
            .open_directory_reader(&mut self.tree, &self.base)
            .await
            .map_err(smb_error)?;
        reader.next_batch().await.map_err(smb_error)?;
        reader.close().await.map_err(smb_error)
    }

    async fn upload(&mut self, mut src: File, name: &str, tmp: &str) -> ZqlResult<()> {
        let tmp = self.path(tmp);
        let dest = self.path(name);
        let expected = src.metadata().await.map_err(local_error)?.len();
        let mut writer = self
            .client
            .create_file_writer_exclusive(&self.tree, &tmp)
            .await
            .map_err(smb_error)?;
        let result = async {
            let mut buf = vec![0; CHUNK];
            loop {
                let n = src.read(&mut buf).await.map_err(local_error)?;
                if n == 0 {
                    break;
                }
                writer.write_chunk(&buf[..n]).await.map_err(smb_error)?;
            }
            if writer.finish().await.map_err(smb_error)? != expected {
                return Err(failure(502, StorageMsg::SmbUploadSizeMismatch.text()));
            }
            self.client
                .rename_with(
                    &self.tree,
                    &tmp,
                    &dest,
                    RenameOptions::new().replace_if_exists(true),
                )
                .await
                .map_err(smb_error)
        }
        .await;
        if result.is_err() {
            let _ = self.client.delete_file(&self.tree, &tmp).await;
        }
        result
    }

    async fn download(&mut self, name: &str, dst: &mut File) -> ZqlResult<u64> {
        let path = self.file(name).await?;
        let mut reader = self
            .client
            .open_file_download(&self.tree, &path)
            .await
            .map_err(smb_error)?;
        let expected = reader.size();
        let mut bytes = 0;
        while let Some(chunk) = reader.next_chunk().await {
            let data = chunk.map_err(smb_error)?;
            dst.write_all(&data).await.map_err(local_error)?;
            bytes += data.len() as u64;
        }
        if bytes != expected {
            return Err(failure(502, StorageMsg::SmbDownloadSizeMismatch.text()));
        }
        Ok(bytes)
    }
    async fn delete(&mut self, name: &str) -> ZqlResult<()> {
        let path = self.file(name).await?;
        self.client
            .delete_file(&self.tree, &path)
            .await
            .map_err(smb_error)
    }
    async fn size(&mut self, name: &str) -> ZqlResult<u64> {
        let path = self.path(name);
        let info = self
            .client
            .stat(&mut self.tree, &path)
            .await
            .map_err(smb_error)?;
        if info.is_link() || info.is_directory {
            return Err(failure(400, StorageMsg::SmbOnlyRegularFile.text()));
        }
        Ok(info.size)
    }
    async fn list(&mut self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let files = self
            .client
            .list_directory(&mut self.tree, &self.base)
            .await
            .map_err(smb_error)?;
        Ok(files
            .into_iter()
            .filter(|f| !f.is_directory && !f.is_link() && valid_name(&f.name))
            .map(|f| RemoteFileMeta {
                name: f.name,
                size: f.size,
            })
            .collect())
    }
}
