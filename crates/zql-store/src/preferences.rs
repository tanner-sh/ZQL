use crate::home::AppHome;
use std::path::{Path, PathBuf};
pub use zql_core::preferences::{
    MAX_RECENT_COMMANDS, MAX_RECENT_OBJECTS, MAX_RECENTLY_CLOSED_TABS, ObjectRef, SqlSessionTab,
    UserPreferences, default_result_copy_format, default_sql_page_size,
    normalize_result_copy_format,
};
use zql_core::{ErrorCode, ZqlError, ZqlResult};

/// Atomic JSON persistence store for `<home>/preferences.json`.
#[derive(Clone, Debug)]
pub struct PreferencesStore {
    path: PathBuf,
}

impl PreferencesStore {
    pub fn from_home(home: &AppHome) -> Self {
        Self {
            path: home.preferences_path(),
        }
    }

    /// Per-user isolated preferences store (`<home>/preferences/user-<id>.json`) for multi-user
    /// Web mode deployments.
    pub fn for_user(home: &AppHome, user_id: i64) -> Self {
        Self {
            path: home.user_preferences_path(user_id),
        }
    }

    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> ZqlResult<UserPreferences> {
        if !self.path.is_file() {
            return Ok(UserPreferences::default());
        }
        let raw = std::fs::read_to_string(&self.path).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to read preferences {}: {e}", self.path.display()),
            )
        })?;
        let mut prefs: UserPreferences = match serde_json::from_str(&raw) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    target: "zql_store::preferences",
                    path = %self.path.display(),
                    error = %e,
                    "Failed to parse preferences JSON; falling back to defaults"
                );
                UserPreferences::default()
            }
        };
        prefs.normalize();
        Ok(prefs)
    }

    pub fn save(&self, prefs: &UserPreferences) -> ZqlResult<()> {
        use std::io::Write;
        let mut normalized = prefs.clone();
        normalized.normalize();
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                ZqlError::new(
                    500,
                    ErrorCode::InternalError,
                    format!("Failed to create directory {}: {e}", parent.display()),
                )
            })?;
        }
        let json = serde_json::to_string_pretty(&normalized).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to serialize preferences: {e}"),
            )
        })?;
        let tmp = self
            .path
            .with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
        let write_result = (|| -> std::io::Result<()> {
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
            }
            std::fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!(
                    "Failed to atomically save preferences {}: {e}",
                    self.path.display()
                ),
            ));
        }
        Ok(())
    }
}
