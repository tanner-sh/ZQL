use std::path::{Path, PathBuf};
use zql_core::{ErrorCode, ZqlError, ZqlResult};

/// Desktop application home directory and standard subdirectories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppHome {
    root: PathBuf,
}

impl AppHome {
    pub const ENV_VAR: &'static str = "ZQL_HOME";

    /// Resolve `ZQL_HOME` or fall back to the OS default data directory.
    pub fn resolve() -> ZqlResult<Self> {
        if let Ok(val) = std::env::var(Self::ENV_VAR) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(Self::new(PathBuf::from(trimmed)));
            }
        }
        Ok(Self::new(Self::os_default_root()?))
    }

    /// Construct from an explicit root directory.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn os_default_root() -> ZqlResult<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var_os("HOME").ok_or_else(|| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    "HOME environment variable is not set",
                )
            })?;
            Ok(PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("ZQL"))
        }
        #[cfg(target_os = "windows")]
        {
            let local_app_data = std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .ok_or_else(|| {
                    ZqlError::new(
                        500,
                        ErrorCode::InternalError,
                        "LOCALAPPDATA environment variable is not set",
                    )
                })?;
            Ok(PathBuf::from(local_app_data).join("ZQL"))
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            if let Some(xdg) = std::env::var_os("XDG_DATA_HOME")
                && !xdg.is_empty()
            {
                return Ok(PathBuf::from(xdg).join("zql"));
            }
            let home = std::env::var_os("HOME").ok_or_else(|| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    "HOME environment variable is not set",
                )
            })?;
            Ok(PathBuf::from(home).join(".local").join("share").join("zql"))
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.root.join("exports")
    }

    pub fn sql_files_dir(&self) -> PathBuf {
        self.root.join("sql-files")
    }

    pub fn migrations_dir(&self) -> PathBuf {
        self.root.join("migrations")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    pub fn secrets_dir(&self) -> PathBuf {
        self.root.join("secrets")
    }

    pub fn drivers_dir(&self) -> PathBuf {
        self.root.join("drivers")
    }

    pub fn agents_dir(&self) -> PathBuf {
        self.drivers_dir().join("agents")
    }

    pub fn jdbc_drivers_dir(&self) -> PathBuf {
        self.drivers_dir().join("jdbc")
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir().join("zql.db")
    }

    pub fn preferences_path(&self) -> PathBuf {
        self.root.join("preferences.json")
    }

    pub fn user_preferences_dir(&self) -> PathBuf {
        self.root.join("preferences")
    }

    pub fn user_preferences_path(&self, user_id: i64) -> PathBuf {
        self.user_preferences_dir()
            .join(format!("user-{user_id}.json"))
    }

    pub fn cli_endpoint_path(&self) -> PathBuf {
        self.runtime_dir().join("cli-endpoint.json")
    }

    pub fn app_lock_path(&self) -> PathBuf {
        self.runtime_dir().join("app.lock")
    }

    pub fn log_path(&self) -> PathBuf {
        self.logs_dir().join("zql.log")
    }

    pub fn master_key_path(&self) -> PathBuf {
        self.secrets_dir().join("zql-master.key")
    }

    /// Create root and all standard subdirectories if missing.
    pub fn ensure_dirs(&self) -> ZqlResult<()> {
        let dirs = [
            self.root.clone(),
            self.data_dir(),
            self.backups_dir(),
            self.exports_dir(),
            self.sql_files_dir(),
            self.migrations_dir(),
            self.logs_dir(),
            self.runtime_dir(),
            self.secrets_dir(),
            self.drivers_dir(),
            self.agents_dir(),
            self.jdbc_drivers_dir(),
        ];
        for dir in dirs {
            std::fs::create_dir_all(&dir).map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Failed to create directory {}: {e}", dir.display()),
                )
            })?;
        }
        // Explicitly tighten Unix permissions on sensitive subdirectories so other local users
        // cannot traverse or list secrets, SQLite metadata DB, or runtime endpoint files.
        for sensitive in [self.secrets_dir(), self.data_dir(), self.runtime_dir()] {
            restrict_dir_permissions(&sensitive)?;
        }
        Ok(())
    }
}

/// Restrict directory permissions to owner-only (`0700`) on Unix platforms.
pub(crate) fn restrict_dir_permissions(path: &Path) -> ZqlResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!(
                    "Failed to set 0700 permissions on directory {}: {e}",
                    path.display()
                ),
            )
        })?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Restrict file permissions to owner read/write only (`0600`) on Unix platforms.
pub(crate) fn restrict_file_permissions(path: &Path) -> ZqlResult<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!(
                    "Failed to set 0600 permissions on file {}: {e}",
                    path.display()
                ),
            )
        })?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
