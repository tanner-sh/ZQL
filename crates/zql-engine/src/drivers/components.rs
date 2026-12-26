//! Managed Agent and JDBC component lifecycle.
//!
//! This module deliberately keeps installation local to `<ZQL_HOME>/drivers`.
//! It does not mutate process-wide environment variables and never trusts a
//! downloaded artifact without a pinned SHA-256 value from a trusted manifest.

use crate::i18n::drivers::{
    DriverMsg, format_cannot_read_component_file, format_cannot_read_jdbc_driver,
    format_cannot_read_selected_driver, format_component_checksum_mismatch,
    format_component_file_not_found, format_copy_component_file_failed,
    format_create_component_dir_failed, format_create_component_staging_dir_failed,
    format_create_download_staging_dir_failed, format_create_download_staging_file_failed,
    format_create_java_dir_failed, format_create_java_staging_dir_failed,
    format_create_temp_component_file_failed, format_download_component_failed,
    format_download_component_http_failed, format_downloading_component,
    format_downloading_component_progress, format_extension_label, format_fetch_java_info_failed,
    format_flush_download_staging_failed, format_flush_temp_component_file_failed,
    format_imported_jdbc_driver, format_install_java_failed, format_jre_create_dir_failed,
    format_jre_create_extract_dir_failed, format_jre_create_parent_dir_failed,
    format_jre_extract_file_failed, format_jre_invalid_zip, format_jre_open_archive_failed,
    format_jre_read_path_failed, format_jre_read_tar_entry_failed, format_jre_read_tar_failed,
    format_jre_read_zip_entry_failed, format_jre_write_file_failed, format_labeled_sha256_mismatch,
    format_maven_charset_ext_installed, format_maven_driver_installed,
    format_no_trusted_download_source, format_open_component_file_failed,
    format_parse_java_info_failed, format_persist_download_staging_failed,
    format_read_component_file_failed, format_read_download_component_failed,
    format_read_jdbc_driver_failed, format_sync_download_staging_failed,
    format_verifying_and_installing_component, format_write_component_file_failed,
    format_write_download_staging_failed,
};
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use tar::Archive;
use tokio::sync::watch;
use uuid::Uuid;
use zip::ZipArchive;
use zql_core::{
    DbType, DriverComponentKind, DriverComponentSpec, DriverComponentState, DriverComponentStatus,
    ErrorCode, ZqlError, ZqlResult,
};
use zql_store::AppHome;

/// A pinned Maven Central artifact used for a JDBC driver.
///
/// Versions are intentionally supplied by ZQL's component manifest. The
/// downloader never resolves `latest` or follows a dependency graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MavenArtifact {
    pub component_id: String,
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
    pub sha256: String,
    pub license: Option<String>,
    pub db_type: DbType,
}

impl MavenArtifact {
    pub fn jar_url(&self) -> String {
        let group_path = self.group_id.replace('.', "/");
        format!(
            "https://repo1.maven.org/maven2/{group_path}/{artifact}/{version}/{artifact}-{version}.jar",
            artifact = self.artifact_id,
            version = self.version
        )
    }

    pub fn file_name(&self) -> String {
        format!("{}-{}.jar", self.artifact_id, self.version)
    }

    fn matches_pinned(&self, other: &Self) -> bool {
        self.component_id == other.component_id
            && self.group_id == other.group_id
            && self.artifact_id == other.artifact_id
            && self.version == other.version
            && self.sha256 == other.sha256
            && self.db_type == other.db_type
    }
}

/// 只安装随应用固定了版本与摘要的驱动，下载阶段无需另取校验文件。
pub async fn download_maven_artifact(
    client: &reqwest::Client,
    artifact: &MavenArtifact,
    drivers_root: &Path,
) -> ZqlResult<DriverComponentState> {
    download_maven_with_progress(client, artifact, drivers_root, None).await
}

type Progress<'a> = Option<&'a watch::Sender<String>>;

fn report(progress: Progress<'_>, message: impl Into<String>) {
    if let Some(tx) = progress {
        tx.send_replace(message.into());
    }
}

async fn download_maven_with_progress(
    client: &reqwest::Client,
    artifact: &MavenArtifact,
    drivers_root: &Path,
    progress: Progress<'_>,
) -> ZqlResult<DriverComponentState> {
    let allowed = default_maven_artifacts(artifact.db_type);
    if !allowed.iter().any(|entry| entry.matches_pinned(artifact)) {
        return Err(ZqlError::bad_request(
            DriverMsg::MavenArtifactMismatch.text(),
        ));
    }
    let is_primary = default_maven_artifact(artifact.db_type)
        .as_ref()
        .is_some_and(|primary| primary.matches_pinned(artifact));
    let download_label = if is_primary {
        DriverMsg::JdbcDriverLabel.text().to_string()
    } else {
        format_extension_label(artifact.db_type, &artifact.artifact_id)
    };
    let destination = jdbc_driver_dir(drivers_root).join(artifact.file_name());
    let path = download_verified_with_label(
        client,
        &artifact.jar_url(),
        &artifact.sha256,
        drivers_root,
        &destination,
        &download_label,
        progress,
    )
    .await?;
    let detail = if is_primary {
        format_maven_driver_installed(artifact.db_type)
    } else {
        format_maven_charset_ext_installed(artifact.db_type, &artifact.artifact_id)
    };
    Ok(DriverComponentState {
        component_id: artifact.component_id.clone(),
        version: Some(artifact.version.clone()),
        kind: DriverComponentKind::JdbcDriver,
        status: DriverComponentStatus::Ready,
        path: Some(path.display().to_string()),
        sha256: Some(artifact.sha256.clone()),
        detail: Some(detail),
    })
}

