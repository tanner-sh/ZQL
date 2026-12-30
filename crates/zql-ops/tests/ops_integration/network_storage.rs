//! 外部实测用例仅连接本机隔离服务，使用随机文件名。
use std::{env, fs, sync::Arc};
use tempfile::tempdir;
use zql_core::ZqlResult;
use zql_ops::{BackupStorage, BackupStorageRegistry};
use zql_store::{StorageProfileRequest, Store};

fn profile(kind: &str) -> StorageProfileRequest {
    StorageProfileRequest {
        name: "isolated".into(),
        storage_type: kind.into(),
        host: "127.0.0.1".into(),
        smb_share: (kind == "SMB").then(|| "backup".into()),
        nfs_export_path: (kind == "NFS").then(|| "/".into()),
        enabled: true,
        ..Default::default()
    }
}

fn adapter(req: StorageProfileRequest) -> ZqlResult<Arc<dyn BackupStorage>> {
    let store = Store::open_in_memory(&uuid::Uuid::new_v4().to_string())?;
    let record = store.create_storage_profile(&req)?;
    let secrets = store.get_storage_profile_secrets(record.id)?;
    BackupStorageRegistry::for_profile(record, secrets)
}

#[tokio::test]
async fn mount_compatibility_and_no_network_downgrade() {
    let dir = tempdir().unwrap();
    for kind in ["SMB", "NFS"] {
        let mut req = profile(kind);
        req.smb_share = None;
        req.nfs_export_path = None;
        assert_eq!(
            adapter(req.clone())
                .unwrap()
                .test_connection()
                .await
                .unwrap_err()
                .status,
            501
        );
        req.base_path = Some(dir.path().display().to_string());
        assert!(
            adapter(req.clone())
                .unwrap()
                .test_connection()
                .await
                .is_ok()
        );
        let mut remote = profile(kind);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        remote.port = Some(listener.local_addr().unwrap().port().into());
        drop(listener);
        if cfg!(windows) {
            // Windows 本机路径含盘符与反斜杠，配置远端共享/导出时必须在校验阶段直接拒绝，不可降级为本机挂载目录。
            let mut with_local_path = remote.clone();
            with_local_path.base_path = req.base_path;
            assert!(matches!(adapter(with_local_path), Err(e) if e.status == 400));
            remote.base_path = Some("backup".into());
        } else {
            remote.base_path = req.base_path;
        }
        let storage = adapter(remote).unwrap();
        let error = storage.test_connection().await.unwrap_err();
        assert_eq!(error.status, 502);
        assert!(!error.message.contains("127.0.0.1"));
        for bad in ["..", "/x", "a/b", "a\\b", "a:b", "x\0", ".. "] {
            assert_eq!(storage.delete(bad).await.unwrap_err().status, 400);
            assert_eq!(
                storage.download(bad, dir.path()).await.unwrap_err().status,
                400
            );
            assert_eq!(
                storage
                    .upload_atomic(dir.path(), bad)
                    .await
                    .unwrap_err()
                    .status,
                400
            );
        }
    }
}

#[test]
fn rejects_invalid_network_configuration_before_connect() {
    for kind in ["SMB", "NFS"] {
        for bad in ["../backup", "/abc/../x", "a\\b", "C:/path"] {
            let mut req = profile(kind);
            req.base_path = Some(bad.into());
            assert!(matches!(adapter(req), Err(e) if e.status == 400));
        }
        let mut req = profile(kind);
        req.port = Some(65536);
        assert!(matches!(adapter(req), Err(e) if e.status == 400));
    }
    let mut req = profile("SMB");
    req.smb_share = Some("share/dir".into());
    assert!(adapter(req).is_err());
    let mut req = profile("NFS");
    req.nfs_export_path = Some("relative".into());
    assert!(adapter(req).is_err());
    for groups in ["-1", "1,invalid", "1,,3", &["1"; 17].join(",")] {
        let mut req = profile("NFS");
        req.nfs_groups = Some(groups.into());
        assert!(adapter(req).is_err());
    }
    let mut req = profile("NFS");
    req.nfs_uid = Some(-1);
    assert!(adapter(req).is_err());
}

async fn roundtrip(mut req: StorageProfileRequest) -> ZqlResult<()> {
    let dir = tempdir().unwrap();
    let src = dir.path().join("src");
    let dst = dir.path().join("dst");
    let name = format!("备份-{}.bin", uuid::Uuid::new_v4());
    // 先验证 nested 确实是可访问目录，再测试同名文件发布失败。
    for base in ["/nested/", "/"] {
        req.base_path = Some(base.into());
        let storage = adapter(req.clone())?;
        storage.test_connection().await?;
        if base == "/" {
            // 同名目录不能被替换，原子改名失败后应清理暂存文件。
            fs::write(&src, b"rollback").unwrap();
            assert!(storage.upload_atomic(&src, "nested").await.is_err());
            assert!(storage.delete("nested").await.is_err());
        }
        for n in [0, 3 * 65536 + 123] {
            let bytes: Vec<_> = (0..n).map(|v| v as u8).collect();
            fs::write(&src, &bytes).unwrap();
            let path = storage.upload_atomic(&src, &name).await?;
            let files = storage.list().await?;
            assert!(files.iter().any(|f| f.name == name && f.size == n as u64));
            assert!(
                !files
                    .iter()
                    .any(|f| f.name.starts_with(".zql-") && f.name.ends_with(".tmp"))
            );
            assert_eq!(storage.download(&path, &dst).await?, n as u64);
            assert_eq!(fs::read(&dst).unwrap(), bytes);
        }
        storage.delete(&name).await?;
        assert!(!storage.list().await?.iter().any(|f| f.name == name));
        fs::write(&dst, b"keep").unwrap();
        assert!(storage.download(&name, &dst).await.is_err());
        assert_eq!(fs::read(&dst).unwrap(), b"keep");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "需本机隔离 Samba 和 ZQL_TEST_SMB_PORT、ZQL_TEST_SMB_PASSWORD"]
async fn live_smb() -> ZqlResult<()> {
    let mut req = profile("SMB");
    req.port = Some(env::var("ZQL_TEST_SMB_PORT").unwrap().parse().unwrap());
    req.username = Some("testzql".into());
    req.smb_domain = Some("WORKGROUP".into());
    req.password = Some(env::var("ZQL_TEST_SMB_PASSWORD").unwrap());
    roundtrip(req).await
}

#[tokio::test]
#[ignore = "需本机隔离 NFSv3 和 ZQL_TEST_NFS_PORT"]
async fn live_nfs() -> ZqlResult<()> {
    let mut req = profile("NFS");
    req.port = Some(env::var("ZQL_TEST_NFS_PORT").unwrap().parse().unwrap());
    req.nfs_uid = Some(1000);
    req.nfs_gid = Some(1000);
    req.nfs_groups = Some("20,30".into());
    roundtrip(req).await
}
