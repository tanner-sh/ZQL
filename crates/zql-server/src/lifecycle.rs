use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use zql_core::{ErrorCode, ZqlError, ZqlResult};

pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Discovery file written atomically to `<desktopHome>/runtime/cli-endpoint.json`
/// so `zql` CLI can auto-discover a running Desktop instance.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CliEndpointFile {
    pub url: String,
    pub port: u16,
    pub pid: u32,
    pub started_at: String,
    pub version: String,
}

impl CliEndpointFile {
    pub fn new(port: u16) -> Self {
        Self::with_url(format!("http://127.0.0.1:{port}"), port)
    }

    pub fn for_addr(addr: std::net::SocketAddr) -> Self {
        let port = addr.port();
        let url = if addr.ip().is_unspecified() {
            format!("http://127.0.0.1:{port}")
        } else if addr.is_ipv6() {
            format!("http://[{}]:{port}", addr.ip())
        } else {
            format!("http://{}:{port}", addr.ip())
        };
        Self::with_url(url, port)
    }

    fn with_url(url: String, port: u16) -> Self {
        Self {
            url,
            port,
            pid: std::process::id(),
            started_at: Utc::now().to_rfc3339(),
            version: SERVER_VERSION.to_string(),
        }
    }

    /// Atomically write `<home>/runtime/cli-endpoint.json` with mode `0600` on Unix.
    pub fn write_atomic(&self, path: &Path) -> ZqlResult<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!(
                    "Failed to create runtime directory {}: {e}",
                    parent.display()
                ),
            )
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }

        let content = serde_json::to_string_pretty(self).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to serialize cli-endpoint.json: {e}"),
            )
        })? + "\n";

        let temp_path = parent.join(format!(".cli-endpoint-{}.tmp", Uuid::new_v4()));
        let res = (|| -> std::io::Result<()> {
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&temp_path)?;
                f.write_all(content.as_bytes())?;
                f.sync_all()?;
            }
            #[cfg(not(unix))]
            {
                fs::write(&temp_path, content.as_bytes())?;
            }
            fs::rename(&temp_path, path)?;
            Ok(())
        })();

        if let Err(e) = res {
            let _ = fs::remove_file(&temp_path);
            return Err(ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to write {}: {e}", path.display()),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }

        Ok(())
    }

    /// Remove `cli-endpoint.json` if it still belongs to this PID & port.
    pub fn remove_if_owned(path: &Path, expected_pid: u32, expected_port: u16) {
        let Ok(raw) = fs::read_to_string(path) else {
            return;
        };
        if let Ok(parsed) = serde_json::from_str::<CliEndpointFile>(&raw)
            && parsed.pid == expected_pid
            && parsed.port == expected_port
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// Guard that cleans up `cli-endpoint.json` when dropped if not explicitly removed earlier.
pub struct EndpointFileGuard {
    path: Option<PathBuf>,
    pid: u32,
    port: u16,
}

impl EndpointFileGuard {
    pub fn write(path: PathBuf, port: u16) -> ZqlResult<Self> {
        let ep = CliEndpointFile::new(port);
        ep.write_atomic(&path)?;
        Ok(Self {
            path: Some(path),
            pid: ep.pid,
            port,
        })
    }

    pub fn write_for_addr(path: PathBuf, addr: std::net::SocketAddr) -> ZqlResult<Self> {
        let ep = CliEndpointFile::for_addr(addr);
        ep.write_atomic(&path)?;
        Ok(Self {
            path: Some(path),
            pid: ep.pid,
            port: addr.port(),
        })
    }

    pub fn noop(port: u16) -> Self {
        Self {
            path: None,
            pid: std::process::id(),
            port,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn cleanup(&mut self) {
        if let Some(p) = self.path.take() {
            CliEndpointFile::remove_if_owned(&p, self.pid, self.port);
        }
    }
}

impl Drop for EndpointFileGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}
