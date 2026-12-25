use crate::i18n::{self, AppMsg};
use crate::menus::{
    AboutZql, CheckUpdates, CloseWindow, HideApp, HideOtherApps, InstallZqlCli, MinimizeWindow,
    NewCommandWindow, OpenAuditMgmt, OpenBackupsMgmt, OpenConnectionsMgmt, OpenDataDir,
    OpenDataSearchMgmt, OpenDiagnosticsMgmt, OpenLogsDir, OpenMcpMgmt, OpenMigrationMgmt,
    OpenSchemaDiffMgmt, QuitApp, ShowAllApps, ZoomWindow, install_zql_cli_for,
    open_directory_in_os_for, parse_management_section, sync_menus,
};
use crate::runtime::DesktopShutdownHandle;
use gpui_kit::{
    App, AppContext as _, Context, CursorStyle, Entity, FocusHandle, Focusable, FontFallbacks,
    InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{Icon, tooltip::Tooltip},
    div,
    prelude::FluentBuilder as _,
    px,
};
use zql_core::i18n::{Locale, current_locale};
use zql_core::{Environment, ManagementSection, SchemaObjectKind, StatusKind, WorkspaceStatus};
use zql_engine::CompleteSchemaCatalog;
use zql_ops::{ActiveOperationItem, AppServices, BackendEvent, OperationKind};
use zql_ui_mgmt::{ManagementDrawerView, WorkspaceToolView};
use zql_ui_shell::{
    ActiveOperations, AppState, BackgroundTaskSummary, BackgroundTasksPopoverView,
    CatalogObjectItem, CellViewerModal, CommandPaletteModal, ConfirmationPrompt, DocumentTab,
    DocumentTabId, DocumentTabStripView, ExplorerColumnItem, FONT_LG, FONT_MD, FONT_SM,
    HeaderDockState, HeaderDockView, ICON_MD, NotificationTab, ObjectSearchModal, ROW_LIST,
    ResourceExplorerView, SHELL_INSET, SPACE_2XL, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    SchemaCatalog, SettingsSection, TAB_STRIP_HEIGHT, ThemeTokens, TypedConfirmationModal,
    WorkbenchEvent, WorkspaceStatusBarView, connection_avatar, connection_env_badge,
    i18n::explorer::format_table_structure_tab_title, i18n::shell::format_sql_tab_title,
    is_staging_tags, is_system_schema, kbd_chip, normalize_schema_key, readonly_badge_for,
    resolve_effective_default_schema, zql_brand_emblem,
    shortcuts::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseActiveTab, CloseModal, ExecuteScript,
        ExecuteSql, FormatSql, NewSqlTab, OpenCommandPalette, OpenManagementCenter,
        OpenObjectSearch, RefreshExplorer, SaveActiveTab, ToggleExplorer, ToggleTheme,
    },
};
use zql_ui_sql::{CommandConsoleView, SqlFileSubmitRequest, SqlWorkspaceView};
use zql_ui_table::{
    ObjectDetailWorkspaceView, SchemaObjectManagerView, TableLifecycleEvent, TableLifecycleMode,
    TableLifecyclePanel, TableWorkspaceView,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::runtime::Runtime;

/// 将引擎层 `CompleteSchemaCatalog`（`objects` + 缓存的 `schema_objects`）聚合转换为无截断共享
/// `SchemaCatalog`：零重复 `VIEW` 查库，O(N) `push_items_dedup` 去重，且始终置
/// `objects_loaded = true`、`has_more = false`、`truncated = false`。
pub(crate) fn build_schema_catalog_from_complete(
    connection_id: i64,
    active_schema: Option<String>,
    schemas: Vec<String>,
    complete: &CompleteSchemaCatalog,
) -> SchemaCatalog {
    let resolved_schema = active_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            complete
                .schema_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| {
            complete
                .objects
                .first()
                .and_then(|o| o.schema_name.clone())
        })
        .or_else(|| {
            complete
                .schema_objects
                .first()
                .and_then(|o| o.schema_name.clone())
        });

    let mut cat = SchemaCatalog {
        active_schema: resolved_schema.clone(),
        schemas,
        objects_loaded: true,
        remarks_loaded: false,
        truncated: false,
        loading: false,
        loading_more: false,
        error: None,
        page: 0,
        page_size: 0,
        total_count: 0,
        has_more: false,
        loaded_keyword: String::new(),
        ..Default::default()
    };

    let mut items = Vec::with_capacity(complete.objects.len() + complete.schema_objects.len());
    for obj in complete.objects.iter() {
        let schema = obj.schema_name.clone().or_else(|| resolved_schema.clone());
        let upper = obj.object_type.to_ascii_uppercase();
        let kind = match upper.as_str() {
            "VIEW" => Some(SchemaObjectKind::View),
            "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => Some(SchemaObjectKind::MaterializedView),
            "SEQUENCE" => Some(SchemaObjectKind::Sequence),
            "TRIGGER" => Some(SchemaObjectKind::Trigger),
            "PROCEDURE" => Some(SchemaObjectKind::Procedure),
            "FUNCTION" => Some(SchemaObjectKind::Function),
            _ => None,
        };
        items.push(CatalogObjectItem {
            connection_id,
            schema,
            name: obj.name.clone(),
            object_type: obj.object_type.clone(),
            kind,
            comment: obj.remarks.clone(),
        });
    }
    for sobj in complete.schema_objects.iter() {
        let obj_type = match sobj.kind {
            SchemaObjectKind::View => "VIEW",
            SchemaObjectKind::MaterializedView => "MATERIALIZED_VIEW",
            SchemaObjectKind::Sequence => "SEQUENCE",
            SchemaObjectKind::Trigger => "TRIGGER",
            SchemaObjectKind::Procedure => "PROCEDURE",
            SchemaObjectKind::Function => "FUNCTION",
        };
        items.push(CatalogObjectItem {
            connection_id,
            schema: sobj.schema_name.clone().or_else(|| resolved_schema.clone()),
            name: sobj.name.clone(),
            object_type: obj_type.to_string(),
            kind: Some(sobj.kind),
            comment: sobj.subtype.clone(),
        });
    }
    cat.push_items_dedup(items);
    cat.total_count = cat.loaded_count();
    cat
}

/// 仅依赖 `AppState::namespaces` 判断是否需要为连接拉取命名空间列表（绝不读取/构造空壳 `SchemaCatalog`）。
/// 未加载或上次处于 `error` 状态且当前无在途请求时返回 `true`（切页签/切连接自动重试）。
pub(crate) fn should_fetch_connection_namespaces(state: &AppState, connection_id: i64) -> bool {
    match state.connection_namespaces(connection_id) {
        None => true,
        Some(ns) => !ns.loading && ns.error.is_some(),
    }
}

/// 仅当侧栏「显示对象注释」开关打开、对应共享目录已加载对象、尚未回填注释且无在途请求时返回 `true`。
pub(crate) fn should_load_explorer_object_remarks(
    state: &AppState,
    remarks_loading_keys: &HashSet<(i64, String)>,
    connection_id: i64,
    schema: Option<&str>,
) -> bool {
    if !state.explorer_show_comments {
        return false;
    }
    let key = (connection_id, normalize_schema_key(schema));
    if remarks_loading_keys.contains(&key) {
        return false;
    }
    state
        .schema_catalog_ref(connection_id, schema)
        .is_some_and(|cat| {
            cat.objects_loaded && !cat.remarks_loaded && !cat.loading && cat.error.is_none()
        })
}

/// 查找可零查库直接复用的完整共享目录快照：
/// - `force_reload == true`（显式失效/手动刷新）时**强制返回 `None`**，跳过前端缓存短路，
///   防止并发 `SqlEditorView` 在失效窗口期内写回的旧目录阻断手动刷新；
/// - `force_reload == false`（被动切连接/切 Schema）且存在显式非空 Schema 时，返回完整就绪的共享快照。
pub(crate) fn find_reusable_cached_catalog(
    state: &AppState,
    connection_id: i64,
    requested_schema: Option<&str>,
    force_reload: bool,
) -> Option<Arc<SchemaCatalog>> {
    if force_reload {
        return None;
    }
    let req_sc = requested_schema.map(str::trim).filter(|s| !s.is_empty())?;
    let key = (connection_id, normalize_schema_key(Some(req_sc)));
    state
        .schema_catalogs
        .get(&key)
        .filter(|c| c.objects_loaded && !c.loading && c.error.is_none())
        .cloned()
}

/// 判断收到 `MetadataInvalidated { connection_id, schema }` 后是否应当刷新左侧对象树：
/// 仅当连接与左侧当前浏览连接一致，且（失效 `schema == None` 或与左侧当前浏览 Schema 规范化后匹配）时返回 `true`。
pub(crate) fn should_refresh_explorer_on_invalidation(
    active_connection_id: Option<i64>,
    explorer_schema: Option<&str>,
    active_catalog_schema: Option<&str>,
    invalidated_connection_id: i64,
    invalidated_schema: Option<&str>,
) -> bool {
    if active_connection_id != Some(invalidated_connection_id) {
        return false;
    }
    let inv_key = normalize_schema_key(invalidated_schema);
    if inv_key.is_empty() {
        return true;
    }
    let exp_key = normalize_schema_key(explorer_schema.or(active_catalog_schema));
    exp_key.is_empty() || exp_key == inv_key
}

/// Cached live GPUI view for an open workbench document tab.
enum TabView {
    Sql(Entity<SqlWorkspaceView>),
    CommandWindow(Entity<CommandConsoleView>),
    TableData(Entity<TableWorkspaceView>),
    ObjectDetail(Entity<ObjectDetailWorkspaceView>),
    SchemaObject(Entity<SchemaObjectManagerView>),
    Tool(Entity<WorkspaceToolView>),
    Management(Entity<ManagementDrawerView>),
}

#[derive(Default)]
struct CloseGuard {
    dirty: usize,
    running: usize,
    transactions: usize,
    submitting: usize,
}

impl CloseGuard {
    #[allow(dead_code)]
    fn reasons(&self) -> Vec<String> {
        self.reasons_for(current_locale())
    }

    fn reasons_for(&self, locale: Locale) -> Vec<String> {
        let mut reasons = Vec::new();
        if self.dirty > 0 {
            reasons.push(i18n::format_close_guard_dirty(self.dirty, locale));
        }
        if self.running > 0 {
            reasons.push(i18n::format_close_guard_running(self.running, locale));
        }
        if self.transactions > 0 {
            reasons.push(i18n::format_close_guard_transactions(
                self.transactions,
                locale,
            ));
        }
        if self.submitting > 0 {
            reasons.push(i18n::format_close_guard_submitting(self.submitting, locale));
        }
        reasons
    }
}

/// Resolve locale-aware CJK fallback font families injected at `WorkbenchRootView::render`
/// so Simplified and Traditional Chinese glyphs render with region-appropriate typefaces.
///
/// Note: On Linux, GPUI 0.3.0 delegates glyph fallback directly to system Fontconfig, so no
/// explicit fallback override list is injected on non-macOS/non-Windows platforms.
pub(crate) fn locale_font_fallbacks(locale: Locale) -> Option<FontFallbacks> {
    let fonts: &[&str] = match locale {
        Locale::ZhTw => {
            #[cfg(target_os = "macos")]
            {
                &["PingFang TC", "Hiragino Sans CNS"]
            }
            #[cfg(target_os = "windows")]
            {
                &["Microsoft JhengHei UI", "Microsoft JhengHei"]
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                &[]
            }
        }
        Locale::ZhCn => {
            #[cfg(target_os = "macos")]
            {
                &["PingFang SC"]
            }
            #[cfg(target_os = "windows")]
            {
                &["Microsoft YaHei UI", "Microsoft YaHei"]
            }
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            {
                &[]
            }
        }
        Locale::En => &[],
    };
    if fonts.is_empty() {
        None
    } else {
        Some(FontFallbacks::from_fonts(
            fonts.iter().map(|s| (*s).to_string()).collect(),
        ))
    }
}

/// Re-localize system-generated workbench tab titles (such as `CommandWindow`, `ObjectDetail`,
/// default generated `Sql` tabs, and visual-script tabs) when the active UI locale changes.
/// User-renamed tabs and bare database object names are left untouched.
pub(crate) fn refresh_dynamic_tab_titles(tabs: &mut [DocumentTab], locale: Locale) -> bool {
    let mut changed = false;
    for tab in tabs {
        let next_title = match &tab.id {
            DocumentTabId::CommandWindow(_) => {
                if Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == AppMsg::TabCommandWindow.get(loc))
                {
                    Some(AppMsg::TabCommandWindow.get(locale).to_string())
                } else {
                    i18n::strip_cmd_window_routine_prefix(&tab.title)
                        .map(|routine| i18n::format_cmd_window_routine_title(routine, locale))
                }
            }
            DocumentTabId::ObjectDetail { name, .. } => {
                let is_dot_structure = Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == format_table_structure_tab_title(name, loc));
                let is_parens_structure = Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == i18n::format_object_detail_parens_title(name, loc));
                if is_dot_structure {
                    Some(format_table_structure_tab_title(name, locale))
                } else if is_parens_structure {
                    Some(i18n::format_object_detail_parens_title(name, locale))
                } else {
                    None
                }
            }
            DocumentTabId::Sql(_) => {
                if Locale::ALL
                    .iter()
                    .any(|&loc| tab.title == AppMsg::VisualScriptTabTitle.get(loc))
                {
                    Some(AppMsg::VisualScriptTabTitle.get(locale).to_string())
                } else {
                    parse_default_sql_tab_seq(&tab.title)
                        .map(|seq| format_sql_tab_title(seq, locale))
                }
            }
            _ => None,
        };
        if let Some(title) = next_title
            && tab.title != title
        {
            tab.title = title;
            changed = true;
        }
    }
    changed
}