/// Return the pinned public JDBC artifacts used by the automatic component
/// bootstrap. A missing entry deliberately falls back to the user-import or
/// enterprise-mirror flow instead of guessing a vendor package.
pub fn default_maven_artifact(db_type: DbType) -> Option<MavenArtifact> {
    let (component_id, group_id, artifact_id, version, sha256, license) = match db_type {
        DbType::H2 => (
            "h2-jdbc",
            "com.h2database",
            "h2",
            "2.2.224",
            "b9d8f19358ada82a4f6eb5b174c6cfe320a375b5a9cb5a4fe456d623e6e55497",
            "MPL-2.0 OR EPL-1.0",
        ),
        DbType::SqlServer => (
            "sqlserver-jdbc",
            "com.microsoft.sqlserver",
            "mssql-jdbc",
            "13.2.1.jre11",
            "2d137aa308c78932878952fe3624ea090ecfe644414b8b23e71a305f425698c5",
            "MIT",
        ),
        DbType::Oracle => (
            "oracle-jdbc",
            "com.oracle.database.jdbc",
            "ojdbc11",
            "23.26.4.0.0",
            "df977e9291499cd4ceee7d577462c285987dd2ad0216637c0865eb98956a9e6e",
            "Oracle FUTC",
        ),
        DbType::OceanBaseOracle => (
            "oceanbase-oracle-jdbc",
            "com.oceanbase",
            "oceanbase-client",
            "2.4.6",
            "16cd8a39b17f46260edaf1f93dc9d2313e544057eea97826b0be3d0014fa05f6",
            "LGPL-2.1",
        ),
        DbType::Dameng => (
            "dameng-jdbc",
            "com.dameng",
            "DmJdbcDriver18",
            "8.1.2.192",
            "afc60f332c8b79d514c1c19d2b58164c3e42112fea455eae68c9d56716834a97",
            DriverMsg::VendorLicense.text(),
        ),
        _ => return None,
    };
    Some(MavenArtifact {
        component_id: component_id.to_string(),
        group_id: group_id.to_string(),
        artifact_id: artifact_id.to_string(),
        version: version.to_string(),
        sha256: sha256.to_string(),
        license: Some(license.to_string()),
        db_type,
    })
}

/// Return pinned companion JAR artifacts required alongside the primary JDBC driver
/// (e.g. `orai18n` for Oracle non-UTF-8 character sets such as `ZHS16GBK`).
pub fn companion_maven_artifacts(db_type: DbType) -> Vec<MavenArtifact> {
    match db_type {
        DbType::Oracle => vec![MavenArtifact {
            component_id: "oracle-jdbc-i18n".to_string(),
            group_id: "com.oracle.database.nls".to_string(),
            artifact_id: "orai18n".to_string(),
            version: "23.26.4.0.0".to_string(),
            sha256: "684a2e3469cdfdf96275ebe0d548b5366d8ec511de1ba36b13920d7afe0b084b".to_string(),
            license: Some("Oracle FUTC".to_string()),
            db_type,
        }],
        _ => Vec::new(),
    }
}

/// Return all pinned Maven artifacts (primary driver + required companions) for `db_type`.
pub fn default_maven_artifacts(db_type: DbType) -> Vec<MavenArtifact> {
    let mut out = Vec::new();
    if let Some(primary) = default_maven_artifact(db_type) {
        out.push(primary);
        out.extend(companion_maven_artifacts(db_type));
    }
    out
}

/// Prepare a JDBC driver when the current managed directory has no matching
/// artifact. Existing drivers are reused.
pub async fn prepare_jdbc_driver(
    client: &reqwest::Client,
    db_type: DbType,
    drivers_root: &Path,
) -> ZqlResult<DriverComponentState> {
    let mut states =
        prepare_jdbc_components_with_progress(client, db_type, drivers_root, None, false).await?;
    Ok(states.remove(0))
}

pub(super) async fn prepare_jdbc_components_with_progress(
    client: &reqwest::Client,
    db_type: DbType,
    drivers_root: &Path,
    progress: Progress<'_>,
    allow_companion_failure: bool,
) -> ZqlResult<Vec<DriverComponentState>> {
    let jars = super::registry::collect_jdbc_jars(drivers_root);
    let mut states = Vec::new();
    if let Some(path) = jars
        .iter()
        .find(|p| super::registry::matches_jdbc_jar(db_type, p))
    {
        states.push(DriverComponentState {
            component_id: format!("{}-jdbc", db_type.code()),
            version: None,
            kind: DriverComponentKind::JdbcDriver,
            status: DriverComponentStatus::Ready,
            path: Some(path.display().to_string()),
            sha256: sha256_file(path).ok(),
            detail: Some(DriverMsg::ReusedLocalJdbcDriver.text().to_string()),
        });
    } else {
        if super::registry::isolation_policy_for(drivers_root).disable_auto_download {
            return Err(ZqlError::new(
                501,
                ErrorCode::ConnectionTestFailed,
                format_no_trusted_download_source(db_type),
            ));
        }
        let artifact = default_maven_artifact(db_type).ok_or_else(|| {
            ZqlError::new(
                424,
                ErrorCode::ArtifactFileMissing,
                format_no_trusted_download_source(db_type),
            )
        })?;
        states.push(download_maven_with_progress(client, &artifact, drivers_root, progress).await?);
    }

    for companion in companion_maven_artifacts(db_type) {
        if let Some(path) = jars.iter().find(|p| {
            super::registry::matches_companion_jdbc_jar(db_type, &companion.artifact_id, p)
        }) {
            states.push(DriverComponentState {
                component_id: companion.component_id,
                version: None,
                kind: DriverComponentKind::JdbcDriver,
                status: DriverComponentStatus::Ready,
                path: Some(path.display().to_string()),
                sha256: sha256_file(path).ok(),
                detail: Some(DriverMsg::ReusedLocalCharsetExt.text().to_string()),
            });
            continue;
        }
        if super::registry::isolation_policy_for(drivers_root).disable_auto_download {
            if allow_companion_failure {
                continue;
            }
            return Err(ZqlError::new(
                501,
                ErrorCode::ConnectionTestFailed,
                format_no_trusted_download_source(db_type),
            ));
        }
        match download_maven_with_progress(client, &companion, drivers_root, progress).await {
            Ok(state) => states.push(state),
            Err(err) if allow_companion_failure => {
                tracing::warn!(
                    db_type = %db_type.code(),
                    artifact = %companion.artifact_id,
                    error = %err.message,
                    "failed to prepare JDBC companion component; continuing with installed primary driver"
                );
            }
            Err(err) => return Err(err),
        }
    }

    Ok(states)
}

