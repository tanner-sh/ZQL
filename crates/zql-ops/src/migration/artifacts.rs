use super::*;
use std::io::Read;

pub(super) struct TempPackage(Option<PathBuf>);
impl TempPackage {
    pub(super) fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }
    pub(super) fn keep(&mut self) {
        self.0 = None;
    }
}
impl Drop for TempPackage {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) fn file_digest(path: &Path) -> ZqlResult<(String, i64)> {
    let mut file = std::fs::File::open(path)
        .map_err(|_| ZqlError::bad_request(MigrationMsg::PackageUnreadable.text()))?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        bytes += n as i64;
    }
    Ok((format!("{:x}", hash.finalize()), bytes))
}
pub(super) fn check_digest(item: &MigrationArtifactRecord) -> ZqlResult<()> {
    let (digest, len) = file_digest(Path::new(&item.file_path))?;
    if digest != item.checksum || len != item.file_size {
        return Err(ZqlError::bad_request(
            MigrationMsg::PackageChangedReupload.text(),
        ));
    }
    Ok(())
}

impl MigrationEngine {
    pub async fn register_package(
        self: &Arc<Self>,
        name: String,
        bytes: Option<Vec<u8>>,
        storage: Option<(i64, String)>,
        user: Option<i64>,
    ) -> ZqlResult<MigrationArtifactRecord> {
        if name.len() > 255
            || !name.to_ascii_lowercase().ends_with(".zqlpkg")
            || name.contains(['/', '\\', '\0', '\r', '\n'])
        {
            return Err(ZqlError::bad_request(MigrationMsg::SelectZqlpkgFile.text()));
        }
        let dir = self.store.home().migrations_dir();
        tokio::fs::create_dir_all(&dir).await.map_err(io_err)?;
        let path = dir.join(format!("{}.zqlpkg", uuid::Uuid::new_v4()));
        let mut cleanup = TempPackage::new(path.clone());
        match (&storage, bytes) {
            (Some((id, remote)), None) => {
                if remote.trim().is_empty()
                    || remote.contains("..")
                    || remote.contains(['\\', '\0', '\r', '\n'])
                    || remote.chars().any(char::is_control)
                {
                    return Err(ZqlError::bad_request(
                        crate::i18n::storage::StorageMsg::RemotePathInvalid.text(),
                    ));
                }
                let adapter = BackupStorageRegistry::for_profile(
                    self.store.get_storage_profile(*id)?,
                    self.store.get_storage_profile_secrets(*id)?,
                )?;
                adapter.download(remote, &path).await?;
            }
            (None, Some(data)) => {
                tokio::fs::write(&path, data).await.map_err(io_err)?;
            }
            _ => {
                return Err(ZqlError::bad_request(
                    MigrationMsg::PackageSourceInvalid.text(),
                ));
            }
        }
        let service = self.clone();
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || {
                let mut reader = ZqlPackageReader::open(&path).map_err(|_| {
                    ZqlError::bad_request(MigrationMsg::PackageOpenCheckFailed.text())
                })?;
                reader.verify_checksums()?;
                let manifest = reader.manifest;
                if manifest.table_count == 0
                    || manifest.table_count != reader.schema.tables.len()
                    || manifest
                        .tables
                        .iter()
                        .any(|t| !reader.schema.tables.iter().any(|d| d.name == t.name))
                {
                    return Err(ZqlError::bad_request(
                        MigrationMsg::PackageMissingTableDefs.text(),
                    ));
                }
                let (checksum, file_size) = file_digest(&path)?;
                let saved = service
                    .store
                    .insert_migration_artifact(&MigrationArtifactRecord {
                        id: 0,
                        name,
                        file_path: path.display().to_string(),
                        storage_profile_id: storage.as_ref().map(|v| v.0),
                        remote_path: storage.map(|v| v.1),
                        file_size,
                        checksum,
                        source_db_type: manifest.source_db_type.code().to_string(),
                        source_version: manifest.source_version.clone(),
                        source_schema: manifest.source_schema.clone(),
                        format_version: manifest.format_version,
                        table_count: manifest.table_count as i64,
                        total_rows: i64::try_from(manifest.total_rows).map_err(|_| {
                            ZqlError::bad_request(MigrationMsg::PackageInvalidRowCount.text())
                        })?,
                        total_bytes: i64::try_from(manifest.total_bytes).map_err(|_| {
                            ZqlError::bad_request(MigrationMsg::PackageInvalidSize.text())
                        })?,
                        manifest_json: serde_json::to_string(&manifest).map_err(|_| {
                            ZqlError::bad_request(MigrationMsg::PackageManifestEncodeFailed.text())
                        })?,
                        owner_user_id: user,
                        created_at: Utc::now().to_rfc3339(),
                        expires_at: None,
                    })?;
                cleanup.keep();
                Ok(saved)
            })
        })
        .await
        .map_err(|_| ZqlError::internal(MigrationMsg::PackageVerifyTaskFailed.text()))?
    }

    pub fn package_path(&self, item: &MigrationArtifactRecord) -> ZqlResult<PathBuf> {
        let path = PathBuf::from(&item.file_path);
        if path.parent() != Some(self.store.home().migrations_dir().as_path())
            || !path.symlink_metadata().is_ok_and(|m| m.is_file())
        {
            return Err(ZqlError::bad_request(
                MigrationMsg::PackageInvalidPath.text(),
            ));
        }
        Ok(path)
    }
    pub async fn download_package(&self, id: i64) -> ZqlResult<tokio::fs::File> {
        let item = self.get_artifact(id)?;
        let path = self.package_path(&item)?;
        let locale = zql_core::i18n::current_locale();
        tokio::task::spawn_blocking(move || {
            zql_core::i18n::with_locale(locale, || check_digest(&item))
        })
        .await
        .map_err(|_| ZqlError::internal(MigrationMsg::PackageVerifyTaskFailed.text()))??;
        tokio::fs::File::open(path)
            .await
            .map_err(|_| ZqlError::bad_request(MigrationMsg::PackageReadFailed.text()))
    }

    pub fn remove_package(&self, id: i64) -> ZqlResult<()> {
        let item = self.get_artifact(id)?;
        let path = self.package_path(&item)?;
        self.store.with_conn(|conn|{
            let tx=conn.transaction().map_err(sqlite_err)?;
            let used:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM migration_job WHERE (source_artifact_id=?1 OR output_artifact_id=?1) AND status IN ('RUNNING','PENDING','QUEUED'))",params![id],|r|r.get(0)).map_err(sqlite_err)?;
            if used {
                return Err(ZqlError::conflict(
                    ErrorCode::ArtifactInUse,
                    MigrationMsg::PackageInUse.text(),
                ));
            }
            tx.execute("DELETE FROM migration_artifact WHERE id=?1",params![id]).map_err(sqlite_err)?;
            let shared:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM migration_artifact WHERE file_path=?1)",params![item.file_path],|r|r.get(0)).map_err(sqlite_err)?;
            if !shared{std::fs::remove_file(&path).map_err(io_err)?;}
            tx.commit().map_err(sqlite_err)
        })
    }
    pub async fn cancel_job(&self, id: i64) -> bool {
        for prefix in ["migration-job", "migration-export", "migration-import"] {
            if self.coordinator.cancel(&format!("{prefix}-{id}")).await {
                return true;
            }
        }
        false
    }
}