fn parse_default_sql_tab_seq(title: &str) -> Option<usize> {
    for &loc in Locale::ALL {
        let sample = format_sql_tab_title(0, loc);
        if let Some(prefix) = sample.strip_suffix('0')
            && let Some(rest) = title.strip_prefix(prefix)
            && let Ok(seq) = rest.parse::<usize>()
        {
            return Some(seq);
        }
    }
    None
}

impl TabView {
    fn render_any(&self) -> gpui_kit::AnyElement {
        match self {
            Self::Sql(v) => v.clone().into_any_element(),
            Self::CommandWindow(v) => v.clone().into_any_element(),
            Self::TableData(v) => v.clone().into_any_element(),
            Self::ObjectDetail(v) => v.clone().into_any_element(),
            Self::SchemaObject(v) => v.clone().into_any_element(),
            Self::Tool(v) => v.clone().into_any_element(),
            Self::Management(v) => v.clone().into_any_element(),
        }
    }
}

/// 跨标签页 SQL 结果集驻留内存预算（128 MiB）：超出时按 LRU 仅在内存中释放最久未访问的非活跃标签结果集，
/// 严禁将目标库业务表数据缓存至本地磁盘或 SQLite。
const MAX_CROSS_TAB_RESULT_MEMORY_BYTES: usize = 128 * 1024 * 1024;

/// 纯函数 LRU 淘汰规划器：给定 `(tab_id, last_accessed_seq, estimated_bytes, can_evict)` 列表、
/// 当前激活标签与内存预算，返回应按最久未访问顺序淘汰的非活跃标签 ID 列表。
fn select_lru_eviction_targets(
    entries: &[(DocumentTabId, u64, usize, bool)],
    active_tab: Option<&DocumentTabId>,
    budget_bytes: usize,
) -> Vec<DocumentTabId> {
    let mut total: usize = entries.iter().map(|(_, _, b, _)| *b).sum();
    if total <= budget_bytes {
        return Vec::new();
    }
    let mut candidates: Vec<(&DocumentTabId, u64, usize)> = entries
        .iter()
        .filter(|(tid, _, bytes, can_evict)| {
            *can_evict && *bytes > 0 && active_tab != Some(tid)
        })
        .map(|(tid, seq, bytes, _)| (tid, *seq, *bytes))
        .collect();
    candidates.sort_by_key(|(_, seq, _)| *seq);

    let mut targets = Vec::new();
    for (tid, _, bytes) in candidates {
        if total <= budget_bytes {
            break;
        }
        targets.push(tid.clone());
        total = total.saturating_sub(bytes);
    }
    targets
}

/// Top-level native GPUI workbench root view uniting all 11 workspace crates:
/// chrome (`zql-ui-shell`), SQL workbench (`zql-ui-sql`), table/designer/ER (`zql-ui-table`),
/// 18-section management drawer + PAT modal (`zql-ui-mgmt`), and live backend (`zql-ops`/`zql-engine`).
pub struct WorkbenchRootView {
    pub app_state: Entity<AppState>,
    services: Arc<AppServices>,
    tokio_rt: Arc<Runtime>,
    shutdown_handle: DesktopShutdownHandle,
    focus_handle: FocusHandle,

    header_dock: Entity<HeaderDockView>,
    explorer: Entity<ResourceExplorerView>,
    tab_strip: Entity<DocumentTabStripView>,
    status_bar: Entity<WorkspaceStatusBarView>,

    management_drawer: Option<Entity<ManagementDrawerView>>,
    command_palette: Option<Entity<CommandPaletteModal>>,
    object_search: Option<Entity<ObjectSearchModal>>,
    confirmation_modal: Option<Entity<TypedConfirmationModal>>,
    cell_viewer_modal: Option<Entity<CellViewerModal>>,
    bg_tasks_popover: Option<Entity<BackgroundTasksPopoverView>>,
    lifecycle_panel: Option<Entity<TableLifecyclePanel>>,
    _lifecycle_sub: Option<Subscription>,

    tab_views: HashMap<DocumentTabId, TabView>,
    sql_result_obs: HashMap<DocumentTabId, Subscription>,
    tab_access_seq: u64,
    tab_last_accessed: HashMap<DocumentTabId, u64>,
    catalog_request_seq: HashMap<i64, u64>,
    remarks_loading_keys: HashSet<(i64, String)>,
    resizing_explorer: bool,
    force_quit_confirmed: bool,
    tray_available: bool,
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    tray_handle: Option<crate::tray::TrayHandle>,
    stale_focus_candidate: Option<FocusHandle>,
    prev_overlay_open: bool,
    prev_explorer_collapsed: bool,
    prev_active_tab_id: Option<DocumentTabId>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for WorkbenchRootView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkbenchRootView {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app_state: Entity<AppState>,
        services: Arc<AppServices>,
        tokio_rt: Arc<Runtime>,
        shutdown_handle: DesktopShutdownHandle,
        server_base_url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let header_dock = cx.new(|cx| HeaderDockView::new(app_state.clone(), cx));
        let explorer = cx.new(|cx| ResourceExplorerView::new(app_state.clone(), window, cx));
        let tab_strip = cx.new(|cx| DocumentTabStripView::new(app_state.clone(), cx));
        let status_bar = cx.new(|cx| WorkspaceStatusBarView::new(app_state.clone(), cx));

        let app_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                this.handle_workbench_event(ev, window, cx);
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut view = Self {
            app_state: app_state.clone(),
            services: services.clone(),
            tokio_rt,
            shutdown_handle,
            focus_handle,
            header_dock,
            explorer,
            tab_strip,
            status_bar,
            management_drawer: None,
            command_palette: None,
            object_search: None,
            confirmation_modal: None,
            cell_viewer_modal: None,
            bg_tasks_popover: None,
            lifecycle_panel: None,
            _lifecycle_sub: None,
            tab_views: HashMap::new(),
            sql_result_obs: HashMap::new(),
            tab_access_seq: 0,
            tab_last_accessed: HashMap::new(),
            catalog_request_seq: HashMap::new(),
            remarks_loading_keys: HashSet::new(),
            resizing_explorer: false,
            force_quit_confirmed: false,
            tray_available: false,
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            tray_handle: None,
            stale_focus_candidate: None,
            prev_overlay_open: false,
            prev_explorer_collapsed: app_state.read(cx).explorer_collapsed,
            prev_active_tab_id: app_state.read(cx).active_tab_id.clone(),
            _subscriptions: vec![app_sub, app_obs],
        };

        // Display local CLI / MCP loopback URL in status bar trailing slot
        app_state.update(cx, |s, _| {
            s.trailing_status = Some(format!("MCP/CLI: {server_base_url}"));
        });

        // Load connections from Store
        view.reload_connections_from_store(cx);

        // Auto-open default `SQL 1` tab when a connection is selected and no session tabs exist
        if let Some(cid) = app_state.read(cx).active_connection_id
            && app_state.read(cx).tabs.is_empty()
        {
            let sc = app_state.read(cx).explorer_schema.clone();
            app_state.update(cx, |s, cx| {
                s.open_new_sql_tab(cid, sc, Some("SQL 1".to_string()), None, cx);
            });
        }

        // Apply optional ZQL_OPEN_MGMT=<section> override (for automated visual checks)
        if let Ok(raw) = std::env::var("ZQL_OPEN_MGMT")
            && let Some(section) = parse_management_section(&raw)
        {
            app_state.update(cx, |s, cx| s.open_management(section, cx));
        }

        // Guarantee management-page temporary sidebar collapse is synchronized for any startup path
        // (including `ZQL_OPEN_MGMT` or pre-populated management tabs) without persisting over user prefs.
        app_state.update(cx, |s, _| {
            s.sync_management_sidebar();
        });

        // 冷启动仅实例化当前激活标签页，其余恢复标签保持轻量 DocumentTab 元数据、切换时由 ensure_tab_view 懒创建。
        if let Some(active_tab) = app_state.read(cx).active_tab().cloned() {
            view.ensure_tab_view(&active_tab, window, cx);
        }
        view.prev_explorer_collapsed = app_state.read(cx).explorer_collapsed;
        view.prev_active_tab_id = app_state.read(cx).active_tab_id.clone();

        crate::visual_script::spawn_from_env(app_state.clone(), cx);

        // Initial metadata catalog load for active connection and any distinct restored tab connections
        if let Some(cid) = app_state.read(cx).active_connection_id {
            let schema = app_state.read(cx).explorer_schema.clone();
            view.refresh_catalog(cid, schema, cx);
        }
        let extra_tab_conns: Vec<i64> = {
            let s = app_state.read(cx);
            let active = s.active_connection_id;
            let mut ids = Vec::new();
            for tab in &s.tabs {
                if tab.id.is_connection_scoped()
                    && Some(tab.connection_id) != active
                    && !ids.contains(&tab.connection_id)
                {
                    ids.push(tab.connection_id);
                }
            }
            ids
        };
        for cid in extra_tab_conns {
            view.ensure_connection_namespaces(cid, cx);
        }

        // Subscribe to real-time BackendEvent::OperationsChanged from OpsHub
        view.start_backend_event_listener(cx);

        view
    }