fn safe_archive_path(path: &Path) -> bool {
    !path.is_absolute()
        && !path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
}

fn extract_jre_archive_file(
    archive_path: &Path,
    archive_name: &str,
    destination: &Path,
) -> ZqlResult<()> {
    fs::create_dir_all(destination)
        .map_err(|err| ZqlError::internal(format_jre_create_extract_dir_failed(err)))?;
    let archive_file = File::open(archive_path).map_err(|err| {
        ZqlError::new(
            404,
            ErrorCode::ArtifactFileMissing,
            format_jre_open_archive_failed(archive_path.display(), err),
        )
    })?;
    if archive_name.ends_with(".zip") {
        let mut archive = ZipArchive::new(BufReader::with_capacity(64 * 1024, archive_file))
            .map_err(|err| {
                ZqlError::new(
                    422,
                    ErrorCode::ArtifactFileMissing,
                    format_jre_invalid_zip(err),
                )
            })?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|err| {
                ZqlError::new(
                    422,
                    ErrorCode::ArtifactFileMissing,
                    format_jre_read_zip_entry_failed(err),
                )
            })?;
            let Some(relative) = entry.enclosed_name() else {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    DriverMsg::JreUnsafeArchivePath.text(),
                ));
            };
            if !safe_archive_path(&relative) {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    DriverMsg::JreUnsafeArchivePath.text(),
                ));
            }
            let output = destination.join(relative);
            if entry.is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|err| ZqlError::internal(format_jre_create_dir_failed(err)))?;
            } else {
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent).map_err(|err| {
                        ZqlError::internal(format_jre_create_parent_dir_failed(err))
                    })?;
                }
                let mut file = File::create(&output)
                    .map_err(|err| ZqlError::internal(format_jre_write_file_failed(err)))?;
                std::io::copy(&mut entry, &mut file)
                    .map_err(|err| ZqlError::internal(format_jre_extract_file_failed(err)))?;
            }
        }
        return Ok(());
    }
    if archive_name.ends_with(".tar.gz") || archive_name.ends_with(".tgz") {
        let decoder = GzDecoder::new(BufReader::with_capacity(64 * 1024, archive_file));
        let mut archive = Archive::new(decoder);
        for entry in archive.entries().map_err(|err| {
            ZqlError::new(
                422,
                ErrorCode::ArtifactFileMissing,
                format_jre_read_tar_failed(err),
            )
        })? {
            let mut entry = entry.map_err(|err| {
                ZqlError::new(
                    422,
                    ErrorCode::ArtifactFileMissing,
                    format_jre_read_tar_entry_failed(err),
                )
            })?;
            let path = entry
                .path()
                .map_err(|err| {
                    ZqlError::new(
                        422,
                        ErrorCode::ArtifactAccessDenied,
                        format_jre_read_path_failed(err),
                    )
                })?
                .to_path_buf();
            if !safe_archive_path(&path) {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    DriverMsg::JreUnsafeArchivePath.text(),
                ));
            }
            let output = destination.join(path);
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| ZqlError::internal(format_jre_create_parent_dir_failed(err)))?;
            }
            if entry.header().entry_type().is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|err| ZqlError::internal(format_jre_create_dir_failed(err)))?;
            } else if entry.header().entry_type().is_file() {
                entry
                    .unpack(&output)
                    .map_err(|err| ZqlError::internal(format_jre_extract_file_failed(err)))?;
            }
        }
        return Ok(());
    }
    Err(ZqlError::bad_request(
        DriverMsg::JreArchiveFormatUnsupported.text(),
    ))
}

fn prune_superseded_jre_dirs(jre_root: &Path, keep_dir: &Path) {
    let Ok(entries) = fs::read_dir(jre_root) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep_dir || !path.is_dir() {
            continue;
        }
        // Only remove broken/incomplete directories or older superseded JRE directories (>10s old)
        // so concurrent in-flight installation directories are never touched.
        let broken = find_java_executable(&path).is_none();
        let older = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age.as_secs() >= 10);
        if broken || older {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

fn find_java_executable(root: &Path) -> Option<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = fs::read_dir(&dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            if path.file_name().and_then(|name| name.to_str())
                == Some(if cfg!(windows) { "java.exe" } else { "java" })
                && path
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    == Some("bin")
            {
                return Some(path);
            }
        }
    }
    None
}

