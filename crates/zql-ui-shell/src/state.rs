use crate::i18n::{
    ShellMsg, explorer::format_table_structure_tab_title, shell::format_sql_tab_title,
};
use crate::noop_client::{NoopPlatformBridge, NoopWorkbenchClient};
use crate::shortcuts::{
    effective_shortcut_raw, format_keystroke_for_display, normalize_binding_str,
    register_keybindings_for_platform, shortcut_descriptor,
};
use crate::theme::{FONT_MONO, ThemeMode, ThemeTokens, sync_gpui_theme_with_source};
use chrono::Utc;
use futures::channel::oneshot;
use gpui_kit::{AppContext as _, Context, Entity, EventEmitter, Subscription};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zql_client::{PlatformBridge, PlatformCapabilities, WorkbenchClient};
use zql_core::i18n::{LanguagePreference, Locale, current_locale, set_default_locale};
use zql_core::{
    AuthMode, AuthStatus, ConnectionProfile, DbType, MAX_RECENT_COMMANDS, MAX_RECENT_OBJECTS,
    MAX_RECENTLY_CLOSED_TABS, ManagementSection, ObjectRef, SchemaObjectKind, SqlFormatOptions,
    SqlSessionTab, StatusKind, UserPreferences, WhoAmI, WorkspaceStatus,
    default_sql_page_size, normalize_result_copy_format,
};

/// 偏好文件后台防抖写入时间窗：通过 GPUI `cx.spawn` + 定时器将连续状态更新合并为一次异步保存。
const PREFS_SAVE_DEBOUNCE: Duration = Duration::from_millis(250);

/// Web / Desktop 统一认证状态：决定根视图是否展示登录态及当前登录主体。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthState {
    pub auth_mode: AuthMode,
    pub whoami: Option<WhoAmI>,
    pub needs_login: bool,
}

impl AuthState {
    pub fn from_capabilities(caps: PlatformCapabilities) -> Self {
        Self {
            auth_mode: caps.auth_mode,
            whoami: None,
            needs_login: caps.auth_mode != AuthMode::Disabled,
        }
    }

    pub fn apply_status(&mut self, status: &AuthStatus) {
        self.auth_mode = status.auth_mode;
        self.needs_login = status.auth_mode != AuthMode::Disabled && !status.authenticated;
    }

    pub fn apply_whoami(&mut self, whoami: WhoAmI) {
        self.needs_login = self.auth_mode != AuthMode::Disabled && !whoami.authenticated;
        self.whoami = Some(whoami);
    }

    pub fn mark_logged_out(&mut self) {
        self.whoami = None;
        self.needs_login = self.auth_mode != AuthMode::Disabled;
    }
}

/// Prefix embedded into `SqlSessionTab::id` when persisting `DocumentTabId::CommandWindow` tabs
/// inside `preferences.json`, keeping full backwards compatibility with legacy `preferences.json`.
const PERSISTED_CMD_WINDOW_PREFIX: &str = "zql:cmd:";

static NEXT_CONFIRMATION_ID: AtomicU64 = AtomicU64::new(1);

fn encode_persisted_session_tab_id(id: &DocumentTabId) -> Option<String> {
    match id {
        DocumentTabId::Sql(raw) => Some(raw.clone()),
        DocumentTabId::CommandWindow(raw) => Some(format!("{PERSISTED_CMD_WINDOW_PREFIX}{raw}")),
        _ => None,
    }
}

fn decode_persisted_session_tab_id(raw: &str) -> DocumentTabId {
    if let Some(cmd_id) = raw.strip_prefix(PERSISTED_CMD_WINDOW_PREFIX) {
        DocumentTabId::CommandWindow(cmd_id.to_string())
    } else {
        DocumentTabId::Sql(raw.to_string())
    }
}

fn tab_id_matches_for_dirty(existing: &DocumentTabId, target: &DocumentTabId) -> bool {
    if existing == target {
        return true;
    }
    match (existing, target) {
        (
            DocumentTabId::ObjectDetail {
                connection_id: c1,
                schema: s1,
                name: n1,
                ..
            },
            DocumentTabId::ObjectDetail {
                connection_id: c2,
                schema: s2,
                name: n2,
                ..
            },
        ) => {
            c1 == c2
                && normalize_schema_key(s1.as_deref()) == normalize_schema_key(s2.as_deref())
                && n1 == n2
        }
        _ => false,
    }
}

fn pick_next_tab_after_close(
    remaining_tabs: &[DocumentTab],
    removed_pos: usize,
    removed_tab: &DocumentTab,
) -> Option<DocumentTabId> {
    if remaining_tabs.is_empty() {
        return None;
    }
    if removed_tab.id.is_connection_scoped() {
        let target_cid = removed_tab.connection_id;
        for dist in 0..=remaining_tabs.len() {
            if let Some(right) = remaining_tabs.get(removed_pos + dist)
                && right.id.is_connection_scoped()
                && right.connection_id == target_cid
            {
                return Some(right.id.clone());
            }
            if let Some(left_idx) = removed_pos.checked_sub(dist + 1)
                && let Some(left) = remaining_tabs.get(left_idx)
                && left.id.is_connection_scoped()
                && left.connection_id == target_cid
            {
                return Some(left.id.clone());
            }
        }
    }
    remaining_tabs
        .get(removed_pos)
        .or_else(|| remaining_tabs.last())
        .map(|t| t.id.clone())
}

/// System catalogs rendered dimmed / grouped last and skipped when inferring a default schema.
pub fn is_system_schema(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "pg_catalog"
            | "information_schema"
            | "pg_toast"
            | "mysql"
            | "performance_schema"
            | "sys"
            | "system"
            | "ctxsys"
            | "mdsys"
            | "xdb"
            | "outln"
            | "sysdba"
            | "sysaudit"
            | "syssso"
    ) || name.starts_with("pg_temp")
        || name.starts_with("pg_toast_temp")
}

fn extract_database_from_url(jdbc_url: &str) -> Option<String> {
    let raw = jdbc_url.trim().trim_start_matches("jdbc:");
    let (_, after_scheme) = raw.split_once("://")?;
    let after_auth = after_scheme
        .rsplit_once('@')
        .map(|(_, r)| r)
        .unwrap_or(after_scheme);
    let path_part = after_auth.split('?').next().unwrap_or(after_auth);
    let (_, db_part) = path_part.split_once('/')?;
    let db = db_part.trim().trim_matches('/');
    if db.is_empty() {
        None
    } else {
        Some(db.to_string())
    }
}

/// Resolve the default schema explicitly configured on a connection profile:
/// 1) Explicit `default_schema` field when non-empty.
/// 2) For catalog-as-namespace dialects (MySQL / MariaDB / OceanBase-MySQL / ClickHouse),
///    the database name embedded in `jdbc_url`.
pub fn resolve_configured_default_schema(conn: &ConnectionProfile) -> Option<String> {
    if let Some(explicit) = conn
        .default_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(explicit.to_string());
    }
    if matches!(
        conn.db_type,
        DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql | DbType::ClickHouse
    ) {
        return extract_database_from_url(&conn.jdbc_url);
    }
    None
}

/// Resolve the effective default schema for a connection given its discovered `schemas`:
/// 1) Configured default schema (matched case-insensitively against `schemas` if available).
/// 2) Dialect convention (e.g. `public` / `main` / `dbo` / Oracle username) when present in `schemas`.
/// 3) First non-system schema in `schemas`.
/// 4) Fallback to `schemas.first()`.
pub fn resolve_effective_default_schema(
    conn: &ConnectionProfile,
    schemas: &[String],
) -> Option<String> {
    let find_ci = |target: &str| -> Option<String> {
        schemas
            .iter()
            .find(|s| s.eq_ignore_ascii_case(target))
            .cloned()
    };

    if let Some(configured) = resolve_configured_default_schema(conn) {
        return find_ci(&configured).or(Some(configured));
    }

    if schemas.is_empty() {
        return None;
    }

    let convention = match conn.db_type {
        DbType::PostgreSql => Some("public"),
        DbType::Sqlite => Some("main"),
        DbType::SqlServer => Some("dbo"),
        DbType::H2 => Some("PUBLIC"),
        DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle => {
            let u = conn.username.trim();
            (!u.is_empty()).then_some(u)
        }
        _ => None,
    };
    if let Some(conv) = convention
        && let Some(matched) = find_ci(conv)
    {
        return Some(matched);
    }

    schemas
        .iter()
        .find(|s| !is_system_schema(s))
        .cloned()
        .or_else(|| schemas.first().cloned())
}

/// System Settings top-level categories (`DocumentTabId::Management`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Appearance,
    SqlFormat,
    Mcp,
    ConfigArchive,
    Shortcuts,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::SqlFormat,
        Self::Mcp,
        Self::ConfigArchive,
        Self::Shortcuts,
        Self::About,
    ];

    pub const fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::General => ShellMsg::SettingsGeneral.get(locale),
            Self::Appearance => ShellMsg::SettingsAppearance.get(locale),
            Self::SqlFormat => ShellMsg::SettingsSqlFormat.get(locale),
            Self::Mcp => ShellMsg::SettingsMcp.get(locale),
            Self::ConfigArchive => ShellMsg::SettingsConfigArchive.get(locale),
            Self::Shortcuts => ShellMsg::SettingsShortcuts.get(locale),
            Self::About => ShellMsg::SettingsAbout.get(locale),
        }
    }

    pub fn label(self) -> &'static str {
        self.label_for(current_locale())
    }

    pub const fn subtitle_for(self, locale: Locale) -> &'static str {
        match self {
            Self::General => ShellMsg::SettingsGeneralSubtitle.get(locale),
            Self::Appearance => ShellMsg::SettingsAppearanceSubtitle.get(locale),
            Self::SqlFormat => ShellMsg::SettingsSqlFormatSubtitle.get(locale),
            Self::Mcp => ShellMsg::SettingsMcpSubtitle.get(locale),
            Self::ConfigArchive => ShellMsg::SettingsConfigArchiveSubtitle.get(locale),
            Self::Shortcuts => ShellMsg::SettingsShortcutsSubtitle.get(locale),
            Self::About => ShellMsg::SettingsAboutSubtitle.get(locale),
        }
    }

    pub fn subtitle(self) -> &'static str {
        self.subtitle_for(current_locale())
    }
}

/// Independent first-class workbench tool tabs (decoupled from System Settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceToolKind {
    Connections,
    Backups,
    Diagnostics,
    Compare,
    ExportTransfer,
    DataSearch,
    Audit,
}

impl WorkspaceToolKind {
    pub const fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::Connections => ShellMsg::ToolConnections.get(locale),
            Self::Backups => ShellMsg::ToolBackups.get(locale),
            Self::Diagnostics => ShellMsg::ToolDiagnostics.get(locale),
            Self::Compare => ShellMsg::ToolCompare.get(locale),
            Self::ExportTransfer => ShellMsg::ToolExportTransfer.get(locale),
            Self::DataSearch => ShellMsg::ToolDataSearch.get(locale),
            Self::Audit => ShellMsg::ToolAudit.get(locale),
        }
    }

    pub fn label(self) -> &'static str {
        self.label_for(current_locale())
    }

    pub fn default_section(self) -> ManagementSection {
        match self {
            Self::Connections => ManagementSection::Connections,
            Self::Backups => ManagementSection::Backups,
            Self::Diagnostics => ManagementSection::Sessions,
            Self::Compare => ManagementSection::SchemaDiff,
            Self::ExportTransfer => ManagementSection::SchemaExport,
            Self::DataSearch => ManagementSection::DataSearch,
            Self::Audit => ManagementSection::Audit,
        }
    }

    pub fn sections(self) -> &'static [ManagementSection] {
        match self {
            Self::Connections => &[ManagementSection::Connections],
            Self::Backups => &[ManagementSection::Backups],
            Self::Diagnostics => &[
                ManagementSection::Sessions,
                ManagementSection::ServerInfo,
                ManagementSection::Pool,
            ],
            Self::Compare => &[
                ManagementSection::SchemaDiff,
                ManagementSection::SchemaSnapshots,
                ManagementSection::DataDiff,
            ],
            Self::ExportTransfer => &[
                ManagementSection::SchemaExport,
                ManagementSection::ScheduledExports,
                ManagementSection::DataTransfer,
                ManagementSection::DatabaseMigration,
            ],
            Self::DataSearch => &[ManagementSection::DataSearch],
            Self::Audit => &[ManagementSection::Audit],
        }
    }

    pub fn from_section(section: ManagementSection) -> Option<Self> {
        match section {
            ManagementSection::Connections => Some(Self::Connections),
            ManagementSection::Backups => Some(Self::Backups),
            ManagementSection::Sessions
            | ManagementSection::ServerInfo
            | ManagementSection::Pool => Some(Self::Diagnostics),
            ManagementSection::SchemaDiff
            | ManagementSection::SchemaSnapshots
            | ManagementSection::DataDiff => Some(Self::Compare),
            ManagementSection::SchemaExport
            | ManagementSection::ScheduledExports
            | ManagementSection::DataTransfer
            | ManagementSection::DatabaseMigration => Some(Self::ExportTransfer),
            ManagementSection::DataSearch => Some(Self::DataSearch),
            ManagementSection::Audit => Some(Self::Audit),
            ManagementSection::Mcp | ManagementSection::Users | ManagementSection::Access => None,
        }
    }
}

/// Unique identifier for a flat multi-connection workbench document tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentTabId {
    Sql(String),
    CommandWindow(String),
    TableData {
        connection_id: i64,
        schema: Option<String>,
        table: String,
    },
    ObjectDetail {
        connection_id: i64,
        schema: Option<String>,
        name: String,
        object_type: String,
    },
    SchemaObject {
        connection_id: i64,
        schema: Option<String>,
        kind: SchemaObjectKind,
        name: String,
    },
    /// First-class standalone workbench tool / connections tab (parallel with SQL tabs).
    Tool(WorkspaceToolKind),
    /// Native in-workbench System Settings tab (general, appearance, MCP, shortcuts, about).
    Management,
}

impl DocumentTabId {
    pub fn is_connection_scoped(&self) -> bool {
        !matches!(self, Self::Management | Self::Tool(_))
    }
}

/// Tab title for a `ManagementSection` in the requested [`Locale`]
/// (Settings tab itself renders `ShellMsg::SettingsTitle` in the tab strip).
pub fn management_tab_title_for(section: ManagementSection, locale: Locale) -> String {
    let label = match section {
        ManagementSection::Connections => ShellMsg::MgmtConnections.get(locale),
        ManagementSection::Backups => ShellMsg::MgmtBackups.get(locale),
        ManagementSection::Sessions => ShellMsg::MgmtSessions.get(locale),
        ManagementSection::ServerInfo => ShellMsg::MgmtServerInfo.get(locale),
        ManagementSection::Pool => ShellMsg::MgmtPool.get(locale),
        ManagementSection::SchemaDiff => ShellMsg::MgmtSchemaDiff.get(locale),
        ManagementSection::SchemaSnapshots => ShellMsg::MgmtSchemaSnapshots.get(locale),
        ManagementSection::DataDiff => ShellMsg::MgmtDataDiff.get(locale),
        ManagementSection::SchemaExport => ShellMsg::MgmtSchemaExport.get(locale),
        ManagementSection::ScheduledExports => ShellMsg::MgmtScheduledExports.get(locale),
        ManagementSection::DataTransfer => ShellMsg::MgmtDataTransfer.get(locale),
        ManagementSection::DatabaseMigration => ShellMsg::MgmtDatabaseMigration.get(locale),
        ManagementSection::DataSearch => ShellMsg::MgmtDataSearch.get(locale),
        ManagementSection::Mcp => ShellMsg::MgmtMcp.get(locale),
        ManagementSection::Audit => ShellMsg::MgmtAudit.get(locale),
        ManagementSection::Users => ShellMsg::MgmtUsers.get(locale),
        ManagementSection::Access => ShellMsg::MgmtAccess.get(locale),
    };
    label.to_string()
}

#[derive(Clone, Debug)]
pub struct DocumentTab {
    pub id: DocumentTabId,
    pub title: String,
    pub connection_id: i64,
    pub execution_schema: Option<String>,
    pub dirty: bool,
    pub initial_sql: Option<Arc<str>>,
}

/// Contextual toolbar item rendered inside the wide-screen `HeaderDock` (viewport >= 1200px).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderDockAction {
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    pub primary: bool,
    pub danger: bool,
    pub disabled: bool,
}

/// Pure-data dropdown menu item attached to a [`HeaderDockAction`] via
/// [`AppState::header_dock_menus`]. Clicking an item emits
/// `WorkbenchEvent::HeaderDockActionClicked(item.id)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderDockMenuItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
    pub danger: bool,
    pub disabled: bool,
}

impl HeaderDockMenuItem {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked: false,
            danger: false,
            disabled: false,
        }
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// Semantic tone for `HeaderDockState::badge_text`, replacing localized substring matching.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum DockBadgeTone {
    #[default]
    Default,
    Running,
    Warning,
    Danger,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderDockState {
    pub actions: Vec<HeaderDockAction>,
    pub badge_text: Option<String>,
}

/// Dedicated lightweight entity isolating high-frequency wide-screen `HeaderDock` updates
/// (such as SQL running elapsed timers) so only `HeaderDockView` repaints without broadcasting
/// `AppState::notify()` to the entire workbench.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeaderDockModel {
    pub dock: HeaderDockState,
    pub badge_tone: DockBadgeTone,
    pub menus: HashMap<String, Vec<HeaderDockMenuItem>>,
}

/// Summary of a running background operation (backup, restore, SQL file, migration, export).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTaskSummary {
    pub task_id: String,
    pub kind: String,
    pub title: String,
    pub connection_name: Option<String>,
    pub progress_pct: Option<u8>,
    pub status_text: String,
    pub cancellable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActiveOperations {
    pub tasks: Vec<BackgroundTaskSummary>,
}

impl ActiveOperations {
    pub fn count(&self) -> usize {
        self.tasks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
}

/// Normalize an optional schema / database name into a canonical lowercase lookup key
/// (`""` when unset or whitespace-only) for shared `(connection_id, schema)` catalog indexing.
pub fn normalize_schema_key(schema: Option<&str>) -> String {
    schema
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Per-connection namespace (schema / database) list state, decoupled from object-level
/// [`SchemaCatalog`] so listing schemas never writes a fake empty `SchemaCatalog` into `catalogs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceListState {
    pub schemas: Vec<String>,
    pub loading: bool,
    pub error: Option<String>,
}

/// Cached database object entry for `ResourceExplorer` and `ObjectSearchModal`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogObjectItem {
    pub connection_id: i64,
    pub schema: Option<String>,
    pub name: String,
    pub object_type: String,
    pub kind: Option<SchemaObjectKind>,
    pub comment: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SchemaCatalog {
    /// 由 apply_set_catalog / apply_set_schema_catalog 在发布时递增，供编辑器识别同一连接下的等量对象替换。
    pub revision: u64,
    pub active_schema: Option<String>,
    pub schemas: Vec<String>,
    pub tables: Vec<CatalogObjectItem>,
    pub views: Vec<CatalogObjectItem>,
    pub materialized_views: Vec<CatalogObjectItem>,
    pub sequences: Vec<CatalogObjectItem>,
    pub triggers: Vec<CatalogObjectItem>,
    pub procedures: Vec<CatalogObjectItem>,
    pub functions: Vec<CatalogObjectItem>,
    /// 仅当对象清单真正从引擎加载完成后置为 `true`；仅拉取命名空间列表时保持 `false`。
    pub objects_loaded: bool,
    /// 按需表/视图注释是否已通过 `list_object_remarks` 回填，避免同一 Schema 重复查慢注释。
    pub remarks_loaded: bool,
    /// 后端引擎是否报告目录存在截断（常规全量加载下为 `false`）。
    pub truncated: bool,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
    pub page: usize,
    pub page_size: usize,
    pub total_count: usize,
    pub has_more: bool,
    pub loaded_keyword: String,
}

impl SchemaCatalog {
    /// Returns true if this catalog's objects were loaded for `schema` (or if `schema` is unset).
    pub fn matches_schema(&self, schema: Option<&str>) -> bool {
        let want = schema.map(str::trim).filter(|s| !s.is_empty());
        let have = self
            .active_schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (want, have) {
            (Some(w), Some(h)) => w.eq_ignore_ascii_case(h),
            (None, _) => true,
            (Some(_), None) => false,
        }
    }

