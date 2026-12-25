use super::*;
use nfs3_client::{
    ConnectError, MountError, Nfs3Connection, Nfs3ConnectionBuilder, RpcError,
    nfs3_types::{
        nfs3::*,
        rpc::{auth_unix, opaque_auth},
        xdr_codec::Opaque,
    },
    tokio::{TokioConnector, TokioIo},
};
use tokio::{io::AsyncReadExt, net::TcpStream, time::timeout};

pub(in crate::storage) struct Config {
    host: String,
    port: u16,
    export: String,
    base: String,
    auth: opaque_auth<'static>,
}

impl Config {
    pub(super) fn new(p: StorageProfileRecord) -> ZqlResult<Self> {
        let (host, port) = endpoint(&p, 2049)?;
        let export = p.nfs_export_path.as_deref().unwrap_or_default().trim();
        if !export.starts_with('/') || export.len() > 1024 {
            return Err(failure(400, StorageMsg::NfsExportPathInvalid.text()));
        }
        let export = format!("/{}", directory(export)?);
        let base = directory(p.base_path.as_deref().unwrap_or_default())?.to_owned();
        let id = |v: Option<i32>| {
            u32::try_from(v.unwrap_or(65534))
                .map_err(|_| failure(400, StorageMsg::NfsNegativeUidGid.text()))
        };
        let groups = p
            .nfs_groups
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.split(',')
                    .map(|v| v.trim().parse::<u32>())
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()
            .map_err(|_| failure(400, StorageMsg::NfsInvalidGroups.text()))?
            .unwrap_or_default();
        let unix = auth_unix::new(0, b"zql", id(p.nfs_uid)?, id(p.nfs_gid)?, groups)
            .map_err(|_| failure(400, StorageMsg::NfsTooManyGroups.text()))?;
        let auth = opaque_auth::auth_unix(&unix)
            .map_err(|_| failure(400, StorageMsg::NfsInvalidAuth.text()))?;
        Ok(Self {
            host,
            port,
            export,
            base,
            auth,
        })
    }

    pub(super) async fn connect(&self) -> ZqlResult<Box<dyn Session>> {
        let addresses = tokio::net::lookup_host((self.host.as_str(), self.port))
            .await
            .map_err(|_| failure(502, StorageMsg::NfsHostLookupFailed.text()))?;
        for addr in addresses {
            let builder = || {
                Nfs3ConnectionBuilder::new(TokioConnector, addr.ip().to_string(), &self.export)
                    .nfs3_port(self.port)
                    .connect_from_privileged_port(false)
                    .credential(self.auth.clone())
            };
            // 常规部署使用 rpcbind 发现 mountd，单端口服务将 MOUNT 与 NFS 复用在同一端口。
            let mounted = match timeout(Duration::from_secs(4), builder().mount()).await {
                Ok(Ok(conn)) => Ok(conn),
                Ok(Err(err @ ConnectError::Mount(_))) => Err(err),
                _ => builder().mount_port(self.port).mount().await,
            };
            let conn = match mounted {
                Ok(conn) => conn,
                Err(ConnectError::Mount(MountError::Denied(_))) => {
                    return Err(failure(403, StorageMsg::NfsMountDenied.text()));
                }
                Err(_) => continue,
            };
            let mut session = Nfs {
                dir: conn.root_nfs_fh3(),
                conn,
            };
            for part in self.base.split('/').filter(|s| !s.is_empty()) {
                let (dir, attr) = session.lookup(part).await?;
                if attr.type_ != ftype3::NF3DIR {
                    return Err(failure(400, StorageMsg::NfsBasePathNotDir.text()));
                }
                session.dir = dir;
            }
            return Ok(Box::new(session));
        }
        Err(failure(502, StorageMsg::NfsConnectFailed.text()))
    }
}

struct Nfs {
    dir: nfs_fh3,
    conn: Nfs3Connection<TokioIo<TcpStream>>,
}