/// Download and install the latest Java 17 JRE selected by Adoptium's API.
/// The archive checksum comes from the same API response and the executable
/// remains private to ZQL's managed drivers directory.
pub async fn ensure_managed_jre(
    client: &reqwest::Client,
    drivers_root: &Path,
) -> ZqlResult<PathBuf> {
    ensure_jre_with_progress(client, drivers_root, None).await
}

pub(super) async fn ensure_jre_with_progress(
    client: &reqwest::Client,
    drivers_root: &Path,
    progress: Progress<'_>,
) -> ZqlResult<PathBuf> {
    if let Some(existing) = crate::drivers::registry::find_java_bin(drivers_root) {
        return Ok(existing);
    }
    if super::registry::isolation_policy_for(drivers_root).disable_auto_download {
        return Err(ZqlError::new(
            501,
            ErrorCode::ConnectionTestFailed,
            DriverMsg::ComponentFileNotFoundShort.text(),
        ));
    }
    let os = if cfg!(target_os = "macos") {
        "mac"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let architecture = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    };
    report(progress, DriverMsg::FetchingJava17Runtime.text());
    let api = format!(
        "https://api.adoptium.net/v3/assets/latest/17/hotspot?architecture={architecture}&image_type=jre&os={os}&vendor=eclipse"
    );
    let value: serde_json::Value = client
        .get(&api)
        .send()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_fetch_java_info_failed(err),
            )
        })?
        .error_for_status()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_fetch_java_info_failed(err),
            )
        })?
        .json()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_parse_java_info_failed(err),
            )
        })?;
    let package = value
        .get(0)
        .and_then(|item| item.get("binary"))
        .and_then(|binary| binary.get("package"))
        .ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                DriverMsg::JavaSourceMissingPackage.text(),
            )
        })?;
    let url = package
        .get("link")
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.starts_with("https://github.com/"))
        .ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactAccessDenied,
                DriverMsg::JavaDownloadUntrustedDomain.text(),
            )
        })?;
    let expected = package
        .get("checksum")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                DriverMsg::JavaSourceMissingSha256.text(),
            )
        })?;
    let name = package
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("zql-jre.tar.gz");
    let version = value
        .get(0)
        .and_then(|item| item.get("version"))
        .and_then(|v| v.get("semver"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("17");
    if !version
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b".+-_".contains(&b))
        || !version.starts_with("17")
    {
        return Err(ZqlError::bad_request(DriverMsg::JavaVersionInvalid.text()));
    }
    let staging = staging_dir(drivers_root).join(format!("jre-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)
        .map_err(|err| ZqlError::internal(format_create_java_staging_dir_failed(err)))?;
    let _cleanup = StagingDir(&staging);
    let archive_file_path = staging.join("jre-archive.part");
    download_to_file_verified(
        client,
        url,
        expected,
        &archive_file_path,
        DriverMsg::JavaRuntimeLabel.text(),
        progress,
    )
    .await?;
    report(
        progress,
        DriverMsg::VerifyingAndInstallingJavaRuntime.text(),
    );
    let extracted = staging.join("extracted");
    extract_jre_archive_file(&archive_file_path, name, &extracted)?;
    // Remove downloaded archive immediately after extraction to reduce peak temporary disk footprint
    let _ = fs::remove_file(&archive_file_path);
    let java = find_java_executable(&extracted).ok_or_else(|| {
        ZqlError::new(
            422,
            ErrorCode::ArtifactFileMissing,
            DriverMsg::JavaArchiveMissingExecutable.text(),
        )
    })?;
    let jre_root = managed_jre_dir(drivers_root);
    let version_dir = jre_root.join(version);
    // 保留已存在的目录，避免覆盖另一个安装任务的结果。
    let version_dir = if version_dir.exists() {
        jre_root.join(format!("{version}-{}", Uuid::new_v4()))
    } else {
        version_dir
    };
    fs::create_dir_all(&jre_root)
        .map_err(|err| ZqlError::internal(format_create_java_dir_failed(err)))?;
    fs::rename(&extracted, &version_dir)
        .map_err(|err| ZqlError::internal(format_install_java_failed(err)))?;
    prune_superseded_jre_dirs(&jre_root, &version_dir);
    super::summary::component_installed();
    let relative = java
        .strip_prefix(&extracted)
        .unwrap_or_else(|_| Path::new("bin/java"));
    let installed_java = version_dir.join(relative);
    if !installed_java.is_file() {
        return Err(ZqlError::internal(
            DriverMsg::JavaExecutableMissingAfterInstall.text(),
        ));
    }
    Ok(installed_java)
}

/// Resolve the managed component root below an application home.
pub fn component_root(drivers_root: &Path) -> PathBuf {
    drivers_root.join("components")
}

/// Resolve the staging directory used for downloads and imports.
pub fn staging_dir(drivers_root: &Path) -> PathBuf {
    component_root(drivers_root).join("staging")
}

/// Resolve the default managed JRE directory.
pub fn managed_jre_dir(drivers_root: &Path) -> PathBuf {
    drivers_root.join("jre")
}

/// Resolve the default JDBC driver directory.
pub fn jdbc_driver_dir(drivers_root: &Path) -> PathBuf {
    drivers_root.join("jdbc")
}

/// Return a lowercase SHA-256 digest for a local file.
pub fn sha256_file(path: &Path) -> ZqlResult<String> {
    let mut file = File::open(path).map_err(|err| {
        ZqlError::new(
            404,
            ErrorCode::ArtifactFileMissing,
            format_cannot_read_component_file(path.display(), err),
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|err| {
            ZqlError::internal(format_read_component_file_failed(path.display(), err))
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Verify a file against a pinned SHA-256 digest.
pub fn verify_component_file(path: &Path, expected_sha256: &str) -> ZqlResult<String> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ZqlError::bad_request(
            DriverMsg::ComponentSha256InvalidFormat.text(),
        ));
    }
    let actual = sha256_file(path)?;
    if actual != expected {
        return Err(ZqlError::new(
            422,
            ErrorCode::ArtifactFileMissing,
            format_component_checksum_mismatch(&expected, &actual),
        ));
    }
    Ok(actual)
}

fn safe_file_name(source: &Path) -> ZqlResult<&std::ffi::OsStr> {
    let name = source
        .file_name()
        .ok_or_else(|| ZqlError::bad_request(DriverMsg::ComponentMissingFileName.text()))?;
    if name.is_empty() || name == "." || name == ".." {
        return Err(ZqlError::bad_request(
            DriverMsg::ComponentInvalidFileName.text(),
        ));
    }
    Ok(name)
}

fn ensure_parent(path: &Path) -> ZqlResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ZqlError::bad_request(DriverMsg::ComponentMissingParentDir.text()))?;
    fs::create_dir_all(parent).map_err(|err| {
        ZqlError::internal(format_create_component_dir_failed(parent.display(), err))
    })
}

/// Copy a component into place through a same-directory temporary file.
/// Existing files are replaced only after the source has been fully copied and
/// verified. The destination is returned on success.
pub fn install_file_atomically(
    source: &Path,
    destination: &Path,
    expected_sha256: &str,
) -> ZqlResult<PathBuf> {
    if !source.is_file() {
        return Err(ZqlError::new(
            404,
            ErrorCode::ArtifactFileMissing,
            format_component_file_not_found(source.display()),
        ));
    }
    ensure_parent(destination)?;

    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".zql-component-{}.part", Uuid::new_v4()));
    let mut input = File::open(source)
        .map_err(|err| ZqlError::internal(format_open_component_file_failed(err)))?;
    let mut file = File::create_new(&temp)
        .map_err(|err| ZqlError::internal(format_create_temp_component_file_failed(err)))?;
    let copy_result = (|| -> ZqlResult<()> {
        std::io::copy(&mut input, &mut file)
            .map_err(|err| ZqlError::internal(format_copy_component_file_failed(err)))?;
        verify_component_file(&temp, expected_sha256)?;
        file.sync_all().map_err(|err| {
            ZqlError::internal(format_flush_temp_component_file_failed(temp.display(), err))
        })?;
        Ok(())
    })();
    drop(file);
    drop(input);
    if let Err(err) = copy_result {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }

    if let Err(err) = fs::rename(&temp, destination) {
        let _ = fs::remove_file(&temp);
        return Err(ZqlError::internal(format_write_component_file_failed(
            destination.display(),
            err,
        )));
    }
    super::summary::component_installed();
    Ok(destination.to_path_buf())
}