    pub fn loaded_count(&self) -> usize {
        self.tables.len()
            + self.views.len()
            + self.materialized_views.len()
            + self.sequences.len()
            + self.triggers.len()
            + self.procedures.len()
            + self.functions.len()
    }

    fn push_item_unchecked(&mut self, item: CatalogObjectItem) {
        let target = match item.kind {
            None => &mut self.tables,
            Some(SchemaObjectKind::View) => &mut self.views,
            Some(SchemaObjectKind::MaterializedView) => &mut self.materialized_views,
            Some(SchemaObjectKind::Sequence) => &mut self.sequences,
            Some(SchemaObjectKind::Trigger) => &mut self.triggers,
            Some(SchemaObjectKind::Procedure) => &mut self.procedures,
            Some(SchemaObjectKind::Function) => &mut self.functions,
        };
        target.push(item);
    }

    /// Batch O(N) deduplicated append backed by a local [`HashSet`] instead of repeated O(N²) scans.
    pub fn push_items_dedup(&mut self, items: impl IntoIterator<Item = CatalogObjectItem>) {
        let iter = items.into_iter();
        let (lower_hint, _) = iter.size_hint();
        let mut seen: HashSet<(Option<SchemaObjectKind>, Option<String>, String)> =
            HashSet::with_capacity(self.loaded_count() + lower_hint);
        for existing in self.all_items() {
            seen.insert((
                existing.kind,
                existing.schema.as_deref().map(str::to_ascii_lowercase),
                existing.name.to_ascii_lowercase(),
            ));
        }
        for item in iter {
            let key = (
                item.kind,
                item.schema.as_deref().map(str::to_ascii_lowercase),
                item.name.to_ascii_lowercase(),
            );
            if seen.insert(key) {
                self.push_item_unchecked(item);
            }
        }
    }

    pub fn merge_page(
        &mut self,
        items: Vec<CatalogObjectItem>,
        page: usize,
        page_size: usize,
        total_count: usize,
        has_more: bool,
        loaded_keyword: String,
    ) {
        if page == 0 {
            self.tables.clear();
            self.views.clear();
            self.materialized_views.clear();
            self.sequences.clear();
            self.triggers.clear();
            self.procedures.clear();
            self.functions.clear();
        }
        self.push_items_dedup(items);
        self.page = page;
        self.page_size = page_size;
        self.total_count = total_count;
        self.has_more = has_more;
        self.loaded_keyword = loaded_keyword;
        self.objects_loaded = true;
        self.loading = false;
        self.loading_more = false;
        self.error = None;
    }

    pub fn all_items(&self) -> Vec<&CatalogObjectItem> {
        let mut out = Vec::new();
        out.extend(self.tables.iter());
        out.extend(self.views.iter());
        out.extend(self.materialized_views.iter());
        out.extend(self.sequences.iter());
        out.extend(self.triggers.iter());
        out.extend(self.procedures.iter());
        out.extend(self.functions.iter());
        out
    }

    /// 将按需拉取的表/视图注释回填到当前目录并标记 `remarks_loaded = true`；
    /// 仅当至少一个对象的注释文本发生变化时返回 `true`。
    pub fn apply_object_remarks(&mut self, remarks: &HashMap<String, String>) -> bool {
        self.remarks_loaded = true;
        if remarks.is_empty() {
            return false;
        }
        let lower_map: HashMap<String, &str> = remarks
            .iter()
            .filter_map(|(k, v)| {
                let trimmed = v.trim();
                (!trimmed.is_empty()).then(|| (k.to_ascii_lowercase(), trimmed))
            })
            .collect();
        if lower_map.is_empty() {
            return false;
        }
        let mut changed = false;
        for bucket in [
            &mut self.tables,
            &mut self.views,
            &mut self.materialized_views,
        ] {
            for item in bucket.iter_mut() {
                let found = remarks
                    .get(&item.name)
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty())
                    .or_else(|| lower_map.get(&item.name.to_ascii_lowercase()).copied());
                if let Some(remark) = found
                    && item.comment.as_deref() != Some(remark)
                {
                    item.comment = Some(remark.to_string());
                    changed = true;
                }
            }
        }
        changed
    }
}

/// Live SQL editor caret & selection telemetry rendered in the bottom status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditorCursorStatus {
    pub line: usize,
    pub column: usize,
    pub selected_chars: usize,
    pub statement_count: usize,
}

/// Dedicated lightweight entity isolating high-frequency caret/keystroke updates
/// so `WorkspaceStatusBarView` refreshes without notifying every `AppState` observer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorCursorModel(pub Option<EditorCursorStatus>);

/// Active manual transaction summary surfaced in the bottom status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveTxStatus {
    pub connection_id: i64,
    pub statement_count: usize,
    pub schema_name: Option<String>,
}

/// Cache key for lightweight expandable table columns inside `ResourceExplorerView`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TableColumnCacheKey {
    pub connection_id: i64,
    pub schema: Option<String>,
    pub table: String,
}

impl TableColumnCacheKey {
    pub fn new(connection_id: i64, schema: Option<String>, table: impl Into<String>) -> Self {
        Self {
            connection_id,
            schema: schema.map(|s| s.to_ascii_lowercase()),
            table: table.into().to_ascii_lowercase(),
        }
    }
}

/// Compact column metadata row rendered under an expanded table node in the Explorer tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerColumnItem {
    pub name: String,
    pub type_name: String,
    pub primary_key: bool,
    pub nullable: bool,
    pub foreign_key: bool,
}

/// On-demand column fetch state for a table node in the Explorer tree.
#[derive(Clone, Debug, Default)]
pub struct TableColumnsEntry {
    pub loading: bool,
    pub error: Option<String>,
    pub columns: Vec<ExplorerColumnItem>,
}

/// Aggregated error entry displayed in the Notification Center (`Errors` tab).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorLogEntry {
    pub id: String,
    pub timestamp: String,
    pub source: String,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NotificationTab {
    #[default]
    All,
    Tasks,
    Errors,
    System,
}

/// Unified entry hosted in the bottom-right Notification Center (errors, export/DDL receipts,
/// system notices).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotificationEntry {
    pub id: String,
    pub timestamp: String,
    pub kind: NotificationKind,
    pub source: String,
    pub code: Option<String>,
    pub message: String,
    /// Optional local file path (e.g. export output) enabling "Reveal in OS / Copy path".
    pub action_path: Option<String>,
}

/// Payload for the top-level dynamic cell full-content / JSON viewer modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellViewerRequest {
    pub row_num: usize,
    pub col_label: String,
    pub raw_text: String,
    pub is_null: bool,
}

/// Prompt payload for `TypedConfirmationModal`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmationPrompt {
    /// Production environment exact-name confirmation.
    Production {
        connection_name: String,
        action_label: String,
        detail: Option<String>,
    },
    /// Unscoped `UPDATE`/`DELETE` (missing WHERE clause) confirmation.
    UnscopedMutation {
        connection_name: String,
        statements: Vec<String>,
    },
    /// Generic destructive confirmation requiring typed confirmation text.
    DangerAction {
        title: String,
        description: String,
        confirm_text: String,
    },
    /// Lightweight confirmation dialog requiring only a button click / Enter (no typed text).
    NoticeConfirm {
        title: String,
        description: String,
        confirm_label: String,
        danger: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmationResult {
    pub typed_text: String,
}

/// Active confirmation request with reply channel wrapped in `Arc<Mutex<Option<...>>>` so UI state stays `Clone`-friendly.
#[derive(Clone)]
pub struct PendingConfirmation {
    /// Monotonically increasing unique instance id so back-to-back identical confirmation prompts
    /// never reuse the previous input buffer or validation state.
    pub id: u64,
    pub prompt: ConfirmationPrompt,
    reply: Arc<Mutex<Option<oneshot::Sender<Option<ConfirmationResult>>>>>,
}

impl std::fmt::Debug for PendingConfirmation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingConfirmation")
            .field("id", &self.id)
            .field("prompt", &self.prompt)
            .finish()
    }
}

impl PendingConfirmation {
    pub fn new(
        prompt: ConfirmationPrompt,
        reply: oneshot::Sender<Option<ConfirmationResult>>,
    ) -> Self {
        Self {
            id: NEXT_CONFIRMATION_ID.fetch_add(1, Ordering::Relaxed),
            prompt,
            reply: Arc::new(Mutex::new(Some(reply))),
        }
    }

    pub fn resolve(&self, result: Option<ConfirmationResult>) {
        if let Ok(mut guard) = self.reply.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(result);
        }
    }
}

/// Events emitted by `AppState` and shell views for `zql-app` and sibling UI crates.
#[derive(Debug)]
pub enum WorkbenchEvent {
    AuthStateChanged,
    RequestLogout,
    SelectConnection(i64),
    SelectExplorerSchema {
        connection_id: i64,
        schema: Option<String>,
    },
    SelectTabSchema {
        tab_id: DocumentTabId,
        schema: Option<String>,
    },
    SelectTabConnection {
        tab_id: DocumentTabId,
        connection_id: i64,
        schema: Option<String>,
    },
    OpenTab(DocumentTab),
    RequestCloseTab(DocumentTabId),
    CloseTab(DocumentTabId),
    ActivateTab(DocumentTabId),
    /// Emitted when an open tab's identity is renamed or canonicalized (e.g. table rename or
    /// Oracle canonical uppercase rekey) so hosts can rekey cached tab views without recreating them.
    TabIdChanged {
        old_id: DocumentTabId,
        new_id: DocumentTabId,
    },
    LoadMoreExplorerObjects {
        connection_id: i64,
        schema: Option<String>,
        keyword: String,
        page: usize,
    },
    OpenSqlWithScript {
        connection_id: i64,
        schema: Option<String>,
        title: String,
        sql: String,
    },
    OpenManagement(ManagementSection),
    ToggleExplorer,
    ExplorerShowCommentsChanged(bool),
    MetadataInvalidated {
        connection_id: i64,
        schema: Option<String>,
    },
    ConnectionsChanged,
    HeaderDockActionClicked(String),
    ExecuteCommand(String),
    OpenCreateTable {
        connection_id: i64,
        schema: Option<String>,
    },
    OpenDataSearch {
        connection_id: i64,
        schema: Option<String>,
        table: Option<String>,
    },
    GenerateDdl {
        connection_id: i64,
        schema: Option<String>,
        object_name: String,
        object_type: String,
    },
    OpenRenameTable {
        connection_id: i64,
        schema: Option<String>,
        table: String,
    },
    OpenDropTable {
        connection_id: i64,
        schema: Option<String>,
        table: String,
    },
    OpenDataDir,
    OpenLogsDir,
    InstallZqlCli,
    CheckUpdates,
    DownloadUpdate,
    CancelUpdateDownload,
    InstallUpdate,
    OpenUpdateReleasePage,
    CancelBackgroundTask(String),
    /// Request focusing/opening the workspace view hosting a specific background task
    /// (especially `SQL_FILE` execution drawer or `COMMAND_WINDOW` console tab).
    FocusBackgroundTask {
        task_id: String,
        kind: String,
    },
    LoadExplorerTableColumns {
        connection_id: i64,
        schema: Option<String>,
        table: String,
    },
    InsertTextIntoActiveSql(String),
    DuplicateSqlTab(DocumentTabId),
    RequestCloseOtherTabs(DocumentTabId),
    RequestCloseRightTabs(DocumentTabId),
    KeybindingsChanged,
    LanguageChanged(Locale),
    RestoreFocus,
}

/// Matched downloadable release asset for the current OS / CPU architecture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size_bytes: Option<u64>,
    /// `true` when running inside a writable macOS `.app` bundle and the asset is a `.zip` bundle
    /// eligible for verified atomic in-place replacement.
    pub can_auto_replace: bool,
}

/// Metadata parsed from a GitHub Release (or compatible HTTPS release feed).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub html_url: String,
    pub published_at: Option<String>,
    pub release_notes: String,
    pub asset: Option<UpdateAssetInfo>,
    pub checksums_url: Option<String>,
}

/// Live lifecycle state of ZQL's built-in software updater.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum AppUpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        checked_version: String,
    },
    Available(UpdateReleaseInfo),
    Downloading {
        release: UpdateReleaseInfo,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying {
        release: UpdateReleaseInfo,
    },
    ReadyToInstall {
        release: UpdateReleaseInfo,
        installer_path: PathBuf,
        verified_sha256: Option<String>,
        can_auto_replace: bool,
    },
    Installing {
        release: UpdateReleaseInfo,
    },
    Error {
        message: String,
        release: Option<UpdateReleaseInfo>,
    },
}

impl AppUpdateState {
    pub fn release(&self) -> Option<&UpdateReleaseInfo> {
        match self {
            Self::Available(r)
            | Self::Downloading { release: r, .. }
            | Self::Verifying { release: r }
            | Self::ReadyToInstall { release: r, .. }
            | Self::Installing { release: r } => Some(r),
            Self::Error { release, .. } => release.as_ref(),
            Self::Idle | Self::Checking | Self::UpToDate { .. } => None,
        }
    }
}

/// Resolve the effective startup [`Locale`] in priority order:
/// 1. `ZQL_LANG` environment variable (when valid BCP-47 tag);
/// 2. persisted [`LanguagePreference`] (when explicit, i.e., not `System`);
/// 3. OS-detected `system_locale` (already resolved via `Locale::resolve_system_tags` with `Locale::En` fallback).
pub fn resolve_startup_locale(
    env_lang: Option<&str>,
    pref: LanguagePreference,
    system_locale: Locale,
) -> Locale {
    if let Some(raw) = env_lang
        && let Some(env_locale) = Locale::from_bcp47_tag(raw)
    {
        return env_locale;
    }
    match pref {
        LanguagePreference::System => system_locale,
        LanguagePreference::ZhCn => Locale::ZhCn,
        LanguagePreference::ZhTw => Locale::ZhTw,
        LanguagePreference::En => Locale::En,
    }
}

fn sync_runtime_locale(locale: Locale) {
    set_default_locale(locale);
    // Sync gpui-component built-in widget locale (`zh-CN` / `zh-TW` / `en`).
    // Note: in `gpui-component 1.0.0`, `zh-TW` only falls back to English upstream on
    // two keys (`Input.Whole Word` and `Table.SortPriority`); all other built-in strings are localized.
    gpui_kit::component::set_locale(locale.code());
}

pub fn default_sql_delimiter_label(db_type: Option<DbType>) -> &'static str {
    match db_type {
        Some(DbType::SqlServer) => "GO",
        Some(DbType::Oracle | DbType::OceanBaseOracle) => "; /",
        _ => ";",
    }
}

/// Central shared GPUI state entity across `zql-ui-shell`, `zql-ui-sql`, `zql-ui-table`, `zql-ui-mgmt`, and `zql-app`.
pub struct AppState {
    /// Effective palette (already resolved when `theme_follow_system` is on).
    pub theme_mode: ThemeMode,
    /// Follow the OS light / dark appearance instead of a manual choice.
    pub theme_follow_system: bool,
    /// Set by "new connection" entry points; the connections panel consumes it to open a blank form.
    pub pending_new_connection: bool,
    pub connections: Vec<ConnectionProfile>,
    pub active_connection_id: Option<i64>,
    pub favorite_connection_ids: HashSet<i64>,

    pub explorer_collapsed: bool,
    pub explorer_width: f32,
    explorer_width_dirty: std::cell::Cell<bool>,
    pub explorer_schema: Option<String>,
    /// 侧栏对象树是否显示表/视图注释（默认 `false`，首屏仅展示对象名、开启后按需异步回填注释）。
    pub explorer_show_comments: bool,
    pub catalogs: HashMap<i64, Arc<SchemaCatalog>>,
    /// Shared per-`(connection_id, normalized_schema)` read-only object catalog cache reused by
    /// Resource Explorer, SQL completion, and `ObjectSearchModal` (`⌘P`).
    pub schema_catalogs: HashMap<(i64, String), Arc<SchemaCatalog>>,
    /// Per-connection namespace (schema / database) list decoupled from object-level `SchemaCatalog`.
    pub namespaces: HashMap<i64, NamespaceListState>,
    pub namespaces_revision: u64,
    catalog_revision_counter: u64,

    pub favorite_objects: Vec<ObjectRef>,
    pub recent_objects: Vec<ObjectRef>,
    pub recent_commands: Vec<String>,

    pub tabs: Vec<DocumentTab>,
    pub active_tab_id: Option<DocumentTabId>,
    pub pinned_tab_ids: HashSet<DocumentTabId>,
    pub closed_tabs: Vec<DocumentTab>,
    saved_sql_baselines: HashMap<DocumentTabId, String>,
    next_sql_tab_seq: usize,

    pub header_dock: HeaderDockState,
    pub header_dock_badge_tone: DockBadgeTone,
    /// Optional dropdown menu definitions for [`HeaderDockAction`] entries keyed by `action.id`.
    pub header_dock_menus: HashMap<String, Vec<HeaderDockMenuItem>>,
    pub header_dock_revision: u64,
    header_dock_entity: Option<gpui_kit::Entity<HeaderDockModel>>,
    /// Currently active SQL statement delimiter key (`"auto"` | `"semicolon"` | `"go"` | `"slash"`)
    /// surfaced as `.checked(...)` inside `HeaderDockView`'s split run menu.
    pub active_sql_delimiter: String,
    pub active_operations: ActiveOperations,
    pub status: WorkspaceStatus,
    tab_statuses: HashMap<DocumentTabId, WorkspaceStatus>,
    pub trailing_status: Option<String>,
    pub editor_cursor: Option<EditorCursorStatus>,
    editor_cursor_entity: Option<gpui_kit::Entity<EditorCursorModel>>,
    pub active_tx_badge: Option<ActiveTxStatus>,
    pub explorer_table_columns: HashMap<TableColumnCacheKey, TableColumnsEntry>,
    pub explorer_columns_revision: u64,
    pub favorites_revision: u64,
    pub connections_revision: u64,
    pub custom_shortcuts_revision: u64,
    pub error_logs: Vec<ErrorLogEntry>,
    pub notifications: Vec<NotificationEntry>,
    pub notification_tab: NotificationTab,
    pub unread_notifications: usize,
    pub last_export_dir: Option<PathBuf>,

