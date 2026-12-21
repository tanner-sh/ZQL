//! Managed Agent and JDBC component lifecycle.
//!
//! This module deliberately keeps installation local to `<ZQL_HOME>/drivers`.
//! It does not mutate process-wide environment variables and never trusts a
//! downloaded artifact without a pinned SHA-256 value from a trusted manifest.

use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zql_core::{
    DbType, DriverComponentKind, DriverComponentSpec, DriverComponentState, DriverComponentStatus,
    ErrorCode, ZqlError, ZqlResult,
};
use zql_store::AppHome;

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
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tempdir() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("zql-component-test-{suffix}"));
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
}