/// 桌面导入时按驱动类识别厂商，避免依赖用户下载时的文件名。
pub fn import_local_driver(source: &Path, drivers_root: &Path) -> ZqlResult<DbType> {
    let name = safe_file_name(source)?.to_string_lossy();
    if !name.to_ascii_lowercase().ends_with(".jar") || !source.is_file() {
        return Err(ZqlError::bad_request(DriverMsg::SelectJdbcJarFile.text()));
    }
    let file = File::open(source)
        .map_err(|err| ZqlError::bad_request(format_cannot_read_selected_driver(err)))?;
    let archive = ZipArchive::new(file)
        .map_err(|_| ZqlError::bad_request(DriverMsg::SelectedFileNotValidJar.text()))?;
    let (db, _, prefix, companion_id) = [
        (DbType::H2, "org/h2/Driver.class", "h2", None),
        (
            DbType::Oracle,
            "oracle/jdbc/OracleDriver.class",
            "ojdbc",
            None,
        ),
        (
            DbType::Oracle,
            "oracle/jdbc/driver/OracleDriver.class",
            "ojdbc",
            None,
        ),
        (
            DbType::Oracle,
            "oracle/i18n/text/converter/CharacterConverterOGS.class",
            "orai18n",
            Some("orai18n"),
        ),
        (
            DbType::Oracle,
            "oracle/sql/converter/CharacterConverterFactoryOGS.class",
            "orai18n",
            Some("orai18n"),
        ),
        (
            DbType::OceanBaseOracle,
            "com/oceanbase/jdbc/Driver.class",
            "oceanbase-client",
            None,
        ),
        (
            DbType::Dameng,
            "dm/jdbc/driver/DmDriver.class",
            "DmJdbcDriver18",
            None,
        ),
        (
            DbType::SqlServer,
            "com/microsoft/sqlserver/jdbc/SQLServerDriver.class",
            "mssql-jdbc",
            None,
        ),
        (
            DbType::SqlServer,
            "net/sourceforge/jtds/jdbc/Driver.class",
            "jtds",
            None,
        ),
        (
            DbType::MySql,
            "com/mysql/cj/jdbc/Driver.class",
            "mysql-connector-j",
            None,
        ),
        (
            DbType::MariaDb,
            "org/mariadb/jdbc/Driver.class",
            "mariadb-java-client",
            None,
        ),
        (
            DbType::PostgreSql,
            "org/postgresql/Driver.class",
            "postgresql",
            None,
        ),
        (
            DbType::ClickHouse,
            "com/clickhouse/jdbc/ClickHouseDriver.class",
            "clickhouse-jdbc",
            None,
        ),
        (DbType::Sqlite, "org/sqlite/JDBC.class", "sqlite-jdbc", None),
    ]
    .into_iter()
    .find(|(_, class, _, _)| archive.index_for_name(class).is_some())
    .ok_or_else(|| ZqlError::bad_request(DriverMsg::NoSupportedJdbcDriverClass.text()))?;
    let digest = sha256_file(source)?;
    let name_matches = match companion_id {
        Some(artifact_id) => super::registry::matches_companion_jdbc_jar(db, artifact_id, source),
        None => super::registry::matches_jdbc_jar(db, source),
    };
    let file_name = if name_matches {
        name.into_owned()
    } else {
        format!("{prefix}-{}.jar", &digest[..12])
    };
    install_file_atomically(
        source,
        &jdbc_driver_dir(drivers_root).join(file_name),
        &digest,
    )?;
    Ok(db)
}