    pub management_open: bool,
    pub settings_section: SettingsSection,
    pub language: String,
    locale: Locale,
    system_locale: Locale,
    pub editor_font_family: Option<String>,
    pub editor_font_size: f32,
    pub auto_check_updates: bool,
    pub app_update: AppUpdateState,
    pub sql_page_size: usize,
    pub result_copy_format: String,
    pub sql_format: SqlFormatOptions,
    pub custom_shortcuts: BTreeMap<String, String>,
    /// Per-tool active sub-section when a `DocumentTabId::Tool` hosts multiple merged sub-tabs.
    pub tool_sections: HashMap<WorkspaceToolKind, ManagementSection>,
    /// Sidebar state to restore when leaving full-width settings/tool tabs (`Some` while active).
    /// Entering temporarily collapses the sidebar without persisting it.
    management_sidebar_restore: Option<bool>,
    pub command_palette_open: bool,
    pub object_search_open: bool,
    pub bg_tasks_open: bool,
    pub cell_viewer: Option<CellViewerRequest>,
    cell_viewer_seq: u64,
    pub pending_confirmation: Option<PendingConfirmation>,
    /// Keyed registry of currently open view-local blocking modals/drawers (e.g. `SqlParameterModal`,
    /// `SqlExportModal`, `TableLifecyclePanel`, `RoutineInvokeModal`) used by [`Self::has_blocking_overlay`].
    active_local_overlays: HashSet<String>,
    /// Active close/quit guards for tabs with in-flight executions (e.g. `CommandWindow` scripts
    /// or `SchemaObject` routine invocations), keyed by `(tab_id, guard_key)`.
    running_tab_guards: HashMap<DocumentTabId, HashSet<String>>,
    /// Global non-tab-scoped active running close/quit guards.
    running_global_guards: HashSet<String>,
    /// Optional pre-selected `(connection_id, schema)` forwarded into `DataSearchPanelView`.
    pub pending_data_search_target: Option<(i64, Option<String>)>,

    /// Unified cross-platform backend client (`LocalWorkbenchClient` on Desktop, `HttpWorkbenchClient` on Web).
    client: Arc<dyn WorkbenchClient>,
    /// Unified cross-platform OS / browser capability bridge.
    platform: Arc<dyn PlatformBridge>,
    /// Current authentication mode and active user identity (used to gate Web login flow).
    pub auth_state: AuthState,

    prefs_persist_enabled: bool,
    prefs_load_ok: bool,
    prefs_cache: RefCell<UserPreferences>,
    prefs_dirty: Cell<bool>,
    prefs_scheduled_gen: Cell<u64>,
    prefs_flushed_gen: Cell<u64>,
    prefs_task_gen: Cell<u64>,
    prefs_write_count: Cell<u64>,
    prefs_save_task: Option<gpui_kit::Task<()>>,
    prefs_autosave_sub: Option<Subscription>,
    session_save_pending: Cell<bool>,
    session_save_task: Option<gpui_kit::Task<()>>,
}

impl EventEmitter<WorkbenchEvent> for AppState {}

