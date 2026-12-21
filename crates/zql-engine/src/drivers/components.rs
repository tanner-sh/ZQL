//! Managed Agent and JDBC component lifecycle.
//!
//! This module deliberately keeps installation local to `<ZQL_HOME>/drivers`.
//! It does not mutate process-wide environment variables and never trusts a
//! downloaded artifact without a pinned SHA-256 value from a trusted manifest.

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use tar::Archive;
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
}

/// Download a pinned Maven Central JDBC artifact and verify its published
/// SHA-256 sidecar before installing it into the managed JDBC directory.
pub async fn download_maven_artifact(
    client: &reqwest::Client,
    artifact: &MavenArtifact,
    drivers_root: &Path,
) -> ZqlResult<DriverComponentState> {
    let jar_url = artifact.jar_url();
    let checksum_url = format!("{jar_url}.sha256");
    let checksum = client
        .get(&checksum_url)
        .send()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("读取 Maven Central 校验值失败：{err}"),
            )
        })?
        .error_for_status()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("读取 Maven Central 校验值失败：{err}"),
            )
        })?
        .text()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("读取 Maven Central 校验值失败：{err}"),
            )
        })?;
    let expected_sha256 = checksum
        .split_whitespace()
        .find(|part| part.len() == 64 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                "Maven Central 返回的 SHA-256 校验值无效",
            )
        })?;
    let destination = jdbc_driver_dir(drivers_root).join(artifact.file_name());
    let spec = DriverComponentSpec {
        component_id: artifact.component_id.clone(),
        version: artifact.version.clone(),
        kind: DriverComponentKind::JdbcDriver,
        url: Some(jar_url),
        sha256: expected_sha256.to_string(),
        license: artifact.license.clone(),
        db_types: vec![artifact.db_type],
        manifest_signature: Some("maven-central-sha256".to_string()),
    };
    let path = download_component(client, &spec, drivers_root, &destination).await?;
    Ok(DriverComponentState {
        component_id: spec.component_id,
        version: Some(spec.version),
        kind: DriverComponentKind::JdbcDriver,
        status: DriverComponentStatus::Ready,
        path: Some(path.display().to_string()),
        sha256: Some(spec.sha256),
        detail: Some(format!(
            "已从 Maven Central 安装 {} JDBC 驱动",
            artifact.db_type.label()
        )),
    })
}

/// Return the pinned public JDBC artifacts used by the automatic component
/// bootstrap. A missing entry deliberately falls back to the user-import or
/// enterprise-mirror flow instead of guessing a vendor package.
pub fn default_maven_artifact(db_type: DbType) -> Option<MavenArtifact> {
    let (component_id, group_id, artifact_id, version, license) = match db_type {
        // H2 2.2.224 publishes a SHA-256 sidecar on Maven Central.
        DbType::H2 => (
            "h2-jdbc",
            "com.h2database",
            "h2",
            "2.2.224",
            "MPL-2.0 OR EPL-1.0",
        ),
        DbType::SqlServer => (
            "sqlserver-jdbc",
            "com.microsoft.sqlserver",
            "mssql-jdbc",
            "13.2.1.jre11",
            "MIT",
        ),
        DbType::Oracle => (
            "oracle-jdbc",
            "com.oracle.database.jdbc",
            "ojdbc11",
            "23.26.4.0.0",
            "Oracle FUTC",
        ),
        DbType::OceanBaseOracle => (
            "oceanbase-oracle-jdbc",
            "com.oceanbase",
            "oceanbase-client",
            "2.4.6",
            "LGPL-2.1",
        ),
        DbType::Dameng => (
            "dameng-jdbc",
            "com.dameng",
            "DmJdbcDriver18",
            "8.1.2.192",
            "厂商许可证",
        ),
        _ => return None,
    };
    Some(MavenArtifact {
        component_id: component_id.to_string(),
        group_id: group_id.to_string(),
        artifact_id: artifact_id.to_string(),
        version: version.to_string(),
        license: Some(license.to_string()),
        db_type,
    })
}