async fn rpc<T, E>(
    op: StorageMsg,
    future: impl Future<Output = Result<Nfs3Result<T, E>, RpcError>>,
) -> ZqlResult<T> {
    match timeout(IO_TIMEOUT, future)
        .await
        .map_err(|_| failure(504, i18n::format_nfs_rpc_timeout(op)))?
        .map_err(|_| failure(502, i18n::format_nfs_rpc_comm_failed(op)))?
    {
        Nfs3Result::Ok(value) => Ok(value),
        Nfs3Result::Err((code, _)) => {
            use nfsstat3::*;
            let status = match code {
                NFS3ERR_PERM | NFS3ERR_ACCES | NFS3ERR_ROFS => 403,
                NFS3ERR_NOENT => 404,
                NFS3ERR_NOSPC | NFS3ERR_DQUOT => 507,
                NFS3ERR_EXIST => 409,
                _ => 502,
            };
            Err(failure(status, i18n::format_nfs_rpc_failed(op, code)))
        }
    }
}

impl Nfs {
    fn entry<'a>(&self, name: &'a str) -> diropargs3<'a> {
        diropargs3 {
            dir: self.dir.clone(),
            name: name.as_bytes().into(),
        }
    }
    async fn lookup(&mut self, name: &str) -> ZqlResult<(nfs_fh3, fattr3)> {
        let args = LOOKUP3args {
            what: self.entry(name),
        };
        let found = rpc(StorageMsg::NfsOpLookup, self.conn.lookup(&args)).await?;
        let attr = match found.obj_attributes {
            Nfs3Option::Some(a) => a,
            Nfs3Option::None => {
                rpc(
                    StorageMsg::NfsOpGetAttr,
                    self.conn.getattr(&found.object.clone().into()),
                )
                .await?
                .obj_attributes
            }
        };
        Ok((found.object, attr))
    }
    async fn file(&mut self, name: &str) -> ZqlResult<(nfs_fh3, u64)> {
        let (file, attr) = self.lookup(name).await?;
        if attr.type_ != ftype3::NF3REG {
            return Err(failure(400, StorageMsg::NfsOnlyRegularFile.text()));
        }
        Ok((file, attr.size))
    }
    async fn limits(&mut self) -> ZqlResult<FSINFO3resok> {
        rpc(
            StorageMsg::NfsOpFsInfo,
            self.conn.fsinfo(&FSINFO3args {
                fsroot: self.dir.clone(),
            }),
        )
        .await
    }
    async fn remove(&mut self, name: &str) -> ZqlResult<()> {
        let args = REMOVE3args {
            object: self.entry(name),
        };
        rpc(StorageMsg::NfsOpRemove, self.conn.remove(&args))
            .await
            .map(|_| ())
    }
    async fn write(&mut self, mut src: File, file: nfs_fh3, chunk: usize) -> ZqlResult<()> {
        let expected = src.metadata().await.map_err(local_error)?.len();
        let mut buf = vec![0; chunk];
        let mut offset = 0;
        loop {
            let n = src.read(&mut buf).await.map_err(local_error)?;
            if n == 0 {
                break;
            }
            let mut data = &buf[..n];
            while !data.is_empty() {
                let args = WRITE3args {
                    file: file.clone(),
                    offset,
                    count: data.len() as u32,
                    stable: stable_how::FILE_SYNC,
                    data: Opaque::borrowed(data),
                };
                let written = rpc(StorageMsg::NfsOpWrite, self.conn.write(&args)).await?;
                let count = written.count as usize;
                if count == 0 || count > data.len() || written.committed != stable_how::FILE_SYNC {
                    return Err(failure(502, StorageMsg::NfsWriteNotSynced.text()));
                }
                data = &data[count..];
                offset += count as u64;
            }
        }
        if offset != expected {
            return Err(failure(502, StorageMsg::NfsUploadSizeMismatch.text()));
        }
        Ok(())
    }
}