/// Import a JDBC JAR into the managed JDBC directory.
pub fn import_jdbc_jar(
    source: &Path,
    drivers_root: &Path,
    db_type: DbType,
    expected_sha256: Option<&str>,
) -> ZqlResult<DriverComponentState> {
    let name = safe_file_name(source)?;
    let name_text = name.to_string_lossy();
    if !name_text.to_ascii_lowercase().ends_with(".jar") {
        return Err(ZqlError::bad_request(DriverMsg::JdbcDriverMustBeJar.text()));
    }
    let mut header = [0_u8; 4];
    let mut file = File::open(source).map_err(|err| {
        ZqlError::new(
            404,
            ErrorCode::ArtifactFileMissing,
            format_cannot_read_jdbc_driver(source.display(), err),
        )
    })?;
    let read = file
        .read(&mut header)
        .map_err(|err| ZqlError::internal(format_read_jdbc_driver_failed(err)))?;
    if read < 4 || header != [b'P', b'K', 3, 4] && header != [b'P', b'K', 5, 6] {
        return Err(ZqlError::bad_request(
            DriverMsg::JdbcDriverNotValidZipJar.text(),
        ));
    }
    let digest = sha256_file(source)?;
    if let Some(expected) = expected_sha256 {
        verify_component_file(source, expected)?;
    }
    let destination = jdbc_driver_dir(drivers_root).join(name);
    install_file_atomically(source, &destination, &digest)?;
    Ok(DriverComponentState {
        component_id: format!("{}-jdbc", db_type.code()),
        version: None,
        kind: DriverComponentKind::JdbcDriver,
        status: DriverComponentStatus::Ready,
        path: Some(destination.display().to_string()),
        sha256: Some(digest),
        detail: Some(format_imported_jdbc_driver(db_type)),
    })
}

/// Inspect a component path against a signed-manifest specification.
pub fn inspect_component(spec: &DriverComponentSpec, path: &Path) -> DriverComponentState {
    let (status, detail, digest) = if !path.is_file() {
        (
            DriverComponentStatus::Missing,
            Some(DriverMsg::ComponentFileNotFoundShort.text().to_string()),
            None,
        )
    } else {
        match verify_component_file(path, &spec.sha256) {
            Ok(actual) => (DriverComponentStatus::Ready, None, Some(actual)),
            Err(err) => (DriverComponentStatus::Invalid, Some(err.message), None),
        }
    };
    DriverComponentState {
        component_id: spec.component_id.clone(),
        version: Some(spec.version.clone()),
        kind: spec.kind,
        status,
        path: Some(path.display().to_string()),
        sha256: digest,
        detail,
    }
}

/// Download one component to staging and install it after hash verification.
/// The manifest signature is intentionally not verified here. Callers must
/// obtain `DriverComponentSpec` from a trusted, signature-verified registry.
pub async fn download_component(
    client: &reqwest::Client,
    spec: &DriverComponentSpec,
    drivers_root: &Path,
    destination: &Path,
) -> ZqlResult<PathBuf> {
    let url = spec
        .url
        .as_deref()
        .filter(|value| value.starts_with("https://"))
        .ok_or_else(|| ZqlError::bad_request(DriverMsg::ComponentDownloadMustUseHttps.text()))?;
    if spec.sha256.trim().is_empty() || spec.manifest_signature.is_none() {
        return Err(ZqlError::new(
            412,
            ErrorCode::ArtifactAccessDenied,
            DriverMsg::ComponentManifestUnverified.text(),
        ));
    }
    download_verified(client, url, &spec.sha256, drivers_root, destination, None).await
}

struct StagingDir<'a>(&'a Path);

impl Drop for StagingDir<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0);
    }
}

async fn download_verified(
    client: &reqwest::Client,
    url: &str,
    sha256: &str,
    drivers_root: &Path,
    destination: &Path,
    progress: Progress<'_>,
) -> ZqlResult<PathBuf> {
    download_verified_with_label(
        client,
        url,
        sha256,
        drivers_root,
        destination,
        DriverMsg::JdbcDriverLabel.text(),
        progress,
    )
    .await
}

async fn download_verified_with_label(
    client: &reqwest::Client,
    url: &str,
    sha256: &str,
    drivers_root: &Path,
    destination: &Path,
    label: &str,
    progress: Progress<'_>,
) -> ZqlResult<PathBuf> {
    let staging = staging_dir(drivers_root).join(Uuid::new_v4().to_string());
    fs::create_dir_all(&staging)
        .map_err(|err| ZqlError::internal(format_create_component_staging_dir_failed(err)))?;
    let _cleanup = StagingDir(&staging);
    let temp = staging.join(safe_file_name(destination)?);
    download_to_file_verified(client, url, sha256, &temp, label, progress).await?;
    report(progress, format_verifying_and_installing_component(label));
    install_file_atomically(&temp, destination, sha256)
}

