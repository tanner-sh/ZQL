use crate::home::AppHome;
use zql_core::{ErrorCode, ZqlError, ZqlResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_RECENT_OBJECTS: usize = 16;
pub const MAX_RECENT_COMMANDS: usize = 5;
pub const MAX_RECENTLY_CLOSED_TABS: usize = 20;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SqlSessionTab {
    pub id: String,
    pub title: String,
    pub connection_id: Option<i64>,
    pub schema_name: Option<String>,
    pub sql: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectRef {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub object_name: String,
    pub object_type: String,
}

/// Persisted UI workbench preferences (`<home>/preferences.json`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserPreferences {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default = "default_theme")]
    pub theme: String, // "light" | "dark" | "system"
    #[serde(default)]
    pub explorer_collapsed: bool,
    #[serde(default = "default_explorer_width")]
    pub explorer_width: f32,
    #[serde(default = "default_sql_split_ratio")]
    pub sql_split_ratio: f32,
    #[serde(default)]
    pub selected_connection_id: Option<i64>,
    #[serde(default)]
    pub favorite_connection_ids: Vec<i64>,
    #[serde(default)]
    pub sql_session_tabs: Vec<SqlSessionTab>,
    #[serde(default)]
    pub active_sql_tab_id: Option<String>,
    #[serde(default)]
    pub recently_closed_tabs: Vec<SqlSessionTab>,
    #[serde(default)]
    pub favorite_objects: Vec<ObjectRef>,
    #[serde(default)]
    pub recent_objects: Vec<ObjectRef>,
    #[serde(default)]
    pub recent_commands: Vec<String>,
    #[serde(default)]
    pub last_export_dir: Option<String>,
}

fn default_version() -> u32 {
    3
}
fn default_theme() -> String {
    "light".to_string()
}
fn default_explorer_width() -> f32 {
    252.0
}
fn default_sql_split_ratio() -> f32 {
    0.45
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            version: default_version(),
            theme: default_theme(),
            explorer_collapsed: false,
            explorer_width: default_explorer_width(),
            sql_split_ratio: default_sql_split_ratio(),
            selected_connection_id: None,
            favorite_connection_ids: Vec::new(),
            sql_session_tabs: Vec::new(),
            active_sql_tab_id: None,
            recently_closed_tabs: Vec::new(),
            favorite_objects: Vec::new(),
            recent_objects: Vec::new(),
            recent_commands: Vec::new(),
            last_export_dir: None,
        }
    }
}

impl UserPreferences {
    /// Enforce size caps (recent objects max 16, recent commands max 5, recently closed tabs max 20).
    pub fn normalize(&mut self) {
        self.version = 3;
        self.explorer_width = self.explorer_width.clamp(180.0, 640.0);
        self.sql_split_ratio = self.sql_split_ratio.clamp(0.15, 0.85);
        self.recent_objects.truncate(MAX_RECENT_OBJECTS);
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
        self.recently_closed_tabs.truncate(MAX_RECENTLY_CLOSED_TABS);
    }

    pub fn push_recent_object(&mut self, obj: ObjectRef) {
        self.recent_objects.retain(|existing| existing != &obj);
        self.recent_objects.insert(0, obj);
        self.recent_objects.truncate(MAX_RECENT_OBJECTS);
    }

    pub fn push_recent_command(&mut self, command_id: impl Into<String>) {
        let id = command_id.into();
        self.recent_commands.retain(|existing| existing != &id);
        self.recent_commands.insert(0, id);
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
    }

    pub fn push_closed_tab(&mut self, tab: SqlSessionTab) {
        self.recently_closed_tabs.retain(|t| t.id != tab.id);
        self.recently_closed_tabs.insert(0, tab);
        self.recently_closed_tabs.truncate(MAX_RECENTLY_CLOSED_TABS);
    }
}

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
        let mut prefs: UserPreferences = serde_json::from_str(&raw).unwrap_or_default();
        prefs.normalize();
        Ok(prefs)
    }

    pub fn save(&self, prefs: &UserPreferences) -> ZqlResult<()> {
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
        let tmp = self.path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
        std::fs::write(&tmp, json).map_err(|e| {
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to write temp preferences {}: {e}", tmp.display()),
            )
        })?;
        std::fs::rename(&tmp, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            ZqlError::new(
                500,
                ErrorCode::InternalError,
                format!("Failed to atomically save preferences {}: {e}", self.path.display()),
            )
        })?;
        Ok(())
    }
}