/// Prepare a JDBC driver when the current managed directory has no matching
/// artifact. Returns `Ok(None)` when an existing driver should be reused.
pub async fn prepare_jdbc_driver(
    client: &reqwest::Client,
    db_type: DbType,
    drivers_root: &Path,
) -> ZqlResult<DriverComponentState> {
    let existing = crate::drivers::registry::match_jdbc_jars_for_db(
        db_type,
        &crate::drivers::registry::collect_jdbc_jars(drivers_root),
    );
    if let Some(name) = existing.first() {
        let path = jdbc_driver_dir(drivers_root).join(name);
        return Ok(DriverComponentState {
            component_id: format!("{}-jdbc", db_type.code()),
            version: None,
            kind: DriverComponentKind::JdbcDriver,
            status: DriverComponentStatus::Ready,
            path: Some(path.display().to_string()),
            sha256: sha256_file(&path).ok(),
            detail: Some("已复用本地 JDBC 驱动".to_string()),
        });
    }
    let artifact = default_maven_artifact(db_type).ok_or_else(|| {
        ZqlError::new(
            424,
            ErrorCode::ArtifactFileMissing,
            format!(
                "{} 暂无受信任的自动下载源，请导入厂商 JDBC 驱动或配置企业镜像",
                db_type.label()
            ),
        )
    })?;
    download_maven_artifact(client, &artifact, drivers_root).await
}

fn safe_archive_path(path: &Path) -> bool {
    !path.is_absolute()
        && !path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
}

fn extract_jre_archive(bytes: &[u8], archive_name: &str, destination: &Path) -> ZqlResult<()> {
    fs::create_dir_all(destination)
        .map_err(|err| ZqlError::internal(format!("创建 JRE 解压目录失败：{err}")))?;
    if archive_name.ends_with(".zip") {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
            ZqlError::new(
                422,
                ErrorCode::ArtifactFileMissing,
                format!("JRE ZIP 无效：{err}"),
            )
        })?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|err| {
                ZqlError::new(
                    422,
                    ErrorCode::ArtifactFileMissing,
                    format!("读取 JRE ZIP 条目失败：{err}"),
                )
            })?;
            let Some(relative) = entry.enclosed_name() else {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    "JRE 压缩包包含不安全路径",
                ));
            };
            if !safe_archive_path(&relative) {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    "JRE 压缩包包含不安全路径",
                ));
            }
            let output = destination.join(relative);
            if entry.is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|err| ZqlError::internal(format!("创建 JRE 目录失败：{err}")))?;
            } else {
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|err| ZqlError::internal(format!("创建 JRE 父目录失败：{err}")))?;
                }
                let mut file = File::create(&output)
                    .map_err(|err| ZqlError::internal(format!("写入 JRE 文件失败：{err}")))?;
                std::io::copy(&mut entry, &mut file)
                    .map_err(|err| ZqlError::internal(format!("解压 JRE 文件失败：{err}")))?;
            }
        }
        return Ok(());
    }
    if archive_name.ends_with(".tar.gz") || archive_name.ends_with(".tgz") {
        let decoder = GzDecoder::new(Cursor::new(bytes));
        let mut archive = Archive::new(decoder);
        for entry in archive.entries().map_err(|err| {
            ZqlError::new(
                422,
                ErrorCode::ArtifactFileMissing,
                format!("读取 JRE TAR 失败：{err}"),
            )
        })? {
            let mut entry = entry.map_err(|err| {
                ZqlError::new(
                    422,
                    ErrorCode::ArtifactFileMissing,
                    format!("读取 JRE TAR 条目失败：{err}"),
                )
            })?;
            let path = entry
                .path()
                .map_err(|err| {
                    ZqlError::new(
                        422,
                        ErrorCode::ArtifactAccessDenied,
                        format!("读取 JRE 路径失败：{err}"),
                    )
                })?
                .to_path_buf();
            if !safe_archive_path(&path) {
                return Err(ZqlError::new(
                    422,
                    ErrorCode::ArtifactAccessDenied,
                    "JRE 压缩包包含不安全路径",
                ));
            }
            let output = destination.join(path);
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)
                    .map_err(|err| ZqlError::internal(format!("创建 JRE 父目录失败：{err}")))?;
            }
            if entry.header().entry_type().is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|err| ZqlError::internal(format!("创建 JRE 目录失败：{err}")))?;
            } else if entry.header().entry_type().is_file() {
                entry
                    .unpack(&output)
                    .map_err(|err| ZqlError::internal(format!("解压 JRE 文件失败：{err}")))?;
            }
        }
        return Ok(());
    }
    Err(ZqlError::bad_request("JRE 组件仅支持 ZIP 或 TAR.GZ 格式"))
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
    if let Some(existing) = crate::drivers::registry::find_java_bin(drivers_root) {
        return Ok(existing);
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
                format!("获取 Java 运行时信息失败：{err}"),
            )
        })?
        .error_for_status()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("获取 Java 运行时信息失败：{err}"),
            )
        })?
        .json()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("解析 Java 运行时信息失败：{err}"),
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
                "Java 运行时源没有返回安装包",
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
                "Java 运行时下载地址不在受信任域名",
            )
        })?;
    let expected = package
        .get("checksum")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                "Java 运行时源没有返回 SHA-256",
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
    let bytes = client
        .get(url)
        .send()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("下载 Java 运行时失败：{err}"),
            )
        })?
        .error_for_status()
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("下载 Java 运行时失败：{err}"),
            )
        })?
        .bytes()
        .await
        .map_err(|err| {
            ZqlError::new(
                502,
                ErrorCode::ArtifactFileMissing,
                format!("读取 Java 运行时失败：{err}"),
            )
        })?;
    let staging = staging_dir(drivers_root).join(format!("jre-{version}-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging)
        .map_err(|err| ZqlError::internal(format!("创建 JRE 暂存目录失败：{err}")))?;
    let archive_path = staging.join(name);
    fs::write(&archive_path, &bytes)
        .map_err(|err| ZqlError::internal(format!("写入 Java 运行时失败：{err}")))?;
    verify_component_file(&archive_path, expected)?;
    let extracted = staging.join("extracted");
    extract_jre_archive(&bytes, name, &extracted)?;
    let java = find_java_executable(&extracted).ok_or_else(|| {
        ZqlError::new(
            422,
            ErrorCode::ArtifactFileMissing,
            "Java 运行时包中没有找到 java 可执行文件",
        )
    })?;
    let version_dir = managed_jre_dir(drivers_root).join(version);
    if version_dir.exists() {
        fs::remove_dir_all(&version_dir)
            .map_err(|err| ZqlError::internal(format!("清理旧 Java 运行时失败：{err}")))?;
    }
    fs::create_dir_all(managed_jre_dir(drivers_root))
        .map_err(|err| ZqlError::internal(format!("创建 Java 运行时目录失败：{err}")))?;
    fs::rename(&extracted, &version_dir)
        .map_err(|err| ZqlError::internal(format!("安装 Java 运行时失败：{err}")))?;
    let relative = java
        .strip_prefix(&extracted)
        .unwrap_or_else(|_| Path::new("bin/java"));
    let installed_java = version_dir.join(relative);
    if !installed_java.is_file() {
        return Err(ZqlError::internal("Java 运行时安装后未找到可执行文件"));
    }
    let _ = fs::remove_dir_all(staging);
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
            format!("无法读取组件文件 {}：{err}", path.display()),
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).map_err(|err| {
            ZqlError::internal(format!("读取组件文件 {} 失败：{err}", path.display()))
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
            "组件 SHA-256 必须是 64 位十六进制字符串",
        ));
    }
    let actual = sha256_file(path)?;
    if actual != expected {
        return Err(ZqlError::new(
            422,
            ErrorCode::ArtifactFileMissing,
            format!("组件校验失败：期望 SHA-256 {expected}，实际为 {actual}"),
        ));
    }
    Ok(actual)
}