async fn download_to_file_verified(
    client: &reqwest::Client,
    url: &str,
    expected_sha256: &str,
    temp_path: &Path,
    label: &str,
    progress: Progress<'_>,
) -> ZqlResult<u64> {
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ZqlError::bad_request(
            DriverMsg::ComponentSha256InvalidFormat.text(),
        ));
    }
    report(progress, format_downloading_component(label));
    let mut response = client.get(url).send().await.map_err(|err| {
        ZqlError::new(
            502,
            ErrorCode::ArtifactFileMissing,
            format_download_component_failed(err),
        )
    })?;
    if !response.status().is_success() {
        return Err(ZqlError::new(
            502,
            ErrorCode::ArtifactFileMissing,
            format_download_component_http_failed(response.status()),
        ));
    }
    if let Some(parent) = temp_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| ZqlError::internal(format_create_download_staging_dir_failed(err)))?;
    }
    let file = File::create(temp_path)
        .map_err(|err| ZqlError::internal(format_create_download_staging_file_failed(err)))?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let total = response.content_length().filter(|n| *n > 0);
    let mut written: u64 = 0;
    let mut reported: u64 = 0;

    let stream_res = async {
        while let Some(chunk) = response.chunk().await.map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format_read_download_component_failed(label, err),
            )
        })? {
            let next_len = written + chunk.len() as u64;
            if next_len > 128 * 1024 * 1024 {
                return Err(ZqlError::bad_request(
                    DriverMsg::DriverComponentExceeds128MiB.text(),
                ));
            }
            hasher.update(&chunk);
            writer.write_all(&chunk).map_err(|err| {
                ZqlError::internal(format_write_download_staging_failed(label, err))
            })?;
            written = next_len;
            if progress.is_some() && written - reported >= 128 * 1024 {
                reported = written;
                let amount = match total {
                    Some(total) => format!("{}%", (reported * 100 / total).min(100)),
                    None => format!("{} KiB", reported / 1024),
                };
                report(
                    progress,
                    format_downloading_component_progress(label, &amount),
                );
            }
        }
        writer
            .flush()
            .map_err(|err| ZqlError::internal(format_flush_download_staging_failed(label, err)))?;
        let file = writer.into_inner().map_err(|err| {
            ZqlError::internal(format_persist_download_staging_failed(label, err))
        })?;
        file.sync_all()
            .map_err(|err| ZqlError::internal(format_sync_download_staging_failed(label, err)))?;
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected {
            return Err(ZqlError::new(
                422,
                ErrorCode::ArtifactFileMissing,
                format_labeled_sha256_mismatch(label, &expected, &actual),
            ));
        }
        Ok(written)
    }
    .await;

    if stream_res.is_err() {
        let _ = fs::remove_file(temp_path);
    }
    stream_res
}