    fn close_guard<'a>(&self, tabs: impl Iterator<Item = &'a DocumentTab>, cx: &App) -> CloseGuard {
        let mut guard = CloseGuard::default();
        for tab in tabs {
            let mut dirty = tab.dirty;
            match self.tab_views.get(&tab.id) {
                Some(TabView::Sql(view)) => {
                    let ws = view.read(cx);
                    let grid = ws.results.read(cx);
                    dirty |= grid.has_pending_edits(cx);
                    guard.submitting += usize::from(ws.transaction_changing() || grid.committing);
                    guard.transactions += usize::from(ws.active_tx.is_some());
                    guard.running += usize::from(ws.running && !ws.transaction_changing());
                }
                Some(TabView::TableData(view)) => {
                    let table = view.read(cx);
                    dirty |= table.has_pending_edits(cx);
                    guard.submitting += usize::from(table.is_committing());
                }
                _ => {}
            }
            guard.dirty += usize::from(dirty);
        }
        guard
    }

    pub fn quit_guard_reasons(&self, cx: &App) -> Vec<String> {
        let state = self.app_state.read(cx);
        let locale = state.locale();
        let mut reasons = self.close_guard(state.tabs.iter(), cx).reasons_for(locale);
        let active_ops = state.active_operations.count();
        if active_ops > 0 {
            reasons.push(i18n::format_quit_guard_active_ops(active_ops, locale));
        }
        reasons
    }

    #[allow(dead_code)]
    pub fn tray_available(&self) -> bool {
        self.tray_available
    }

    #[allow(dead_code)]
    pub fn set_tray_available(&mut self, available: bool) {
        self.tray_available = available;
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[allow(dead_code)]
    pub fn set_tray_handle(&mut self, handle: Option<crate::tray::TrayHandle>) {
        self.tray_handle = handle;
    }

    pub fn request_close_window_or_hide(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if self.tray_available {
            self.app_state.read(cx).flush_sql_session();
            #[cfg(target_os = "macos")]
            {
                let _ = window;
                cx.hide();
            }
            #[cfg(not(target_os = "macos"))]
            if let Some(w) = window {
                w.minimize_window();
            }
            return;
        }
        if self.request_quit(cx) {
            cx.quit();
        }
    }

    /// Handle window close or Quit action with Quit Guard confirmation when active work exists.
    /// Returns `true` if the application may close immediately, or `false` if confirmation is shown.
    pub fn request_quit(&mut self, cx: &mut Context<Self>) -> bool {
        self.app_state.read(cx).flush_sql_session();
        if self.force_quit_confirmed {
            self.shutdown_handle.shutdown();
            return true;
        }
        let reasons = self.quit_guard_reasons(cx);
        if reasons.is_empty() {
            self.force_quit_confirmed = true;
            self.shutdown_handle.shutdown();
            return true;
        }
        if self.app_state.read(cx).pending_confirmation.is_some() {
            return false;
        }

        let locale = self.app_state.read(cx).locale();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: AppMsg::QuitConfirmTitle.get(locale).to_string(),
            description: i18n::format_quit_confirm_description(&reasons, locale),
            confirm_label: AppMsg::QuitConfirmAction.get(locale).to_string(),
            danger: true,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app_state
            .update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));

        let shutdown_handle = self.shutdown_handle.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Some(_)) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    this.force_quit_confirmed = true;
                    this.app_state.read(cx).flush_sql_session();
                    shutdown_handle.shutdown();
                    cx.quit();
                });
            }
        })
        .detach();
        false
    }

    fn start_backend_event_listener(&mut self, cx: &mut Context<Self>) {
        let mut rx = self.services.subscribe_events();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();

        cx.spawn(async move |_, cx| {
            loop {
                let next_event = rt
                    .spawn(async move {
                        let ev = rx.recv().await;
                        (rx, ev)
                    })
                    .await;
                let Ok((returned_rx, recv_res)) = next_event else {
                    break;
                };
                rx = returned_rx;
                match recv_res {
                    Ok(BackendEvent::OperationsChanged(snapshot)) => {
                        app_state.update(cx, |state, cx| {
                            let tasks = snapshot
                                .items
                                .iter()
                                .map(|item| map_active_op_to_summary(item, state))
                                .collect();
                            state.set_active_operations(ActiveOperations { tasks }, cx);
                        });
                    }
                    Ok(BackendEvent::MigrationProgress { .. })
                    | Ok(BackendEvent::CommandLogAppended { .. }) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .detach();
    }

    fn reload_connections_from_store(&mut self, cx: &mut Context<Self>) {
        match self.services.store.list_connections() {
            Ok(conns) => {
                self.app_state
                    .update(cx, |s, cx| s.set_connections(conns, cx));
            }
            Err(e) => {
                self.app_state.update(cx, |s, cx| {
                    let src = AppMsg::ErrSourceBootConnections.get(s.locale());
                    s.push_error(src, Some(e.code.to_string()), e.message, cx);
                });
            }
        }
    }

    /// 加载指定连接与 Schema 的无截断全量共享目录（默认允许复用已就绪共享缓存），并按需异步回填表/视图注释。
    fn refresh_catalog(
        &mut self,
        connection_id: i64,
        requested_schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.refresh_catalog_with_options(connection_id, requested_schema, false, cx);
    }

    /// 加载指定连接与 Schema 的无截断全量共享目录：
    /// `force_reload == true` 时强制跳过 `AppState::schema_catalogs` 缓存短路，确保显式失效后一定重新向引擎拉取。
    fn refresh_catalog_with_options(
        &mut self,
        connection_id: i64,
        requested_schema: Option<String>,
        force_reload: bool,
        cx: &mut Context<Self>,
    ) {
        let req_seq = {
            let entry = self.catalog_request_seq.entry(connection_id).or_insert(0);
            *entry = entry.wrapping_add(1);
            *entry
        };

        // 仅在非强制刷新且请求的明确 Schema 已完整缓存在共享目录底座时，零查库即时复用并按需补注释。
        if let Some(cached) = find_reusable_cached_catalog(
            self.app_state.read(cx),
            connection_id,
            requested_schema.as_deref(),
            force_reload,
        ) {
            let effective_sc = cached.active_schema.clone().or(requested_schema);
            self.app_state.update(cx, |s, cx| {
                s.catalogs.insert(connection_id, Arc::clone(&cached));
                if s.active_connection_id == Some(connection_id) && s.explorer_schema.is_none() {
                    s.explorer_schema = effective_sc.clone();
                }
                cx.notify();
            });
            self.ensure_connection_namespaces(connection_id, cx);
            self.maybe_load_explorer_object_remarks(connection_id, effective_sc, cx);
            return;
        }

        let should_mark_ns_loading =
            should_fetch_connection_namespaces(self.app_state.read(cx), connection_id);
        self.app_state.update(cx, |s, cx| {
            let existing_schemas = s.connection_schema_names(connection_id).to_vec();
            // 用干净的加载占位槽替代旧 Schema 快照，防止 S1 的表在切换至 S2 加载期间串入 S2 查询。
            s.catalogs.insert(
                connection_id,
                Arc::new(SchemaCatalog {
                    active_schema: requested_schema.clone(),
                    schemas: existing_schemas,
                    objects_loaded: false,
                    remarks_loaded: false,
                    loading: true,
                    loading_more: false,
                    error: None,
                    ..Default::default()
                }),
            );
            if should_mark_ns_loading {
                s.set_connection_namespaces_loading(connection_id, cx);
            } else {
                cx.notify();
            }
        });

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        let conn_profile = self
            .app_state
            .read(cx)
            .connection_by_id(connection_id)
            .cloned();
        let requested_schema_for_err = requested_schema.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let ns_res = services
                        .engine
                        .metadata
                        .list_namespaces_shared(connection_id)
                        .await;
                    let (schemas, ns_err) = match ns_res {
                        Ok(arc) => ((*arc).clone(), None),
                        Err(err) => (Vec::new(), Some(err.message)),
                    };
                    let active_schema = requested_schema
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|req| {
                            schemas
                                .iter()
                                .find(|s| s.eq_ignore_ascii_case(req))
                                .cloned()
                                .unwrap_or_else(|| req.to_string())
                        })
                        .or_else(|| {
                            conn_profile
                                .as_ref()
                                .and_then(|c| resolve_effective_default_schema(c, &schemas))
                        })
                        .or_else(|| {
                            schemas
                                .iter()
                                .find(|s| !is_system_schema(s))
                                .cloned()
                        })
                        .or_else(|| schemas.first().cloned());

                    let complete = services
                        .engine
                        .metadata
                        .list_complete_schema_catalog(connection_id, active_schema.as_deref())
                        .await;
                    (schemas, ns_err, active_schema, complete)
                })
                .await;

            let _ = this.update(cx, |this, cx| {
                let is_latest =
                    this.catalog_request_seq.get(&connection_id).copied() == Some(req_seq);
                let mut remarks_target: Option<Option<String>> = None;

                app_state.update(cx, |state, cx| match res {
                    Ok((schemas, ns_err, active_schema, Ok(complete))) => {
                        if let Some(err_msg) = ns_err {
                            state.set_connection_namespaces_error(connection_id, err_msg, cx);
                        } else {
                            state.set_connection_namespaces(connection_id, schemas.clone(), cx);
                        }

                        let cat = build_schema_catalog_from_complete(
                            connection_id,
                            active_schema.clone(),
                            schemas,
                            &complete,
                        );
                        let effective_schema = cat.active_schema.clone().or(active_schema);

                        if is_latest
                            && state.active_connection_id == Some(connection_id)
                            && state.explorer_schema.is_none()
                        {
                            state.explorer_schema = effective_schema.clone();
                        }

                        if is_latest
                            && let Some(existing) = state.catalogs.get_mut(&connection_id)
                            && existing.loading
                            && existing.active_schema.is_none()
                        {
                            let inner = Arc::make_mut(existing);
                            inner.loading = false;
                            inner.active_schema = effective_schema.clone();
                        }

                        state.set_schema_catalog(
                            connection_id,
                            effective_schema.clone(),
                            Arc::new(cat),
                            cx,
                        );
                        if is_latest {
                            remarks_target = Some(effective_schema);
                        }
                    }
                    Ok((schemas, ns_err, active_schema, Err(err))) => {
                        if let Some(err_msg) = ns_err {
                            state.set_connection_namespaces_error(connection_id, err_msg, cx);
                        } else {
                            state.set_connection_namespaces(connection_id, schemas, cx);
                        }
                        if !is_latest {
                            return;
                        }
                        let locale = state.locale();
                        let existing_schemas = state.connection_schema_names(connection_id).to_vec();
                        state.catalogs.insert(
                            connection_id,
                            Arc::new(SchemaCatalog {
                                active_schema: active_schema.or(requested_schema_for_err),
                                schemas: existing_schemas,
                                objects_loaded: false,
                                remarks_loaded: false,
                                loading: false,
                                loading_more: false,
                                error: Some(err.message.clone()),
                                ..Default::default()
                            }),
                        );
                        state.push_error(
                            AppMsg::ErrSourceMetadataLoad.get(locale),
                            Some(err.code.to_string()),
                            err.message,
                            cx,
                        );
                    }
                    Err(e) => {
                        let locale = state.locale();
                        let msg = i18n::format_metadata_task_error(e, locale);
                        if state
                            .connection_namespaces(connection_id)
                            .is_some_and(|ns| ns.loading)
                        {
                            state.set_connection_namespaces_error(connection_id, msg.clone(), cx);
                        }
                        if !is_latest {
                            return;
                        }
                        let existing_schemas = state.connection_schema_names(connection_id).to_vec();
                        state.catalogs.insert(
                            connection_id,
                            Arc::new(SchemaCatalog {
                                active_schema: requested_schema_for_err,
                                schemas: existing_schemas,
                                objects_loaded: false,
                                remarks_loaded: false,
                                loading: false,
                                loading_more: false,
                                error: Some(msg),
                                ..Default::default()
                            }),
                        );
                        cx.notify();
                    }
                });

                if let Some(effective_schema) = remarks_target {
                    this.maybe_load_explorer_object_remarks(connection_id, effective_schema, cx);
                }
            });
        })
        .detach();
    }

    /// 仅当侧栏「显示对象注释」开关打开且目标目录尚未回填注释时，非阻塞异步拉取并回填表/视图注释。
    fn maybe_load_explorer_object_remarks(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !should_load_explorer_object_remarks(
            self.app_state.read(cx),
            &self.remarks_loading_keys,
            connection_id,
            schema.as_deref(),
        ) {
            return;
        }
        let key = (connection_id, normalize_schema_key(schema.as_deref()));
        self.remarks_loading_keys.insert(key.clone());

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        let schema_for_req = schema.clone();

        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .list_object_remarks(connection_id, schema_for_req.as_deref())
                        .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.remarks_loading_keys.remove(&key);
                if let Ok(Ok(remarks)) = res {
                    app_state.update(cx, |state, cx| {
                        state.set_schema_object_remarks(
                            connection_id,
                            schema.as_deref(),
                            &remarks,
                            cx,
                        );
                    });
                }
            });
        })
        .detach();
    }

    fn request_close_tab_guarded(&mut self, id: DocumentTabId, cx: &mut Context<Self>) {
        self.request_close_tabs_guarded(vec![id], cx);
    }

    fn request_close_tabs_guarded(&mut self, ids: Vec<DocumentTabId>, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let tabs = self.app_state.read(cx).tabs.iter().filter(|tab| ids.contains(&tab.id));
        let guard = self.close_guard(tabs, cx);
        if guard.submitting > 0 {
            self.app_state.update(cx, |s, cx| {
                s.set_status(WorkspaceStatus {
                    kind: StatusKind::Info,
                    text: AppMsg::CloseTabsSubmittingBusy.get(locale).into(),
                    detail: None,
                }, cx);
            });
            return;
        }
        let reasons = guard.reasons_for(locale);
        if reasons.is_empty() {
            self.close_confirmed_tabs(ids, cx);
            return;
        }
        // 每批关闭共用一次轻量确认，无需手动输入确认词。取消时连同未修改的标签也保持原样。
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: i18n::format_close_tabs_title(ids.len(), locale),
            description: i18n::format_close_tabs_description(&reasons, locale),
            confirm_label: AppMsg::CloseTabsConfirmAction.get(locale).to_string(),
            danger: false,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
        cx.spawn(async move |this, cx| {
            if let Ok(Some(_)) = rx.await {
                let _ = this.update(cx, |this, cx| this.close_confirmed_tabs(ids, cx));
            }
        }).detach();
    }

    fn close_confirmed_tabs(&self, ids: Vec<DocumentTabId>, cx: &mut Context<Self>) {
        for id in ids {
            if let Some(TabView::Sql(view)) = self.tab_views.get(&id) {
                view.update(cx, |ws, cx| ws.close_confirmed(cx));
            } else {
                self.app_state.update(cx, |s, cx| s.close_tab(&id, cx));
            }
        }
    }

    fn ensure_tab_view(
        &mut self,
        tab: &DocumentTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_views.contains_key(&tab.id) {
            return;
        }
        let engine = self.services.engine.clone();
        let app_state = self.app_state.clone();
        let tab_view = match &tab.id {
            DocumentTabId::Sql(_) => {
                let tid = tab.id.clone();
                let cid = tab.connection_id;
                let schema = tab.execution_schema.clone();
                let init_sql = tab.initial_sql.as_deref().map(ToOwned::to_owned);
                let ops_for_file = self.services.ops.clone();
                let view = cx.new(|cx| {
                    SqlWorkspaceView::new(
                        tid,
                        cid,
                        schema,
                        init_sql,
                        engine,
                        app_state,
                        window,
                        cx,
                    )
                });
                // Wire Large SQL File drawer directly to streaming OpsHub::sql_file (no 500-stmt cap)
                view.update(cx, |ws, cx| {
                    ws.set_file_submit_callback(
                        Arc::new(move |req: SqlFileSubmitRequest| {
                            let ops = ops_for_file.clone();
                            Box::pin(async move {
                                let file_name = std::path::Path::new(&req.file_path)
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| req.file_path.clone());
                                let ops_req = zql_ops::SqlFileSubmitRequest {
                                    connection_id: req.connection_id,
                                    schema_name: req.schema_name,
                                    file_name,
                                    file_path: req.file_path,
                                    delimiter: None,
                                    transaction_mode: req.transaction_mode,
                                    end_of_file_action: req.end_of_file_action,
                                    production_confirmation: req.production_confirmation,
                                    unscoped_mutation_confirmed: req.unscoped_mutation_confirmed,
                                    actor: Some("desktop".to_string()),
                                };
                                ops.sql_file.execute_file(&ops_req).await
                            })
                        }),
                        cx,
                    );
                });
                // 观察该 SQL 标签结果集实体变化，新大结果落地时自动触发跨标签 LRU 内存预算检查。
                let results_entity = view.read(cx).results.clone();
                let tid_obs = tab.id.clone();
                let obs = cx.observe(&results_entity, move |this, _, cx| {
                    this.record_tab_access(&tid_obs);
                    this.enforce_cross_tab_result_memory_budget(cx);
                });
                self.sql_result_obs.insert(tab.id.clone(), obs);
                TabView::Sql(view)
            }
            DocumentTabId::CommandWindow(_) => {
                let tid = tab.id.clone();
                let cid = tab.connection_id;
                let schema = tab.execution_schema.clone();
                let init_sql = tab.initial_sql.as_deref().map(ToOwned::to_owned);
                let view = cx.new(|cx| {
                    CommandConsoleView::new(tid, cid, schema, init_sql, engine, app_state, window, cx)
                });
                TabView::CommandWindow(view)
            }
            DocumentTabId::TableData {
                connection_id,
                schema,
                table,
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let tbl = table.clone();
                let view = cx.new(|cx| {
                    TableWorkspaceView::new(engine, app_state, cid, sc, tbl, window, cx)
                });
                TabView::TableData(view)
            }
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let obj_name = name.clone();
                let view = cx.new(|cx| {
                    ObjectDetailWorkspaceView::new(engine, app_state, cid, sc, obj_name, window, cx)
                });
                TabView::ObjectDetail(view)
            }
            DocumentTabId::SchemaObject {
                connection_id,
                schema,
                kind,
                name,
            } => {
                let cid = *connection_id;
                let sc = schema.clone();
                let k = *kind;
                let obj_name = name.clone();
                let view = cx.new(|cx| {
                    SchemaObjectManagerView::new(engine, app_state, cid, sc, k, obj_name, window, cx)
                });
                TabView::SchemaObject(view)
            }
            DocumentTabId::Tool(kind) => {
                let k = *kind;
                let services = self.services.clone();
                let view = cx.new(|cx| WorkspaceToolView::new(k, services, app_state, window, cx));
                TabView::Tool(view)
            }
            DocumentTabId::Management => {
                let services = self.services.clone();
                let drawer = self.management_drawer.get_or_insert_with(|| {
                    cx.new(|cx| ManagementDrawerView::new(services, app_state, window, cx))
                });
                TabView::Management(drawer.clone())
            }
        };
        self.tab_views.insert(tab.id.clone(), tab_view);
        self.record_tab_access(&tab.id);
    }

    fn record_tab_access(&mut self, id: &DocumentTabId) {
        self.tab_access_seq = self.tab_access_seq.wrapping_add(1);
        self.tab_last_accessed
            .insert(id.clone(), self.tab_access_seq);
    }

    fn enforce_cross_tab_result_memory_budget(&mut self, cx: &mut Context<Self>) {
        if self.tab_views.len() <= 1 {
            return;
        }
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        let mut entries: Vec<(DocumentTabId, u64, usize, bool)> = Vec::new();
        for (tid, tv) in &self.tab_views {
            if let TabView::Sql(ws) = tv {
                let ws_ref = ws.read(cx);
                let bytes = ws_ref.estimated_result_memory_bytes(cx);
                if bytes > 0 {
                    let seq = self.tab_last_accessed.get(tid).copied().unwrap_or(0);
                    let can_evict = ws_ref.can_evict_results(cx);
                    entries.push((tid.clone(), seq, bytes, can_evict));
                }
            }
        }
        let targets = select_lru_eviction_targets(
            &entries,
            active_id.as_ref(),
            MAX_CROSS_TAB_RESULT_MEMORY_BYTES,
        );
        for tid in targets {
            if let Some(TabView::Sql(ws)) = self.tab_views.get(&tid) {
                let _ = ws.update(cx, |ws, cx| ws.evict_results_for_memory(cx));
            }
        }
    }

    fn open_lifecycle_panel(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: String,
        mode: TableLifecycleMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.services.engine.clone();
        let app_state = self.app_state.clone();
        let panel = cx.new(|cx| {
            let mut p = TableLifecyclePanel::new(
                engine,
                app_state,
                connection_id,
                schema.clone(),
                table.clone(),
                mode,
                window,
                cx,
            );
            p.open_mode(mode, table, window, cx);
            p
        });
        let sub = cx.subscribe_in(
            &panel,
            window,
            move |this, _, ev: &TableLifecycleEvent, _, cx| match ev {
                TableLifecycleEvent::Closed => {
                    this.lifecycle_panel = None;
                    this._lifecycle_sub = None;
                    cx.notify();
                }
                TableLifecycleEvent::Completed { .. } => {
                    // `TableLifecyclePanel` 已在发出 Completed 前同步发射对应 Schema 的 `MetadataInvalidated`，
                    // 此处仅关闭面板避免重复刷新或误用左侧 `explorer_schema`。
                    this.lifecycle_panel = None;
                    this._lifecycle_sub = None;
                    cx.notify();
                }
            },
        );
        self.lifecycle_panel = Some(panel);
        self._lifecycle_sub = Some(sub);
        cx.notify();
    }

    fn invalidate_and_refresh(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let should_evict_pool = schema.is_none()
            || self
                .app_state
                .read(cx)
                .catalogs
                .get(&connection_id)
                .is_some_and(|c| c.error.is_some());

        if schema.is_none() {
            self.remarks_loading_keys
                .retain(|(cid, _)| *cid != connection_id);
        } else {
            let norm = normalize_schema_key(schema.as_deref());
            self.remarks_loading_keys
                .retain(|(cid, sc)| *cid != connection_id || (!sc.is_empty() && sc != &norm));
        }

        self.app_state.update(cx, |s, cx| {
            if schema.is_none() {
                s.invalidate_connection_catalogs(connection_id, cx);
            } else {
                s.invalidate_schema_catalog(connection_id, schema.as_deref(), cx);
                let target_key = normalize_schema_key(schema.as_deref());
                let before = s.explorer_table_columns.len();
                s.explorer_table_columns.retain(|k, _| {
                    if k.connection_id != connection_id {
                        return true;
                    }
                    let col_key = normalize_schema_key(k.schema.as_deref());
                    !col_key.is_empty() && col_key != target_key
                });
                if s.explorer_table_columns.len() != before {
                    s.explorer_columns_revision = s.explorer_columns_revision.wrapping_add(1);
                    cx.notify();
                }
            }
        });

        let services = self.services.clone();
        let rt = self.tokio_rt.clone();
        let schema_for_backend = schema.clone();
        cx.spawn(async move |this, cx| {
            let _ = rt
                .spawn(async move {
                    // 先微秒级失效引擎元数据缓存，最大限度压缩与并发 SqlEditorView 重载的竞态窗口。
                    if schema_for_backend.is_none() {
                        services
                            .engine
                            .metadata
                            .invalidate_connection(connection_id)
                            .await;
                    } else {
                        services
                            .engine
                            .metadata
                            .invalidate_schema(connection_id, schema_for_backend.as_deref())
                            .await;
                    }
                    if should_evict_pool {
                        // JDBC 驱动可能在池内保留已被数据库关闭的会话（例如 ORA-17008）。
                        // 重试或全连接失效时淘汰连接池，确保下一次元数据请求建立新会话。
                        services.engine.pools.evict(connection_id).await;
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let (active_cid, explorer_schema, active_catalog_schema) = {
                    let s = this.app_state.read(cx);
                    (
                        s.active_connection_id,
                        s.explorer_schema.clone(),
                        s.catalogs
                            .get(&connection_id)
                            .and_then(|c| c.active_schema.clone()),
                    )
                };
                if should_refresh_explorer_on_invalidation(
                    active_cid,
                    explorer_schema.as_deref(),
                    active_catalog_schema.as_deref(),
                    connection_id,
                    schema.as_deref(),
                ) {
                    // 显式失效刷新必须 force_reload = true，绝不因并发编辑器写回旧缓存而短路跳过查库。
                    this.refresh_catalog_with_options(connection_id, explorer_schema, true, cx);
                }
            });
        })
        .detach();
    }

    /// 懒加载独立页签所用连接的命名空间列表：仅写入 `AppState::namespaces`，
    /// 绝不构造空对象 `SchemaCatalog` 污染 `app_state.catalogs`；失败态切换页签/连接时自动重试。
    fn ensure_connection_namespaces(&mut self, connection_id: i64, cx: &mut Context<Self>) {
        if !should_fetch_connection_namespaces(self.app_state.read(cx), connection_id) {
            return;
        }
        self.app_state.update(cx, |s, cx| {
            s.set_connection_namespaces_loading(connection_id, cx);
        });
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |_, cx| {
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .list_namespaces_shared(connection_id)
                        .await
                })
                .await;
            app_state.update(cx, |state, cx| match res {
                Ok(Ok(schemas)) => {
                    state.set_connection_namespaces(connection_id, (*schemas).clone(), cx);
                }
                Ok(Err(err)) => {
                    state.set_connection_namespaces_error(connection_id, err.message, cx);
                }
                Err(e) => {
                    let locale = state.locale();
                    state.set_connection_namespaces_error(
                        connection_id,
                        i18n::format_metadata_task_error(e, locale),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn load_explorer_table_columns(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: String,
        cx: &mut Context<Self>,
    ) {
        self.app_state.update(cx, |s, cx| {
            s.set_explorer_table_columns_loading(connection_id, schema.clone(), &table, cx);
        });
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let rt = self.tokio_rt.clone();
        cx.spawn(async move |_, cx| {
            let sc_req = schema.clone();
            let tbl_req = table.clone();
            let res = rt
                .spawn(async move {
                    services
                        .engine
                        .metadata
                        .object_detail(connection_id, sc_req.as_deref(), &tbl_req)
                        .await
                })
                .await;
            app_state.update(cx, |s, cx| match res {
                Ok(Ok(detail)) => {
                    let fk_cols: std::collections::HashSet<String> = detail
                        .foreign_keys
                        .iter()
                        .map(|fk| fk.column.to_ascii_lowercase())
                        .collect();
                    let cols: Vec<ExplorerColumnItem> = detail
                        .columns
                        .into_iter()
                        .map(|c| {
                            let is_fk = fk_cols.contains(&c.name.to_ascii_lowercase());
                            ExplorerColumnItem {
                                name: c.name,
                                type_name: c.type_name,
                                primary_key: c.primary_key,
                                nullable: c.nullable,
                                foreign_key: is_fk,
                            }
                        })
                        .collect();
                    s.set_explorer_table_columns(connection_id, schema, &table, cols, cx);
                }
                Ok(Err(e)) => {
                    s.set_explorer_table_columns_error(connection_id, schema, &table, e.message, cx);
                }
                Err(e) => {
                    let locale = s.locale();
                    s.set_explorer_table_columns_error(
                        connection_id,
                        schema,
                        &table,
                        i18n::format_load_columns_failed(e, locale),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn open_new_sql_tab_action(&mut self, cx: &mut Context<Self>) {
        let cid = self.app_state.read(cx).active_connection_id;
        if let Some(cid) = cid {
            self.app_state.update(cx, |s, cx| {
                let sc = s.explorer_schema.clone();
                s.open_new_sql_tab(cid, sc, None, None, cx);
            });
        } else {
            self.app_state
                .update(cx, |s, cx| s.open_management(ManagementSection::Connections, cx));
        }
    }

    pub fn close_active_tab_action(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if let Some(id) = self.app_state.read(cx).active_tab_id.clone() {
            self.request_close_tab_guarded(id, cx);
        } else {
            self.request_close_window_or_hide(window, cx);
        }
    }

    pub fn close_topmost_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if gpui_kit::component::GlobalState::is_in_deferred_context(cx) {
            return;
        }
        let has_pending_confirm = self.app_state.read(cx).pending_confirmation.is_some();
        if has_pending_confirm {
            self.app_state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(None);
                }
                cx.notify();
            });
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.app_state.read(cx).cell_viewer.is_some() {
            self.app_state.update(cx, |s, cx| s.close_cell_viewer(cx));
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.app_state.read(cx).bg_tasks_open {
            self.app_state.update(cx, |s, cx| {
                s.bg_tasks_open = false;
                cx.notify();
            });
            window.focus(&self.focus_handle, cx);
            return;
        }
        let (obj_open, cmd_open) = {
            let s = self.app_state.read(cx);
            (s.object_search_open, s.command_palette_open)
        };
        if obj_open {
            self.app_state.update(cx, |s, cx| {
                s.object_search_open = false;
                cx.notify();
            });
            window.focus(&self.focus_handle, cx);
            return;
        }
        if cmd_open {
            self.app_state.update(cx, |s, cx| {
                s.command_palette_open = false;
                cx.notify();
            });
            window.focus(&self.focus_handle, cx);
            return;
        }
        if let Some(panel) = self.lifecycle_panel.take() {
            panel.update(cx, |p, cx| p.close(cx));
            self._lifecycle_sub = None;
            window.focus(&self.focus_handle, cx);
            return;
        }
        if self.app_state.read(cx).management_open {
            self.app_state.update(cx, |s, cx| s.close_management(cx));
            window.focus(&self.focus_handle, cx);
        }
    }

    fn open_new_command_window_action(&mut self, cx: &mut Context<Self>) {
        let (cid, schema, locale) = {
            let s = self.app_state.read(cx);
            (s.active_connection_id, s.explorer_schema.clone(), s.locale())
        };
        if let Some(cid) = cid {
            let id = DocumentTabId::CommandWindow(format!("cmd-{}", uuid::Uuid::new_v4().simple()));
            let tab = DocumentTab {
                id,
                title: AppMsg::TabCommandWindow.get(locale).to_string(),
                connection_id: cid,
                execution_schema: schema,
                dirty: false,
                initial_sql: None,
            };
            self.app_state
                .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
        } else {
            self.app_state
                .update(cx, |s, cx| s.open_management(ManagementSection::Connections, cx));
        }
    }

    fn trigger_active_sql_execute(&mut self, as_script: bool, window: &mut Window, cx: &mut Context<Self>) {
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id
            && let Some(TabView::Sql(sql_view)) = self.tab_views.get(&id).cloned()
        {
            sql_view.update(cx, |ws, cx| ws.trigger_execute(as_script, window, cx));
        }
    }

    fn with_active_sql_view(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SqlWorkspaceView, &mut Context<SqlWorkspaceView>),
    ) {
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id
            && let Some(TabView::Sql(sql_view)) = self.tab_views.get(&id).cloned()
        {
            sql_view.update(cx, f);
        }
    }

    fn trigger_active_sql_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id
            && let Some(TabView::Sql(sql_view)) = self.tab_views.get(&id).cloned()
        {
            sql_view.update(cx, |ws, cx| ws.format_sql(window, cx));
        }
    }

    fn trigger_active_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active_id = self.app_state.read(cx).active_tab_id.clone();
        if let Some(id) = active_id {
            match self.tab_views.get(&id).cloned() {
                Some(TabView::TableData(table_view)) => {
                    table_view.update(cx, |tv, cx| tv.open_commit_preview(window, cx));
                }
                Some(TabView::Sql(_)) => {
                    self.app_state.update(cx, |s, cx| {
                        let locale = s.locale();
                        s.mark_sql_tab_saved(&id, cx);
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Success,
                                text: AppMsg::StatusSqlDraftSaved.get(locale).to_string(),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
                _ => {}
            }
        }
    }

    fn handle_workbench_event(
        &mut self,
        ev: &WorkbenchEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            WorkbenchEvent::SelectConnection(cid) => {
                let (sc, has_tabs) = {
                    let s = self.app_state.read(cx);
                    (s.explorer_schema.clone(), !s.tabs.is_empty())
                };
                if !has_tabs {
                    let sc_for_tab = sc.clone();
                    self.app_state.update(cx, |s, cx| {
                        s.open_new_sql_tab(
                            *cid,
                            sc_for_tab,
                            Some("SQL 1".to_string()),
                            None,
                            cx,
                        );
                    });
                }
                self.refresh_catalog(*cid, sc, cx);
            }
            WorkbenchEvent::SelectExplorerSchema {
                connection_id,
                schema,
            } => {
                self.refresh_catalog(*connection_id, schema.clone(), cx);
            }
            WorkbenchEvent::SelectTabConnection { connection_id, .. } => {
                self.ensure_connection_namespaces(*connection_id, cx);
            }
            WorkbenchEvent::OpenTab(tab) => {
                self.ensure_tab_view(tab, window, cx);
                self.record_tab_access(&tab.id);
                if tab.id.is_connection_scoped() {
                    self.ensure_connection_namespaces(tab.connection_id, cx);
                }
                self.enforce_cross_tab_result_memory_budget(cx);
                self.app_state.update(cx, |s, cx| {
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::ActivateTab(id) => {
                let tab_opt = self
                    .app_state
                    .read(cx)
                    .tabs
                    .iter()
                    .find(|t| &t.id == id)
                    .cloned();
                if let Some(tab) = tab_opt {
                    self.ensure_tab_view(&tab, window, cx);
                    self.record_tab_access(&tab.id);
                    if tab.id.is_connection_scoped() {
                        self.ensure_connection_namespaces(tab.connection_id, cx);
                    }
                }
                self.enforce_cross_tab_result_memory_budget(cx);
                self.app_state.update(cx, |s, cx| {
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::RequestCloseTab(id) => {
                self.request_close_tab_guarded(id.clone(), cx);
            }
            WorkbenchEvent::CloseTab(id) => {
                self.tab_views.remove(id);
                self.sql_result_obs.remove(id);
                self.tab_last_accessed.remove(id);
                // 关闭设置标签页时同步销毁 ManagementDrawerView 及其全部子面板与 AppState 观察订阅。
                if matches!(id, DocumentTabId::Management) {
                    self.management_drawer = None;
                }
                self.app_state.update(cx, |s, cx| {
                    if s.active_tab_id.is_none() {
                        s.set_header_dock(HeaderDockState::default(), cx);
                    }
                    if s.sync_management_sidebar() {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::LoadMoreExplorerObjects {
                connection_id,
                schema,
                ..
            } => {
                // 全量目录模式下不再退回 200 切片分页或服务端关键字截断，直接强制拉取完整目录。
                self.refresh_catalog_with_options(*connection_id, schema.clone(), true, cx);
            }
            WorkbenchEvent::ExplorerShowCommentsChanged(show) => {
                if *show {
                    let (cid_opt, sc) = {
                        let s = self.app_state.read(cx);
                        let sc = s.explorer_schema.clone().or_else(|| {
                            s.active_catalog_ref().and_then(|c| c.active_schema.clone())
                        });
                        (s.active_connection_id, sc)
                    };
                    if let Some(cid) = cid_opt {
                        self.maybe_load_explorer_object_remarks(cid, sc, cx);
                    }
                }
            }
            WorkbenchEvent::OpenSqlWithScript {
                connection_id,
                schema,
                title,
                sql,
            } => {
                self.app_state.update(cx, |s, cx| {
                    s.open_new_sql_tab(
                        *connection_id,
                        schema.clone(),
                        Some(title.clone()),
                        Some(sql.clone()),
                        cx,
                    );
                });
            }
            WorkbenchEvent::MetadataInvalidated {
                connection_id,
                schema,
            } => {
                self.invalidate_and_refresh(*connection_id, schema.clone(), cx);
            }
            WorkbenchEvent::KeybindingsChanged => {
                let locale = self.app_state.read(cx).locale();
                sync_menus(locale, cx);
            }
            WorkbenchEvent::LanguageChanged(locale) => {
                sync_menus(*locale, cx);
                #[cfg(any(target_os = "macos", target_os = "windows"))]
                if let Some(ref tray) = self.tray_handle {
                    tray.set_locale(*locale);
                }
                self.app_state.update(cx, |s, cx| {
                    if refresh_dynamic_tab_titles(&mut s.tabs, *locale) {
                        cx.notify();
                    }
                });
                cx.notify();
            }
            WorkbenchEvent::RestoreFocus => {
                window.focus(&self.focus_handle, cx);
            }
            WorkbenchEvent::CancelBackgroundTask(task_id) => {
                let services = self.services.clone();
                let tid = task_id.clone();
                let rt = self.tokio_rt.clone();
                rt.spawn(async move {
                    let _ = services.ops.coordinator.cancel(&tid).await;
                });
            }
            WorkbenchEvent::LoadExplorerTableColumns {
                connection_id,
                schema,
                table,
            } => {
                self.load_explorer_table_columns(*connection_id, schema.clone(), table.clone(), cx);
            }
            WorkbenchEvent::DuplicateSqlTab(src_id) => {
                let (src, locale) = {
                    let s = self.app_state.read(cx);
                    (
                        s.tabs.iter().find(|t| &t.id == src_id).cloned(),
                        s.locale(),
                    )
                };
                if let Some(tab) = src {
                    let sql_text = match self.tab_views.get(src_id) {
                        Some(TabView::Sql(sv)) => Some(sv.read(cx).current_sql(cx)),
                        _ => tab.initial_sql.as_deref().map(ToOwned::to_owned),
                    };
                    let title = i18n::format_duplicate_tab_title(&tab.title, locale);
                    self.app_state.update(cx, |s, cx| {
                        s.open_new_sql_tab(
                            tab.connection_id,
                            tab.execution_schema.clone(),
                            Some(title),
                            sql_text,
                            cx,
                        );
                    });
                }
            }
            WorkbenchEvent::RequestCloseOtherTabs(keep_id) => {
                let to_close: Vec<DocumentTabId> = {
                    let s = self.app_state.read(cx);
                    s.tabs
                        .iter()
                        .filter(|t| &t.id != keep_id && !s.is_tab_pinned(&t.id))
                        .map(|t| t.id.clone())
                        .collect()
                };
                self.request_close_tabs_guarded(to_close, cx);
            }
            WorkbenchEvent::RequestCloseRightTabs(anchor_id) => {
                let to_close: Vec<DocumentTabId> = {
                    let s = self.app_state.read(cx);
                    let pos = s.tabs.iter().position(|t| &t.id == anchor_id);
                    match pos {
                        Some(ix) => s.tabs[ix + 1..]
                            .iter()
                            .filter(|t| !s.is_tab_pinned(&t.id))
                            .map(|t| t.id.clone())
                            .collect(),
                        None => Vec::new(),
                    }
                };
                self.request_close_tabs_guarded(to_close, cx);
            }
            WorkbenchEvent::InsertTextIntoActiveSql(text) => {
                let active_id = self.app_state.read(cx).active_tab_id.clone();
                let mut inserted = false;
                if let Some(id) = active_id
                    && let Some(TabView::Sql(sv)) = self.tab_views.get(&id).cloned()
                {
                    sv.update(cx, |ws, cx| ws.append_text_to_editor(text, window, cx));
                    inserted = true;
                }
                if !inserted {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.clone()));
                    self.app_state.update(cx, |s, cx| {
                        let locale = s.locale();
                        s.set_status(
                            WorkspaceStatus {
                                kind: StatusKind::Info,
                                text: i18n::format_copied_to_clipboard(text, locale),
                                detail: None,
                            },
                            cx,
                        );
                    });
                }
            }
            WorkbenchEvent::OpenCreateTable {
                connection_id,
                schema,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    "new_table".to_string(),
                    TableLifecycleMode::Create,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenTableLifecycle {
                connection_id,
                schema,
                table,
            }
            | WorkbenchEvent::OpenRenameTable {
                connection_id,
                schema,
                table,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    table.clone(),
                    TableLifecycleMode::Rename,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenDropTable {
                connection_id,
                schema,
                table,
            } => {
                self.open_lifecycle_panel(
                    *connection_id,
                    schema.clone(),
                    table.clone(),
                    TableLifecycleMode::Drop,
                    window,
                    cx,
                );
            }
            WorkbenchEvent::OpenDataDir => {
                let locale = self.app_state.read(cx).locale();
                let dir = self.services.store.home().root().to_path_buf();
                if let Err(err) = open_directory_in_os_for(&dir, locale) {
                    self.app_state.update(cx, |s, cx| {
                        s.push_error(AppMsg::MenuOpenDataDir.get(locale), None, err, cx);
                    });
                }
            }
            WorkbenchEvent::OpenLogsDir => {
                let locale = self.app_state.read(cx).locale();
                let dir = self.services.store.home().logs_dir();
                if let Err(err) = open_directory_in_os_for(&dir, locale) {
                    self.app_state.update(cx, |s, cx| {
                        s.push_error(AppMsg::MenuOpenLogsDir.get(locale), None, err, cx);
                    });
                }
            }
            WorkbenchEvent::InstallZqlCli => {
                let locale = self.app_state.read(cx).locale();
                match install_zql_cli_for(locale) {
                    Ok(msg) => {
                        self.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        self.app_state.update(cx, |s, cx| {
                            s.push_error(AppMsg::MenuInstallZqlCli.get(locale), None, err, cx);
                        });
                    }
                }
            }
            WorkbenchEvent::CheckUpdates => {
                crate::updates::request(window, cx, true);
            }
            WorkbenchEvent::OpenDataSearch {
                connection_id,
                schema,
                ..
            } => {
                self.app_state.update(cx, |s, cx| {
                    s.pending_data_search_target = Some((*connection_id, schema.clone()));
                    s.open_management(ManagementSection::DataSearch, cx);
                });
            }
            WorkbenchEvent::GenerateDdl {
                connection_id,
                schema,
                object_name,
                ..
            } => {
                let services = self.services.clone();
                let app_state = self.app_state.clone();
                let rt = self.tokio_rt.clone();
                let cid = *connection_id;
                let sc = schema.clone();
                let name = object_name.clone();
                cx.spawn(async move |_, cx| {
                    let sc_for_req = sc.clone();
                    let name_for_req = name.clone();
                    let outcome = rt
                        .spawn(async move {
                            services
                                .engine
                                .metadata
                                .object_ddl(cid, sc_for_req.as_deref(), &name_for_req)
                                .await
                        })
                        .await;
                    app_state.update(cx, |s, cx| match outcome {
                        Ok(Ok(ddl)) => {
                            s.open_new_sql_tab(
                                cid,
                                sc,
                                Some(format!("{name} · DDL")),
                                Some(ddl),
                                cx,
                            );
                        }
                        Ok(Err(e)) => {
                            let locale = s.locale();
                            s.push_error(
                                AppMsg::ErrSourceGenerateDdl.get(locale),
                                Some(e.code.to_string()),
                                e.message,
                                cx,
                            );
                        }
                        Err(e) => {
                            let locale = s.locale();
                            s.push_error(
                                AppMsg::ErrSourceGenerateDdl.get(locale),
                                None,
                                i18n::format_task_error(e, locale),
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
            WorkbenchEvent::ExecuteCommand(cmd_id) => match cmd_id.as_str() {
                "sql.new_tab" => self.open_new_sql_tab_action(cx),
                "sql.new_cmd_window" => self.open_new_command_window_action(cx),
                "sql.execute" => self.trigger_active_sql_execute(false, window, cx),
                "sql.execute_script" => self.trigger_active_sql_execute(true, window, cx),
                "sql.format" => self.trigger_active_sql_format(window, cx),
                "sql.explain" => self.with_active_sql_view(cx, |ws, cx| ws.trigger_explain(cx)),
                "sql.goto_def" => {
                    self.with_active_sql_view(cx, |ws, cx| {
                        ws.goto_definition(cx);
                    });
                }
                "sql.history" => self.with_active_sql_view(cx, |ws, cx| ws.open_history(window, cx)),
                "sql.snippets" => self.with_active_sql_view(cx, |ws, cx| ws.open_snippets(window, cx)),
                "sql.files" => self.with_active_sql_view(cx, |ws, cx| ws.open_files(window, cx)),
                "sql.tx.begin" => self.with_active_sql_view(cx, |ws, cx| ws.trigger_begin_tx(cx)),
                "sql.tx.commit" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.trigger_finish_tx(true, cx));
                }
                "sql.tx.rollback" => {
                    self.with_active_sql_view(cx, |ws, cx| ws.trigger_finish_tx(false, cx));
                }
                "view.refresh_metadata" => {
                    if let Some(cid) = self.app_state.read(cx).active_connection_id {
                        self.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: cid,
                                schema: None,
                            });
                        });
                    }
                }
                "view.object_search" => self.app_state.update(cx, |s, cx| s.open_object_search(cx)),
                "view.toggle_explorer" => self.app_state.update(cx, |s, cx| s.toggle_explorer(cx)),
                "view.toggle_theme" => self.app_state.update(cx, |s, cx| s.toggle_theme(cx)),
                "view.error_center" => self.app_state.update(cx, |s, cx| {
                    s.open_notification_center(NotificationTab::Errors, cx);
                }),
                "view.reopen_closed_tab" => self.app_state.update(cx, |s, cx| {
                    s.reopen_closed_tab(0, cx);
                }),
                "mgmt.connections" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Connections, cx)),
                "mgmt.backups" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Backups, cx)),
                "mgmt.sessions" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Sessions, cx)),
                "mgmt.server_info" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::ServerInfo, cx)),
                "mgmt.schema_diff" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::SchemaDiff, cx)),
                "mgmt.schema_snapshots" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::SchemaSnapshots, cx)
                }),
                "mgmt.data_diff" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::DataDiff, cx)),
                "mgmt.schema_export" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::SchemaExport, cx)),
                "mgmt.scheduled_exports" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::ScheduledExports, cx)
                }),
                "mgmt.data_transfer" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::DataTransfer, cx)),
                "mgmt.migration" => self.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::DatabaseMigration, cx)
                }),
                "mgmt.data_search" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::DataSearch, cx)),
                "mgmt.mcp" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Mcp, cx)),
                "mgmt.audit" => self
                    .app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Audit, cx)),
                _ => {}
            },
            _ => {}
        }
    }

    fn render_welcome_empty(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (has_any_conns, quick_conns, fav_ids) = {
            let s = self.app_state.read(cx);
            (
                !s.connections.is_empty(),
                s.sorted_connections()
                    .into_iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>(),
                s.favorite_connection_ids.clone(),
            )
        };

        type WelcomeAction =
            Box<dyn Fn(&mut WorkbenchRootView, &mut Window, &mut Context<WorkbenchRootView>) + 'static>;
        let hover_bg = ThemeTokens::color(tokens.surface_hover);
        let emph_hover_bg = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.24 } else { 0.14 },
        );
        let emph_border = ThemeTokens::color_alpha(
            tokens.primary,
            if tokens.mode.is_dark() { 0.36 } else { 0.24 },
        );
        let cmd_row = |id: &'static str,
                       icon: IconName,
                       label: &'static str,
                       keys: Option<&'static str>,
                       emphasize: bool,
                       on_click: WelcomeAction,
                       cx: &mut Context<Self>| {
            div()
                .id(id)
                .w(px(360.0))
                .h(px(ROW_LIST))
                .px(px(SPACE_LG))
                .rounded(ThemeTokens::radius_md())
                .when(emphasize, |d| {
                    d.bg(ThemeTokens::color(tokens.primary_soft))
                        .border_1()
                        .border_color(emph_border)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_LG))
                .cursor_pointer()
                .hover(move |s| {
                    if emphasize {
                        s.bg(emph_hover_bg)
                    } else {
                        s.bg(hover_bg)
                    }
                })
                .active({
                    let press_bg = ThemeTokens::color(tokens.surface_active);
                    move |s| {
                        if emphasize {
                            s.bg(emph_hover_bg)
                        } else {
                            s.bg(press_bg)
                        }
                    }
                })
                .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .min_w_0()
                        .flex_1()
                        .child(
                            Icon::new(icon)
                                .size(px(ICON_MD))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(if emphasize {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                })),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(FONT_MD))
                                .font_weight(if emphasize {
                                    gpui_kit::FontWeight::MEDIUM
                                } else {
                                    gpui_kit::FontWeight::NORMAL
                                })
                                .text_color(ThemeTokens::color(if emphasize {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                }))
                                .child(label),
                        ),
                )
                .children(keys.map(|k| div().flex_shrink_0().child(kbd_chip(k, tokens))))
        };

        if !has_any_conns {
            let empty_lead = div()
                .w(px(360.0))
                .pb(px(SPACE_LG))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .size(px(64.0))
                        .mb(px(SPACE_XS))
                        .rounded(px(14.0))
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(zql_brand_emblem(44.0, tokens)),
                )
                .child(
                    div()
                        .text_size(px(FONT_LG))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(ThemeTokens::color(tokens.text))
                        .child(AppMsg::WelcomeNoConnTitle.get(locale)),
                )
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .text_center()
                        .child(AppMsg::WelcomeNoConnSubtitle.get(locale)),
                );

            let first_run_commands = div()
                .flex()
                .flex_col()
                .gap(px(SPACE_XS))
                .child(cmd_row(
                    "welcome-open-conn",
                    IconName::Plus,
                    AppMsg::WelcomeNewConn.get(locale),
                    None,
                    true,
                    Box::new(|this, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_management(ManagementSection::Connections, cx);
                        });
                    }),
                    cx,
                ))
                .child(cmd_row(
                    "welcome-cmd-palette",
                    IconName::Search,
                    AppMsg::WelcomeCmdPalette.get(locale),
                    Some("⌘K"),
                    false,
                    Box::new(|this, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.open_command_palette(cx));
                    }),
                    cx,
                ))
                .child(cmd_row(
                    "welcome-toggle-sidebar",
                    IconName::PanelLeft,
                    AppMsg::WelcomeToggleSidebar.get(locale),
                    Some("⌘B"),
                    false,
                    Box::new(|this, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    }),
                    cx,
                ));

            return div()
                .size_full()
                .p(px(SPACE_2XL))
                .bg(ThemeTokens::color(tokens.surface))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(empty_lead)
                .child(first_run_commands);
        }

        let recent_conns_block = (!quick_conns.is_empty()).then(|| {
            let mut block = div()
                .w(px(360.0))
                .pb(px(SPACE_MD))
                .mb(px(SPACE_SM))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .px(px(SPACE_LG))
                        .pb(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(AppMsg::WelcomeRecentConns.get(locale)),
                );
            for (ix, conn) in quick_conns.into_iter().enumerate() {
                let cid = conn.id;
                let is_fav = fav_ids.contains(&cid);
                let conn_tip = conn.name.clone();
                let mut badges = div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_shrink_0()
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(conn.db_type.label_for(locale)),
                    );
                if conn.environment != Environment::Dev || is_staging_tags(&conn.tags) {
                    badges = badges.child(connection_env_badge(
                        conn.environment,
                        &conn.tags,
                        tokens,
                    ));
                }
                if conn.readonly {
                    badges = badges.child(readonly_badge_for(locale, tokens));
                }
                block = block.child(
                    div()
                        .id(SharedString::from(format!("welcome-quick-conn-{ix}")))
                        .w_full()
                        .h(px(ROW_LIST))
                        .px(px(SPACE_LG))
                        .rounded(ThemeTokens::radius_md())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .cursor_pointer()
                        .tooltip(move |window, cx| Tooltip::new(conn_tip.clone()).build(window, cx))
                        .hover(move |s| s.bg(hover_bg))
                        .active({
                            let press_bg = ThemeTokens::color(tokens.surface_active);
                            move |s| s.bg(press_bg)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state
                                .update(cx, |s, cx| s.select_connection(cid, cx));
                        }))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .min_w_0()
                                .flex_1()
                                .child(connection_avatar(
                                    Some(conn.db_type),
                                    Some(conn.environment),
                                    20.0,
                                    tokens,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(if is_fav {
                                            format!("★ {}", conn.name)
                                        } else {
                                            conn.name
                                        }),
                                ),
                        )
                        .child(badges),
                );
            }
            block
        });

        let brand_anchor = div()
            .w(px(360.0))
            .px(px(SPACE_LG))
            .pb(px(SPACE_MD))
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(zql_brand_emblem(30.0, tokens))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(SPACE_SM))
                    .min_w_0()
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(FONT_LG))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child("ZQL"),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(AppMsg::WelcomeSubtitle.get(locale)),
                    ),
            );

        let commands = div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(cmd_row(
                "welcome-new-sql",
                IconName::FilePlus,
                AppMsg::WelcomeNewSql.get(locale),
                Some("⌥N"),
                true,
                Box::new(|this, _, cx| this.open_new_sql_tab_action(cx)),
                cx,
            ))
            .child(cmd_row(
                "welcome-obj-search",
                IconName::Layers,
                AppMsg::WelcomeJumpToObject.get(locale),
                Some("⌘P"),
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.open_object_search(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-cmd-palette",
                IconName::Search,
                AppMsg::WelcomeCmdPalette.get(locale),
                Some("⌘K"),
                false,
                Box::new(|this, _, cx| {
                    this.app_state
                        .update(cx, |s, cx| s.open_command_palette(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-toggle-sidebar",
                IconName::PanelLeft,
                AppMsg::WelcomeToggleSidebar.get(locale),
                Some("⌘B"),
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                }),
                cx,
            ))
            .child(cmd_row(
                "welcome-open-settings",
                IconName::Settings,
                AppMsg::WelcomeConnMgmt.get(locale),
                Some("⌘,"),
                false,
                Box::new(|this, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.open_management(ManagementSection::Connections, cx);
                    });
                }),
                cx,
            ));

        div()
            .size_full()
            .bg(ThemeTokens::color(tokens.surface))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(brand_anchor)
            .children(recent_conns_block)
            .child(commands)
    }
}