impl AppState {
    /// Construct [`AppState`] wired to a real [`WorkbenchClient`] and [`PlatformBridge`].
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        platform: Arc<dyn PlatformBridge>,
        preloaded: Option<UserPreferences>,
    ) -> Self {
        Self::new_with_prefs_status(client, platform, preloaded, true, true)
    }

    /// Construct [`AppState`] with explicit persistence & preload status (used when startup disk
    /// load failed so corrupted preference files are never overwritten by defaults).
    pub fn new_with_prefs_status(
        client: Arc<dyn WorkbenchClient>,
        platform: Arc<dyn PlatformBridge>,
        preloaded: Option<UserPreferences>,
        prefs_persist_enabled: bool,
        prefs_load_ok: bool,
    ) -> Self {
        let mut prefs = preloaded.unwrap_or_default();
        prefs.normalize();
        let cached_prefs = prefs.clone();
        let caps = platform.capabilities();
        let auth_state = AuthState::from_capabilities(caps);

        let theme_mode = ThemeMode::from_pref(&prefs.theme);
        let theme_follow_system = prefs.theme.trim().eq_ignore_ascii_case("system");
        let favorite_connection_ids = prefs.favorite_connection_ids.iter().copied().collect();
        let system_locale = Locale::resolve_system_tags(platform.system_locales());
        let lang_pref = prefs.language_preference();
        #[cfg(not(target_family = "wasm"))]
        let env_lang = std::env::var("ZQL_LANG").ok();
        #[cfg(target_family = "wasm")]
        let env_lang: Option<String> = None;
        let locale = resolve_startup_locale(env_lang.as_deref(), lang_pref, system_locale);
        sync_runtime_locale(locale);

        let mut tabs = Vec::new();
        let mut pinned_tab_ids = HashSet::new();
        let mut saved_sql_baselines = HashMap::new();
        for st in &prefs.sql_session_tabs {
            if let Some(cid) = st.connection_id {
                let id = decode_persisted_session_tab_id(&st.id);
                if st.pinned {
                    pinned_tab_ids.insert(id.clone());
                }
                saved_sql_baselines.insert(id.clone(), st.sql.clone());
                tabs.push(DocumentTab {
                    id,
                    title: st.title.clone(),
                    connection_id: cid,
                    execution_schema: st.schema_name.clone(),
                    dirty: false,
                    initial_sql: Some(Arc::from(st.sql.as_str())),
                });
            }
        }
        let active_tab_id = prefs
            .active_sql_tab_id
            .as_deref()
            .map(decode_persisted_session_tab_id)
            .filter(|id| tabs.iter().any(|t| &t.id == id))
            .or_else(|| tabs.first().map(|t| t.id.clone()));

        let closed_tabs: Vec<DocumentTab> = prefs
            .recently_closed_tabs
            .iter()
            .filter_map(|st| {
                let cid = st.connection_id?;
                Some(DocumentTab {
                    id: decode_persisted_session_tab_id(&st.id),
                    title: st.title.clone(),
                    connection_id: cid,
                    execution_schema: st.schema_name.clone(),
                    dirty: false,
                    initial_sql: (!st.sql.is_empty()).then(|| Arc::from(st.sql.as_str())),
                })
            })
            .collect();

        Self {
            theme_mode,
            theme_follow_system,
            pending_new_connection: false,
            connections: Vec::new(),
            active_connection_id: prefs.selected_connection_id,
            favorite_connection_ids,
            explorer_collapsed: prefs.explorer_collapsed,
            explorer_width: prefs.explorer_width.clamp(200.0, 560.0),
            explorer_width_dirty: Cell::new(false),
            explorer_schema: None,
            explorer_show_comments: false,
            catalogs: HashMap::new(),
            schema_catalogs: HashMap::new(),
            namespaces: HashMap::new(),
            namespaces_revision: 0,
            catalog_revision_counter: 0,
            favorite_objects: prefs.favorite_objects,
            recent_objects: prefs.recent_objects,
            recent_commands: prefs.recent_commands,
            tabs,
            active_tab_id,
            pinned_tab_ids,
            closed_tabs,
            saved_sql_baselines,
            next_sql_tab_seq: prefs.sql_session_tabs.len() + 1,
            header_dock: HeaderDockState::default(),
            header_dock_badge_tone: DockBadgeTone::Default,
            header_dock_menus: HashMap::new(),
            header_dock_revision: 0,
            header_dock_entity: None,
            active_sql_delimiter: "auto".to_string(),
            active_operations: ActiveOperations::default(),
            status: WorkspaceStatus {
                kind: StatusKind::Info,
                text: ShellMsg::StatusReady.get(locale).to_string(),
                detail: None,
            },
            tab_statuses: HashMap::new(),
            trailing_status: None,
            editor_cursor: None,
            editor_cursor_entity: None,
            active_tx_badge: None,
            explorer_table_columns: HashMap::new(),
            explorer_columns_revision: 0,
            favorites_revision: 0,
            connections_revision: 0,
            custom_shortcuts_revision: 0,
            error_logs: Vec::new(),
            notifications: Vec::new(),
            notification_tab: NotificationTab::All,
            unread_notifications: 0,
            last_export_dir: prefs
                .last_export_dir
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            management_open: false,
            settings_section: SettingsSection::General,
            language: lang_pref.as_str().to_string(),
            locale,
            system_locale,
            editor_font_family: prefs.editor_font_family,
            editor_font_size: prefs.editor_font_size.clamp(12.0, 20.0),
            auto_check_updates: prefs.auto_check_updates,
            app_update: AppUpdateState::Idle,
            sql_page_size: if prefs.sql_page_size == 0 {
                default_sql_page_size()
            } else {
                prefs.sql_page_size.clamp(1, 10_000)
            },
            result_copy_format: normalize_result_copy_format(&prefs.result_copy_format).to_string(),
            sql_format: prefs.sql_format,
            custom_shortcuts: prefs.custom_shortcuts,
            tool_sections: HashMap::new(),
            management_sidebar_restore: None,
            command_palette_open: false,
            object_search_open: false,
            bg_tasks_open: false,
            cell_viewer: None,
            cell_viewer_seq: 0,
            pending_confirmation: None,
            active_local_overlays: HashSet::new(),
            running_tab_guards: HashMap::new(),
            running_global_guards: HashSet::new(),
            pending_data_search_target: None,
            client,
            platform,
            auth_state,
            prefs_persist_enabled,
            prefs_load_ok,
            prefs_cache: RefCell::new(cached_prefs),
            prefs_dirty: Cell::new(false),
            prefs_scheduled_gen: Cell::new(0),
            prefs_flushed_gen: Cell::new(0),
            prefs_task_gen: Cell::new(0),
            prefs_write_count: Cell::new(0),
            prefs_save_task: None,
            prefs_autosave_sub: None,
            session_save_pending: Cell::new(false),
            session_save_task: None,
        }
    }

    /// Lightweight headless constructor backed by [`NoopWorkbenchClient`] and [`NoopPlatformBridge`],
    /// suitable for unit tests and offline UI previews.
    pub fn new_noop() -> Self {
        Self::new_with_prefs_status(
            Arc::new(NoopWorkbenchClient),
            Arc::new(NoopPlatformBridge::desktop()),
            None,
            false,
            false,
        )
    }

    /// Headless constructor with custom [`PlatformBridge`] (e.g. Web capabilities or locale overrides).
    pub fn new_noop_with_platform(
        platform: Arc<dyn PlatformBridge>,
        preloaded: Option<UserPreferences>,
    ) -> Self {
        let has_preloaded = preloaded.is_some();
        Self::new_with_prefs_status(
            Arc::new(NoopWorkbenchClient),
            platform,
            preloaded,
            false,
            has_preloaded,
        )
    }

    /// Create an `Entity<AppState>` with 250ms debounced GPUI preference autosave automatically attached.
    pub fn new_entity(
        client: Arc<dyn WorkbenchClient>,
        platform: Arc<dyn PlatformBridge>,
        preloaded: Option<UserPreferences>,
        cx: &mut gpui_kit::App,
    ) -> Entity<Self> {
        cx.new(|cx| {
            let mut state = Self::new(client, platform, preloaded);
            state.attach_preferences_autosave(cx);
            state
        })
    }

    /// Attach a `cx.observe_self` observer that schedules 250ms debounced async preference saves
    /// via `client.preferences().save(snapshot)` whenever `AppState` mutates preferences.
    pub fn attach_preferences_autosave(&mut self, cx: &mut Context<Self>) {
        if self.prefs_autosave_sub.is_some() {
            return;
        }
        let sub = cx.observe_self(|state, cx| {
            state.schedule_preferences_save(cx);
        });
        self.prefs_autosave_sub = Some(sub);
    }

    pub fn client(&self) -> &Arc<dyn WorkbenchClient> {
        &self.client
    }

    pub fn platform(&self) -> &Arc<dyn PlatformBridge> {
        &self.platform
    }

    pub fn capabilities(&self) -> PlatformCapabilities {
        self.platform.capabilities()
    }

    pub fn auth_state(&self) -> &AuthState {
        &self.auth_state
    }

    pub fn apply_auth_status(&mut self, status: &AuthStatus, cx: &mut Context<Self>) {
        self.auth_state.apply_status(status);
        cx.emit(WorkbenchEvent::AuthStateChanged);
        cx.notify();
    }

    pub fn apply_whoami(&mut self, whoami: WhoAmI, cx: &mut Context<Self>) {
        self.auth_state.apply_whoami(whoami);
        cx.emit(WorkbenchEvent::AuthStateChanged);
        cx.notify();
    }

    pub fn mark_logged_out(&mut self, cx: &mut Context<Self>) {
        self.auth_state.mark_logged_out();
        cx.emit(WorkbenchEvent::AuthStateChanged);
        cx.notify();
    }

    /// Apply preferences fetched asynchronously from the remote server after Web authentication,
    /// keeping theme, locale, shortcuts, favorites, and persisted tabs synchronized without
    /// writing back a redundant roundtrip save.
    pub fn apply_remote_preferences(&mut self, mut prefs: UserPreferences, cx: &mut Context<Self>) {
        prefs.normalize();
        self.prefs_cache.replace(prefs.clone());
        self.prefs_load_ok = true;

        let next_follow_system = prefs.theme.trim().eq_ignore_ascii_case("system");
        let next_mode = ThemeMode::from_pref(&prefs.theme);
        if self.theme_follow_system != next_follow_system || self.theme_mode != next_mode {
            self.theme_follow_system = next_follow_system;
            self.theme_mode = next_mode;
        }
        let lang_pref = prefs.language_preference();
        self.editor_font_family = prefs.editor_font_family;
        self.editor_font_size = prefs.editor_font_size.clamp(12.0, 20.0);
        self.apply_gpui_theme(cx);

        let (_, locale_changed) = self.apply_language_preference(lang_pref);
        // `apply_language_preference` marks prefs dirty; reset since we just loaded from server.
        self.prefs_dirty.set(false);
        if let Some(next_locale) = locale_changed {
            cx.emit(WorkbenchEvent::LanguageChanged(next_locale));
        }

        self.favorite_connection_ids = prefs.favorite_connection_ids.iter().copied().collect();
        self.favorite_objects = prefs.favorite_objects;
        self.recent_objects = prefs.recent_objects;
        self.recent_commands = prefs.recent_commands;
        self.favorites_revision = self.favorites_revision.wrapping_add(1);
        self.explorer_collapsed = prefs.explorer_collapsed;
        self.explorer_width = prefs.explorer_width.clamp(200.0, 560.0);
        self.sql_page_size = if prefs.sql_page_size == 0 {
            default_sql_page_size()
        } else {
            prefs.sql_page_size.clamp(1, 10_000)
        };
        self.result_copy_format = normalize_result_copy_format(&prefs.result_copy_format).to_string();
        self.sql_format = prefs.sql_format;
        if self.custom_shortcuts != prefs.custom_shortcuts {
            self.custom_shortcuts = prefs.custom_shortcuts;
            self.custom_shortcuts_revision = self.custom_shortcuts_revision.wrapping_add(1);
            crate::shortcuts::register_keybindings_with_overrides(&self.custom_shortcuts, cx);
            cx.emit(WorkbenchEvent::KeybindingsChanged);
        }
        if self.active_connection_id.is_none() {
            self.active_connection_id = prefs.selected_connection_id;
        }
        if self.tabs.is_empty() && !prefs.sql_session_tabs.is_empty() {
            for st in &prefs.sql_session_tabs {
                if let Some(cid) = st.connection_id {
                    let id = decode_persisted_session_tab_id(&st.id);
                    if st.pinned {
                        self.pinned_tab_ids.insert(id.clone());
                    }
                    self.saved_sql_baselines.insert(id.clone(), st.sql.clone());
                    self.tabs.push(DocumentTab {
                        id,
                        title: st.title.clone(),
                        connection_id: cid,
                        execution_schema: st.schema_name.clone(),
                        dirty: false,
                        initial_sql: Some(Arc::from(st.sql.as_str())),
                    });
                }
            }
            self.active_tab_id = prefs
                .active_sql_tab_id
                .as_deref()
                .map(decode_persisted_session_tab_id)
                .filter(|id| self.tabs.iter().any(|t| &t.id == id))
                .or_else(|| self.tabs.first().map(|t| t.id.clone()));
            self.next_sql_tab_seq = self.tabs.len() + 1;
        }
        cx.notify();
    }

    /// Clear all user-scoped in-memory session state (connections, favorites, recents, catalogs,
    /// tabs, overlays, tasks, pending preference autosaves) and transition into `needs_login = true`
    /// when signing out or handling HTTP 401 expiry.
    pub fn reset_session_for_logout(&mut self, cx: &mut Context<Self>) {
        self.pending_new_connection = false;
        self.connections.clear();
        self.active_connection_id = None;
        self.favorite_connection_ids.clear();
        self.favorite_objects.clear();
        self.recent_objects.clear();
        self.recent_commands.clear();
        self.favorites_revision = self.favorites_revision.wrapping_add(1);
        self.explorer_schema = None;
        self.catalogs.clear();
        self.schema_catalogs.clear();
        self.namespaces.clear();
        self.explorer_table_columns.clear();
        self.connections_revision = self.connections_revision.wrapping_add(1);
        self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        self.catalog_revision_counter = self.catalog_revision_counter.wrapping_add(1);
        self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);

        self.tabs.clear();
        self.active_tab_id = None;
        self.pinned_tab_ids.clear();
        self.closed_tabs.clear();
        self.saved_sql_baselines.clear();
        self.next_sql_tab_seq = 1;
        self.tab_statuses.clear();
        self.status = WorkspaceStatus {
            kind: StatusKind::Info,
            text: ShellMsg::StatusReady.get(self.locale).to_string(),
            detail: None,
        };
        self.editor_cursor = None;
        self.active_tx_badge = None;
        self.header_dock = HeaderDockState::default();
        self.header_dock_menus.clear();
        self.header_dock_revision = self.header_dock_revision.wrapping_add(1);
        self.active_operations = ActiveOperations::default();
        self.error_logs.clear();
        self.notifications.clear();
        self.unread_notifications = 0;
        self.last_export_dir = None;
        self.tool_sections.clear();
        self.management_sidebar_restore = None;
        self.command_palette_open = false;
        self.object_search_open = false;
        self.bg_tasks_open = false;
        self.cell_viewer = None;
        if let Some(pending) = self.pending_confirmation.take() {
            pending.resolve(None);
        }
        self.management_open = false;
        self.active_local_overlays.clear();
        self.running_tab_guards.clear();
        self.running_global_guards.clear();
        self.pending_data_search_target = None;

        // Cancel pending debounced saves and disable autosave until the next authenticated
        // session fetches remote preferences (`apply_remote_preferences` re-enables `prefs_load_ok`).
        self.prefs_save_task = None;
        self.session_save_task = None;
        self.prefs_dirty.set(false);
        self.session_save_pending.set(false);
        self.explorer_width_dirty.set(false);
        self.prefs_load_ok = false;
        self.prefs_cache.replace(UserPreferences::default());

        self.mark_logged_out(cx);
    }

    #[cfg(all(test, not(target_family = "wasm")))]
    pub(crate) fn new_with_desktop_prefs_store(store: zql_store::PreferencesStore) -> Self {
        let (preloaded, load_ok) = match store.load() {
            Ok(p) => (Some(p), true),
            Err(_) => (None, false),
        };
        let bridge = zql_client_local::DesktopPlatformBridge::new().with_preferences_store(store);
        Self::new_with_prefs_status(
            Arc::new(NoopWorkbenchClient),
            Arc::new(bridge),
            preloaded,
            true,
            load_ok,
        )
    }

    pub fn tokens(&self) -> ThemeTokens {
        ThemeTokens::for_mode(self.theme_mode)
    }

    pub fn active_connection(&self) -> Option<&ConnectionProfile> {
        let id = self.active_connection_id?;
        self.connections.iter().find(|c| c.id == id)
    }

    pub fn connection_by_id(&self, id: i64) -> Option<&ConnectionProfile> {
        self.connections.iter().find(|c| c.id == id)
    }

    /// Connections ordered with selected first, then favorites, then alphabetical name.
    pub fn sorted_connections(&self) -> Vec<&ConnectionProfile> {
        let mut list: Vec<&ConnectionProfile> = self.connections.iter().collect();
        list.sort_by(|a, b| {
            let a_sel = Some(a.id) == self.active_connection_id;
            let b_sel = Some(b.id) == self.active_connection_id;
            let a_fav = self.favorite_connection_ids.contains(&a.id);
            let b_fav = self.favorite_connection_ids.contains(&b.id);
            b_sel
                .cmp(&a_sel)
                .then_with(|| b_fav.cmp(&a_fav))
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        list
    }

    pub fn active_tab(&self) -> Option<&DocumentTab> {
        let id = self.active_tab_id.as_ref()?;
        self.tabs.iter().find(|t| &t.id == id)
    }

    /// 侧栏可以独立浏览其他连接，工作区警示和命名空间必须跟随实际执行目标。
    pub fn execution_connection(&self) -> Option<&ConnectionProfile> {
        match self.active_tab().filter(|t| t.id.is_connection_scoped()) {
            Some(tab) => self.connection_by_id(tab.connection_id),
            None => self.active_connection(),
        }
    }

    pub fn has_multiple_tab_connections(&self) -> bool {
        let mut seen: Option<i64> = None;
        for t in &self.tabs {
            if !t.id.is_connection_scoped() {
                continue;
            }
            match seen {
                None => seen = Some(t.connection_id),
                Some(prev) if prev != t.connection_id => return true,
                _ => {}
            }
        }
        false
    }

    pub fn active_catalog(&self) -> Option<&SchemaCatalog> {
        self.active_connection_id
            .and_then(|cid| self.catalogs.get(&cid).map(Arc::as_ref))
    }

    fn next_catalog_revision(&mut self) -> u64 {
        self.catalog_revision_counter = self.catalog_revision_counter.wrapping_add(1).max(1);
        self.catalog_revision_counter
    }

    /// Return the namespace list state for `connection_id` without ever fabricating an empty
    /// [`SchemaCatalog`].
    pub fn connection_namespaces(&self, connection_id: i64) -> Option<&NamespaceListState> {
        self.namespaces.get(&connection_id)
    }

    /// Return discovered schema / database names for `connection_id`, preferring [`Self::namespaces`]
    /// and falling back to [`Self::catalogs`] for backwards compatibility.
    pub fn connection_schema_names(&self, connection_id: i64) -> &[String] {
        if let Some(ns) = self.namespaces.get(&connection_id)
            && !ns.schemas.is_empty()
        {
            return ns.schemas.as_slice();
        }
        self.catalogs
            .get(&connection_id)
            .map(|cat| cat.schemas.as_slice())
            .unwrap_or(&[])
    }

    fn reconcile_schemas_for_connection(
        &mut self,
        connection_id: i64,
        schemas: &[String],
        preferred_active_schema: Option<&str>,
    ) -> Vec<WorkbenchEvent> {
        let resolved_default = self
            .connection_by_id(connection_id)
            .and_then(|c| resolve_effective_default_schema(c, schemas));
        if self.active_connection_id == Some(connection_id) {
            if let Some(ref cur) = self.explorer_schema {
                if let Some(matched) = schemas.iter().find(|s| s.eq_ignore_ascii_case(cur)) {
                    self.explorer_schema = Some(matched.clone());
                }
            } else {
                self.explorer_schema = resolved_default
                    .clone()
                    .or_else(|| preferred_active_schema.map(ToOwned::to_owned))
                    .or_else(|| schemas.first().cloned());
            }
        }
        let fallback_schema = resolved_default
            .or_else(|| preferred_active_schema.map(ToOwned::to_owned))
            .or_else(|| schemas.iter().find(|s| !is_system_schema(s)).cloned())
            .or_else(|| schemas.first().cloned());
        let mut backfilled_tabs = Vec::new();
        if let Some(ref schema) = fallback_schema {
            for tab in &mut self.tabs {
                if tab.connection_id == connection_id
                    && matches!(tab.id, DocumentTabId::Sql(_))
                    && tab.execution_schema.is_none()
                {
                    tab.execution_schema = Some(schema.clone());
                    backfilled_tabs.push(tab.id.clone());
                }
            }
        }
        let mut events = Vec::new();
        if let Some(schema) = fallback_schema {
            for tab_id in backfilled_tabs {
                events.push(WorkbenchEvent::SelectTabSchema {
                    tab_id,
                    schema: Some(schema.clone()),
                });
            }
        }
        events
    }

    /// Pure namespace list update: writes ONLY to [`Self::namespaces`] (never creates an empty
    /// [`SchemaCatalog`] shell in `catalogs` or `schema_catalogs`).
    pub fn apply_set_connection_namespaces(
        &mut self,
        connection_id: i64,
        schemas: Vec<String>,
    ) -> Vec<WorkbenchEvent> {
        self.namespaces.insert(
            connection_id,
            NamespaceListState {
                schemas: schemas.clone(),
                loading: false,
                error: None,
            },
        );
        self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        if let Some(existing) = self.catalogs.get_mut(&connection_id) {
            Arc::make_mut(existing).schemas = schemas.clone();
        }
        self.reconcile_schemas_for_connection(connection_id, &schemas, None)
    }

    pub fn set_connection_namespaces(
        &mut self,
        connection_id: i64,
        schemas: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        for ev in self.apply_set_connection_namespaces(connection_id, schemas) {
            cx.emit(ev);
        }
        cx.notify();
    }

    pub fn set_connection_namespaces_loading(
        &mut self,
        connection_id: i64,
        cx: &mut Context<Self>,
    ) {
        let entry = self.namespaces.entry(connection_id).or_default();
        entry.loading = true;
        entry.error = None;
        self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        cx.notify();
    }

    pub fn set_connection_namespaces_error(
        &mut self,
        connection_id: i64,
        error: String,
        cx: &mut Context<Self>,
    ) {
        let entry = self.namespaces.entry(connection_id).or_default();
        entry.loading = false;
        entry.error = Some(error);
        self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        cx.notify();
    }

    /// Zero-copy borrowed lookup for the shared [`SchemaCatalog`] of `(connection_id, schema)`.
    /// Prefer this over [`Self::schema_catalog`] on high-frequency paths (fingerprints, cache
    /// keys, object counts) to avoid cloning fallback entries from [`Self::catalogs`].
    pub fn schema_catalog_ref(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> Option<&SchemaCatalog> {
        let key = normalize_schema_key(schema);
        if let Some(arc) = self.schema_catalogs.get(&(connection_id, key)) {
            return Some(arc.as_ref());
        }
        if schema.is_none()
            && let Some(active_sc) = self
                .catalogs
                .get(&connection_id)
                .and_then(|c| c.active_schema.as_deref())
        {
            let active_key = normalize_schema_key(Some(active_sc));
            if let Some(arc) = self.schema_catalogs.get(&(connection_id, active_key)) {
                return Some(arc.as_ref());
            }
        }
        self.catalogs
            .get(&connection_id)
            .filter(|c| (c.objects_loaded || c.loaded_count() > 0) && c.matches_schema(schema))
            .map(Arc::as_ref)
    }

    /// Zero-copy borrowed lookup for the active sidebar connection's [`SchemaCatalog`].
    pub fn active_catalog_ref(&self) -> Option<&SchemaCatalog> {
        let cid = self.active_connection_id?;
        if let Some(cat) = self.catalogs.get(&cid)
            && (cat.loading || cat.error.is_some())
            && cat.matches_schema(self.explorer_schema.as_deref())
        {
            return Some(cat.as_ref());
        }
        self.schema_catalog_ref(cid, self.explorer_schema.as_deref())
            .or_else(|| self.catalogs.get(&cid).map(Arc::as_ref))
    }

    /// Look up the shared read-only [`Arc<SchemaCatalog>`] for `(connection_id, schema)`.
    /// Only returns catalogs whose objects have actually been loaded (`objects_loaded == true`
    /// or non-empty object buckets), never an empty namespace-only shell.
    pub fn schema_catalog(
        &self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> Option<Arc<SchemaCatalog>> {
        let key = normalize_schema_key(schema);
        if let Some(arc) = self.schema_catalogs.get(&(connection_id, key)) {
            return Some(Arc::clone(arc));
        }
        if schema.is_none()
            && let Some(active_sc) = self
                .catalogs
                .get(&connection_id)
                .and_then(|c| c.active_schema.as_deref())
        {
            let active_key = normalize_schema_key(Some(active_sc));
            if let Some(arc) = self.schema_catalogs.get(&(connection_id, active_key)) {
                return Some(Arc::clone(arc));
            }
        }
        self.catalogs
            .get(&connection_id)
            .filter(|c| (c.objects_loaded || c.loaded_count() > 0) && c.matches_schema(schema))
            .map(Arc::clone)
    }

    /// Return the active sidebar connection's [`Arc<SchemaCatalog>`], preferring the shared
    /// `(connection_id, explorer_schema)` cache when not overridden by a loading/error state.
    pub fn active_catalog_arc(&self) -> Option<Arc<SchemaCatalog>> {
        let cid = self.active_connection_id?;
        if let Some(cat) = self.catalogs.get(&cid)
            && (cat.loading || cat.error.is_some())
            && cat.matches_schema(self.explorer_schema.as_deref())
        {
            return Some(Arc::clone(cat));
        }
        self.schema_catalog(cid, self.explorer_schema.as_deref())
            .or_else(|| self.catalogs.get(&cid).map(Arc::clone))
    }

    /// Pure shared catalog publication keyed by `(connection_id, normalized_schema)`.
    pub fn apply_set_schema_catalog(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        mut catalog: Arc<SchemaCatalog>,
    ) -> Vec<WorkbenchEvent> {
        let effective_schema = schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                catalog
                    .active_schema
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            });
        let rev = self.next_catalog_revision();
        {
            let inner = Arc::make_mut(&mut catalog);
            inner.revision = rev;
            if inner.active_schema.is_none() {
                inner.active_schema = effective_schema.clone();
            }
            if !inner.loading && inner.error.is_none() {
                inner.objects_loaded = true;
            }
            if inner.schemas.is_empty()
                && let Some(ns) = self.namespaces.get(&connection_id)
                && !ns.schemas.is_empty()
            {
                inner.schemas = ns.schemas.clone();
            }
        }

        if !catalog.schemas.is_empty() {
            self.namespaces.insert(
                connection_id,
                NamespaceListState {
                    schemas: catalog.schemas.clone(),
                    loading: false,
                    error: None,
                },
            );
            self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        }

        let key = normalize_schema_key(effective_schema.as_deref());
        if catalog.objects_loaded {
            self.schema_catalogs
                .insert((connection_id, key), Arc::clone(&catalog));
        }

        let schemas_for_reconcile = self.connection_schema_names(connection_id).to_vec();
        let events = self.reconcile_schemas_for_connection(
            connection_id,
            &schemas_for_reconcile,
            effective_schema.as_deref(),
        );

        let should_sync_active = !self.catalogs.contains_key(&connection_id)
            || (self.active_connection_id == Some(connection_id)
                && catalog.matches_schema(self.explorer_schema.as_deref()))
            || self
                .catalogs
                .get(&connection_id)
                .is_some_and(|existing| existing.matches_schema(effective_schema.as_deref()));
        if should_sync_active {
            self.catalogs.insert(connection_id, Arc::clone(&catalog));
        }

        events
    }

    pub fn set_schema_catalog(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        catalog: Arc<SchemaCatalog>,
        cx: &mut Context<Self>,
    ) {
        for ev in self.apply_set_schema_catalog(connection_id, schema, catalog) {
            cx.emit(ev);
        }
        cx.notify();
    }

    /// 将按需拉取的表/视图注释回填到 `(connection_id, schema)` 共享目录与匹配的左侧目录缓存，
    /// 置 `remarks_loaded = true` 防止重复查库；仅当注释内容实际变化时递增 `revision` 并返回 `true`。
    pub fn apply_schema_object_remarks(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
        remarks: &HashMap<String, String>,
    ) -> bool {
        let key = normalize_schema_key(schema);
        let mut comments_changed = false;
        let mut updated_shared: Option<Arc<SchemaCatalog>> = None;
        if let Some(arc) = self.schema_catalogs.get_mut(&(connection_id, key.clone())) {
            let inner = Arc::make_mut(arc);
            if inner.apply_object_remarks(remarks) {
                comments_changed = true;
            }
        }
        if comments_changed {
            let rev = self.next_catalog_revision();
            if let Some(arc) = self.schema_catalogs.get_mut(&(connection_id, key)) {
                Arc::make_mut(arc).revision = rev;
                updated_shared = Some(Arc::clone(arc));
            }
            if let Some(cat) = self.catalogs.get_mut(&connection_id)
                && cat.matches_schema(schema)
            {
                if let Some(shared_arc) = updated_shared {
                    *cat = shared_arc;
                } else {
                    let inner = Arc::make_mut(cat);
                    inner.apply_object_remarks(remarks);
                    inner.revision = rev;
                }
            }
        } else {
            if let Some(arc) = self.schema_catalogs.get(&(connection_id, key)) {
                updated_shared = Some(Arc::clone(arc));
            }
            if let Some(cat) = self.catalogs.get_mut(&connection_id)
                && cat.matches_schema(schema)
            {
                if let Some(shared_arc) = updated_shared {
                    *cat = shared_arc;
                } else {
                    Arc::make_mut(cat).remarks_loaded = true;
                }
            }
        }
        comments_changed
    }

    pub fn set_schema_object_remarks(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
        remarks: &HashMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        if self.apply_schema_object_remarks(connection_id, schema, remarks) {
            cx.notify();
        }
    }

    pub fn apply_invalidate_schema_catalog(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
    ) -> bool {
        let key = normalize_schema_key(schema);
        let removed_shared = if key.is_empty() {
            // `schema = None` (or whitespace) clears all cached schema slots for `connection_id`
            // while preserving `self.namespaces` (matching `MetadataCacheService::invalidate_schema`).
            let before = self.schema_catalogs.len();
            self.schema_catalogs
                .retain(|(cid, _), _| *cid != connection_id);
            self.schema_catalogs.len() != before
        } else {
            // Invalidate both the named schema slot and the connection's default ("") slot.
            let removed_named = self.schema_catalogs.remove(&(connection_id, key)).is_some();
            let removed_default = self
                .schema_catalogs
                .remove(&(connection_id, String::new()))
                .is_some();
            removed_named || removed_default
        };
        let removed_legacy = if self.catalogs.get(&connection_id).is_some_and(|c| {
            c.matches_schema(schema)
                || c.active_schema
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none()
        }) {
            self.catalogs.remove(&connection_id).is_some()
        } else {
            false
        };
        removed_shared || removed_legacy
    }

    pub fn invalidate_schema_catalog(
        &mut self,
        connection_id: i64,
        schema: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.apply_invalidate_schema_catalog(connection_id, schema) {
            cx.notify();
        }
    }

    pub fn apply_invalidate_connection_catalogs(&mut self, connection_id: i64) -> bool {
        let before_shared = self.schema_catalogs.len();
        self.schema_catalogs
            .retain(|(cid, _), _| *cid != connection_id);
        let removed_shared = self.schema_catalogs.len() != before_shared;
        let removed_legacy = self.catalogs.remove(&connection_id).is_some();
        let removed_ns = self.namespaces.remove(&connection_id).is_some();
        self.invalidate_explorer_columns_for_connection(connection_id);
        if removed_ns {
            self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        }
        removed_shared || removed_legacy || removed_ns
    }

    pub fn invalidate_connection_catalogs(&mut self, connection_id: i64, cx: &mut Context<Self>) {
        if self.apply_invalidate_connection_catalogs(connection_id) {
            cx.notify();
        }
    }

    /// Default idle status bar summary for the active locale.
    pub fn default_ready_status(&self) -> WorkspaceStatus {
        WorkspaceStatus {
            kind: StatusKind::Info,
            text: ShellMsg::StatusReady.get(self.locale).to_string(),
            detail: None,
        }
    }

    /// Synchronize status bar, header dock, cursor, transaction badge, and management flag
    /// whenever `active_tab_id` changes from `prev_active`.
    fn sync_chrome_for_active_tab(&mut self, prev_active: Option<&DocumentTabId>) {
        if self.active_tab_id.as_ref() == prev_active {
            return;
        }
        let next_is_scoped = self
            .active_tab_id
            .as_ref()
            .is_some_and(DocumentTabId::is_connection_scoped);
        if !next_is_scoped {
            self.clear_header_dock();
        }
        self.editor_cursor = None;
        self.active_tx_badge = None;
        self.management_open = matches!(self.active_tab_id, Some(DocumentTabId::Management));
        self.status = self
            .active_tab_id
            .as_ref()
            .and_then(|id| self.tab_statuses.get(id).cloned())
            .unwrap_or_else(|| self.default_ready_status());
    }

    fn sync_editor_cursor_entity(&self, cx: &mut Context<Self>) {
        if let Some(ent) = self.editor_cursor_entity.clone() {
            let next_cursor = self.editor_cursor.clone();
            ent.update(cx, |m, cx| {
                if m.0 != next_cursor {
                    m.0 = next_cursor;
                    cx.notify();
                }
            });
        }
    }

    /// Inspect all currently open tabs scoped to `connection_id` (useful before deleting a connection).
    pub fn connection_tabs(&self, connection_id: i64) -> Vec<&DocumentTab> {
        self.tabs
            .iter()
            .filter(|t| t.id.is_connection_scoped() && t.connection_id == connection_id)
            .collect()
    }

    /// Count open dirty tabs scoped to `connection_id`.
    pub fn connection_dirty_tab_count(&self, connection_id: i64) -> usize {
        self.tabs
            .iter()
            .filter(|t| t.id.is_connection_scoped() && t.connection_id == connection_id && t.dirty)
            .count()
    }

    /// Returns `true` when `connection_id` has an active manual transaction badge recorded.
    pub fn connection_has_active_tx(&self, connection_id: i64) -> bool {
        self.active_tx_badge
            .as_ref()
            .is_some_and(|tx| tx.connection_id == connection_id)
    }

    /// Returns `true` when `connection_id` has any dirty tab or non-empty SQL / CommandWindow draft.
    pub fn has_unsaved_drafts_for_connection(&self, connection_id: i64) -> bool {
        self.tabs.iter().any(|t| {
            t.id.is_connection_scoped()
                && t.connection_id == connection_id
                && (t.dirty
                    || (matches!(
                        t.id,
                        DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_)
                    ) && t
                        .initial_sql
                        .as_deref()
                        .is_some_and(|sql| !sql.trim().is_empty())))
        })
    }

    /// Pure connection-list reconciliation: updates active connection, schema,
    /// cleans up deleted-connection caches/tabs (preserving non-empty SQL/CommandWindow drafts
    /// into `closed_tabs` when a fallback connection remains), and returns events to emit.
    pub fn apply_set_connections(
        &mut self,
        connections: Vec<ConnectionProfile>,
    ) -> Vec<WorkbenchEvent> {
        let mut events = Vec::new();
        let prev_active = self.active_connection_id;
        let prev_active_tab = self.active_tab_id.clone();
        let prev_configured_schema = self
            .active_connection()
            .and_then(resolve_configured_default_schema);
        self.connections = connections;
        let valid_ids: HashSet<i64> = self.connections.iter().map(|c| c.id).collect();
        if let Some(active) = self.active_connection_id
            && !valid_ids.contains(&active)
        {
            self.active_connection_id = self.connections.first().map(|c| c.id);
        } else if self.active_connection_id.is_none() {
            self.active_connection_id = self.connections.first().map(|c| c.id);
        }
        let active_conn_changed = self.active_connection_id != prev_active;
        let next_configured_schema = self
            .active_connection()
            .and_then(resolve_configured_default_schema);
        let schema_config_changed = next_configured_schema != prev_configured_schema;
        if active_conn_changed || schema_config_changed {
            self.explorer_schema = self.active_connection().and_then(|conn| {
                let schemas = self.connection_schema_names(conn.id);
                resolve_effective_default_schema(conn, schemas)
            });
        } else if self.explorer_schema.is_none()
            && let Some(conn) = self.active_connection()
        {
            let schemas = self.connection_schema_names(conn.id);
            self.explorer_schema = resolve_effective_default_schema(conn, schemas);
        }

        // Prune caches and favorites belonging to deleted connections.
        let before_fav = self.favorite_connection_ids.len();
        self.favorite_connection_ids
            .retain(|cid| valid_ids.contains(cid));
        if self.favorite_connection_ids.len() != before_fav {
            self.favorites_revision = self.favorites_revision.wrapping_add(1);
        }
        self.catalogs.retain(|cid, _| valid_ids.contains(cid));
        self.schema_catalogs
            .retain(|(cid, _), _| valid_ids.contains(cid));
        let before_ns = self.namespaces.len();
        self.namespaces.retain(|cid, _| valid_ids.contains(cid));
        if self.namespaces.len() != before_ns {
            self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        }
        let before_cols = self.explorer_table_columns.len();
        self.explorer_table_columns
            .retain(|k, _| valid_ids.contains(&k.connection_id));
        if self.explorer_table_columns.len() != before_cols {
            self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);
        }
        if self
            .active_tx_badge
            .as_ref()
            .is_some_and(|tx| !valid_ids.contains(&tx.connection_id))
        {
            self.active_tx_badge = None;
        }

        // Remove ghost tabs whose connections have been deleted or no longer exist.
        let prev_active_pos = self
            .active_tab_id
            .as_ref()
            .and_then(|aid| self.tabs.iter().position(|t| &t.id == aid))
            .unwrap_or(0);
        let removed_tabs: Vec<DocumentTab> = self
            .tabs
            .iter()
            .filter(|t| t.id.is_connection_scoped() && !valid_ids.contains(&t.connection_id))
            .cloned()
            .collect();
        if !removed_tabs.is_empty() {
            let fallback_conn = self.active_connection_id;
            let fallback_schema = fallback_conn.and_then(|cid| {
                self.connection_by_id(cid).and_then(|c| {
                    let schemas = self.connection_schema_names(cid);
                    resolve_effective_default_schema(c, schemas)
                })
            });
            for tab in &removed_tabs {
                self.saved_sql_baselines.remove(&tab.id);
                self.pinned_tab_ids.remove(&tab.id);
                self.tab_statuses.remove(&tab.id);
                self.running_tab_guards.remove(&tab.id);
            }
            self.tabs
                .retain(|t| !t.id.is_connection_scoped() || valid_ids.contains(&t.connection_id));
            self.closed_tabs
                .retain(|t| !t.id.is_connection_scoped() || valid_ids.contains(&t.connection_id));

            // Preserve non-empty SQL / CommandWindow drafts in recently closed tabs (rebound to the
            // surviving active connection) so deleting a connection never destroys unsaved scripts.
            if let Some(target_cid) = fallback_conn {
                for tab in removed_tabs.iter().rev() {
                    if matches!(
                        tab.id,
                        DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_)
                    ) && tab
                        .initial_sql
                        .as_deref()
                        .is_some_and(|sql| !sql.trim().is_empty())
                    {
                        let mut recoverable = tab.clone();
                        recoverable.connection_id = target_cid;
                        recoverable.execution_schema = fallback_schema.clone();
                        recoverable.dirty = false;
                        self.closed_tabs.retain(|c| c.id != recoverable.id);
                        self.closed_tabs.insert(0, recoverable);
                    }
                }
                self.closed_tabs.truncate(20);
            }

            let active_removed = self
                .active_tab_id
                .as_ref()
                .is_some_and(|aid| !self.tabs.iter().any(|t| &t.id == aid));
            let mut next_activated = None;
            if active_removed {
                let next_tab_id = self
                    .tabs
                    .get(prev_active_pos)
                    .or_else(|| self.tabs.last())
                    .map(|t| t.id.clone());
                self.active_tab_id = next_tab_id.clone();
                self.sync_chrome_for_active_tab(prev_active_tab.as_ref());
                next_activated = next_tab_id;
            }
            self.persist_preferences();
            for tab in removed_tabs {
                events.push(WorkbenchEvent::CloseTab(tab.id));
            }
            if let Some(next_id) = next_activated {
                events.push(WorkbenchEvent::ActivateTab(next_id));
            }
            if self.sync_management_sidebar() {
                events.push(WorkbenchEvent::ToggleExplorer);
            }
        } else if active_conn_changed {
            self.persist_preferences();
        }

        if active_conn_changed && let Some(next_cid) = self.active_connection_id {
            events.push(WorkbenchEvent::SelectConnection(next_cid));
        } else if !active_conn_changed
            && schema_config_changed
            && let Some(cid) = self.active_connection_id
        {
            events.push(WorkbenchEvent::SelectExplorerSchema {
                connection_id: cid,
                schema: self.explorer_schema.clone(),
            });
        }
        events.push(WorkbenchEvent::ConnectionsChanged);
        self.connections_revision = self.connections_revision.wrapping_add(1);
        events
    }

    pub fn set_connections(&mut self, connections: Vec<ConnectionProfile>, cx: &mut Context<Self>) {
        let events = self.apply_set_connections(connections);
        self.sync_editor_cursor_entity(cx);
        for ev in events {
            cx.emit(ev);
        }
        cx.notify();
    }

    pub fn select_connection(&mut self, connection_id: i64, cx: &mut Context<Self>) {
        self.active_connection_id = Some(connection_id);
        self.explorer_schema = self.connection_by_id(connection_id).and_then(|c| {
            let schemas = self.connection_schema_names(connection_id);
            resolve_effective_default_schema(c, schemas)
        });
        self.persist_preferences();
        cx.emit(WorkbenchEvent::SelectConnection(connection_id));
        cx.notify();
    }

    pub fn toggle_favorite_connection(&mut self, connection_id: i64, cx: &mut Context<Self>) {
        if !self.favorite_connection_ids.remove(&connection_id) {
            self.favorite_connection_ids.insert(connection_id);
        }
        self.favorites_revision = self.favorites_revision.wrapping_add(1);
        self.persist_preferences();
        cx.notify();
    }

    pub fn set_explorer_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        self.explorer_schema = schema.clone();
        if let Some(cid) = self.active_connection_id {
            cx.emit(WorkbenchEvent::SelectExplorerSchema {
                connection_id: cid,
                schema,
            });
        }
        cx.notify();
    }

    /// Pure catalog update that also syncs [`Self::namespaces`], populates the shared
    /// `(connection_id, normalized_schema)` cache when objects are loaded, and backfills
    /// missing `execution_schema` on SQL tabs belonging to `connection_id`.
    pub fn apply_set_catalog(
        &mut self,
        connection_id: i64,
        mut catalog: SchemaCatalog,
    ) -> Vec<WorkbenchEvent> {
        if !catalog.schemas.is_empty() {
            self.namespaces.insert(
                connection_id,
                NamespaceListState {
                    schemas: catalog.schemas.clone(),
                    loading: false,
                    error: None,
                },
            );
            self.namespaces_revision = self.namespaces_revision.wrapping_add(1);
        } else if let Some(ns) = self.namespaces.get(&connection_id)
            && !ns.schemas.is_empty()
        {
            catalog.schemas = ns.schemas.clone();
        }

        let schemas_for_reconcile = catalog.schemas.clone();
        let active_sc = catalog.active_schema.clone();
        let events = self.reconcile_schemas_for_connection(
            connection_id,
            &schemas_for_reconcile,
            active_sc.as_deref(),
        );

        catalog.revision = self.next_catalog_revision();
        if !catalog.loading && catalog.error.is_none() && catalog.loaded_count() > 0 {
            catalog.objects_loaded = true;
        }
        let shared_arc = Arc::new(catalog);
        if shared_arc.objects_loaded && !shared_arc.loading && shared_arc.error.is_none() {
            let key = normalize_schema_key(shared_arc.active_schema.as_deref());
            self.schema_catalogs
                .insert((connection_id, key), Arc::clone(&shared_arc));
        }
        self.catalogs.insert(connection_id, shared_arc);
        events
    }

    pub fn set_catalog(
        &mut self,
        connection_id: i64,
        catalog: SchemaCatalog,
        cx: &mut Context<Self>,
    ) {
        for ev in self.apply_set_catalog(connection_id, catalog) {
            cx.emit(ev);
        }
        cx.notify();
    }

    /// Sync the temporary "full-page settings/tool collapses the sidebar" behaviour with the active tab:
    /// entering settings or a workbench tool tab remembers the user's sidebar state and collapses it;
    /// leaving restores it. Manual `⌘B` toggles while on that tab are honoured until leaving.
    /// Returns `true` when `explorer_collapsed` changed.
    pub fn sync_management_sidebar(&mut self) -> bool {
        let on_management = matches!(
            self.active_tab_id,
            Some(DocumentTabId::Management | DocumentTabId::Tool(_))
        );
        let before = self.explorer_collapsed;
        match (on_management, self.management_sidebar_restore) {
            (true, None) => {
                self.management_sidebar_restore = Some(self.explorer_collapsed);
                self.explorer_collapsed = true;
            }
            (false, Some(restore)) => {
                self.management_sidebar_restore = None;
                self.explorer_collapsed = restore;
            }
            _ => {}
        }
        before != self.explorer_collapsed
    }

    /// User sidebar preference (ignores the temporary management-page collapse).
    pub fn preferred_explorer_collapsed(&self) -> bool {
        self.management_sidebar_restore
            .unwrap_or(self.explorer_collapsed)
    }

    fn after_active_tab_changed(&mut self, cx: &mut Context<Self>) {
        if self.sync_management_sidebar() {
            cx.emit(WorkbenchEvent::ToggleExplorer);
        }
    }

    pub fn toggle_explorer(&mut self, cx: &mut Context<Self>) {
        self.explorer_collapsed = !self.explorer_collapsed;
        self.persist_preferences();
        cx.emit(WorkbenchEvent::ToggleExplorer);
        cx.notify();
    }

    pub fn set_explorer_show_comments(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.explorer_show_comments != show {
            self.explorer_show_comments = show;
            cx.emit(WorkbenchEvent::ExplorerShowCommentsChanged(show));
            cx.notify();
        }
    }

    /// Pure in-memory sidebar width update during drag (zero disk I/O).
    /// Returns `true` when the clamped width actually changed by at least `0.5px`
    /// (filtering subpixel drag noise while preserving finite clamping & drop-flush safety).
    pub fn apply_explorer_width_transient(&mut self, width: f32) -> bool {
        let clamped = if width.is_finite() {
            width.clamp(200.0, 560.0)
        } else {
            self.explorer_width
        };
        if (self.explorer_width - clamped).abs() < 0.5 {
            return false;
        }
        self.explorer_width = clamped;
        self.explorer_width_dirty.set(true);
        true
    }

    /// Update sidebar width in memory during mouse-move dragging without touching disk.
    /// Call [`Self::commit_explorer_width`] on mouse release to persist to `preferences.json`.
    pub fn set_explorer_width_transient(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.apply_explorer_width_transient(width) {
            cx.notify();
        }
    }

    /// Persist the current sidebar width to `preferences.json` (call once on drag release).
    pub fn commit_explorer_width(&self) {
        self.explorer_width_dirty.set(false);
        self.persist_preferences();
    }

    pub fn set_explorer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let clamped = if width.is_finite() {
            width.clamp(200.0, 560.0)
        } else {
            self.explorer_width
        };
        if (clamped - self.explorer_width).abs() < 0.5 {
            self.explorer_width_dirty.set(false);
            return;
        }
        self.explorer_width = clamped;
        self.explorer_width_dirty.set(false);
        self.persist_preferences();
        cx.notify();
    }

    pub fn reset_explorer_width(&mut self, cx: &mut Context<Self>) {
        self.set_explorer_width(252.0, cx);
    }

    pub fn set_preferred_explorer_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if let Some(ref mut restore) = self.management_sidebar_restore {
            *restore = collapsed;
        } else {
            self.explorer_collapsed = collapsed;
            cx.emit(WorkbenchEvent::ToggleExplorer);
        }
        self.persist_preferences();
        cx.notify();
    }

    pub fn apply_gpui_theme(&self, cx: &mut gpui_kit::App) {
        sync_gpui_theme_with_source(
            self.theme_mode,
            self.theme_follow_system,
            self.editor_font_family.as_deref(),
            self.editor_font_size,
            cx,
        );
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_follow_system = false;
        self.theme_mode = self.theme_mode.toggle();
        self.apply_gpui_theme(cx);
        self.persist_preferences();
        cx.notify();
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.theme_mode != mode || self.theme_follow_system {
            self.theme_follow_system = false;
            self.theme_mode = mode;
            self.apply_gpui_theme(cx);
            self.persist_preferences();
            cx.notify();
        }
    }

    /// Turn "follow system" on or off. `appearance` is the window's current OS appearance; when it
    /// still reports a previously forced value, the appearance observer corrects it right after.
    pub fn set_theme_follow_system(
        &mut self,
        follow: bool,
        appearance: gpui_kit::WindowAppearance,
        cx: &mut Context<Self>,
    ) {
        if self.theme_follow_system == follow {
            return;
        }
        self.theme_follow_system = follow;
        if follow {
            self.theme_mode = ThemeMode::from_window_appearance(appearance);
        }
        self.apply_gpui_theme(cx);
        self.persist_preferences();
        cx.notify();
    }

    /// React to an OS appearance change; a no-op unless "follow system" is on.
    pub fn sync_system_appearance(
        &mut self,
        appearance: gpui_kit::WindowAppearance,
        cx: &mut Context<Self>,
    ) {
        let mode = ThemeMode::from_window_appearance(appearance);
        if !self.theme_follow_system || self.theme_mode == mode {
            return;
        }
        self.theme_mode = mode;
        self.apply_gpui_theme(cx);
        cx.notify();
    }

    pub fn locale(&self) -> Locale {
        self.locale
    }

    pub fn language_preference(&self) -> LanguagePreference {
        LanguagePreference::parse(&self.language)
    }

    pub fn system_locale(&self) -> Locale {
        self.system_locale
    }

    /// Pure language preference transition: updates cached `locale` & `language`, refreshes default
    /// ready status and non-connection-scoped tab titles, syncs core + gpui-component locale, and
    /// persists preferences. Returns `(state_changed, effective_locale_changed)`.
    pub fn apply_language_preference(
        &mut self,
        pref: LanguagePreference,
    ) -> (bool, Option<Locale>) {
        let next_locale = match pref {
            LanguagePreference::System => self.system_locale,
            LanguagePreference::ZhCn => Locale::ZhCn,
            LanguagePreference::ZhTw => Locale::ZhTw,
            LanguagePreference::En => Locale::En,
        };
        let next_pref_str = pref.as_str();
        let pref_changed = self.language != next_pref_str;
        let locale_changed = self.locale != next_locale;
        if !pref_changed && !locale_changed {
            return (false, None);
        }
        self.language = next_pref_str.to_string();
        self.locale = next_locale;
        if self.status.kind == StatusKind::Info
            && self.status.detail.is_none()
            && Locale::ALL
                .iter()
                .any(|&loc| self.status.text == ShellMsg::StatusReady.get(loc))
        {
            self.status.text = ShellMsg::StatusReady.get(next_locale).to_string();
        }
        for tab in &mut self.tabs {
            match &tab.id {
                DocumentTabId::Management => {
                    tab.title = ShellMsg::SettingsTitle.get(next_locale).to_string();
                }
                DocumentTabId::Tool(kind) => {
                    tab.title = kind.label_for(next_locale).to_string();
                }
                _ => {}
            }
        }
        sync_runtime_locale(next_locale);
        self.persist_preferences();
        (true, locale_changed.then_some(next_locale))
    }

    pub fn set_language_preference(&mut self, pref: LanguagePreference, cx: &mut Context<Self>) {
        let (changed, locale_changed) = self.apply_language_preference(pref);
        if let Some(next_locale) = locale_changed {
            cx.emit(WorkbenchEvent::LanguageChanged(next_locale));
        }
        if changed {
            cx.notify();
        }
    }

    pub fn set_editor_font_family(&mut self, family: Option<String>, cx: &mut Context<Self>) {
        let cleaned = family
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if self.editor_font_family != cleaned {
            self.editor_font_family = cleaned;
            self.apply_gpui_theme(cx);
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn set_editor_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let clamped = if size.is_finite() {
            size.clamp(12.0, 20.0)
        } else {
            FONT_MONO
        };
        if (self.editor_font_size - clamped).abs() > f32::EPSILON {
            self.editor_font_size = clamped;
            self.apply_gpui_theme(cx);
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn set_auto_check_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.auto_check_updates != enabled {
            self.auto_check_updates = enabled;
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn set_app_update(&mut self, state: AppUpdateState, cx: &mut Context<Self>) {
        if self.app_update != state {
            self.app_update = state;
            cx.notify();
        }
    }

    pub fn set_sql_page_size(&mut self, page_size: usize, cx: &mut Context<Self>) {
        let clamped = page_size.clamp(1, 10_000);
        if self.sql_page_size != clamped {
            self.sql_page_size = clamped;
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn set_result_copy_format(&mut self, format: impl Into<String>, cx: &mut Context<Self>) {
        let raw = format.into();
        let normalized = normalize_result_copy_format(&raw);
        if self.result_copy_format != normalized {
            self.result_copy_format = normalized.to_string();
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn set_sql_format(&mut self, options: SqlFormatOptions, cx: &mut Context<Self>) {
        if self.sql_format != options {
            self.sql_format = options;
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn reset_sql_format(&mut self, cx: &mut Context<Self>) {
        self.set_sql_format(SqlFormatOptions::default(), cx);
    }

    pub fn set_export_dir(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        self.last_export_dir = dir;
        self.persist_preferences();
        cx.notify();
    }

    pub fn effective_shortcut_raw(&self, id: &str) -> String {
        effective_shortcut_raw(id, &self.custom_shortcuts)
    }

    pub fn effective_shortcut_display(&self, id: &str) -> String {
        format_keystroke_for_display(&self.effective_shortcut_raw(id))
    }

    pub fn set_custom_shortcut(&mut self, id: &str, raw_binding: String, cx: &mut Context<Self>) {
        let norm = normalize_binding_str(&raw_binding);
        if norm.is_empty() {
            return;
        }
        if let Some(desc) = shortcut_descriptor(id)
            && desc.default_binding() == norm
        {
            self.custom_shortcuts.remove(id);
        } else {
            self.custom_shortcuts.insert(id.to_string(), norm);
        }
        register_keybindings_for_platform(&self.custom_shortcuts, self.capabilities().is_web, cx);
        self.custom_shortcuts_revision = self.custom_shortcuts_revision.wrapping_add(1);
        self.persist_preferences();
        cx.emit(WorkbenchEvent::KeybindingsChanged);
        cx.notify();
    }

    pub fn reset_custom_shortcut(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.custom_shortcuts.remove(id).is_some() {
            register_keybindings_for_platform(&self.custom_shortcuts, self.capabilities().is_web, cx);
            self.custom_shortcuts_revision = self.custom_shortcuts_revision.wrapping_add(1);
            self.persist_preferences();
            cx.emit(WorkbenchEvent::KeybindingsChanged);
            cx.notify();
        }
    }

    pub fn reset_all_custom_shortcuts(&mut self, cx: &mut Context<Self>) {
        if !self.custom_shortcuts.is_empty() {
            self.custom_shortcuts.clear();
            register_keybindings_for_platform(&self.custom_shortcuts, self.capabilities().is_web, cx);
            self.custom_shortcuts_revision = self.custom_shortcuts_revision.wrapping_add(1);
            self.persist_preferences();
            cx.emit(WorkbenchEvent::KeybindingsChanged);
            cx.notify();
        }
    }

    /// Resolve the initial `execution_schema` for a newly opened SQL tab on `connection_id`:
    /// 1. Explicit `requested_schema` (when non-empty);
    /// 2. Currently active tab's `execution_schema` when it is a SQL tab on the same `connection_id`;
    /// 3. Sidebar `explorer_schema` when the sidebar is browsing `connection_id`;
    /// 4. Effective default schema of `connection_id`.
    pub fn resolve_new_sql_tab_schema(
        &self,
        connection_id: i64,
        requested_schema: Option<String>,
    ) -> Option<String> {
        requested_schema
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.active_tab()
                    .filter(|t| {
                        matches!(t.id, DocumentTabId::Sql(_)) && t.connection_id == connection_id
                    })
                    .and_then(|t| t.execution_schema.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| {
                (self.active_connection_id == Some(connection_id))
                    .then(|| {
                        self.explorer_schema
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                    })
                    .flatten()
            })
            .or_else(|| {
                self.connection_by_id(connection_id).and_then(|c| {
                    let schemas = self.connection_schema_names(connection_id);
                    resolve_effective_default_schema(c, schemas)
                })
            })
    }

    pub fn open_or_activate_tab(&mut self, tab: DocumentTab, cx: &mut Context<Self>) {
        let prev_active = self.active_tab_id.clone();
        if let Some(existing) = self.tabs.iter_mut().find(|t| t.id == tab.id) {
            existing.title = tab.title.clone();
            let existing_id = existing.id.clone();
            self.active_tab_id = Some(existing_id.clone());
            self.sync_chrome_for_active_tab(prev_active.as_ref());
            self.sync_editor_cursor_entity(cx);
            cx.emit(WorkbenchEvent::ActivateTab(existing_id));
        } else {
            let id = tab.id.clone();
            if matches!(id, DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_)) {
                self.saved_sql_baselines.insert(
                    id.clone(),
                    tab.initial_sql.as_deref().unwrap_or_default().to_string(),
                );
            }
            self.tabs.push(tab.clone());
            self.active_tab_id = Some(id);
            self.sync_chrome_for_active_tab(prev_active.as_ref());
            self.sync_editor_cursor_entity(cx);
            self.persist_preferences();
            cx.emit(WorkbenchEvent::OpenTab(tab));
        }
        self.after_active_tab_changed(cx);
        cx.notify();
    }

    pub fn open_new_sql_tab(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        title: Option<String>,
        initial_sql: Option<String>,
        cx: &mut Context<Self>,
    ) -> DocumentTabId {
        let seq = self.next_sql_tab_seq;
        self.next_sql_tab_seq += 1;
        let id = DocumentTabId::Sql(format!("sql-{seq}-{}", uuid::Uuid::new_v4().simple()));
        let resolved_schema = self.resolve_new_sql_tab_schema(connection_id, schema);
        let tab = DocumentTab {
            id: id.clone(),
            title: title.unwrap_or_else(|| format_sql_tab_title(seq, self.locale)),
            connection_id,
            execution_schema: resolved_schema,
            dirty: false,
            initial_sql: initial_sql.map(Arc::from),
        };
        self.open_or_activate_tab(tab, cx);
        id
    }

    pub fn activate_tab(&mut self, id: &DocumentTabId, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.tabs.iter().find(|t| &t.id == id).map(|t| t.id.clone()) {
            let prev_active = self.active_tab_id.clone();
            self.active_tab_id = Some(tab_id.clone());
            self.sync_chrome_for_active_tab(prev_active.as_ref());
            self.sync_editor_cursor_entity(cx);
            self.persist_preferences();
            cx.emit(WorkbenchEvent::ActivateTab(tab_id));
            self.after_active_tab_changed(cx);
            cx.notify();
        }
    }

    pub fn is_tab_pinned(&self, id: &DocumentTabId) -> bool {
        self.pinned_tab_ids.contains(id)
    }

    pub fn toggle_pin_tab(&mut self, id: &DocumentTabId, cx: &mut Context<Self>) {
        let Some(pos) = self.tabs.iter().position(|t| &t.id == id) else {
            return;
        };
        if !self.pinned_tab_ids.remove(id) {
            self.pinned_tab_ids.insert(id.clone());
            // Move pinned tab right after existing pinned tabs
            let tab = self.tabs.remove(pos);
            let insert_at = self
                .tabs
                .iter()
                .take_while(|t| self.pinned_tab_ids.contains(&t.id))
                .count();
            self.tabs.insert(insert_at, tab);
        } else {
            // Move unpinned tab right after remaining pinned tabs
            let tab = self.tabs.remove(pos);
            let insert_at = self
                .tabs
                .iter()
                .take_while(|t| self.pinned_tab_ids.contains(&t.id))
                .count();
            self.tabs.insert(insert_at, tab);
        }
        self.persist_preferences();
        cx.notify();
    }

    pub fn ensure_editor_cursor_entity(
        &mut self,
        cx: &mut gpui_kit::App,
    ) -> gpui_kit::Entity<EditorCursorModel> {
        use gpui_kit::AppContext as _;
        if let Some(ref existing) = self.editor_cursor_entity {
            return existing.clone();
        }
        let initial = self.editor_cursor.clone();
        let ent = cx.new(|_| EditorCursorModel(initial));
        self.editor_cursor_entity = Some(ent.clone());
        ent
    }

    pub fn set_editor_cursor(
        &mut self,
        cursor: Option<EditorCursorStatus>,
        cx: &mut Context<Self>,
    ) {
        if self.editor_cursor != cursor {
            self.editor_cursor = cursor.clone();
            if let Some(ent) = self.editor_cursor_entity.clone() {
                ent.update(cx, |m, cx| {
                    m.0 = cursor;
                    cx.notify();
                });
            } else {
                cx.notify();
            }
        }
    }

    pub fn set_active_tx_badge(&mut self, badge: Option<ActiveTxStatus>, cx: &mut Context<Self>) {
        if self.active_tx_badge != badge {
            self.active_tx_badge = badge;
            cx.notify();
        }
    }

    fn trim_explorer_columns_cache(&mut self, keep_key: &TableColumnCacheKey) {
        const MAX_CACHED_TABLES: usize = 256;
        if self.explorer_table_columns.len() <= MAX_CACHED_TABLES {
            return;
        }
        let active_cid = self.active_connection_id;
        if let Some(victim) = self
            .explorer_table_columns
            .keys()
            .find(|k| *k != keep_key && Some(k.connection_id) != active_cid)
            .or_else(|| self.explorer_table_columns.keys().find(|k| *k != keep_key))
            .cloned()
        {
            self.explorer_table_columns.remove(&victim);
        }
    }

    pub fn set_explorer_table_columns_loading(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: &str,
        cx: &mut Context<Self>,
    ) {
        let key = TableColumnCacheKey::new(connection_id, schema, table);
        self.trim_explorer_columns_cache(&key);
        let entry = self.explorer_table_columns.entry(key).or_default();
        entry.loading = true;
        entry.error = None;
        self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);
        cx.notify();
    }

    pub fn set_explorer_table_columns(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: &str,
        columns: Vec<ExplorerColumnItem>,
        cx: &mut Context<Self>,
    ) {
        let key = TableColumnCacheKey::new(connection_id, schema, table);
        self.trim_explorer_columns_cache(&key);
        self.explorer_table_columns.insert(
            key,
            TableColumnsEntry {
                loading: false,
                error: None,
                columns,
            },
        );
        self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);
        cx.notify();
    }

    pub fn set_explorer_table_columns_error(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: &str,
        error: String,
        cx: &mut Context<Self>,
    ) {
        let key = TableColumnCacheKey::new(connection_id, schema, table);
        self.trim_explorer_columns_cache(&key);
        self.explorer_table_columns.insert(
            key,
            TableColumnsEntry {
                loading: false,
                error: Some(error),
                columns: Vec::new(),
            },
        );
        self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);
        cx.notify();
    }

    pub fn invalidate_explorer_columns_for_connection(&mut self, connection_id: i64) {
        self.explorer_table_columns
            .retain(|k, _| k.connection_id != connection_id);
        self.explorer_columns_revision = self.explorer_columns_revision.wrapping_add(1);
    }

    pub fn activate_tab_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.get(index).map(|t| t.id.clone()) {
            self.activate_tab(&id, cx);
        }
    }

    /// Pure tab-closing transition returning emitted events (`CloseTab` + optional `ActivateTab`).
    /// Prefers the nearest same-connection neighbor when closing a connection-scoped tab, and
    /// immediately clears cursor / transaction badge / stale status when switching away from SQL.
    pub fn apply_close_tab(&mut self, id: &DocumentTabId) -> Vec<WorkbenchEvent> {
        let Some(pos) = self.tabs.iter().position(|t| &t.id == id) else {
            return Vec::new();
        };
        let prev_active = self.active_tab_id.clone();
        let removed = self.tabs.remove(pos);
        self.pinned_tab_ids.remove(id);
        self.saved_sql_baselines.remove(id);
        self.tab_statuses.remove(id);
        self.running_tab_guards.remove(id);
        if matches!(removed.id, DocumentTabId::Management) {
            self.management_open = false;
        } else if !matches!(removed.id, DocumentTabId::Tool(_)) {
            self.closed_tabs.insert(0, removed.clone());
            self.closed_tabs.truncate(20);
        }

        let mut next_activated: Option<DocumentTabId> = None;
        if self.active_tab_id.as_ref() == Some(id) {
            let next_tab_id = pick_next_tab_after_close(&self.tabs, pos, &removed);
            self.active_tab_id = next_tab_id.clone();
            self.sync_chrome_for_active_tab(prev_active.as_ref());
            next_activated = next_tab_id;
        }
        self.persist_preferences();
        let mut events = vec![WorkbenchEvent::CloseTab(id.clone())];
        if let Some(next_id) = next_activated {
            events.push(WorkbenchEvent::ActivateTab(next_id));
        }
        if self.sync_management_sidebar() {
            events.push(WorkbenchEvent::ToggleExplorer);
        }
        events
    }

    pub fn close_tab(&mut self, id: &DocumentTabId, cx: &mut Context<Self>) {
        let events = self.apply_close_tab(id);
        if events.is_empty() {
            return;
        }
        self.sync_editor_cursor_entity(cx);
        for ev in events {
            cx.emit(ev);
        }
        cx.notify();
    }

    pub fn request_close_tab(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        cx.emit(WorkbenchEvent::RequestCloseTab(id));
    }

    pub fn reopen_closed_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.closed_tabs.len() {
            let mut tab = self.closed_tabs.remove(index);
            if tab.id.is_connection_scoped() && self.connection_by_id(tab.connection_id).is_none() {
                if let Some(fallback_cid) = self.active_connection_id {
                    tab.connection_id = fallback_cid;
                    tab.execution_schema = self.connection_by_id(fallback_cid).and_then(|c| {
                        let schemas = self.connection_schema_names(fallback_cid);
                        resolve_effective_default_schema(c, schemas)
                    });
                } else {
                    self.persist_preferences();
                    cx.notify();
                    return;
                }
            }
            self.persist_preferences();
            self.open_or_activate_tab(tab, cx);
        }
    }

    pub fn set_tab_dirty(&mut self, id: &DocumentTabId, dirty: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| tab_id_matches_for_dirty(&t.id, id))
            && tab.dirty != dirty
        {
            tab.dirty = dirty;
            cx.notify();
        }
    }

    /// Pure internal helper for renaming or canonicalizing an `ObjectDetail` tab identity.
    /// Synchronizes `tabs` (including `title` and `dirty`), `active_tab_id`, `pinned_tab_ids`,
    /// `tab_statuses`, `running_tab_guards`, and `closed_tabs`. If a tab with `new_name` already
    /// exists (e.g. Oracle lowercase jump colliding with an already-open uppercase tab), merges
    /// into the existing canonical tab cleanly.
    fn apply_rekey_object_detail_tab_inner(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        old_name: &str,
        new_name: &str,
    ) -> Vec<WorkbenchEvent> {
        let trimmed_new = new_name.trim();
        if trimmed_new.is_empty() || old_name == trimmed_new {
            return Vec::new();
        }
        let target_sc = normalize_schema_key(schema);
        let find_detail = |tabs: &[DocumentTab], want_name: &str, exact: bool| -> Option<usize> {
            tabs.iter().position(|t| match &t.id {
                DocumentTabId::ObjectDetail {
                    connection_id,
                    schema: sc,
                    name,
                    ..
                } => {
                    *connection_id == conn_id
                        && normalize_schema_key(sc.as_deref()) == target_sc
                        && if exact {
                            name == want_name
                        } else {
                            name.eq_ignore_ascii_case(want_name)
                        }
                }
                _ => false,
            })
        };

        let old_pos = find_detail(&self.tabs, old_name, true)
            .or_else(|| find_detail(&self.tabs, old_name, false));
        let Some(old_pos) = old_pos else {
            return Vec::new();
        };

        let old_id = self.tabs[old_pos].id.clone();
        let (old_schema, old_obj_type) = match &old_id {
            DocumentTabId::ObjectDetail {
                schema: sc,
                object_type,
                ..
            } => (sc.clone(), object_type.clone()),
            _ => return Vec::new(),
        };
        let new_id = DocumentTabId::ObjectDetail {
            connection_id: conn_id,
            schema: old_schema,
            name: trimmed_new.to_string(),
            object_type: old_obj_type,
        };
        if old_id == new_id {
            return Vec::new();
        }

        // Check if another tab already holds the canonical target name.
        let existing_pos = self.tabs.iter().enumerate().position(|(ix, t)| {
            ix != old_pos
                && matches!(
                    &t.id,
                    DocumentTabId::ObjectDetail {
                        connection_id,
                        schema: sc,
                        name,
                        ..
                    } if *connection_id == conn_id
                        && normalize_schema_key(sc.as_deref()) == target_sc
                        && name == trimmed_new
                )
        });

        if let Some(raw_existing_pos) = existing_pos {
            let removed = self.tabs.remove(old_pos);
            let keep_pos = if old_pos < raw_existing_pos {
                raw_existing_pos - 1
            } else {
                raw_existing_pos
            };
            let existing_id = self.tabs[keep_pos].id.clone();
            self.tabs[keep_pos].dirty |= removed.dirty;
            if self.pinned_tab_ids.remove(&old_id) {
                self.pinned_tab_ids.insert(existing_id.clone());
            }
            if let Some(old_guards) = self.running_tab_guards.remove(&old_id) {
                self.running_tab_guards
                    .entry(existing_id.clone())
                    .or_default()
                    .extend(old_guards);
            }
            self.tab_statuses.remove(&old_id);
            self.closed_tabs.retain(|t| t.id != old_id);

            let mut events = vec![WorkbenchEvent::CloseTab(old_id.clone())];
            if self.active_tab_id.as_ref() == Some(&old_id) {
                self.active_tab_id = Some(existing_id.clone());
                self.status = self
                    .tab_statuses
                    .get(&existing_id)
                    .cloned()
                    .unwrap_or_else(|| self.default_ready_status());
                events.push(WorkbenchEvent::ActivateTab(existing_id));
            }
            return events;
        }

        // In-place rekey preserving dirty state, pinned state, status, guards, and active tab.
        self.tabs[old_pos].id = new_id.clone();
        self.tabs[old_pos].title = format_table_structure_tab_title(trimmed_new, self.locale);
        if self.active_tab_id.as_ref() == Some(&old_id) {
            self.active_tab_id = Some(new_id.clone());
        }
        if self.pinned_tab_ids.remove(&old_id) {
            self.pinned_tab_ids.insert(new_id.clone());
        }
        if let Some(st) = self.tab_statuses.remove(&old_id) {
            self.tab_statuses.insert(new_id.clone(), st);
        }
        if let Some(guards) = self.running_tab_guards.remove(&old_id) {
            self.running_tab_guards.insert(new_id.clone(), guards);
        }
        for closed in &mut self.closed_tabs {
            if closed.id == old_id {
                closed.id = new_id.clone();
                closed.title = format_table_structure_tab_title(trimmed_new, self.locale);
            }
        }
        vec![WorkbenchEvent::TabIdChanged { old_id, new_id }]
    }

    /// Pure rename of an open `ObjectDetail` tab (e.g. after `ALTER TABLE RENAME`).
    pub fn apply_rename_object_detail_tab(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        old_name: &str,
        new_name: &str,
    ) -> Vec<WorkbenchEvent> {
        self.apply_rekey_object_detail_tab_inner(conn_id, schema, old_name, new_name)
    }

    /// Rename an open `ObjectDetail` tab and synchronize `tabs`, `active_tab_id`, `pinned_tab_ids`,
    /// dirty state, status summary, and running close-guards. Emits `TabIdChanged` (or `CloseTab` +
    /// `ActivateTab` if merged with an already-open tab of the target name).
    pub fn rename_object_detail_tab(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        old_name: &str,
        new_name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let events = self.apply_rename_object_detail_tab(conn_id, schema, old_name, new_name);
        if events.is_empty() {
            return false;
        }
        for ev in events {
            cx.emit(ev);
        }
        cx.notify();
        true
    }

    /// Pure canonical rekey of an `ObjectDetail` tab (e.g. Oracle lowercase `"users"` -> canonical
    /// `"USERS"` returned by metadata), deduplicating if the canonical tab is already open.
    pub fn apply_rekey_object_detail_tab(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        old_name: &str,
        canonical_name: &str,
    ) -> Vec<WorkbenchEvent> {
        self.apply_rekey_object_detail_tab_inner(conn_id, schema, old_name, canonical_name)
    }

    /// Canonicalize an open `ObjectDetail` tab key (e.g. Oracle lowercase jump -> canonical case)
    /// and deduplicate against an already-open canonical tab if present.
    pub fn rekey_object_detail_tab(
        &mut self,
        conn_id: i64,
        schema: Option<&str>,
        old_name: &str,
        canonical_name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let events = self.apply_rekey_object_detail_tab(conn_id, schema, old_name, canonical_name);
        if events.is_empty() {
            return false;
        }
        for ev in events {
            cx.emit(ev);
        }
        cx.notify();
        true
    }

    /// Pure SQL content update returning `true` if state changed.
    pub fn apply_sql_tab_content(&mut self, id: &DocumentTabId, sql: String) -> bool {
        self.record_sql_buffer(id, sql)
    }

    /// Keep the SQL buffer in the persisted session model without marking an
    /// untouched empty tab dirty. Dirty state is evaluated against the tab's
    /// saved/persisted baseline and clears automatically when emptied or saved.
    pub fn update_sql_tab_content(
        &mut self,
        id: &DocumentTabId,
        sql: String,
        cx: &mut Context<Self>,
    ) {
        let (changed, dirty_flipped) = self.record_sql_buffer_with_dirty(id, sql);
        if changed {
            // 替换任务会取消上一个计时器，所有编辑器共享同一次后台防抖会话写入（不阻塞 UI 主线程）。
            if self.prefs_persist_enabled {
                self.session_save_task = Some(cx.spawn(async move |state, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(350))
                        .await;
                    let _ = state.update(cx, |state, cx| {
                        state.persist_sql_session_async();
                        state.schedule_preferences_save(cx);
                    });
                }));
            }
            if dirty_flipped {
                cx.notify();
            }
        }
    }

    /// Pure save baseline update returning `true` if the tab exists.
    pub fn apply_mark_sql_tab_saved(&mut self, id: &DocumentTabId) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == id) else {
            return false;
        };
        let saved_sql = tab.initial_sql.as_deref().unwrap_or_default().to_string();
        self.saved_sql_baselines.insert(id.clone(), saved_sql);
        tab.dirty = false;
        self.persist_preferences();
        true
    }

    /// Mark the current SQL tab draft as saved/persisted, updating its dirty
    /// baseline and clearing the dirty flag.
    pub fn mark_sql_tab_saved(&mut self, id: &DocumentTabId, cx: &mut Context<Self>) {
        if self.apply_mark_sql_tab_saved(id) {
            cx.notify();
        }
    }

    fn record_sql_buffer(&mut self, id: &DocumentTabId, sql: String) -> bool {
        self.record_sql_buffer_with_dirty(id, sql).0
    }

    fn record_sql_buffer_with_dirty(&mut self, id: &DocumentTabId, sql: String) -> (bool, bool) {
        let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == id) else {
            return (false, false);
        };
        if !matches!(
            tab.id,
            DocumentTabId::Sql(_) | DocumentTabId::CommandWindow(_)
        ) {
            return (false, false);
        }
        let current = tab.initial_sql.as_deref().unwrap_or("");
        if current == sql.as_str() {
            return (false, false);
        }
        let baseline = self
            .saved_sql_baselines
            .get(id)
            .map(String::as_str)
            .unwrap_or("");
        let was_dirty = tab.dirty;
        let is_dirty = !sql.is_empty() && sql.as_str() != baseline;
        tab.initial_sql = if sql.is_empty() {
            None
        } else {
            Some(Arc::from(sql))
        };
        tab.dirty = is_dirty;
        self.session_save_pending.set(true);
        (true, was_dirty != is_dirty)
    }

    /// 非阻塞触发 SQL 草稿会话后台写入（供编辑防抖定时器调用）。
    fn persist_sql_session_async(&self) {
        if self.session_save_pending.get() {
            self.persist_preferences();
        }
    }

    /// 同步刷盘 SQL 会话及任何待落盘的后台偏好快照（供窗口隐藏/关闭/退出与 `Drop` 使用）。
    pub fn flush_sql_session(&self) {
        if self.session_save_pending.get() || self.prefs_dirty.get() {
            self.flush_preferences_sync();
        }
    }

    pub fn set_tab_execution_schema(
        &mut self,
        id: &DocumentTabId,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| &t.id == id) {
            tab.execution_schema = schema.clone();
            self.persist_preferences();
            cx.emit(WorkbenchEvent::SelectTabSchema {
                tab_id: id.clone(),
                schema,
            });
            cx.notify();
        }
    }

    /// Pure tab connection update returning the emitted event when the tab exists.
    pub fn apply_set_tab_connection(
        &mut self,
        id: &DocumentTabId,
        connection_id: i64,
        schema: Option<String>,
    ) -> Option<WorkbenchEvent> {
        let resolved_schema = schema.or_else(|| {
            self.connection_by_id(connection_id).and_then(|c| {
                let schemas = self.connection_schema_names(connection_id);
                resolve_effective_default_schema(c, schemas)
            })
        });
        let tab = self.tabs.iter_mut().find(|t| &t.id == id)?;
        tab.connection_id = connection_id;
        tab.execution_schema = resolved_schema.clone();
        self.persist_preferences();
        Some(WorkbenchEvent::SelectTabConnection {
            tab_id: id.clone(),
            connection_id,
            schema: resolved_schema,
        })
    }

    pub fn set_tab_connection(
        &mut self,
        id: &DocumentTabId,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ev) = self.apply_set_tab_connection(id, connection_id, schema) {
            cx.emit(ev);
            cx.notify();
        }
    }

    pub fn record_recent_object(&mut self, obj: ObjectRef, cx: &mut Context<Self>) {
        self.recent_objects.retain(|o| o != &obj);
        self.recent_objects.insert(0, obj);
        self.recent_objects.truncate(MAX_RECENT_OBJECTS);
        self.persist_preferences();
        cx.notify();
    }

    pub fn toggle_favorite_object(&mut self, obj: ObjectRef, cx: &mut Context<Self>) {
        if let Some(pos) = self.favorite_objects.iter().position(|o| o == &obj) {
            self.favorite_objects.remove(pos);
        } else {
            self.favorite_objects.insert(0, obj);
        }
        self.favorites_revision = self.favorites_revision.wrapping_add(1);
        self.persist_preferences();
        cx.notify();
    }

    pub fn record_recent_command(&mut self, command_id: impl Into<String>, cx: &mut Context<Self>) {
        let id = command_id.into();
        self.recent_commands.retain(|c| c != &id);
        self.recent_commands.insert(0, id);
        self.recent_commands.truncate(MAX_RECENT_COMMANDS);
        self.persist_preferences();
        cx.notify();
    }

    /// 更新底部状态栏的瞬态操作提示，不自动写入右下角通知中心或累加未读角标。
    /// 后台长任务、导出文件回执与错误统一经 `push_notification` / `push_error` 显式投递。
    pub fn set_status(&mut self, status: WorkspaceStatus, cx: &mut Context<Self>) {
        self.status = status;
        cx.notify();
    }

    /// Pure per-tab status update: stores `status` for `tab_id`, and immediately updates the
    /// visible status bar only when `tab_id` is the active tab. Returns `true` when the active
    /// status bar changed.
    pub fn apply_set_tab_status(
        &mut self,
        tab_id: &DocumentTabId,
        status: WorkspaceStatus,
    ) -> bool {
        if !self.tabs.iter().any(|t| &t.id == tab_id) {
            return false;
        }
        self.tab_statuses.insert(tab_id.clone(), status.clone());
        if self.active_tab_id.as_ref() == Some(tab_id) {
            self.status = status;
            true
        } else {
            false
        }
    }

    /// Record a tab-scoped status summary (rows / latency / object stats) so switching back to a
    /// cached tab automatically restores its own summary and never leaks another tab's summary.
    pub fn set_tab_status(
        &mut self,
        tab_id: &DocumentTabId,
        status: WorkspaceStatus,
        cx: &mut Context<Self>,
    ) {
        if self.apply_set_tab_status(tab_id, status) {
            cx.notify();
        }
    }

    /// Clear any cached status summary for `tab_id`; if active, resets the status bar to Ready.
    pub fn clear_tab_status(&mut self, tab_id: &DocumentTabId, cx: &mut Context<Self>) {
        self.tab_statuses.remove(tab_id);
        if self.active_tab_id.as_ref() == Some(tab_id) {
            self.reset_status_to_ready(cx);
        }
    }

    /// Read the cached status summary for `tab_id`, if any.
    pub fn tab_status(&self, tab_id: &DocumentTabId) -> Option<&WorkspaceStatus> {
        self.tab_statuses.get(tab_id)
    }

    /// Immediately reset the global status bar summary back to Ready.
    pub fn reset_status_to_ready(&mut self, cx: &mut Context<Self>) {
        let ready = self.default_ready_status();
        if self.status != ready {
            self.status = ready;
            cx.notify();
        }
    }

    fn record_notification_internal(
        &mut self,
        kind: NotificationKind,
        source: impl Into<String>,
        code: Option<String>,
        message: String,
        action_path: Option<String>,
    ) {
        self.notifications.insert(
            0,
            NotificationEntry {
                id: uuid::Uuid::new_v4().to_string(),
                timestamp: Utc::now().format("%H:%M:%S").to_string(),
                kind,
                source: source.into(),
                code,
                message,
                action_path,
            },
        );
        self.notifications.truncate(100);
        if !self.bg_tasks_open {
            self.unread_notifications = self.unread_notifications.saturating_add(1).min(99);
        }
    }

    pub fn push_notification(
        &mut self,
        kind: NotificationKind,
        source: impl Into<String>,
        message: impl Into<String>,
        action_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let msg = message.into();
        self.record_notification_internal(kind, source, None, msg.clone(), action_path);
        let status_kind = match kind {
            NotificationKind::Error => StatusKind::Error,
            NotificationKind::Success => StatusKind::Success,
            NotificationKind::Info | NotificationKind::Warning => StatusKind::Info,
        };
        self.status = WorkspaceStatus {
            kind: status_kind,
            text: msg,
            detail: None,
        };
        cx.notify();
    }

    pub fn open_notification_center(&mut self, tab: NotificationTab, cx: &mut Context<Self>) {
        self.notification_tab = tab;
        self.bg_tasks_open = true;
        self.unread_notifications = 0;
        cx.notify();
    }

    pub fn toggle_notification_center(&mut self, cx: &mut Context<Self>) {
        self.bg_tasks_open = !self.bg_tasks_open;
        if self.bg_tasks_open {
            self.unread_notifications = 0;
        }
        cx.notify();
    }

    pub fn set_notification_tab(&mut self, tab: NotificationTab, cx: &mut Context<Self>) {
        self.notification_tab = tab;
        cx.notify();
    }

    pub fn clear_notifications(&mut self, tab: NotificationTab, cx: &mut Context<Self>) {
        match tab {
            NotificationTab::Errors => {
                self.error_logs.clear();
                self.notifications
                    .retain(|n| n.kind != NotificationKind::Error);
            }
            NotificationTab::System => {
                self.notifications
                    .retain(|n| n.kind == NotificationKind::Error);
            }
            NotificationTab::All | NotificationTab::Tasks => {
                self.error_logs.clear();
                self.notifications.clear();
            }
        }
        self.unread_notifications = 0;
        cx.notify();
    }

    pub fn push_error(
        &mut self,
        source: impl Into<String>,
        code: Option<String>,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let src = source.into();
        let msg = message.into();
        let ts = Utc::now().format("%H:%M:%S").to_string();
        let id = uuid::Uuid::new_v4().to_string();
        self.error_logs.insert(
            0,
            ErrorLogEntry {
                id: id.clone(),
                timestamp: ts.clone(),
                source: src.clone(),
                code: code.clone(),
                message: msg.clone(),
            },
        );
        self.error_logs.truncate(100);
        self.notifications.insert(
            0,
            NotificationEntry {
                id,
                timestamp: ts,
                kind: NotificationKind::Error,
                source: src,
                code,
                message: msg.clone(),
                action_path: None,
            },
        );
        self.notifications.truncate(100);
        if !self.bg_tasks_open {
            self.unread_notifications = self.unread_notifications.saturating_add(1).min(99);
        }
        self.status = WorkspaceStatus {
            kind: StatusKind::Error,
            text: msg,
            detail: None,
        };
        cx.notify();
    }

    /// Resolve the initial directory for interactive "Save As" export dialogs:
    /// last remembered user export directory (if it still exists) -> `~/Downloads` -> OS temp dir.
    pub fn default_export_dir(&self) -> PathBuf {
        #[cfg(target_family = "wasm")]
        {
            self.last_export_dir.clone().unwrap_or_default()
        }
        #[cfg(not(target_family = "wasm"))]
        {
            if let Some(ref saved) = self.last_export_dir
                && saved.is_dir()
            {
                return saved.clone();
            }
            let home_dir = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            home_dir
                .as_ref()
                .map(|h| h.join("Downloads"))
                .filter(|p| p.is_dir())
                .or(home_dir)
                .unwrap_or_else(std::env::temp_dir)
        }
    }

    /// Remember the parent directory of the user's chosen export file path across sessions.
    pub fn remember_export_dir(&mut self, path: &Path, cx: &mut Context<Self>) {
        let dir = if path.is_dir() {
            Some(path.to_path_buf())
        } else {
            path.parent().map(Path::to_path_buf)
        };
        if let Some(d) = dir
            && self.last_export_dir.as_ref() != Some(&d)
        {
            self.last_export_dir = Some(d);
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn cell_viewer_seq(&self) -> u64 {
        self.cell_viewer_seq
    }

    pub fn open_cell_viewer(&mut self, req: CellViewerRequest, cx: &mut Context<Self>) {
        self.cell_viewer_seq = self.cell_viewer_seq.wrapping_add(1);
        self.cell_viewer = Some(req);
        cx.notify();
    }

    pub fn close_cell_viewer(&mut self, cx: &mut Context<Self>) {
        if self.cell_viewer.take().is_some() {
            self.cell_viewer_seq = self.cell_viewer_seq.wrapping_add(1);
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        }
    }

    pub fn ensure_header_dock_entity(
        &mut self,
        cx: &mut gpui_kit::App,
    ) -> gpui_kit::Entity<HeaderDockModel> {
        use gpui_kit::AppContext as _;
        if let Some(ref existing) = self.header_dock_entity {
            return existing.clone();
        }
        let initial = HeaderDockModel {
            dock: self.header_dock.clone(),
            badge_tone: self.header_dock_badge_tone,
            menus: self.header_dock_menus.clone(),
        };
        let ent = cx.new(|_| initial);
        self.header_dock_entity = Some(ent.clone());
        ent
    }

    fn notify_header_dock_updated(&mut self, cx: &mut Context<Self>) {
        self.header_dock_revision = self.header_dock_revision.wrapping_add(1);
        if let Some(ent) = self.header_dock_entity.clone() {
            let next = HeaderDockModel {
                dock: self.header_dock.clone(),
                badge_tone: self.header_dock_badge_tone,
                menus: self.header_dock_menus.clone(),
            };
            ent.update(cx, |m, cx| {
                if *m != next {
                    *m = next;
                    cx.notify();
                }
            });
        } else {
            cx.notify();
        }
    }

    /// Register or unregister a view-local blocking modal/drawer by stable key (e.g.
    /// `"sql-params:<tab_id>"`, `"sql-export:<tab_id>"`, `"table-lifecycle"`).
    /// Idempotent: repeated calls with the same key never double-count or underflow.
    pub fn set_local_modal_active(&mut self, key: impl Into<String>, active: bool) -> bool {
        let key = key.into();
        if active {
            self.active_local_overlays.insert(key)
        } else {
            self.active_local_overlays.remove(&key)
        }
    }

    /// Remove all registered view-local blocking overlays matching `prefix` (e.g. on tab close).
    pub fn clear_local_modals_with_prefix(&mut self, prefix: &str) -> usize {
        let before = self.active_local_overlays.len();
        self.active_local_overlays
            .retain(|k| !k.starts_with(prefix));
        before - self.active_local_overlays.len()
    }

    /// Clear all registered view-local blocking overlays.
    pub fn clear_local_modals(&mut self) {
        self.active_local_overlays.clear();
    }

    /// Count of currently active registered view-local blocking overlays.
    pub fn active_local_modal_count(&self) -> usize {
        self.active_local_overlays.len()
    }

    /// Returns `true` when any shell-level modal/palette/popover OR any registered view-local
    /// modal/drawer is currently open and must block underlying workbench shortcuts.
    pub fn has_blocking_overlay(&self) -> bool {
        self.pending_confirmation.is_some()
            || self.cell_viewer.is_some()
            || self.command_palette_open
            || self.object_search_open
            || self.bg_tasks_open
            || !self.active_local_overlays.is_empty()
    }

    /// Returns `true` when a non-palette modal/drawer/popover is active (used to prevent `⌘K`/`⌘P`
    /// from opening palettes over confirmations, cell viewer, or view-local dialogs).
    pub fn has_modal_blocking_palettes(&self) -> bool {
        self.pending_confirmation.is_some()
            || self.cell_viewer.is_some()
            || self.bg_tasks_open
            || !self.active_local_overlays.is_empty()
    }

    /// Register or unregister a tab-scoped running close/quit guard (e.g. running `CommandWindow`
    /// script or `SchemaObject` routine invocation). Idempotent per `(tab_id, guard_key)`.
    pub fn set_tab_running_guard(
        &mut self,
        tab_id: &DocumentTabId,
        guard_key: impl Into<String>,
        running: bool,
    ) -> bool {
        let key = guard_key.into();
        if running {
            self.running_tab_guards
                .entry(tab_id.clone())
                .or_default()
                .insert(key)
        } else if let Some(set) = self.running_tab_guards.get_mut(tab_id) {
            let removed = set.remove(&key);
            if set.is_empty() {
                self.running_tab_guards.remove(tab_id);
            }
            removed
        } else {
            false
        }
    }

    /// Remove all running close-guards for `tab_id`.
    pub fn clear_tab_running_guards(&mut self, tab_id: &DocumentTabId) -> bool {
        self.running_tab_guards.remove(tab_id).is_some()
    }

    /// Returns `true` if `tab_id` has any active running close-guard registered.
    pub fn is_tab_running_guarded(&self, tab_id: &DocumentTabId) -> bool {
        self.running_tab_guards
            .get(tab_id)
            .is_some_and(|s| !s.is_empty())
    }

    /// Count how many of `tab_ids` currently have active running close-guards registered.
    pub fn running_guarded_tab_count<'a>(
        &self,
        tab_ids: impl IntoIterator<Item = &'a DocumentTabId>,
    ) -> usize {
        tab_ids
            .into_iter()
            .filter(|id| self.is_tab_running_guarded(id))
            .count()
    }

    /// Register or unregister a global (non-tab-scoped) running close/quit guard.
    pub fn set_global_running_guard(
        &mut self,
        guard_key: impl Into<String>,
        running: bool,
    ) -> bool {
        let key = guard_key.into();
        if running {
            self.running_global_guards.insert(key)
        } else {
            self.running_global_guards.remove(&key)
        }
    }

    /// Count of active global (non-tab-scoped) running close/quit guards.
    pub fn global_running_guard_count(&self) -> usize {
        self.running_global_guards.len()
    }

    /// Returns `true` when any tab-scoped or global running close/quit guard is active.
    pub fn has_any_running_guard(&self) -> bool {
        !self.running_global_guards.is_empty()
            || self.running_tab_guards.values().any(|s| !s.is_empty())
    }
    pub fn clear_header_dock(&mut self) {
        if self.header_dock.actions.is_empty()
            && self.header_dock.badge_text.is_none()
            && self.header_dock_badge_tone == DockBadgeTone::Default
            && self.header_dock_menus.is_empty()
        {
            return;
        }
        self.header_dock = HeaderDockState::default();
        self.header_dock_badge_tone = DockBadgeTone::Default;
        self.header_dock_menus.clear();
        self.header_dock_revision = self.header_dock_revision.wrapping_add(1);
    }

    pub fn set_header_dock(&mut self, dock: HeaderDockState, cx: &mut Context<Self>) {
        if self.header_dock == dock
            && self.header_dock_badge_tone == DockBadgeTone::Default
            && self.header_dock_menus.is_empty()
        {
            return;
        }
        self.header_dock = dock;
        self.header_dock_badge_tone = DockBadgeTone::Default;
        self.header_dock_menus.clear();
        self.notify_header_dock_updated(cx);
    }

    pub fn set_header_dock_with_tone(
        &mut self,
        dock: HeaderDockState,
        badge_tone: DockBadgeTone,
        cx: &mut Context<Self>,
    ) {
        if self.header_dock == dock
            && self.header_dock_badge_tone == badge_tone
            && self.header_dock_menus.is_empty()
        {
            return;
        }
        self.header_dock = dock;
        self.header_dock_badge_tone = badge_tone;
        self.header_dock_menus.clear();
        self.notify_header_dock_updated(cx);
    }

    /// Atomically set [`HeaderDockState`], [`DockBadgeTone`], and per-action dropdown menus.
    pub fn set_header_dock_with_menus(
        &mut self,
        dock: HeaderDockState,
        badge_tone: DockBadgeTone,
        menus: HashMap<String, Vec<HeaderDockMenuItem>>,
        cx: &mut Context<Self>,
    ) {
        if self.header_dock == dock
            && self.header_dock_badge_tone == badge_tone
            && self.header_dock_menus == menus
        {
            return;
        }
        self.header_dock = dock;
        self.header_dock_badge_tone = badge_tone;
        self.header_dock_menus = menus;
        self.notify_header_dock_updated(cx);
    }

    pub fn set_active_sql_delimiter(&mut self, delim: impl Into<String>, cx: &mut Context<Self>) {
        let next = delim.into();
        if self.active_sql_delimiter != next {
            self.active_sql_delimiter = next;
            cx.notify();
        }
    }

    pub fn set_active_operations(&mut self, ops: ActiveOperations, cx: &mut Context<Self>) {
        self.active_operations = ops;
        cx.notify();
    }

    pub fn active_tool_section(&self, kind: WorkspaceToolKind) -> ManagementSection {
        self.tool_sections
            .get(&kind)
            .copied()
            .filter(|s| kind.sections().contains(s))
            .unwrap_or_else(|| kind.default_section())
    }

    pub fn set_tool_section(
        &mut self,
        kind: WorkspaceToolKind,
        section: ManagementSection,
        cx: &mut Context<Self>,
    ) {
        if kind.sections().contains(&section) {
            let prev = self.active_tool_section(kind);
            self.tool_sections.insert(kind, section);
            if prev != section {
                if self.active_tab_id == Some(DocumentTabId::Tool(kind)) {
                    self.set_header_dock(HeaderDockState::default(), cx);
                }
                cx.emit(WorkbenchEvent::OpenManagement(section));
            }
            cx.notify();
        }
    }

    /// Open a standalone workbench tool tab (Connections, Backups, Diagnostics, Compare,
    /// ExportTransfer, or DataSearch) parallel to SQL tabs.
    pub fn open_tool(
        &mut self,
        kind: WorkspaceToolKind,
        section: Option<ManagementSection>,
        cx: &mut Context<Self>,
    ) {
        let target_sec = section
            .filter(|s| kind.sections().contains(s))
            .unwrap_or_else(|| self.active_tool_section(kind));
        self.tool_sections.insert(kind, target_sec);
        self.clear_header_dock();
        let tab = DocumentTab {
            id: DocumentTabId::Tool(kind),
            title: kind.label_for(self.locale).to_string(),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        };
        self.open_or_activate_tab(tab, cx);
        cx.emit(WorkbenchEvent::OpenManagement(target_sec));
        cx.notify();
    }

    /// Open System Settings (`DocumentTabId::Management`) on the requested `SettingsSection`
    /// (defaults to the last active settings section, initially `SettingsSection::General`).
    pub fn open_settings(&mut self, section: Option<SettingsSection>, cx: &mut Context<Self>) {
        let target = section.unwrap_or(self.settings_section);
        self.management_open = true;
        self.settings_section = target;
        self.clear_header_dock();
        let tab = DocumentTab {
            id: DocumentTabId::Management,
            title: ShellMsg::SettingsTitle.get(self.locale).to_string(),
            connection_id: 0,
            execution_schema: None,
            dirty: false,
            initial_sql: None,
        };
        self.open_or_activate_tab(tab, cx);
        cx.emit(WorkbenchEvent::OpenManagement(ManagementSection::Mcp));
        cx.notify();
    }

    /// Route any `ManagementSection` to either its standalone workbench tool tab (`DocumentTabId::Tool`)
    /// or System Settings (`DocumentTabId::Management`).
    pub fn open_management(&mut self, section: ManagementSection, cx: &mut Context<Self>) {
        if let Some(tool_kind) = WorkspaceToolKind::from_section(section) {
            self.open_tool(tool_kind, Some(section), cx);
        } else {
            let target = match section {
                ManagementSection::Mcp => SettingsSection::Mcp,
                _ => SettingsSection::General,
            };
            self.open_settings(Some(target), cx);
        }
    }

    /// Open connection management directly on a blank "new connection" form.
    pub fn open_new_connection(&mut self, cx: &mut Context<Self>) {
        self.pending_new_connection = true;
        self.open_management(ManagementSection::Connections, cx);
    }

    pub fn close_management(&mut self, cx: &mut Context<Self>) {
        self.management_open = false;
        self.close_tab(&DocumentTabId::Management, cx);
        cx.notify();
    }

    pub fn open_command_palette(&mut self, cx: &mut Context<Self>) {
        self.object_search_open = false;
        self.command_palette_open = true;
        cx.notify();
    }

    pub fn toggle_command_palette(&mut self, cx: &mut Context<Self>) {
        if self.command_palette_open {
            self.command_palette_open = false;
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        } else {
            self.open_command_palette(cx);
        }
    }

    pub fn open_object_search(&mut self, cx: &mut Context<Self>) {
        self.command_palette_open = false;
        self.object_search_open = true;
        cx.notify();
    }

    pub fn toggle_object_search(&mut self, cx: &mut Context<Self>) {
        if self.object_search_open {
            self.object_search_open = false;
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        } else {
            self.open_object_search(cx);
        }
    }

    pub fn open_confirmation(
        &mut self,
        prompt: ConfirmationPrompt,
        reply: oneshot::Sender<Option<ConfirmationResult>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(prev) = self.pending_confirmation.take() {
            prev.resolve(None);
        }
        self.pending_confirmation = Some(PendingConfirmation::new(prompt, reply));
        cx.notify();
    }

    pub fn close_all_modals(&mut self, cx: &mut Context<Self>) {
        self.command_palette_open = false;
        self.object_search_open = false;
        self.bg_tasks_open = false;
        if self.cell_viewer.take().is_some() {
            self.cell_viewer_seq = self.cell_viewer_seq.wrapping_add(1);
        }
        if let Some(pending) = self.pending_confirmation.take() {
            pending.resolve(None);
        }
        cx.notify();
    }

    /// 将当前 `AppState` 字段同步更新到内存偏好快照并返回待写入副本。
    /// 若初始加载偏好文件失败（例如磁盘 JSON 损坏），返回 `None` 以免默认值覆盖原文件。
    fn build_preferences_snapshot(&self) -> Option<UserPreferences> {
        if !self.prefs_load_ok || !self.prefs_persist_enabled {
            return None;
        }
        let mut prefs = self.prefs_cache.borrow_mut();
        prefs.theme = if self.theme_follow_system {
            "system".to_string()
        } else {
            self.theme_mode.as_str().to_string()
        };
        prefs.explorer_collapsed = self.preferred_explorer_collapsed();
        prefs.explorer_width = self.explorer_width;
        prefs.selected_connection_id = self.active_connection_id;
        prefs.favorite_connection_ids = self.favorite_connection_ids.iter().copied().collect();
        prefs.favorite_objects = self.favorite_objects.clone();
        prefs.recent_objects = self.recent_objects.clone();
        prefs.recent_commands = self.recent_commands.clone();
        prefs.last_export_dir = self
            .last_export_dir
            .as_ref()
            .map(|p| p.display().to_string());
        prefs.language = self.language.clone();
        prefs.editor_font_family = self.editor_font_family.clone();
        prefs.editor_font_size = self.editor_font_size;
        prefs.auto_check_updates = self.auto_check_updates;
        prefs.sql_page_size = self.sql_page_size;
        prefs.result_copy_format = self.result_copy_format.clone();
        prefs.sql_format = self.sql_format;
        prefs.custom_shortcuts = self.custom_shortcuts.clone();
        prefs.sql_session_tabs = self
            .tabs
            .iter()
            .filter_map(|t| {
                let encoded_id = encode_persisted_session_tab_id(&t.id)?;
                Some(SqlSessionTab {
                    id: encoded_id,
                    title: t.title.clone(),
                    connection_id: Some(t.connection_id),
                    schema_name: t.execution_schema.clone(),
                    sql: t.initial_sql.as_deref().unwrap_or_default().to_string(),
                    pinned: self.pinned_tab_ids.contains(&t.id),
                })
            })
            .collect();
        prefs.active_sql_tab_id = self
            .active_tab_id
            .as_ref()
            .and_then(encode_persisted_session_tab_id);
        prefs.recently_closed_tabs = self
            .closed_tabs
            .iter()
            .filter_map(|t| {
                let encoded_id = encode_persisted_session_tab_id(&t.id)?;
                Some(SqlSessionTab {
                    id: encoded_id,
                    title: t.title.clone(),
                    connection_id: Some(t.connection_id),
                    schema_name: t.execution_schema.clone(),
                    sql: t.initial_sql.as_deref().unwrap_or_default().to_string(),
                    pinned: false,
                })
            })
            .take(MAX_RECENTLY_CLOSED_TABS)
            .collect();
        Some(prefs.clone())
    }

    /// 非阻塞标记偏好脏状态并刷新内存快照；若已挂载 GPUI autosave，将在 250ms 防抖后通过
    /// `client.preferences().save(snapshot)` 异步持久化（跨桌面与 Web 零 OS 线程）。
    pub fn persist_preferences(&self) {
        if !self.prefs_persist_enabled || !self.prefs_load_ok {
            return;
        }
        if self.build_preferences_snapshot().is_none() {
            return;
        }
        self.prefs_scheduled_gen
            .set(self.prefs_scheduled_gen.get().saturating_add(1));
        self.prefs_dirty.set(true);
        self.session_save_pending.set(false);
        self.explorer_width_dirty.set(false);
    }

    /// 在 GPUI 上下文中触发/重置 250ms 防抖异步偏好保存任务（每次新变更自动取消旧定时器）。
    pub fn schedule_preferences_save(&mut self, cx: &mut Context<Self>) {
        if !self.prefs_persist_enabled || !self.prefs_load_ok || !self.prefs_dirty.get() {
            return;
        }
        let target_gen = self.prefs_scheduled_gen.get();
        if self.prefs_flushed_gen.get() >= target_gen || self.prefs_task_gen.get() == target_gen {
            return;
        }
        self.prefs_task_gen.set(target_gen);
        let client = self.client.clone();
        self.prefs_save_task = Some(cx.spawn(async move |state, cx| {
            cx.background_executor().timer(PREFS_SAVE_DEBOUNCE).await;
            let snapshot = state
                .read_with(cx, |s, _| {
                    if s.prefs_flushed_gen.get() >= target_gen {
                        None
                    } else {
                        s.build_preferences_snapshot()
                    }
                })
                .ok()
                .flatten();
            if let Some(snapshot) = snapshot
                && client.preferences().save(snapshot).await.is_ok()
            {
                let _ = state.update(cx, |s, _| {
                    s.prefs_flushed_gen
                        .set(s.prefs_flushed_gen.get().max(target_gen));
                    if s.prefs_flushed_gen.get() >= s.prefs_scheduled_gen.get() {
                        s.prefs_dirty.set(false);
                    }
                    s.prefs_write_count
                        .set(s.prefs_write_count.get().saturating_add(1));
                });
            }
        }));
    }

    /// 同步原子落盘最新偏好快照：桌面端委托 `PlatformBridge::flush_preferences_sync` 保退出零丢失，
    /// Web 端无同步本地落盘能力，保留脏标记以防吞掉尚未发出的防抖异步保存。
    pub fn flush_preferences_sync(&self) {
        if !self.prefs_persist_enabled || !self.prefs_load_ok {
            return;
        }
        if !self.platform.capabilities().local_filesystem {
            return;
        }
        if !self.prefs_dirty.get()
            && !self.session_save_pending.get()
            && !self.explorer_width_dirty.get()
        {
            return;
        }
        let Some(snapshot) = self.build_preferences_snapshot() else {
            return;
        };
        if self.platform.flush_preferences_sync(&snapshot).is_ok() {
            let next_gen = self.prefs_scheduled_gen.get().saturating_add(1);
            self.prefs_scheduled_gen.set(next_gen);
            self.prefs_flushed_gen.set(next_gen);
            self.prefs_dirty.set(false);
            self.session_save_pending.set(false);
            self.explorer_width_dirty.set(false);
            self.prefs_write_count
                .set(self.prefs_write_count.get().saturating_add(1));
        }
    }

    #[cfg(test)]
    pub(crate) fn prefs_write_count(&self) -> u64 {
        self.prefs_write_count.get()
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        if self.prefs_dirty.get() || self.explorer_width_dirty.get() {
            self.flush_preferences_sync();
        } else {
            self.flush_sql_session();
        }
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod session_tests {
    use super::*;
    use zql_store::PreferencesStore;

    #[test]
    fn edits_are_coalesced_and_latest_text_survives_immediate_exit() {
        let dir = std::env::temp_dir().join(format!("zql-buffer-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));
        let id = DocumentTabId::Sql("tab-1".into());
        let mut prefs = store.load().unwrap();
        prefs.sql_session_tabs.push(SqlSessionTab {
            id: "tab-1".into(),
            title: "查询 1".into(),
            connection_id: Some(1),
            schema_name: Some("main".into()),
            sql: "SELECT 1".into(),
            pinned: true,
        });
        store.save(&prefs).unwrap();
        {
            let mut state = AppState::new_with_desktop_prefs_store(store.clone());
            assert!(!state.record_sql_buffer(&id, "SELECT 1".into()));
            assert!(!state.tabs[0].dirty);
            for n in 2..=100 {
                assert!(state.record_sql_buffer(&id, format!("SELECT {n}")));
            }
            assert_eq!(store.load().unwrap().sql_session_tabs[0].sql, "SELECT 1");
            state.flush_sql_session();
            assert_eq!(store.load().unwrap().sql_session_tabs[0].sql, "SELECT 100");
            assert!(!state.session_save_pending.get());
            assert!(state.record_sql_buffer(&id, "SELECT '你好';\n-- 未保存".into()));
            assert!(state.tabs[0].dirty);
        }
        let reloaded = AppState::new_with_desktop_prefs_store(store.clone());
        assert_eq!(reloaded.active_tab_id, Some(id));
        assert_eq!(
            reloaded.tabs[0].initial_sql.as_deref(),
            Some("SELECT '你好';\n-- 未保存")
        );
        assert!(store.load().unwrap().sql_session_tabs[0].pinned);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explicit_notifications_increment_unread_while_default_prefs_roundtrip() {
        let dir = std::env::temp_dir().join(format!("zql-prefs-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(store.clone());
        assert_eq!(state.sql_page_size, 500);
        assert_eq!(state.result_copy_format, "tsv");
        assert_eq!(state.unread_notifications, 0);

        state.sql_page_size = 200;
        state.result_copy_format = "insert".into();
        state.sql_format = SqlFormatOptions::plsql_river();
        state.persist_preferences();
        state.flush_preferences_sync();

        state.record_notification_internal(
            NotificationKind::Success,
            "导出",
            None,
            "已导出 200 行".into(),
            None,
        );
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.unread_notifications, 1);

        let reloaded = AppState::new_with_desktop_prefs_store(store);
        assert_eq!(reloaded.sql_page_size, 200);
        assert_eq!(reloaded.result_copy_format, "insert");
        assert_eq!(reloaded.sql_format, SqlFormatOptions::plsql_river());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rapid_persist_preferences_coalesces_into_single_background_write_and_flushes_cleanly() {
        let dir = std::env::temp_dir().join(format!("zql-prefs-coalesce-{}", uuid::Uuid::new_v4()));
        let store = PreferencesStore::new(dir.join("preferences.json"));
        let mut state = AppState::new_with_desktop_prefs_store(store.clone());

        for w in 220..270 {
            state.explorer_width = w as f32;
            state.persist_preferences();
        }
        // 在 250ms 防抖窗口内连续投递 50 次，合并刷盘后只需 1 次磁盘写
        state.flush_preferences_sync();
        assert_eq!(state.prefs_write_count(), 1);
        assert_eq!(store.load().unwrap().explorer_width, 269.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn schema_catalog_arc_is_shared_between_schema_catalogs_and_active_catalogs() {
        let mut state = AppState::new_noop();
        state.active_connection_id = Some(1);
        let cat = SchemaCatalog {
            active_schema: Some("public".into()),
            objects_loaded: true,
            ..Default::default()
        };
        let _ = state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(cat));

        let shared = state.schema_catalog(1, Some("public")).unwrap();
        let active = state.catalogs.get(&1).unwrap();
        assert!(
            Arc::ptr_eq(&shared, active),
            "AppState::catalogs must share Arc<SchemaCatalog> with schema_catalogs without deep clone"
        );
    }

    #[gpui_kit::test]
    fn reset_session_for_logout_clears_user_scoped_state_and_web_flush_keeps_dirty(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let web_bridge = Arc::new(NoopPlatformBridge::web(AuthMode::Local));
        let state = cx.new(|_| {
            AppState::new_with_prefs_status(
                Arc::new(NoopWorkbenchClient),
                web_bridge,
                None,
                true,
                true,
            )
        });

        state.update(cx, |s, cx| {
            s.favorite_connection_ids.insert(7);
            s.favorite_objects.push(ObjectRef {
                connection_id: 7,
                schema_name: Some("public".into()),
                object_name: "orders".into(),
                object_type: "TABLE".into(),
            });
            s.recent_objects.push(ObjectRef {
                connection_id: 7,
                schema_name: Some("public".into()),
                object_name: "users".into(),
                object_type: "TABLE".into(),
            });
            s.recent_commands.push("sql.execute".into());
            s.next_sql_tab_seq = 9;
            s.status = WorkspaceStatus {
                kind: StatusKind::Success,
                text: "200 rows".into(),
                detail: None,
            };
            s.sql_page_size = 250;
            s.persist_preferences();
            assert!(s.prefs_dirty.get());

            // Web bridge has no local filesystem: sync flush must NOT clear `prefs_dirty`.
            s.flush_preferences_sync();
            assert!(
                s.prefs_dirty.get(),
                "Web flush_preferences_sync must keep prefs_dirty so debounced PUT /api/preferences is not dropped"
            );
            assert_eq!(s.prefs_write_count(), 0);

            // Logout must wipe all user-scoped state and disable prefs writes until next remote load.
            s.reset_session_for_logout(cx);
            assert!(s.favorite_connection_ids.is_empty());
            assert!(s.favorite_objects.is_empty());
            assert!(s.recent_objects.is_empty());
            assert!(s.recent_commands.is_empty());
            assert_eq!(s.next_sql_tab_seq, 1);
            assert_eq!(s.status.kind, StatusKind::Info);
            assert!(!s.prefs_dirty.get());
            assert!(!s.prefs_load_ok);
            assert!(s.prefs_save_task.is_none());
            assert!(s.auth_state.needs_login);

            // Theme/locale tweaks on login screen after logout must not re-dirty remote prefs.
            s.toggle_theme(cx);
            assert!(
                !s.prefs_dirty.get(),
                "post-logout UI tweaks must not schedule unauthenticated PUT /api/preferences"
            );
        });
    }
}