/// Resolve the application-managed drivers root.
pub fn resolved_component_root() -> ZqlResult<PathBuf> {
    Ok(AppHome::resolve()?.drivers_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tempdir() -> PathBuf {
        let path = std::env::temp_dir().join(format!("zql-component-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn hashes_and_installs_atomically() {
        let dir = tempdir();
        let source = dir.join("source.jar");
        fs::write(&source, b"PK\x03\x04test component").unwrap();
        let digest = sha256_file(&source).unwrap();
        let destination = dir.join("nested").join("installed.jar");
        let installed = install_file_atomically(&source, &destination, &digest).unwrap();
        assert_eq!(installed, destination);
        assert_eq!(fs::read(&destination).unwrap(), fs::read(&source).unwrap());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_only_jar_files_and_returns_state() {
        let dir = tempdir();
        let source = dir.join("h2-2.5.jar");
        fs::write(&source, b"PK\x03\x04h2").unwrap();
        let state = import_jdbc_jar(&source, &dir, DbType::H2, None).unwrap();
        assert_eq!(state.status, DriverComponentStatus::Ready);
        assert!(dir.join("jdbc").join("h2-2.5.jar").is_file());

        let bad = dir.join("driver.txt");
        fs::write(&bad, b"not a jar").unwrap();
        assert!(import_jdbc_jar(&bad, &dir, DbType::H2, None).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_bad_digest() {
        let dir = tempdir();
        let source = dir.join("source.jar");
        fs::write(&source, b"PK\x03\x04test").unwrap();
        let destination = dir.join("installed.jar");
        let err = install_file_atomically(&source, &destination, &"0".repeat(64)).unwrap_err();
        assert_eq!(err.status, 422);
        assert!(!destination.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn failed_replacement_preserves_current_driver_and_cleans_up() {
        let dir = tempdir();
        let source = dir.join("new.jar");
        let destination = dir.join("existing.jar");
        fs::write(&source, b"new").unwrap();
        fs::write(&destination, b"old").unwrap();
        let err = install_file_atomically(&source, &destination, &"0".repeat(64)).unwrap_err();
        assert_eq!(err.status, 422);
        assert_eq!(fs::read(&destination).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn desktop_import_recognizes_renamed_driver_and_reuses_it_offline() {
        let dir = tempdir();
        let source = dir.join("download.jar");
        let mut jar = zip::ZipWriter::new(File::create(&source).unwrap());
        jar.start_file(
            "org/h2/Driver.class",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        jar.finish().unwrap();
        assert_eq!(import_local_driver(&source, &dir).unwrap(), DbType::H2);
        let digest = sha256_file(&source).unwrap();
        let installed = dir.join("jdbc").join(format!("h2-{}.jar", &digest[..12]));
        assert_eq!(sha256_file(&installed).unwrap(), digest);
        super::super::install_component_rustls_provider();
        let client = reqwest::Client::new();
        let states = prepare_jdbc_components_with_progress(&client, DbType::H2, &dir, None, false)
            .await
            .unwrap();
        let state = &states[0];
        assert_eq!(state.path, Some(installed.display().to_string()));
        assert_eq!(state.sha256.as_deref(), Some(digest.as_str()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn desktop_import_recognizes_orai18n_and_reuses_oracle_companions_offline() {
        let dir = tempdir();

        let ojdbc_src = dir.join("custom-oracle.jar");
        let mut ojdbc = zip::ZipWriter::new(File::create(&ojdbc_src).unwrap());
        ojdbc
            .start_file(
                "oracle/jdbc/OracleDriver.class",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        ojdbc.finish().unwrap();
        assert_eq!(
            import_local_driver(&ojdbc_src, &dir).unwrap(),
            DbType::Oracle
        );

        let i18n_src = dir.join("charset-ext.jar");
        let mut i18n = zip::ZipWriter::new(File::create(&i18n_src).unwrap());
        i18n.start_file(
            "oracle/i18n/text/converter/CharacterConverterOGS.class",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        i18n.finish().unwrap();
        assert_eq!(
            import_local_driver(&i18n_src, &dir).unwrap(),
            DbType::Oracle
        );

        let i18n_digest = sha256_file(&i18n_src).unwrap();
        let installed_i18n = dir
            .join("jdbc")
            .join(format!("orai18n-{}.jar", &i18n_digest[..12]));
        assert_eq!(sha256_file(&installed_i18n).unwrap(), i18n_digest);

        super::super::install_component_rustls_provider();
        let client = reqwest::Client::new();
        let states =
            prepare_jdbc_components_with_progress(&client, DbType::Oracle, &dir, None, false)
                .await
                .unwrap();
        assert_eq!(states.len(), 2);
        assert_eq!(states[1].component_id, "oracle-jdbc-i18n");
        assert_eq!(states[1].path, Some(installed_i18n.display().to_string()));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn desktop_import_rejects_jar_without_driver_even_if_named_like_one() {
        use zql_core::i18n::{Locale, contains_cjk, with_locale};

        let dir = tempdir();
        let source = dir.join("ojdbc11.jar");
        let jar = zip::ZipWriter::new(File::create(&source).unwrap());
        jar.finish().unwrap();
        for &loc in Locale::ALL {
            let err = with_locale(loc, || import_local_driver(&source, &dir).unwrap_err());
            assert_eq!(err.code, ErrorCode::BadRequest);
            assert_eq!(err.message, DriverMsg::NoSupportedJdbcDriverClass.get(loc));
            if loc == Locale::En {
                assert!(!contains_cjk(&err.message));
            }
        }
        assert!(!dir.join("jdbc").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn refuses_mismatched_maven_artifact_before_download() {
        let dir = tempdir();
        let mut artifact = default_maven_artifact(DbType::H2).unwrap();
        artifact.sha256 = "0".repeat(64);
        super::super::install_component_rustls_provider();
        let err = download_maven_artifact(&reqwest::Client::new(), &artifact, &dir)
            .await
            .unwrap_err();
        assert_eq!(err.status, 400);
        assert_eq!(err.code, ErrorCode::BadRequest);
        assert_eq!(
            err.message,
            DriverMsg::MavenArtifactMismatch.get(zql_core::i18n::Locale::ZhCn)
        );
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn builds_pinned_maven_urls_without_latest_resolution() {
        let artifact = default_maven_artifact(DbType::H2).unwrap();
        assert_eq!(artifact.file_name(), "h2-2.2.224.jar");
        assert_eq!(
            artifact.jar_url(),
            "https://repo1.maven.org/maven2/com/h2database/h2/2.2.224/h2-2.2.224.jar"
        );
        assert!(default_maven_artifact(DbType::PostgreSql).is_none());
    }

    #[test]
    fn extracts_jre_from_file_and_prunes_broken_sibling_jre_dirs() {
        let dir = tempdir();
        let zip_path = dir.join("jre-test.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
            let bin_name = if cfg!(windows) {
                "jdk-17.0.12-jre/bin/java.exe"
            } else {
                "jdk-17.0.12-jre/bin/java"
            };
            zip.start_file(bin_name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"#!/bin/sh\n").unwrap();
            zip.finish().unwrap();
        }
        let jre_root = managed_jre_dir(&dir);
        let stale_broken = jre_root.join("17.0.1-broken");
        fs::create_dir_all(&stale_broken).unwrap();
        fs::write(stale_broken.join("partial.txt"), b"incomplete").unwrap();

        let keep_dir = jre_root.join("17.0.12");
        extract_jre_archive_file(&zip_path, "jre-test.zip", &keep_dir).unwrap();
        assert!(find_java_executable(&keep_dir).is_some());

        prune_superseded_jre_dirs(&jre_root, &keep_dir);
        assert!(keep_dir.exists(), "active JRE dir must be preserved");
        assert!(
            !stale_broken.exists(),
            "stale broken JRE sibling dir must be pruned"
        );
        let _ = fs::remove_dir_all(dir);
    }
}