impl Clone for TabView {
    fn clone(&self) -> Self {
        match self {
            Self::Sql(v) => Self::Sql(v.clone()),
            Self::CommandWindow(v) => Self::CommandWindow(v.clone()),
            Self::TableData(v) => Self::TableData(v.clone()),
            Self::ObjectDetail(v) => Self::ObjectDetail(v.clone()),
            Self::SchemaObject(v) => Self::SchemaObject(v.clone()),
            Self::Tool(v) => Self::Tool(v.clone()),
            Self::Management(v) => Self::Management(v.clone()),
        }
    }
}

impl Render for WorkbenchRootView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            locale,
            explorer_collapsed,
            explorer_width,
            has_tabs,
            active_tab_id,
            active_tab_opt,
            is_prod_active,
            is_staging_active,
            is_test_active,
            cmd_palette_open,
            obj_search_open,
            bg_popover_open,
            cell_viewer_open,
            confirm_open,
            any_overlay_open,
        ) = {
            let s = self.app_state.read(cx);
            let cmd_open = s.command_palette_open;
            let obj_open = s.object_search_open;
            let bg_open = s.bg_tasks_open;
            let cell_open = s.cell_viewer.is_some();
            let conf_open = s.pending_confirmation.is_some();
            let overlay = cmd_open
                || obj_open
                || bg_open
                || cell_open
                || conf_open
                || self.lifecycle_panel.is_some();
            let exec_conn = s.execution_connection();
            let prod = exec_conn.is_some_and(|c| c.environment == Environment::Prod);
            let staging = !prod && exec_conn.is_some_and(|c| is_staging_tags(&c.tags));
            let test = !prod && !staging && exec_conn.is_some_and(|c| c.environment == Environment::Test);
            (
                s.tokens(),
                s.locale(),
                s.explorer_collapsed,
                s.explorer_width,
                !s.tabs.is_empty(),
                s.active_tab_id.clone(),
                s.active_tab().cloned(),
                prod,
                staging,
                test,
                cmd_open,
                obj_open,
                bg_open,
                cell_open,
                conf_open,
                overlay,
            )
        };

        // 浮层关闭即卸载并释放实体（含其内部 EditorState/tree-sitter-json 语法树与 AppState 观察订阅），
        // 避免 Esc / close_topmost_modal / close_all_modals / 按钮关闭后大对象与订阅长期滞留。
        let active_command_palette = if cmd_palette_open {
            let st = self.app_state.clone();
            Some(
                self.command_palette
                    .get_or_insert_with(|| cx.new(|cx| CommandPaletteModal::new(st, window, cx)))
                    .clone(),
            )
        } else {
            self.command_palette = None;
            None
        };
        let active_object_search = if obj_search_open {
            let st = self.app_state.clone();
            Some(
                self.object_search
                    .get_or_insert_with(|| cx.new(|cx| ObjectSearchModal::new(st, window, cx)))
                    .clone(),
            )
        } else {
            self.object_search = None;
            None
        };
        let active_cell_viewer = if cell_viewer_open {
            let st = self.app_state.clone();
            Some(
                self.cell_viewer_modal
                    .get_or_insert_with(|| cx.new(|cx| CellViewerModal::new(st, cx)))
                    .clone(),
            )
        } else {
            self.cell_viewer_modal = None;
            None
        };
        let active_bg_popover = if bg_popover_open {
            let st = self.app_state.clone();
            Some(
                self.bg_tasks_popover
                    .get_or_insert_with(|| cx.new(|cx| BackgroundTasksPopoverView::new(st, cx)))
                    .clone(),
            )
        } else {
            self.bg_tasks_popover = None;
            None
        };
        let active_confirmation = if confirm_open {
            let st = self.app_state.clone();
            Some(
                self.confirmation_modal
                    .get_or_insert_with(|| {
                        cx.new(|cx| TypedConfirmationModal::new(st, window, cx))
                    })
                    .clone(),
            )
        } else {
            self.confirmation_modal = None;
            None
        };

        // Heal dangling/unmounted focus so global shortcuts never require clicking the window first:
        // 1) Any overlay closed, explorer collapsed, active tab changed, or focus became None.
        // 2) Require 2 consecutive unrendered frames before treating a non-rendered focus handle as
        //    stale, so newly mounted popovers/Select dropdowns/dialogs are never blurred on frame 1.
        let overlay_just_closed = self.prev_overlay_open && !any_overlay_open;
        let explorer_just_collapsed = !self.prev_explorer_collapsed && explorer_collapsed;
        let tab_changed = self.prev_active_tab_id != active_tab_id;
        self.prev_overlay_open = any_overlay_open;
        self.prev_explorer_collapsed = explorer_collapsed;
        self.prev_active_tab_id = active_tab_id.clone();

        if !any_overlay_open {
            let current_focus = window.focused(cx);
            let explicit_restore = overlay_just_closed
                || explorer_just_collapsed
                || tab_changed
                || current_focus.is_none();
            let confirmed_stale = match current_focus {
                Some(ref handle) if !handle.is_rendered(window) => {
                    if self.stale_focus_candidate.as_ref() == Some(handle) {
                        self.stale_focus_candidate = None;
                        true
                    } else {
                        self.stale_focus_candidate = Some(handle.clone());
                        false
                    }
                }
                _ => {
                    self.stale_focus_candidate = None;
                    false
                }
            };
            if explicit_restore || confirmed_stale {
                self.stale_focus_candidate = None;
                window.focus(&self.focus_handle, cx);
            }
        } else {
            self.stale_focus_candidate = None;
        }

        if let Some(ref tab) = active_tab_opt {
            self.ensure_tab_view(tab, window, cx);
        }

        let workspace_content = if let Some(ref id) = active_tab_id
            && let Some(view) = self.tab_views.get(id)
        {
            view.render_any()
        } else {
            self.render_welcome_empty(&tokens, locale, cx).into_any_element()
        };

        let mut body_row = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .pt(px(SHELL_INSET))
            .px(px(SHELL_INSET))
            .flex()
            .flex_row()
            .overflow_hidden();

        if !explorer_collapsed {
            let resizing = self.resizing_explorer;
            let primary = ThemeTokens::color(tokens.primary);
            let resizer_line = if resizing {
                primary
            } else {
                ThemeTokens::transparent()
            };
            let sidebar_panel = div()
                .w(px(explorer_width))
                .h_full()
                .flex_shrink_0()
                .rounded(ThemeTokens::radius_panel())
                .bg(ThemeTokens::color(tokens.panel))
                .shadow(tokens.panel_shadow())
                .overflow_hidden()
                .child(self.explorer.clone());

            let gutter_resizer = div()
                .id("workbench-explorer-resizer")
                .group("shell-gutter-resizer")
                .relative()
                .w(px(SHELL_INSET))
                .h_full()
                .flex_shrink_0()
                .cursor(CursorStyle::ResizeLeftRight)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.resizing_explorer = true;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(2.0))
                        .h_full()
                        .my(px(12.0))
                        .rounded(px(1.0))
                        .bg(resizer_line)
                        .group_hover("shell-gutter-resizer", move |s| s.bg(primary)),
                );

            body_row = body_row.child(sidebar_panel).child(gutter_resizer);
        }

        let main_top_row = div()
            .w_full()
            .h(px(TAB_STRIP_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .when(has_tabs, |d| {
                d.bg(ThemeTokens::color(tokens.surface_subtle))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.tab_strip.clone()),
            )
            .children(has_tabs.then(|| self.header_dock.clone()));

        let mut main_pane = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(ThemeTokens::radius_panel())
            .bg(ThemeTokens::color(tokens.surface))
            .shadow(tokens.panel_shadow())
            .when(is_prod_active, |d| {
                d.border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.danger, 0.55))
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(main_top_row)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(workspace_content),
            );

        if is_prod_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(2.0))
                    .bg(ThemeTokens::color(tokens.danger)),
            );
        } else if is_staging_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.62)),
            );
        } else if is_test_active {
            main_pane = main_pane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.5))
                    .bg(ThemeTokens::color_alpha(tokens.env_test, 0.56)),
            );
        }

        body_row = body_row.child(main_pane);

        div()
            .id("zql-workbench-root")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(ThemeTokens::color(tokens.app_bg))
            .text_color(ThemeTokens::color(tokens.text))
            .text_size(px(FONT_MD))
            .when_some(locale_font_fallbacks(locale), |mut d, fallbacks| {
                d.text_style().font_fallbacks = Some(fallbacks);
                d
            })
            .flex()
            .flex_col()
            .overflow_hidden()
            // Draggable Explorer PaneResizer handlers (offset by Activity Rail width)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if this.resizing_explorer {
                    let x: f32 = ev.position.x.into();
                    let dock_w = x - SHELL_INSET;
                    this.app_state
                        .update(cx, |s, cx| s.set_explorer_width_transient(dock_w, cx));
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.resizing_explorer {
                        this.resizing_explorer = false;
                        this.app_state.read(cx).commit_explorer_width();
                        cx.notify();
                    }
                }),
            )
            // Global workbench keyboard actions
            .on_action(cx.listener(|this, _: &ToggleExplorer, window, cx| {
                this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                if this.app_state.read(cx).explorer_collapsed {
                    window.focus(&this.focus_handle, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleTheme, _, cx| {
                this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.toggle_command_palette(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenObjectSearch, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.toggle_object_search(cx));
            }))
            .on_action(cx.listener(|this, _: &OpenManagementCenter, _, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(None, cx);
                });
            }))
            .on_action(cx.listener(|this, _: &NewSqlTab, _, cx| {
                this.open_new_sql_tab_action(cx);
            }))
            .on_action(cx.listener(|this, _: &NewCommandWindow, _, cx| {
                this.open_new_command_window_action(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseActiveTab, window, cx| {
                this.close_active_tab_action(Some(window), cx);
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.request_close_window_or_hide(Some(window), cx);
            }))
            .on_action(cx.listener(|_, _: &HideApp, _, cx| {
                cx.hide();
            }))
            .on_action(cx.listener(|_, _: &HideOtherApps, _, cx| {
                cx.hide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &ShowAllApps, _, cx| {
                cx.unhide_other_apps();
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &ZoomWindow, window, _| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|this, _: &ExecuteSql, window, cx| {
                this.trigger_active_sql_execute(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExecuteScript, window, cx| {
                this.trigger_active_sql_execute(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FormatSql, window, cx| {
                this.trigger_active_sql_format(window, cx);
            }))
            .on_action(cx.listener(|this, _: &SaveActiveTab, window, cx| {
                this.trigger_active_save(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RefreshExplorer, _, cx| {
                if let Some(cid) = this.app_state.read(cx).active_connection_id {
                    this.app_state.update(cx, |_, cx| {
                        cx.emit(WorkbenchEvent::MetadataInvalidated {
                            connection_id: cid,
                            schema: None,
                        });
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, window, cx| {
                this.close_topmost_modal(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateTab1, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(0, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab2, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(1, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab3, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(2, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab4, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(3, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab5, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(4, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab6, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(5, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab7, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(6, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab8, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(7, cx));
            }))
            .on_action(cx.listener(|this, _: &ActivateTab9, _, cx| {
                this.app_state.update(cx, |s, cx| s.activate_tab_index(8, cx));
            }))
            // Native OS Menu actions
            .on_action(cx.listener(|this, _: &AboutZql, _, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.open_settings(Some(SettingsSection::About), cx);
                });
            }))
            .on_action(cx.listener(|_, _: &CheckUpdates, window, cx| {
                crate::updates::request(window, cx, true);
            }))
            .on_action(cx.listener(|this, _: &OpenDataDir, _, cx| {
                let locale = this.app_state.read(cx).locale();
                let dir = this.services.store.home().root().to_path_buf();
                if let Err(err) = open_directory_in_os_for(&dir, locale) {
                    this.app_state.update(cx, |s, cx| {
                        s.push_error(AppMsg::MenuOpenDataDir.get(locale), None, err, cx);
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &OpenLogsDir, _, cx| {
                let locale = this.app_state.read(cx).locale();
                let dir = this.services.store.home().logs_dir();
                if let Err(err) = open_directory_in_os_for(&dir, locale) {
                    this.app_state.update(cx, |s, cx| {
                        s.push_error(AppMsg::MenuOpenLogsDir.get(locale), None, err, cx);
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &InstallZqlCli, _, cx| {
                let locale = this.app_state.read(cx).locale();
                match install_zql_cli_for(locale) {
                    Ok(msg) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Success,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(err) => {
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(AppMsg::MenuInstallZqlCli.get(locale), None, err, cx);
                        });
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &QuitApp, _, cx| {
                if this.request_quit(cx) {
                    cx.quit();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenConnectionsMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Connections, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenDataSearchMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::DataSearch, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenBackupsMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Backups, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenDiagnosticsMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Sessions, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSchemaDiffMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::SchemaDiff, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenMigrationMgmt, _, cx| {
                this.app_state.update(cx, |s, cx| {
                    s.open_management(ManagementSection::SchemaExport, cx)
                });
            }))
            .on_action(cx.listener(|this, _: &OpenMcpMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Mcp, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenAuditMgmt, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.open_management(ManagementSection::Audit, cx));
            }))
            // Winc floating dual-panel shell on `app_bg` + transparent bottom StatusBar
            .child(body_row)
            .child(self.status_bar.clone())
            // Overlay stack: Lifecycle Panel, Palettes, Cell Viewer, Notification Center, Confirmation Modal (topmost)
            .children(self.lifecycle_panel.clone())
            .children(active_command_palette)
            .children(active_object_search)
            .children(active_cell_viewer)
            .children(active_bg_popover)
            .children(active_confirmation)
    }
}

fn map_active_op_to_summary(item: &ActiveOperationItem, state: &AppState) -> BackgroundTaskSummary {
    let kind = match item.kind {
        OperationKind::Backup => "BACKUP",
        OperationKind::Restore => "RESTORE",
        OperationKind::SqlFile => "SQL_FILE",
        OperationKind::CommandWindow => "COMMAND_WINDOW",
        OperationKind::ScheduledQuery => "SCHEDULED_QUERY",
        OperationKind::DataTransfer => "DATA_TRANSFER",
        OperationKind::Migration => "MIGRATION",
        OperationKind::DriverInstall => "DRIVER_INSTALL",
    };
    let connection_name = item
        .connection_id
        .and_then(|cid| state.connection_by_id(cid))
        .map(|c| c.name.clone());
    let progress_pct = item
        .progress_current
        .saturating_mul(100)
        .checked_div(item.progress_total)
        .map(|pct| pct.min(100) as u8);
    let status_text = match item.phase.as_deref() {
        Some(phase) if !phase.is_empty() => format!("{} · {}", item.status, phase),
        _ => item.status.clone(),
    };
    BackgroundTaskSummary {
        task_id: item.id.clone(),
        kind: kind.to_string(),
        title: item.title.clone(),
        connection_name,
        progress_pct,
        status_text,
        cancellable: true,
    }
}

#[cfg(test)]
mod close_guard_tests {
    use super::*;
    use zql_core::i18n::{contains_cjk, with_locale};

    #[test]
    fn closing_a_batch_accounts_for_all_unfinished_work_together() {
        for &loc in Locale::ALL {
            assert!(CloseGuard::default().reasons_for(loc).is_empty());
        }

        // Simplified Chinese
        let guard = CloseGuard {
            dirty: 3,
            running: 1,
            transactions: 1,
            submitting: 0,
        };
        let cn = guard.reasons_for(Locale::ZhCn);
        assert_eq!(cn.len(), 3);
        assert!(cn.iter().any(|s| s.contains("3 个标签页")));
        assert!(cn.iter().any(|s| s.contains("请求取消")));
        assert!(cn.iter().any(|s| s.contains("回滚")));

        // Traditional Chinese (Taiwan technical terms)
        let tw = guard.reasons_for(Locale::ZhTw);
        assert_eq!(tw.len(), 3);
        assert!(tw.iter().any(|s| s.contains("3 個分頁")));
        assert!(tw.iter().any(|s| s.contains("請求取消")));
        assert!(tw.iter().any(|s| s.contains("交易") && s.contains("回滾")));

        // English plural & singular forms + zero CJK
        let en_plural_guard = CloseGuard {
            dirty: 3,
            running: 2,
            transactions: 2,
            submitting: 4,
        };
        let en_plural_reasons = en_plural_guard.reasons_for(Locale::En);
        assert_eq!(en_plural_reasons.len(), 4);
        assert!(en_plural_reasons[0].contains("3 tabs have"));
        assert!(en_plural_reasons[1].contains("2 SQL queries are"));
        assert!(en_plural_reasons[2].contains("2 open manual SQL transactions;"));
        assert!(en_plural_reasons[3].contains("4 tabs are"));
        for reason in &en_plural_reasons {
            assert!(!contains_cjk(reason), "English reason contains CJK: {reason:?}");
        }

        let en_singular_guard = CloseGuard {
            dirty: 1,
            running: 1,
            transactions: 1,
            submitting: 1,
        };
        let en_singular_reasons = en_singular_guard.reasons_for(Locale::En);
        assert_eq!(en_singular_reasons.len(), 4);
        assert!(en_singular_reasons[0].contains("1 tab has"));
        assert!(en_singular_reasons[1].contains("1 SQL query is"));
        assert!(en_singular_reasons[2].contains("1 open manual SQL transaction;"));
        assert!(en_singular_reasons[3].contains("1 tab is"));

        // `reasons()` delegates to `current_locale()`
        with_locale(Locale::En, || {
            let delegated = en_singular_guard.reasons();
            assert_eq!(delegated, en_singular_reasons);
        });
        with_locale(Locale::ZhTw, || {
            let delegated = guard.reasons();
            assert_eq!(delegated, tw);
        });
    }

    #[test]
    fn locale_font_fallbacks_match_platform_rules() {
        assert!(locale_font_fallbacks(Locale::En).is_none());
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                locale_font_fallbacks(Locale::ZhTw)
                    .unwrap()
                    .fallback_list(),
                &["PingFang TC".to_string(), "Hiragino Sans CNS".to_string()]
            );
            assert_eq!(
                locale_font_fallbacks(Locale::ZhCn)
                    .unwrap()
                    .fallback_list(),
                &["PingFang SC".to_string()]
            );
        }
        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                locale_font_fallbacks(Locale::ZhTw)
                    .unwrap()
                    .fallback_list(),
                &[
                    "Microsoft JhengHei UI".to_string(),
                    "Microsoft JhengHei".to_string()
                ]
            );
            assert_eq!(
                locale_font_fallbacks(Locale::ZhCn)
                    .unwrap()
                    .fallback_list(),
                &[
                    "Microsoft YaHei UI".to_string(),
                    "Microsoft YaHei".to_string()
                ]
            );
        }
    }

    #[test]
    fn refresh_dynamic_tab_titles_tracks_locale_without_touching_custom_titles() {
        let mut tabs = vec![
            DocumentTab {
                id: DocumentTabId::CommandWindow("cmd-1".into()),
                title: AppMsg::TabCommandWindow.get(Locale::ZhCn).into(),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::CommandWindow("cmd-routine-1".into()),
                title: i18n::format_cmd_window_routine_title("sp_sync", Locale::ZhCn),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::ObjectDetail {
                    connection_id: 1,
                    schema: Some("public".into()),
                    name: "orders".into(),
                    object_type: "TABLE".into(),
                },
                title: format_table_structure_tab_title("orders", Locale::ZhCn),
                connection_id: 1,
                execution_schema: Some("public".into()),
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::Sql("sql-1".into()),
                title: format_sql_tab_title(2, Locale::ZhCn),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
            DocumentTab {
                id: DocumentTabId::Sql("sql-custom".into()),
                title: "My Custom Report".into(),
                connection_id: 1,
                execution_schema: None,
                dirty: false,
                initial_sql: None,
            },
        ];

        assert!(refresh_dynamic_tab_titles(&mut tabs, Locale::En));
        assert_eq!(tabs[0].title, "Command Console");
        assert_eq!(tabs[1].title, "Console: sp_sync");
        assert_eq!(tabs[2].title, "orders · Structure");
        assert_eq!(tabs[3].title, "Query 2");
        assert_eq!(tabs[4].title, "My Custom Report");

        assert!(refresh_dynamic_tab_titles(&mut tabs, Locale::ZhTw));
        assert_eq!(tabs[0].title, "命令視窗");
        assert_eq!(tabs[1].title, "命令視窗: sp_sync");
        assert_eq!(tabs[2].title, "orders · 結構");
        assert_eq!(tabs[3].title, "查詢 2");
        assert_eq!(tabs[4].title, "My Custom Report");
    }

    #[test]
    fn build_schema_catalog_from_complete_loads_unthrottled_and_deduplicates_views() {
        let mut raw_objects: Vec<zql_engine::RawObjectSummary> = (0..500usize)
            .map(|i| zql_engine::RawObjectSummary {
                schema_name: Some("sales".into()),
                name: format!("tbl_{i:04}"),
                object_type: "TABLE".into(),
                remarks: None,
            })
            .collect();
        raw_objects.push(zql_engine::RawObjectSummary {
            schema_name: Some("sales".into()),
            name: "v_orders".into(),
            object_type: "VIEW".into(),
            remarks: Some("订单视图".into()),
        });
        raw_objects.push(zql_engine::RawObjectSummary {
            schema_name: Some("sales".into()),
            name: "mv_daily".into(),
            object_type: "MATERIALIZED_VIEW".into(),
            remarks: None,
        });

        let complete = CompleteSchemaCatalog {
            schema_name: Some("sales".into()),
            objects: Arc::new(raw_objects),
            schema_objects: Arc::new(vec![
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::View,
                    schema_name: Some("sales".into()),
                    name: "v_orders".into(),
                    status: "VALID".into(),
                    object_key: "View:sales:v_orders".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::MaterializedView,
                    schema_name: Some("sales".into()),
                    name: "mv_daily".into(),
                    status: "VALID".into(),
                    object_key: "MaterializedView:sales:mv_daily".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Function,
                    schema_name: Some("sales".into()),
                    name: "calc_tax".into(),
                    status: "VALID".into(),
                    object_key: "Function:sales:calc_tax".into(),
                    subtype: Some("SCALAR".into()),
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Procedure,
                    schema_name: Some("sales".into()),
                    name: "sync_ledger".into(),
                    status: "VALID".into(),
                    object_key: "Procedure:sales:sync_ledger".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Sequence,
                    schema_name: Some("sales".into()),
                    name: "seq_id".into(),
                    status: "VALID".into(),
                    object_key: "Sequence:sales:seq_id".into(),
                    subtype: None,
                },
                zql_engine::SchemaObjectSummary {
                    kind: SchemaObjectKind::Trigger,
                    schema_name: Some("sales".into()),
                    name: "trg_audit".into(),
                    status: "VALID".into(),
                    object_key: "Trigger:sales:trg_audit".into(),
                    subtype: None,
                },
            ]),
        };

        let cat = build_schema_catalog_from_complete(
            7,
            Some("sales".into()),
            vec!["sales".into(), "analytics".into()],
            &complete,
        );

        assert!(cat.objects_loaded);
        assert!(!cat.remarks_loaded);
        assert!(!cat.has_more, "无前端截断阈值下 has_more 必须为 false");
        assert!(!cat.truncated);
        assert_eq!(cat.active_schema.as_deref(), Some("sales"));
        assert_eq!(cat.tables.len(), 500, "超过 200 张表也不应截断");
        assert_eq!(cat.views.len(), 1, "VIEW 必须去重且保留原始 remarks");
        assert_eq!(cat.views[0].comment.as_deref(), Some("订单视图"));
        assert_eq!(cat.materialized_views.len(), 1, "MATERIALIZED_VIEW 必须去重");
        assert_eq!(cat.functions.len(), 1);
        assert_eq!(cat.functions[0].comment.as_deref(), Some("SCALAR"));
        assert_eq!(cat.procedures.len(), 1);
        assert_eq!(cat.sequences.len(), 1);
        assert_eq!(cat.triggers.len(), 1);
        assert_eq!(cat.total_count, 506);
        assert_eq!(cat.loaded_count(), 506);
    }

    #[test]
    fn namespace_fetch_isolation_and_error_retry_never_creates_empty_catalog_shell() {
        let mut state = AppState::new(None);
        // 首次连接未拉取命名空间：允许拉取
        assert!(should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 正在加载时阻止并发重复拉取
        state.namespaces.insert(
            42,
            zql_ui_shell::NamespaceListState {
                schemas: Vec::new(),
                loading: true,
                error: None,
            },
        );
        assert!(!should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 加载失败时允许在切换页签/连接后自动重试
        state.namespaces.insert(
            42,
            zql_ui_shell::NamespaceListState {
                schemas: Vec::new(),
                loading: false,
                error: Some("connection timeout".into()),
            },
        );
        assert!(should_fetch_connection_namespaces(&state, 42));
        assert!(!state.catalogs.contains_key(&42));

        // 成功后写入 namespaces 且绝不在 catalogs / schema_catalogs 中制造空壳目录
        let _ = state.apply_set_connection_namespaces(42, vec!["public".into(), "analytics".into()]);
        assert!(!should_fetch_connection_namespaces(&state, 42));
        assert_eq!(state.connection_schema_names(42), &["public", "analytics"]);
        assert!(!state.catalogs.contains_key(&42));
        assert!(state.schema_catalog_ref(42, Some("public")).is_none());

        // 真实返回 0 个命名空间也不应死循环重复拉取
        let _ = state.apply_set_connection_namespaces(99, Vec::new());
        assert!(!should_fetch_connection_namespaces(&state, 99));
    }

    #[test]
    fn explorer_object_remarks_load_only_when_enabled_and_unloaded() {
        let mut state = AppState::new(None);
        let mut cat = SchemaCatalog {
            active_schema: Some("public".into()),
            schemas: vec!["public".into()],
            objects_loaded: true,
            remarks_loaded: false,
            ..Default::default()
        };
        cat.push_items_dedup(vec![CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "users".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        }]);
        state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(cat));

        let mut in_flight = HashSet::new();
        // 默认关闭注释开关：绝不触发慢注释查库
        assert!(!state.explorer_show_comments);
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));

        // 开启开关后：允许按需拉取
        state.explorer_show_comments = true;
        assert!(should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));

        // 在途去重：同一 (cid, schema) 不重复触发
        in_flight.insert((1, "public".to_string()));
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("PUBLIC")
        ));
        in_flight.clear();

        // 回填完成（remarks_loaded = true）后不再重复查询
        let mut remarks = HashMap::new();
        remarks.insert("users".to_string(), "用户表".to_string());
        assert!(state.apply_schema_object_remarks(1, Some("public"), &remarks));
        assert!(!should_load_explorer_object_remarks(
            &state,
            &in_flight,
            1,
            Some("public")
        ));
    }

    #[test]
    fn metadata_invalidation_only_refreshes_matching_sidebar_scope() {
        // 不同连接不刷新左侧
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            2,
            Some("s1")
        ));
        // 同连接但后台 SQL 页签在 S2 执行 DDL，不覆盖左侧 S1 对象树
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            1,
            Some("s2")
        ));
        // 同连接同 Schema（忽略大小写与空白）才刷新左侧
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            Some("S1"),
            Some("S1"),
            1,
            Some("  s1 ")
        ));
        // 同连接全连接失效（schema == None）刷新左侧
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            Some("s1"),
            Some("s1"),
            1,
            None
        ));
        // explorer_schema 尚未显式设置时，按 active_catalog_schema 守卫不被 S2 覆盖
        assert!(!should_refresh_explorer_on_invalidation(
            Some(1),
            None,
            Some("s1"),
            1,
            Some("s2")
        ));
        assert!(should_refresh_explorer_on_invalidation(
            Some(1),
            None,
            Some("s1"),
            1,
            Some("s1")
        ));
    }

    #[test]
    fn workbench_source_guards_enforce_unthrottled_catalog_and_deferred_modal_guard() {
        let workbench_src = include_str!("workbench.rs");
        let prod_end = workbench_src
            .find("#[cfg(test)]")
            .unwrap_or(workbench_src.len());
        let prod = &workbench_src[..prod_end];
        assert!(
            !prod.contains("EXPLORER_PAGE_SIZE"),
            "workbench.rs 生产代码不得残留 EXPLORER_PAGE_SIZE 前端分页切片"
        );
        assert!(
            prod.contains("list_complete_schema_catalog"),
            "workbench.rs 必须接入 list_complete_schema_catalog 全量共享目录"
        );
        assert!(
            prod.contains("GlobalState::is_in_deferred_context(cx)"),
            "close_topmost_modal 必须校验 GlobalState::is_in_deferred_context(cx)"
        );

        let app_src = include_str!("app.rs");
        let app_prod_end = app_src.find("#[cfg(test)]").unwrap_or(app_src.len());
        assert!(
            app_src[..app_prod_end].contains("GlobalState::is_in_deferred_context(cx)"),
            "app.rs 全局 CloseModal 入口必须校验 GlobalState::is_in_deferred_context(cx)"
        );

        let inv_fn_start = prod
            .find("fn invalidate_and_refresh(")
            .expect("invalidate_and_refresh exists");
        let inv_fn_end = prod[inv_fn_start..]
            .find("fn ensure_connection_namespaces(")
            .map(|rel| inv_fn_start + rel)
            .expect("ensure_connection_namespaces follows invalidate_and_refresh");
        let inv_fn_body = &prod[inv_fn_start..inv_fn_end];
        let inv_meta_pos = inv_fn_body
            .find("invalidate_connection(connection_id)")
            .expect("invalidate_connection call");
        let evict_pos = inv_fn_body
            .find("services.engine.pools.evict(connection_id)")
            .expect("pools.evict call");
        assert!(
            inv_meta_pos < evict_pos,
            "invalidate_and_refresh 必须先失效引擎元数据缓存再淘汰连接池"
        );
        assert!(
            inv_fn_body.contains("refresh_catalog_with_options(connection_id, explorer_schema, true, cx)"),
            "invalidate_and_refresh 必须以 force_reload=true 重新拉取，避免被并发编辑器旧缓存短路"
        );
    }

    #[test]
    fn force_reload_bypasses_cached_schema_catalog_even_after_concurrent_stale_writeback() {
        let mut state = AppState::new(None);
        let mut stale_cat = SchemaCatalog {
            active_schema: Some("public".into()),
            schemas: vec!["public".into()],
            objects_loaded: true,
            ..Default::default()
        };
        stale_cat.push_items_dedup(vec![CatalogObjectItem {
            connection_id: 1,
            schema: Some("public".into()),
            name: "old_table".into(),
            object_type: "TABLE".into(),
            kind: None,
            comment: None,
        }]);
        state.apply_set_schema_catalog(1, Some("public".into()), Arc::new(stale_cat));

        // 被动切 Schema（force_reload = false）允许零查库复用
        assert!(find_reusable_cached_catalog(&state, 1, Some("public"), false).is_some());
        assert!(find_reusable_cached_catalog(&state, 1, Some("  PUBLIC "), false).is_some());
        // 显式失效刷新（force_reload = true）即使已有完整缓存也必须跳过短路强制查库
        assert!(find_reusable_cached_catalog(&state, 1, Some("public"), true).is_none());
        // 未指定明确 Schema 时同样不走短路
        assert!(find_reusable_cached_catalog(&state, 1, None, false).is_none());
    }

    #[test]
    fn select_lru_eviction_targets_evicts_oldest_inactive_evictable_tabs_only() {
        let t1 = DocumentTabId::Sql("tab-1".into());
        let t2 = DocumentTabId::Sql("tab-2".into());
        let t3 = DocumentTabId::Sql("tab-3".into());
        let t4 = DocumentTabId::Sql("tab-4".into());

        let entries = vec![
            (t1.clone(), 1, 50, true),  // 最久未访问，可淘汰
            (t2.clone(), 2, 60, false), // 有未提交编辑/运行中，绝不淘汰
            (t3.clone(), 3, 50, true),  // 次久未访问，可淘汰
            (t4.clone(), 4, 50, true),  // 当前激活标签，绝不淘汰
        ];
        // 总计 210，预算 250 -> 无需淘汰
        assert!(select_lru_eviction_targets(&entries, Some(&t4), 250).is_empty());
        // 总计 210，预算 170 -> 仅需淘汰最旧的 t1 (210 - 50 = 160 <= 170)
        assert_eq!(
            select_lru_eviction_targets(&entries, Some(&t4), 170),
            vec![t1.clone()]
        );
        // 总计 210，预算 110 -> 跳过不可淘汰的 t2 与激活的 t4，依次淘汰 t1、t3 (210 - 100 = 110)
        assert_eq!(
            select_lru_eviction_targets(&entries, Some(&t4), 110),
            vec![t1, t3]
        );
    }
}
