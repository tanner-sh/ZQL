use crate::home::AppHome;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zql_core::{ErrorCode, SqlFormatOptions, ZqlError, ZqlResult};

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
    /// UI language preference (`"system"` | `"zh-CN"` | `"zh-TW"` | `"en"`).
    #[serde(default = "default_language")]
    pub language: String,
    /// Optional custom SQL/code monospace font family (`None` = system default monospace).
    #[serde(default)]
    pub editor_font_family: Option<String>,
    /// SQL/code editor monospace font size in px (`12.0..=20.0`, default `14.0`).
    #[serde(default = "default_editor_font_size")]
    pub editor_font_size: f32,
    /// Reserved auto-update check preference.
    #[serde(default = "default_auto_check_updates")]
    pub auto_check_updates: bool,
    /// Default SQL query page size / max rows per page (`1..=10_000`, default `500`).
    #[serde(default = "default_sql_page_size")]
    pub sql_page_size: usize,
    /// Default result-grid clipboard copy format (`"tsv"` | `"pipe"` | `"markdown"` | `"insert"` | `"csv"` | `"json"`).
    #[serde(default = "default_result_copy_format")]
    pub result_copy_format: String,
    /// SQL beautifier formatting preferences.
    #[serde(default)]
    pub sql_format: SqlFormatOptions,
    /// User-overridden keyboard shortcuts keyed by stable descriptor id (e.g. `"sql.execute"` -> `"cmd-enter"`).
    #[serde(default)]
    pub custom_shortcuts: BTreeMap<String, String>,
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
fn default_language() -> String {
    "system".to_string()
}
fn default_editor_font_size() -> f32 {
    14.0
}
fn default_auto_check_updates() -> bool {
    true
}
pub fn default_sql_page_size() -> usize {
    500
}
pub fn default_result_copy_format() -> String {
    "tsv".to_string()
}
pub fn normalize_result_copy_format(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "pipe" => "pipe",
        "markdown" => "markdown",
        "insert" => "insert",
        "csv" => "csv",
        "json" => "json",
        _ => "tsv",
    }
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
            language: default_language(),
            editor_font_family: None,
            editor_font_size: default_editor_font_size(),
            auto_check_updates: default_auto_check_updates(),
            sql_page_size: default_sql_page_size(),
            result_copy_format: default_result_copy_format(),
            sql_format: SqlFormatOptions::default(),
            custom_shortcuts: BTreeMap::new(),
        }
    }
}

impl UserPreferences {
    /// Enforce size caps (recent objects max 16, recent commands max 5, recently closed tabs max 20).
    pub fn normalize(&mut self) {
        self.version = 3;
        self.theme = match self.theme.trim().to_ascii_lowercase().as_str() {
            "dark" => "dark".to_string(),
            "system" => "system".to_string(),
            _ => default_theme(),
        };
        self.explorer_width = if self.explorer_width.is_finite() {
            self.explorer_width.clamp(180.0, 640.0)
        } else {
            default_explorer_width()
        };
        self.sql_split_ratio = if self.sql_split_ratio.is_finite() {
            self.sql_split_ratio.clamp(0.15, 0.85)
        } else {
            default_sql_split_ratio()
        };
        self.editor_font_size = if self.editor_font_size.is_finite() {
            self.editor_font_size.clamp(12.0, 20.0)
        } else {
            default_editor_font_size()
        };
        self.language = zql_core::i18n::LanguagePreference::parse(&self.language)
            .as_str()
            .to_string();
        self.sql_page_size = if self.sql_page_size == 0 {
            default_sql_page_size()
        } else {
            self.sql_page_size.clamp(1, 10_000)
        };
        self.result_copy_format =
            normalize_result_copy_format(&self.result_copy_format).to_string();
        if let Some(ref f) = self.editor_font_family
            && f.trim().is_empty()
        {
            self.editor_font_family = None;
        }
        self.custom_shortcuts
            .retain(|k, v| !k.trim().is_empty() && !v.trim().is_empty());
        self.recent_objects.truncate(MAX_RECENT_OBJECTS);
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
        self.recently_closed_tabs.truncate(MAX_RECENTLY_CLOSED_TABS);
    }

    /// Parse the stored language string as a strongly-typed [`zql_core::i18n::LanguagePreference`].
    pub fn language_preference(&self) -> zql_core::i18n::LanguagePreference {
        zql_core::i18n::LanguagePreference::parse(&self.language)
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