#[async_trait]
impl Session for Nfs {
    async fn probe(&mut self) -> ZqlResult<()> {
        let args = READDIR3args {
            dir: self.dir.clone(),
            cookie: 0,
            cookieverf: cookieverf3::default(),
            count: 4096,
        };
        rpc(StorageMsg::NfsOpReadDir, self.conn.readdir(&args))
            .await
            .map(|_| ())
    }
    async fn upload(&mut self, src: File, name: &str, tmp: &str) -> ZqlResult<()> {
        let chunk = (self.limits().await?.wtmax as usize).min(CHUNK);
        if chunk == 0 {
            return Err(failure(502, StorageMsg::NfsWriteDisallowed.text()));
        }
        let args = CREATE3args {
            where_: self.entry(tmp),
            how: createhow3::GUARDED(sattr3 {
                mode: Nfs3Option::Some(0o600),
                ..Default::default()
            }),
        };
        let created = rpc(StorageMsg::NfsOpCreateTemp, self.conn.create(&args)).await?;
        let result = async {
            let file = match created.obj {
                Nfs3Option::Some(f) => f,
                Nfs3Option::None => self.file(tmp).await?.0,
            };
            self.write(src, file, chunk).await?;
            let rename = RENAME3args {
                from: self.entry(tmp),
                to: self.entry(name),
            };
            rpc(StorageMsg::NfsOpRename, self.conn.rename(&rename))
                .await
                .map(|_| ())
        }
        .await;
        if result.is_err() {
            let _ = self.remove(tmp).await;
        }
        result
    }
    async fn download(&mut self, name: &str, dst: &mut File) -> ZqlResult<u64> {
        let (file, size) = self.file(name).await?;
        let chunk = self.limits().await?.rtmax.min(CHUNK as u32);
        let mut offset = 0;
        while offset < size {
            let count = (size - offset).min(chunk.into()) as u32;
            let result = rpc(
                StorageMsg::NfsOpReadFile,
                self.conn.read(&READ3args {
                    file: file.clone(),
                    offset,
                    count,
                }),
            )
            .await?;
            if result.count == 0
                || result.count > count
                || result.count as usize != result.data.len()
            {
                return Err(failure(502, StorageMsg::NfsInvalidReadLength.text()));
            }
            dst.write_all(&result.data).await.map_err(local_error)?;
            offset += u64::from(result.count);
            if result.eof && offset != size {
                return Err(failure(502, StorageMsg::NfsDownloadIncomplete.text()));
            }
        }
        Ok(offset)
    }
    async fn delete(&mut self, name: &str) -> ZqlResult<()> {
        self.file(name).await?;
        self.remove(name).await
    }
    async fn size(&mut self, name: &str) -> ZqlResult<u64> {
        let (_, size) = self.file(name).await?;
        Ok(size)
    }
    async fn list(&mut self) -> ZqlResult<Vec<RemoteFileMeta>> {
        let mut files = Vec::new();
        let mut args = READDIR3args {
            dir: self.dir.clone(),
            cookie: 0,
            cookieverf: cookieverf3::default(),
            count: CHUNK as u32,
        };
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = rpc(StorageMsg::NfsOpListDir, self.conn.readdir(&args)).await?;
            args.cookieverf = page.cookieverf;
            for item in page.reply.entries.0 {
                args.cookie = item.cookie;
                let Ok(name) = std::str::from_utf8(item.name.as_ref()) else {
                    continue;
                };
                if !valid_name(name) {
                    continue;
                }
                match self.lookup(name).await {
                    Ok((_, attr)) if attr.type_ == ftype3::NF3REG => files.push(RemoteFileMeta {
                        name: name.into(),
                        size: attr.size,
                    }),
                    Err(e) if e.status != 404 => return Err(e),
                    _ => {}
                }
            }
            if page.reply.eof {
                return Ok(files);
            }
            if args.cookie == 0 || !seen.insert(args.cookie) {
                return Err(failure(502, StorageMsg::NfsReaddirNotAdvancing.text()));
            }
        }
    }
    async fn close(self: Box<Self>) {
        let _ = timeout(Duration::from_secs(2), self.conn.unmount()).await;
    }
}