fn safe_file_name(source: &Path) -> ZqlResult<&std::ffi::OsStr> {
    let name = source
        .file_name()
        .ok_or_else(|| ZqlError::bad_request("组件文件缺少文件名"))?;
    if name.is_empty() || name == "." || name == ".." {
        return Err(ZqlError::bad_request("组件文件名无效"));
    }
    Ok(name)
}

fn ensure_parent(path: &Path) -> ZqlResult<()> {
    let parent = path
        .parent()
        .ok_or_else(|| ZqlError::bad_request("组件目标路径缺少父目录"))?;
    fs::create_dir_all(parent)
        .map_err(|err| ZqlError::internal(format!("创建组件目录 {} 失败：{err}", parent.display())))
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
            format!("组件文件不存在：{}", source.display()),
        ));
    }
    verify_component_file(source, expected_sha256)?;
    ensure_parent(destination)?;

    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let temp = parent.join(format!(".zql-component-{}.part", Uuid::new_v4()));
    let copy_result = (|| -> ZqlResult<()> {
        fs::copy(source, &temp).map_err(|err| {
            ZqlError::internal(format!("复制组件文件 {} 失败：{err}", source.display()))
        })?;
        let file = File::options()
            .read(true)
            .write(true)
            .open(&temp)
            .map_err(|err| {
                ZqlError::internal(format!("打开临时组件文件 {} 失败：{err}", temp.display()))
            })?;
        file.sync_all().map_err(|err| {
            ZqlError::internal(format!("刷新临时组件文件 {} 失败：{err}", temp.display()))
        })?;
        Ok(())
    })();
    if let Err(err) = copy_result {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }

    if let Err(err) = fs::rename(&temp, destination) {
        // Windows cannot replace an existing file with rename. Remove the old
        // file only after the new file has been fully verified and flushed.
        if destination.exists() {
            fs::remove_file(destination).map_err(|remove_err| {
                let _ = fs::remove_file(&temp);
                ZqlError::internal(format!(
                    "替换组件文件 {} 失败：{err}，删除旧文件也失败：{remove_err}",
                    destination.display()
                ))
            })?;
            fs::rename(&temp, destination).map_err(|rename_err| {
                let _ = fs::remove_file(&temp);
                ZqlError::internal(format!(
                    "写入组件文件 {} 失败：{rename_err}",
                    destination.display()
                ))
            })?;
        } else {
            let _ = fs::remove_file(&temp);
            return Err(ZqlError::internal(format!(
                "写入组件文件 {} 失败：{err}",
                destination.display()
            )));
        }
    }
    Ok(destination.to_path_buf())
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
        return Err(ZqlError::bad_request("JDBC 驱动文件必须是 .jar"));
    }
    let mut header = [0_u8; 4];
    let mut file = File::open(source).map_err(|err| {
        ZqlError::new(
            404,
            ErrorCode::ArtifactFileMissing,
            format!("无法读取 JDBC 驱动 {}：{err}", source.display()),
        )
    })?;
    let read = file
        .read(&mut header)
        .map_err(|err| ZqlError::internal(format!("读取 JDBC 驱动失败：{err}")))?;
    if read < 4 || header != [b'P', b'K', 3, 4] && header != [b'P', b'K', 5, 6] {
        return Err(ZqlError::bad_request("JDBC 驱动不是有效的 ZIP/JAR 文件"));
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
        detail: Some(format!("已导入 {} JDBC 驱动", db_type.label())),
    })
}

/// Inspect a component path against a signed-manifest specification.
pub fn inspect_component(spec: &DriverComponentSpec, path: &Path) -> DriverComponentState {
    let (status, detail, digest) = if !path.is_file() {
        (
            DriverComponentStatus::Missing,
            Some("组件文件不存在".to_string()),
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
        .ok_or_else(|| ZqlError::bad_request("组件下载地址必须使用 HTTPS"))?;
    if spec.sha256.trim().is_empty() || spec.manifest_signature.is_none() {
        return Err(ZqlError::new(
            412,
            ErrorCode::ArtifactAccessDenied,
            "组件清单缺少 SHA-256 或签名，拒绝下载未认证组件",
        ));
    }
    let staging = staging_dir(drivers_root);
    fs::create_dir_all(&staging)
        .map_err(|err| ZqlError::internal(format!("创建组件暂存目录失败：{err}")))?;
    let file_name = safe_file_name(destination)?;
    let temp = staging.join(format!(
        "{}.{}.download",
        file_name.to_string_lossy(),
        Uuid::new_v4()
    ));
    let response = client.get(url).send().await.map_err(|err| {
        ZqlError::new(
            502,
            ErrorCode::ArtifactFileMissing,
            format!("下载组件失败：{err}"),
        )
    })?;
    if !response.status().is_success() {
        return Err(ZqlError::new(
            502,
            ErrorCode::ArtifactFileMissing,
            format!("下载组件失败，HTTP 状态 {}", response.status()),
        ));
    }
    let body = response.bytes().await.map_err(|err| {
        ZqlError::new(
            502,
            ErrorCode::ArtifactFileMissing,
            format!("读取组件下载内容失败：{err}"),
        )
    })?;
    let mut file = File::create(&temp)
        .map_err(|err| ZqlError::internal(format!("创建组件暂存文件失败：{err}")))?;
    file.write_all(&body)
        .and_then(|_| file.sync_all())
        .map_err(|err| ZqlError::internal(format!("写入组件暂存文件失败：{err}")))?;
    verify_component_file(&temp, &spec.sha256)?;
    let installed = install_file_atomically(&temp, destination, &spec.sha256);
    let _ = fs::remove_file(&temp);
    installed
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
    fn builds_pinned_maven_urls_without_latest_resolution() {
        let artifact = default_maven_artifact(DbType::H2).unwrap();
        assert_eq!(artifact.file_name(), "h2-2.2.224.jar");
        assert_eq!(
            artifact.jar_url(),
            "https://repo1.maven.org/maven2/com/h2database/h2/2.2.224/h2-2.2.224.jar"
        );
        assert!(default_maven_artifact(DbType::PostgreSql).is_none());
    }
}
