use crate::{
    header::{connection_switcher, favorite_connections_button},
    i18n::{
        ExplorerMsg,
        explorer::{
            format_explorer_columns_error, format_explorer_jump_label, format_explorer_load_more,
            format_explorer_schema_tooltip, format_explorer_server_search,
            format_table_query_tab_title, format_table_structure_tab_title,
        },
        shell::format_shortcut_tooltip,
    },
    primitives::{
        ErrorBanner, PanelEmpty, PanelLoading, inline_spinner, key_badge, matched_text,
        selection_rail, window_drag_area, zql_icon_button,
    },
    state::{
        AppState, CatalogObjectItem, DocumentTab, DocumentTabId, ExplorerColumnItem, SchemaCatalog,
        TableColumnCacheKey, WorkbenchEvent, is_system_schema,
    },
    theme::{
        CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_SM, ICON_XS, ROW_LIST, ROW_TREE,
        SIDEBAR_CONN_ROW_HEIGHT, SIDEBAR_HEAD_HEIGHT, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
        SPACE_SM, SPACE_XS, ThemeMode, ThemeTokens, active_mono_font, traffic_light_safe_width,
    },
};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::{cell::Cell, collections::HashSet, ops::Range, rc::Rc, sync::Arc, time::Duration};
use zql_core::i18n::Locale;
use zql_core::sql_export::quote_sql_identifier_for_db;
use zql_core::{DbType, ManagementSection, ObjectRef, SchemaObjectKind};

/// Build a dialect-valid preview `SELECT` statement with properly quoted schema/table
/// identifiers and row-limit clause for the given [`DbType`].
pub fn build_explorer_preview_select(
    db_type: Option<DbType>,
    schema: Option<&str>,
    table: &str,
    limit: usize,
) -> String {
    let quoted_table = quote_sql_identifier_for_db(db_type, table);
    let target = match schema.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sc) => {
            let quoted_sc = quote_sql_identifier_for_db(db_type, sc);
            format!("{quoted_sc}.{quoted_table}")
        }
        None => quoted_table,
    };
    match db_type {
        Some(DbType::SqlServer) => format!("SELECT TOP {limit} * FROM {target};\n"),
        Some(DbType::Oracle | DbType::OceanBaseOracle) => {
            format!("SELECT * FROM {target}\nFETCH FIRST {limit} ROWS ONLY;\n")
        }
        _ => format!("SELECT * FROM {target}\nLIMIT {limit};\n"),
    }
}

/// Threshold above which explorer search input enables an 80ms debounce (<= 2,000 keeps 0ms instant filter).
pub(crate) const EXPLORER_FILTER_DEBOUNCE_THRESHOLD: usize = 2_000;
const EXPLORER_FILTER_DEBOUNCE_MS: u64 = 80;

/// Decide whether the sidebar filter bar should wrap the Schema selector and object filter
/// input onto two full-width rows so neither the filter placeholder (`过滤对象...` /
/// `Filter objects...`) nor the active schema name gets clipped when the sidebar is narrow.
pub(crate) fn should_stack_explorer_filter_bar(
    explorer_width: f32,
    locale: Locale,
    schema_label: &str,
) -> bool {
    const CHROME_OVERHEAD: f32 = SPACE_MD * 2.0 + SPACE_XS;
    let min_filter_width = match locale {
        Locale::En => 156.0,
        Locale::ZhCn | Locale::ZhTw => 126.0,
    };
    let est_label_w: f32 = schema_label
        .chars()
        .map(|c| if c.is_ascii() { 8.5 } else { 13.5 })
        .sum::<f32>()
        .min(108.0);
    let est_schema_chip_w = 52.0 + est_label_w;
    explorer_width < CHROME_OVERHEAD + min_filter_width + est_schema_chip_w
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ExplorerObjectKind {
    #[default]
    Tables,
    Views,
    MaterializedViews,
    Sequences,
    Triggers,
    Procedures,
    Functions,
}

impl ExplorerObjectKind {
    pub const ALL: [Self; 7] = [
        Self::Tables,
        Self::Views,
        Self::MaterializedViews,
        Self::Sequences,
        Self::Triggers,
        Self::Procedures,
        Self::Functions,
    ];

    pub const fn label_for(self, locale: Locale) -> &'static str {
        match self {
            Self::Tables => ExplorerMsg::KindTables.get(locale),
            Self::Views => ExplorerMsg::KindViews.get(locale),
            Self::MaterializedViews => ExplorerMsg::KindMaterializedViews.get(locale),
            Self::Sequences => ExplorerMsg::KindSequences.get(locale),
            Self::Triggers => ExplorerMsg::KindTriggers.get(locale),
            Self::Procedures => ExplorerMsg::KindProcedures.get(locale),
            Self::Functions => ExplorerMsg::KindFunctions.get(locale),
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Tables => IconName::Table2,
            Self::Views | Self::MaterializedViews => IconName::Eye,
            Self::Sequences => IconName::Hash,
            Self::Triggers => IconName::Zap,
            Self::Procedures | Self::Functions => IconName::Code,
        }
    }

    pub fn items(self, cat: &SchemaCatalog) -> &[CatalogObjectItem] {
        match self {
            Self::Tables => &cat.tables,
            Self::Views => &cat.views,
            Self::MaterializedViews => &cat.materialized_views,
            Self::Sequences => &cat.sequences,
            Self::Triggers => &cat.triggers,
            Self::Procedures => &cat.procedures,
            Self::Functions => &cat.functions,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExplorerWatchFingerprint {
    pub(crate) theme_mode: ThemeMode,
    pub(crate) locale: Locale,
    pub(crate) collapsed: bool,
    pub(crate) active_connection_id: Option<i64>,
    pub(crate) connections_revision: u64,
    pub(crate) namespaces_revision: u64,
    pub(crate) explorer_schema: Option<String>,
    pub(crate) explorer_show_comments: bool,
    pub(crate) filter_bar_stacked: bool,
    pub(crate) catalog_state: Option<(u64, bool, bool, bool, usize, usize)>,
    pub(crate) columns_revision: u64,
    pub(crate) favorites_revision: u64,
    pub(crate) active_object_tab: Option<(i64, Option<String>, String)>,
    pub(crate) custom_shortcuts_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExplorerTreeCacheKey {
    pub(crate) connection_id: i64,
    pub(crate) locale: Locale,
    pub(crate) explorer_schema: Option<String>,
    pub(crate) catalog_revision: u64,
    pub(crate) catalog_page: usize,
    pub(crate) catalog_total: usize,
    pub(crate) catalog_has_more: bool,
    pub(crate) catalog_loading_more: bool,
    pub(crate) catalog_loaded_keyword: String,
    pub(crate) columns_revision: u64,
    pub(crate) favorites_revision: u64,
    pub(crate) keyword: String,
    pub(crate) favorites_only: bool,
    pub(crate) local_tree_version: u64,
}

#[derive(Clone, Debug)]
enum ExplorerVirtualRow {
    FavoritesHeader {
        count: usize,
        expanded: bool,
    },
    KindHeader {
        kind: ExplorerObjectKind,
        count: usize,
        expanded: bool,
        connection_id: i64,
        schema: Option<String>,
    },
    EmptyGroupHint {
        kind: ExplorerObjectKind,
    },
    FavoriteItem {
        seq: usize,
        item: Arc<CatalogObjectItem>,
        is_expanded: bool,
    },
    ObjectItem {
        seq: usize,
        kind: ExplorerObjectKind,
        item_idx: usize,
        is_fav: bool,
        is_expanded: bool,
    },
    ColumnsLoading {
        seq: usize,
    },
    ColumnsError {
        seq: usize,
        message: String,
    },
    ColumnsEmpty {
        seq: usize,
    },
    ColumnItem {
        obj_seq: usize,
        col_ix: usize,
        table_name: SharedString,
        col: ExplorerColumnItem,
    },
    LoadMore {
        connection_id: i64,
        schema: Option<String>,
        loaded_keyword: String,
        next_page: usize,
        remaining: usize,
        loading_more: bool,
    },
    ServerSearch {
        connection_id: i64,
        schema: Option<String>,
        keyword: String,
    },
}

fn contains_ignore_case(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn active_object_tab_key(tab_id: Option<&DocumentTabId>) -> Option<(i64, Option<String>, String)> {
    match tab_id? {
        DocumentTabId::TableData {
            connection_id,
            schema,
            table,
        } => Some((*connection_id, schema.clone(), table.to_ascii_lowercase())),
        DocumentTabId::ObjectDetail {
            connection_id,
            schema,
            name,
            ..
        }
        | DocumentTabId::SchemaObject {
            connection_id,
            schema,
            name,
            ..
        } => Some((*connection_id, schema.clone(), name.to_ascii_lowercase())),
        _ => None,
    }
}

/// Winc floating sidebar panel content:
/// - Row 1: traffic-light safe area + sidebar toggle + window drag region + explorer actions
/// - Row 2: full-width database product vector icon connection switcher
/// - Body: filter + schema chip & virtualized collapsible object tree (`uniform_list`)
pub struct ResourceExplorerView {
    app_state: Entity<AppState>,
    search_input: Entity<InputState>,
    tree_scroll_handle: UniformListScrollHandle,
    expanded_kinds: HashSet<ExplorerObjectKind>,
    favorites_expanded: bool,
    favorites_only: bool,
    expanded_tables: HashSet<TableColumnCacheKey>,
    local_tree_version: u64,
    last_watch: Option<ExplorerWatchFingerprint>,
    cached_catalog: Arc<SchemaCatalog>,
    cached_tree_key: Option<ExplorerTreeCacheKey>,
    cached_rows: Vec<ExplorerVirtualRow>,
    cached_fav_empty: bool,
    debounced_keyword: String,
    filter_debounce_seq: u64,
    filter_debounce_task: Option<gpui_kit::Task<()>>,
    drag_armed: Rc<Cell<bool>>,
    _subscriptions: Vec<Subscription>,
}

fn resolve_explorer_catalog_ref<'a>(
    state: &'a AppState,
    connection_id: i64,
    explorer_schema: Option<&str>,
) -> Option<&'a SchemaCatalog> {
    if let Some(cat) = state.catalogs.get(&connection_id)
        && (cat.loading || cat.error.is_some())
        && cat.matches_schema(explorer_schema)
    {
        return Some(cat.as_ref());
    }
    state
        .schema_catalog_ref(connection_id, explorer_schema)
        .or_else(|| state.catalogs.get(&connection_id).map(Arc::as_ref))
}

fn resolve_explorer_catalog(
    state: &AppState,
    connection_id: i64,
    explorer_schema: Option<&str>,
) -> Option<Arc<SchemaCatalog>> {
    if let Some(cat) = state.catalogs.get(&connection_id)
        && (cat.loading || cat.error.is_some())
        && cat.matches_schema(explorer_schema)
    {
        return Some(Arc::clone(cat));
    }
    state
        .schema_catalog(connection_id, explorer_schema)
        .or_else(|| state.catalogs.get(&connection_id).map(Arc::clone))
}

impl ResourceExplorerView {
    pub(crate) fn compute_watch_fingerprint(state: &AppState) -> ExplorerWatchFingerprint {
        let catalog_state = state.active_connection_id.and_then(|cid| {
            resolve_explorer_catalog_ref(state, cid, state.explorer_schema.as_deref()).map(|c| {
                (
                    c.revision,
                    c.loading,
                    c.loading_more,
                    c.error.is_some(),
                    c.page,
                    c.total_count,
                )
            })
        });
        let locale = state.locale();
        let schema_label = state
            .explorer_schema
            .as_deref()
            .unwrap_or_else(|| ExplorerMsg::SchemaDefault.get(locale));
        ExplorerWatchFingerprint {
            theme_mode: state.theme_mode,
            locale,
            collapsed: state.explorer_collapsed,
            active_connection_id: state.active_connection_id,
            connections_revision: state.connections_revision,
            namespaces_revision: state.namespaces_revision,
            explorer_schema: state.explorer_schema.clone(),
            explorer_show_comments: state.explorer_show_comments,
            filter_bar_stacked: should_stack_explorer_filter_bar(
                state.explorer_width,
                locale,
                schema_label,
            ),
            catalog_state,
            columns_revision: state.explorer_columns_revision,
            favorites_revision: state.favorites_revision,
            active_object_tab: active_object_tab_key(state.active_tab_id.as_ref()),
            custom_shortcuts_revision: state.custom_shortcuts_revision,
        }
    }

    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ExplorerMsg::FilterPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(
            &search_input,
            window,
            |this, input, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => {
                    let next_kw = input.read(cx).value().trim().to_lowercase();
                    let total_objects = {
                        let st = this.app_state.read(cx);
                        st.active_connection_id
                            .and_then(|cid| {
                                resolve_explorer_catalog_ref(st, cid, st.explorer_schema.as_deref())
                            })
                            .map_or(0, SchemaCatalog::loaded_count)
                    };
                    this.filter_debounce_seq = this.filter_debounce_seq.wrapping_add(1);
                    if next_kw.is_empty() || total_objects <= EXPLORER_FILTER_DEBOUNCE_THRESHOLD {
                        this.filter_debounce_task = None;
                        if this.debounced_keyword != next_kw {
                            this.debounced_keyword = next_kw;
                            cx.notify();
                        }
                    } else {
                        let seq = this.filter_debounce_seq;
                        this.filter_debounce_task = Some(cx.spawn(async move |view, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(EXPLORER_FILTER_DEBOUNCE_MS))
                                .await;
                            let _ = view.update(cx, |this, cx| {
                                if this.filter_debounce_seq == seq
                                    && this.debounced_keyword != next_kw
                                {
                                    this.debounced_keyword = next_kw;
                                    cx.notify();
                                }
                            });
                        }));
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let kw_raw = input.read(cx).value().trim().to_string();
                    let kw_lower = kw_raw.to_lowercase();
                    this.filter_debounce_seq = this.filter_debounce_seq.wrapping_add(1);
                    this.filter_debounce_task = None;
                    if this.debounced_keyword != kw_lower {
                        this.debounced_keyword = kw_lower;
                        cx.notify();
                    }
                    let (cid_opt, sc, should_server_search) = {
                        let st = this.app_state.read(cx);
                        let cat = st.active_connection_id.and_then(|cid| {
                            resolve_explorer_catalog_ref(st, cid, st.explorer_schema.as_deref())
                        });
                        let server_mode =
                            cat.is_some_and(|c| c.has_more || !c.loaded_keyword.is_empty());
                        (
                            st.active_connection_id,
                            st.explorer_schema.clone(),
                            server_mode,
                        )
                    };
                    if should_server_search && let Some(cid) = cid_opt {
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                connection_id: cid,
                                schema: sc,
                                keyword: kw_raw,
                                page: 0,
                            });
                        });
                    }
                }
                _ => {}
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, app_state, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::LanguageChanged(locale) => {
                    this.search_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            ExplorerMsg::FilterPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
                WorkbenchEvent::AuthStateChanged
                    if app_state.read(cx).auth_state.needs_login =>
                {
                    this.filter_debounce_seq = this.filter_debounce_seq.wrapping_add(1);
                    this.filter_debounce_task = None;
                    this.debounced_keyword.clear();
                    this.favorites_only = false;
                    this.expanded_tables.clear();
                    this.cached_tree_key = None;
                    this.cached_rows.clear();
                    this.local_tree_version = this.local_tree_version.wrapping_add(1);
                    this.search_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                    });
                    cx.notify();
                }
                _ => {}
            },
        );
        let initial_watch = Self::compute_watch_fingerprint(app_state.read(cx));
        let app_obs = cx.observe(&app_state, |this, state, cx| {
            let next = Self::compute_watch_fingerprint(state.read(cx));
            if this.last_watch.as_ref() != Some(&next) {
                this.last_watch = Some(next);
                cx.notify();
            }
        });

        let mut expanded_kinds = HashSet::new();
        expanded_kinds.insert(ExplorerObjectKind::Tables);
        expanded_kinds.insert(ExplorerObjectKind::Views);

        Self {
            app_state,
            search_input,
            tree_scroll_handle: UniformListScrollHandle::new(),
            expanded_kinds,
            favorites_expanded: true,
            favorites_only: false,
            expanded_tables: HashSet::new(),
            local_tree_version: 0,
            last_watch: Some(initial_watch),
            cached_catalog: Arc::new(SchemaCatalog::default()),
            cached_tree_key: None,
            cached_rows: Vec::new(),
            cached_fav_empty: true,
            debounced_keyword: String::new(),
            filter_debounce_seq: 0,
            filter_debounce_task: None,
            drag_armed: Rc::new(Cell::new(false)),
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    fn toggle_kind_group(&mut self, kind: ExplorerObjectKind, cx: &mut Context<Self>) {
        if !self.expanded_kinds.remove(&kind) {
            self.expanded_kinds.insert(kind);
        }
        self.local_tree_version = self.local_tree_version.wrapping_add(1);
        cx.notify();
    }

    fn toggle_table_columns(
        &mut self,
        connection_id: i64,
        schema: Option<String>,
        table: &str,
        cx: &mut Context<Self>,
    ) {
        let key = TableColumnCacheKey::new(connection_id, schema.clone(), table);
        if !self.expanded_tables.remove(&key) {
            self.expanded_tables.insert(key.clone());
            let need_fetch = self
                .app_state
                .read(cx)
                .explorer_table_columns
                .get(&key)
                .is_none_or(|e| e.error.is_some());
            if need_fetch {
                let tbl_name = table.to_string();
                self.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::LoadExplorerTableColumns {
                        connection_id,
                        schema,
                        table: tbl_name,
                    });
                });
            }
        }
        self.local_tree_version = self.local_tree_version.wrapping_add(1);
        cx.notify();
    }

    fn collapse_all_groups(&mut self, cx: &mut Context<Self>) {
        self.expanded_kinds.clear();
        self.expanded_tables.clear();
        self.local_tree_version = self.local_tree_version.wrapping_add(1);
        cx.notify();
    }

    fn expand_all_groups(&mut self, cx: &mut Context<Self>) {
        for k in ExplorerObjectKind::ALL {
            self.expanded_kinds.insert(k);
        }
        self.local_tree_version = self.local_tree_version.wrapping_add(1);
        cx.notify();
    }

    fn open_item_primary(&self, item: &CatalogObjectItem, cx: &mut Context<Self>) {
        let obj_ref = ObjectRef {
            connection_id: item.connection_id,
            schema_name: item.schema.clone(),
            object_name: item.name.clone(),
            object_type: item.object_type.clone(),
        };
        let tab = if let Some(kind) = item.kind {
            DocumentTab {
                id: DocumentTabId::SchemaObject {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    kind,
                    name: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        } else {
            DocumentTab {
                id: DocumentTabId::TableData {
                    connection_id: item.connection_id,
                    schema: item.schema.clone(),
                    table: item.name.clone(),
                },
                title: item.name.clone(),
                connection_id: item.connection_id,
                execution_schema: item.schema.clone(),
                dirty: false,
                initial_sql: None,
            }
        };
        self.app_state.update(cx, |s, cx| {
            s.record_recent_object(obj_ref, cx);
            s.open_or_activate_tab(tab, cx);
        });
    }

    fn is_item_active(item: &CatalogObjectItem, active_tab_id: Option<&DocumentTabId>) -> bool {
        let Some(tab_id) = active_tab_id else {
            return false;
        };
        match tab_id {
            DocumentTabId::TableData {
                connection_id,
                schema,
                table,
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && table.eq_ignore_ascii_case(&item.name)
            }
            DocumentTabId::ObjectDetail {
                connection_id,
                schema,
                name,
                ..
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && name.eq_ignore_ascii_case(&item.name)
            }
            DocumentTabId::SchemaObject {
                connection_id,
                schema,
                name,
                ..
            } => {
                *connection_id == item.connection_id
                    && *schema == item.schema
                    && name.eq_ignore_ascii_case(&item.name)
            }
            _ => false,
        }
    }

    fn item_icon(item: &CatalogObjectItem) -> IconName {
        match item.kind {
            None => IconName::Table2,
            Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView) => IconName::Eye,
            Some(SchemaObjectKind::Sequence) => IconName::Hash,
            Some(SchemaObjectKind::Trigger) => IconName::Zap,
            Some(SchemaObjectKind::Procedure | SchemaObjectKind::Function) => IconName::Code,
        }
    }
}

impl Render for ResourceExplorerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, collapsed) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.explorer_collapsed)
        };

        if collapsed {
            return div().w(px(0.0)).overflow_hidden().into_any_element();
        }

        let head = self.render_sidebar_head(cx);
        let conn_row = self.render_connection_row(&tokens, cx);
        let body = self.render_explorer_body(&tokens, cx);

        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(head)
            .child(conn_row)
            .child(body)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    /// Row 1 (`SIDEBAR_HEAD_HEIGHT`): traffic-light safe area + sidebar toggle + drag region + explorer actions.
    fn render_sidebar_head(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let (
            locale,
            active_conn_id,
            explorer_schema,
            show_comments,
            obj_search_sc,
            toggle_sidebar_sc,
            native_window_controls,
        ) = {
            let s = self.app_state.read(cx);
            (
                s.locale(),
                s.active_connection_id,
                s.explorer_schema.clone(),
                s.explorer_show_comments,
                s.effective_shortcut_display("view.object_search"),
                s.effective_shortcut_display("view.toggle_explorer"),
                s.capabilities().native_window_controls,
            )
        };
        let has_conn = active_conn_id.is_some();
        let sc_refresh = explorer_schema.clone();
        let state_for_more = self.app_state.clone();
        let view_weak = cx.entity().downgrade();
        let favorites_only = self.favorites_only;
        let obj_search_label = format_explorer_jump_label(&obj_search_sc, locale);
        let hide_sidebar_tip =
            format_shortcut_tooltip(ExplorerMsg::HideSidebar.get(locale), &toggle_sidebar_sc);

        let actions = div()
            .flex()
            .items_center()
            .gap(px(SPACE_2XS))
            .flex_shrink_0()
            .child(
                zql_icon_button("sidebar-refresh", IconName::RefreshCw)
                    .tooltip(ExplorerMsg::RefreshMetadataTooltip.get(locale))
                    .disabled(!has_conn)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(cid) = active_conn_id {
                            let sc = sc_refresh.clone();
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::MetadataInvalidated {
                                    connection_id: cid,
                                    schema: sc,
                                });
                            });
                        }
                    })),
            )
            .child(
                zql_icon_button("sidebar-more-menu", IconName::Ellipsis)
                    .tooltip(ExplorerMsg::TreeOptionsTooltip.get(locale))
                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                        let vw_exp = view_weak.clone();
                        let vw_col = view_weak.clone();
                        let vw_fav = view_weak.clone();
                        let st_cmt = state_for_more.clone();
                        let st_jump = state_for_more.clone();
                        menu.min_w(px(220.0))
                            .item(
                                PopupMenuItem::new(ExplorerMsg::ExpandAllGroups.get(locale))
                                    .icon(IconName::ChevronsUpDown)
                                    .disabled(!has_conn)
                                    .on_click(move |_, _, cx| {
                                        let _ = vw_exp.update(cx, |this, cx| {
                                            this.expand_all_groups(cx);
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(ExplorerMsg::CollapseAllNodes.get(locale))
                                    .icon(IconName::ChevronsDownUp)
                                    .disabled(!has_conn)
                                    .on_click(move |_, _, cx| {
                                        let _ = vw_col.update(cx, |this, cx| {
                                            this.collapse_all_groups(cx);
                                        });
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(ExplorerMsg::ShowFavoritesOnly.get(locale))
                                    .icon(IconName::Star)
                                    .checked(favorites_only)
                                    .disabled(!has_conn)
                                    .on_click(move |_, _, cx| {
                                        let _ = vw_fav.update(cx, |this, cx| {
                                            this.favorites_only = !this.favorites_only;
                                            if this.favorites_only {
                                                this.favorites_expanded = true;
                                            }
                                            this.local_tree_version =
                                                this.local_tree_version.wrapping_add(1);
                                            cx.notify();
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(ExplorerMsg::ShowObjectComments.get(locale))
                                    .icon(IconName::FileText)
                                    .checked(show_comments)
                                    .disabled(!has_conn)
                                    .on_click(move |_, _, cx| {
                                        st_cmt.update(cx, |s, cx| {
                                            s.set_explorer_show_comments(!show_comments, cx);
                                        });
                                    }),
                            )
                            .separator()
                            .item(
                                PopupMenuItem::new(obj_search_label.clone())
                                    .icon(IconName::Search)
                                    .disabled(!has_conn)
                                    .on_click(move |_, _, cx| {
                                        st_jump.update(cx, |s, cx| {
                                            s.open_object_search(cx);
                                        });
                                    }),
                            )
                    }),
            );

        window_drag_area("sidebar-head-drag", self.drag_armed.clone())
            .w_full()
            .h(px(SIDEBAR_HEAD_HEIGHT))
            .flex_shrink_0()
            .pl(px(traffic_light_safe_width(native_window_controls)))
            .pr(px(SPACE_MD))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .child(
                zql_icon_button("sidebar-toggle", IconName::PanelLeft)
                    .tooltip(hide_sidebar_tip)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| s.toggle_explorer(cx));
                    })),
            )
            .child(actions)
            .into_any_element()
    }

    /// Row 2 (`SIDEBAR_CONN_ROW_HEIGHT`): connection product-icon switcher + favorites-only star menu.
    fn render_connection_row(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let switcher =
            connection_switcher("sidebar-conn-switcher", self.app_state.clone(), tokens, cx);
        let fav_btn = favorite_connections_button(
            "sidebar-fav-conns-btn",
            self.app_state.clone(),
            tokens,
            cx,
        );

        div()
            .w_full()
            .h(px(SIDEBAR_CONN_ROW_HEIGHT))
            .flex_shrink_0()
            .px(px(SPACE_SM))
            .flex()
            .items_center()
            .gap(px(SPACE_2XS))
            .child(div().flex_1().min_w_0().overflow_hidden().child(switcher))
            .child(fav_btn)
            .into_any_element()
    }

    /// Object-tree segment: filter + schema chip, virtualized collapsible tree.
    fn render_explorer_body(
        &mut self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let (
            locale,
            explorer_width,
            active_conn_id,
            explorer_schema,
            cat_loading,
            cat_error,
            schemas,
        ) = {
            let state = self.app_state.read(cx);
            let active_cid = state.active_connection_id;
            let cat = active_cid.and_then(|cid| {
                resolve_explorer_catalog_ref(state, cid, state.explorer_schema.as_deref())
            });
            let schemas = active_cid
                .map(|cid| state.connection_schema_names(cid).to_vec())
                .unwrap_or_default();
            (
                state.locale(),
                state.explorer_width,
                active_cid,
                state.explorer_schema.clone(),
                cat.is_some_and(|c| c.loading),
                cat.and_then(|c| c.error.clone()),
                schemas,
            )
        };

        let Some(cid) = active_conn_id else {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            return div()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_MD))
                .child(
                    div()
                        .id("explorer-empty-conn-cta")
                        .w_full()
                        .h(px(ROW_LIST))
                        .px(px(SPACE_MD))
                        .rounded(ThemeTokens::radius_md())
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .text_size(px(FONT_MD))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .active({
                            let press_bg = ThemeTokens::color(tokens.surface_active);
                            move |s| s.bg(press_bg)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                if s.connections.is_empty() {
                                    s.open_new_connection(cx);
                                } else {
                                    s.open_management(ManagementSection::Connections, cx);
                                }
                            });
                        }))
                        .child(
                            Icon::new(IconName::Plus)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_muted)),
                        )
                        .child(
                            div()
                                .truncate()
                                .child(ExplorerMsg::ConnectDatabase.get(locale)),
                        ),
                )
                .into_any_element();
        };

        let keyword = self.debounced_keyword.clone();
        let schema_label = explorer_schema
            .clone()
            .unwrap_or_else(|| ExplorerMsg::SchemaDefault.get(locale).to_string());
        let filter_bar_stacked =
            should_stack_explorer_filter_bar(explorer_width, locale, &schema_label);
        let schema_tip = format_explorer_schema_tooltip(&schema_label, locale);
        let schema_is_system = explorer_schema.as_deref().is_some_and(is_system_schema);
        let cur_explorer_schema = explorer_schema.clone();
        let state_for_schema = self.app_state.clone();

        let schema_label_el = div()
            .min_w_0()
            .overflow_hidden()
            .truncate()
            .text_size(px(FONT_SM))
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .text_color(ThemeTokens::color(if schema_is_system {
                tokens.text_muted
            } else {
                tokens.text_secondary
            }))
            .when(filter_bar_stacked, |d| d.flex_1())
            .when(!filter_bar_stacked, |d| d.max_w(px(108.0)))
            .child(schema_label);

        let schema_chip = Button::new("explorer-schema-select")
            .ghost()
            .small()
            .h(px(CONTROL_SM))
            .when(filter_bar_stacked, |b| b.w_full())
            .bg(ThemeTokens::color(tokens.surface_inset))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .rounded(ThemeTokens::radius_md())
            .dropdown_caret(true)
            .tooltip(schema_tip)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .when(filter_bar_stacked, |d| d.flex_1().overflow_hidden())
                    .child(
                        Icon::new(IconName::Database)
                            .size(px(ICON_XS))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(if schema_is_system {
                                tokens.text_disabled
                            } else {
                                tokens.primary
                            })),
                    )
                    .child(schema_label_el),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _window, _cx| {
                menu = menu.min_w(px(210.0)).max_h(px(320.0)).scrollable(true);
                if schemas.is_empty() {
                    return menu.item(
                        PopupMenuItem::new(ExplorerMsg::NoSchemasAvailable.get(locale))
                            .disabled(true),
                    );
                }
                let (system, user): (Vec<&String>, Vec<&String>) =
                    schemas.iter().partition(|s| is_system_schema(s));
                for sc in user {
                    let sc_val = sc.clone();
                    let st = state_for_schema.clone();
                    let checked = cur_explorer_schema.as_deref() == Some(sc.as_str());
                    menu = menu.item(PopupMenuItem::new(sc.clone()).checked(checked).on_click(
                        move |_, _, cx| {
                            st.update(cx, |s, cx| s.set_explorer_schema(Some(sc_val.clone()), cx));
                        },
                    ));
                }
                if !system.is_empty() {
                    menu = menu
                        .separator()
                        .label(ExplorerMsg::SystemSchemasHeading.get(locale));
                    for sc in system {
                        let sc_val = sc.clone();
                        let st = state_for_schema.clone();
                        let checked = cur_explorer_schema.as_deref() == Some(sc.as_str());
                        menu = menu.item(
                            PopupMenuItem::new(format!("{sc} · SYS"))
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    st.update(cx, |s, cx| {
                                        s.set_explorer_schema(Some(sc_val.clone()), cx)
                                    });
                                }),
                        );
                    }
                }
                menu
            });

        let filter_bar = if filter_bar_stacked {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(SPACE_MD))
                .pt(px(SPACE_2XS))
                .pb(px(SPACE_SM))
                .flex()
                .flex_col()
                .gap(px(SPACE_XS))
                .child(div().w_full().min_w_0().child(schema_chip))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .child(sidebar_filter_input(&self.search_input, tokens)),
                )
        } else {
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(SPACE_MD))
                .pt(px(SPACE_2XS))
                .pb(px(SPACE_SM))
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .child(sidebar_filter_input(&self.search_input, tokens)),
                )
                .child(div().flex_shrink_0().child(schema_chip))
        };

        let tree_body: gpui_kit::AnyElement = if cat_loading {
            div()
                .flex_1()
                .min_h_0()
                .child(PanelLoading::render(
                    ExplorerMsg::LoadingMetadata.get(locale),
                    tokens,
                ))
                .into_any_element()
        } else if let Some(err) = cat_error {
            let sc_retry = explorer_schema.clone();
            div()
                .flex_1()
                .min_h_0()
                .p(px(SPACE_MD))
                .child(ErrorBanner::render_for(
                    "explorer-retry-load",
                    err,
                    Some(cx.listener(move |this, _, _, cx| {
                        let sc = sc_retry.clone();
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::MetadataInvalidated {
                                connection_id: cid,
                                schema: sc,
                            });
                        });
                    })),
                    locale,
                    tokens,
                ))
                .into_any_element()
        } else {
            self.render_virtual_tree(cid, explorer_schema, &keyword, locale, tokens, cx)
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(filter_bar)
            .child(tree_body)
            .into_any_element()
    }
}

impl ResourceExplorerView {
    pub(crate) fn build_tree_cache_key(
        state: &AppState,
        connection_id: i64,
        explorer_schema: &Option<String>,
        keyword: &str,
        favorites_only: bool,
        local_tree_version: u64,
    ) -> ExplorerTreeCacheKey {
        let empty_cat = SchemaCatalog::default();
        let cat = resolve_explorer_catalog_ref(state, connection_id, explorer_schema.as_deref())
            .unwrap_or(&empty_cat);
        ExplorerTreeCacheKey {
            connection_id,
            locale: state.locale(),
            explorer_schema: explorer_schema.clone(),
            catalog_revision: cat.revision,
            catalog_page: cat.page,
            catalog_total: cat.total_count,
            catalog_has_more: cat.has_more,
            catalog_loading_more: cat.loading_more,
            catalog_loaded_keyword: cat.loaded_keyword.clone(),
            columns_revision: state.explorer_columns_revision,
            favorites_revision: state.favorites_revision,
            keyword: keyword.to_string(),
            favorites_only,
            local_tree_version,
        }
    }

    fn rebuild_virtual_rows_if_needed(
        &mut self,
        connection_id: i64,
        explorer_schema: &Option<String>,
        keyword: &str,
        cx: &gpui_kit::App,
    ) {
        let state = self.app_state.read(cx);
        let key = Self::build_tree_cache_key(
            state,
            connection_id,
            explorer_schema,
            keyword,
            self.favorites_only,
            self.local_tree_version,
        );
        if self.cached_tree_key.as_ref() == Some(&key) {
            return;
        }

        let cat_arc = resolve_explorer_catalog(state, connection_id, explorer_schema.as_deref())
            .unwrap_or_else(|| Arc::new(SchemaCatalog::default()));
        let cat = cat_arc.as_ref();
        let searching = !keyword.is_empty();
        let has_expanded_tables = !self.expanded_tables.is_empty();
        let mut rows = Vec::new();
        let mut row_seq = 0usize;

        let push_expanded_columns = |rows: &mut Vec<ExplorerVirtualRow>,
                                     cur_seq: usize,
                                     table_name: &str,
                                     col_key: &TableColumnCacheKey,
                                     state: &AppState| {
            match state.explorer_table_columns.get(col_key) {
                None => rows.push(ExplorerVirtualRow::ColumnsLoading { seq: cur_seq }),
                Some(entry) if entry.loading => {
                    rows.push(ExplorerVirtualRow::ColumnsLoading { seq: cur_seq });
                }
                Some(entry) if entry.error.is_some() => {
                    rows.push(ExplorerVirtualRow::ColumnsError {
                        seq: cur_seq,
                        message: entry.error.clone().unwrap_or_default(),
                    });
                }
                Some(entry) if entry.columns.is_empty() => {
                    rows.push(ExplorerVirtualRow::ColumnsEmpty { seq: cur_seq });
                }
                Some(entry) => {
                    let tbl_shared = SharedString::from(table_name.to_string());
                    for (col_ix, col) in entry.columns.iter().enumerate() {
                        rows.push(ExplorerVirtualRow::ColumnItem {
                            obj_seq: cur_seq,
                            col_ix,
                            table_name: tbl_shared.clone(),
                            col: col.clone(),
                        });
                    }
                }
            }
        };

        // Pre-build a local favorite lookup set for `connection_id` once (O(F)) instead of O(N×F).
        let fav_set: HashSet<(Option<&str>, String)> = state
            .favorite_objects
            .iter()
            .filter(|o| o.connection_id == connection_id)
            .map(|o| (o.schema_name.as_deref(), o.object_name.to_ascii_lowercase()))
            .collect();

        let fav_items: Vec<Arc<CatalogObjectItem>> = if fav_set.is_empty() {
            Vec::new()
        } else {
            // O(N) 一次性为收藏夹建立注释索引，替代每条收藏线性扫描桶数组的 O(F×N) 复杂度。
            let mut fav_comments: std::collections::HashMap<
                (Option<SchemaObjectKind>, Option<&str>, String),
                &str,
            > = std::collections::HashMap::with_capacity(fav_set.len());
            for (kind, bucket) in [
                (None, &cat.tables),
                (Some(SchemaObjectKind::View), &cat.views),
                (
                    Some(SchemaObjectKind::MaterializedView),
                    &cat.materialized_views,
                ),
                (Some(SchemaObjectKind::Sequence), &cat.sequences),
                (Some(SchemaObjectKind::Trigger), &cat.triggers),
                (Some(SchemaObjectKind::Procedure), &cat.procedures),
                (Some(SchemaObjectKind::Function), &cat.functions),
            ] {
                for it in bucket {
                    if let Some(comment) = it.comment.as_deref() {
                        let low = it.name.to_ascii_lowercase();
                        if fav_set.contains(&(it.schema.as_deref(), low.clone())) {
                            fav_comments.insert((kind, it.schema.as_deref(), low), comment);
                        }
                    }
                }
            }
            state
                .favorite_objects
                .iter()
                .filter(|o| {
                    o.connection_id == connection_id
                        && (!searching || contains_ignore_case(&o.object_name, keyword))
                })
                .map(|o| {
                    let kind = object_type_to_kind(&o.object_type);
                    let comment = fav_comments
                        .get(&(
                            kind,
                            o.schema_name.as_deref(),
                            o.object_name.to_ascii_lowercase(),
                        ))
                        .map(|c| (*c).to_string());
                    Arc::new(CatalogObjectItem {
                        connection_id: o.connection_id,
                        schema: o.schema_name.clone(),
                        name: o.object_name.clone(),
                        kind,
                        object_type: o.object_type.clone(),
                        comment,
                    })
                })
                .collect()
        };

        self.cached_fav_empty = fav_items.is_empty();
        if !fav_items.is_empty() {
            let fav_expanded = searching || self.favorites_expanded;
            rows.push(ExplorerVirtualRow::FavoritesHeader {
                count: fav_items.len(),
                expanded: fav_expanded,
            });
            if fav_expanded {
                for item in fav_items {
                    let is_table = item.kind.is_none();
                    let col_key = (is_table && has_expanded_tables).then(|| {
                        TableColumnCacheKey::new(
                            item.connection_id,
                            item.schema.clone(),
                            &item.name,
                        )
                    });
                    let is_expanded = col_key
                        .as_ref()
                        .is_some_and(|k| self.expanded_tables.contains(k));
                    let cur_seq = row_seq;
                    row_seq += 1;
                    let tbl_name = item.name.clone();
                    rows.push(ExplorerVirtualRow::FavoriteItem {
                        seq: cur_seq,
                        item,
                        is_expanded,
                    });
                    if is_expanded && let Some(ref k) = col_key {
                        push_expanded_columns(&mut rows, cur_seq, &tbl_name, k, state);
                    }
                }
            }
        }

        if self.favorites_only {
            self.cached_catalog = cat_arc;
            self.cached_rows = rows;
            self.cached_tree_key = Some(key);
            return;
        }

        let load_more_host_kind = if !cat.tables.is_empty() {
            ExplorerObjectKind::Tables
        } else {
            ExplorerObjectKind::ALL
                .into_iter()
                .max_by_key(|k| k.items(cat).len())
                .filter(|k| !k.items(cat).is_empty())
                .unwrap_or(ExplorerObjectKind::Tables)
        };

        for kind in ExplorerObjectKind::ALL {
            let all_items = kind.items(cat);
            let matched_indices: Vec<usize> = if !searching {
                (0..all_items.len()).collect()
            } else {
                all_items
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, i)| {
                        let ok = contains_ignore_case(&i.name, keyword)
                            || i.comment
                                .as_deref()
                                .is_some_and(|c| contains_ignore_case(c, keyword));
                        ok.then_some(idx)
                    })
                    .collect()
            };

            let hosts_load_more = cat.has_more && kind == load_more_host_kind;
            if matched_indices.is_empty()
                && !hosts_load_more
                && (searching || kind != ExplorerObjectKind::Tables)
            {
                continue;
            }
            let expanded = searching || self.expanded_kinds.contains(&kind);
            rows.push(ExplorerVirtualRow::KindHeader {
                kind,
                count: matched_indices.len(),
                expanded,
                connection_id,
                schema: explorer_schema.clone(),
            });

            if expanded {
                if matched_indices.is_empty() && !hosts_load_more {
                    rows.push(ExplorerVirtualRow::EmptyGroupHint { kind });
                } else {
                    let has_favs = !fav_set.is_empty();
                    for item_idx in matched_indices {
                        let item = &all_items[item_idx];
                        let is_fav = has_favs
                            && fav_set.contains(&(
                                item.schema.as_deref(),
                                item.name.to_ascii_lowercase(),
                            ));
                        let is_table = item.kind.is_none();
                        let col_key = (is_table && has_expanded_tables).then(|| {
                            TableColumnCacheKey::new(
                                item.connection_id,
                                item.schema.clone(),
                                &item.name,
                            )
                        });
                        let is_expanded = col_key
                            .as_ref()
                            .is_some_and(|k| self.expanded_tables.contains(k));
                        let cur_seq = row_seq;
                        row_seq += 1;
                        rows.push(ExplorerVirtualRow::ObjectItem {
                            seq: cur_seq,
                            kind,
                            item_idx,
                            is_fav,
                            is_expanded,
                        });
                        if is_expanded && let Some(ref k) = col_key {
                            push_expanded_columns(&mut rows, cur_seq, &item.name, k, state);
                        }
                    }
                    if hosts_load_more {
                        let loaded = cat.tables.len();
                        let remaining = cat.total_count.saturating_sub(loaded);
                        rows.push(ExplorerVirtualRow::LoadMore {
                            connection_id,
                            schema: explorer_schema.clone(),
                            loaded_keyword: cat.loaded_keyword.clone(),
                            next_page: cat.page + 1,
                            remaining,
                            loading_more: cat.loading_more,
                        });
                    }
                }
            }
        }

        if searching
            && (cat.has_more
                || (!cat.loaded_keyword.is_empty()
                    && !cat.loaded_keyword.eq_ignore_ascii_case(keyword)))
        {
            rows.push(ExplorerVirtualRow::ServerSearch {
                connection_id,
                schema: explorer_schema.clone(),
                keyword: keyword.to_string(),
            });
        }

        self.cached_catalog = cat_arc;
        self.cached_rows = rows;
        self.cached_tree_key = Some(key);
    }

    fn render_virtual_tree(
        &mut self,
        connection_id: i64,
        explorer_schema: Option<String>,
        keyword: &str,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        self.rebuild_virtual_rows_if_needed(connection_id, &explorer_schema, keyword, cx);
        let searching = !keyword.is_empty();

        if self.favorites_only && self.cached_fav_empty {
            return div()
                .flex_1()
                .min_h_0()
                .child(PanelEmpty::render(
                    IconName::Star,
                    if searching {
                        ExplorerMsg::NoMatchingFavorites.get(locale)
                    } else {
                        ExplorerMsg::NoFavoritesForConnection.get(locale)
                    },
                    Some(ExplorerMsg::FavoritesEmptyHint.get(locale).into()),
                    tokens,
                ))
                .into_any_element();
        }

        let cat_has_more = self.cached_catalog.has_more;
        if self.cached_rows.is_empty() && !cat_has_more {
            return div()
                .flex_1()
                .min_h_0()
                .child(PanelEmpty::render(
                    IconName::Search,
                    if searching {
                        ExplorerMsg::NoMatchingObjects.get(locale)
                    } else {
                        ExplorerMsg::NoObjectsInSchema.get(locale)
                    },
                    None,
                    tokens,
                ))
                .into_any_element();
        }

        let row_count = self.cached_rows.len();
        let list = uniform_list(
            "explorer-virtual-list",
            row_count,
            cx.processor(move |this, visible_range: Range<usize>, _window, cx| {
                let (tokens, locale, active_tab_id, show_comments, raw_kw) = {
                    let st = this.app_state.read(cx);
                    (
                        st.tokens(),
                        st.locale(),
                        st.active_tab_id.clone(),
                        st.explorer_show_comments,
                        this.debounced_keyword.clone(),
                    )
                };
                let mut elements = Vec::with_capacity(visible_range.len());
                for row_ix in visible_range {
                    if let Some(vrow) = this.cached_rows.get(row_ix).cloned() {
                        elements.push(this.render_virtual_row(
                            vrow,
                            active_tab_id.as_ref(),
                            &raw_kw,
                            show_comments,
                            locale,
                            &tokens,
                            cx,
                        ));
                    }
                }
                elements
            }),
        )
        .size_full()
        .track_scroll(&self.tree_scroll_handle);

        div()
            .id("explorer-tree-scroll")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .pb(px(SPACE_XS))
            .child(list)
            .vertical_scrollbar(&self.tree_scroll_handle)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_virtual_row(
        &self,
        vrow: ExplorerVirtualRow,
        active_tab_id: Option<&DocumentTabId>,
        search_kw: &str,
        show_comments: bool,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        match vrow {
            ExplorerVirtualRow::FavoritesHeader { count, expanded } => {
                let hover_bg = ThemeTokens::color(tokens.surface_hover);
                div()
                    .id("tree-grp-favorites")
                    .h(px(ROW_TREE))
                    .mx(px(SPACE_SM))
                    .px(px(SPACE_XS))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_XS))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .active({
                        let press_bg = ThemeTokens::color(tokens.surface_active);
                        move |s| s.bg(press_bg)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.favorites_expanded = !this.favorites_expanded;
                        this.local_tree_version = this.local_tree_version.wrapping_add(1);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(ICON_XS))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_muted)),
                            )
                            .child(
                                Icon::new(IconName::Star)
                                    .size(px(ICON_XS))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.warning)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(ExplorerMsg::FavoritesGroupLabel.get(locale)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_XS))
                            .font_family(active_mono_font())
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.warning))
                            .child(format!("{count}")),
                    )
                    .into_any_element()
            }
            ExplorerVirtualRow::KindHeader {
                kind,
                count,
                expanded,
                connection_id,
                schema,
            } => {
                let hover_bg = ThemeTokens::color(tokens.surface_hover);
                let group_header = div()
                    .id(SharedString::from(format!("tree-grp-{kind:?}")))
                    .h(px(ROW_TREE))
                    .mx(px(SPACE_SM))
                    .px(px(SPACE_XS))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_XS))
                    .overflow_hidden()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .active({
                        let press_bg = ThemeTokens::color(tokens.surface_active);
                        move |s| s.bg(press_bg)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_kind_group(kind, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(ICON_XS))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.text_muted)),
                            )
                            .child(
                                Icon::new(kind.icon())
                                    .size(px(ICON_XS))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color_alpha(
                                        kind_icon_color(kind, tokens),
                                        0.82,
                                    )),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(kind.label_for(locale)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(SPACE_XS))
                            .font_family(active_mono_font())
                            .text_size(px(FONT_XS))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(format!("{count}")),
                    );

                if kind == ExplorerObjectKind::Tables {
                    let st_tbl_grp = self.app_state.clone();
                    group_header
                        .context_menu(move |menu: PopupMenu, _, _| {
                            let st_new = st_tbl_grp.clone();
                            let st_ref = st_tbl_grp.clone();
                            let sc_new = schema.clone();
                            let sc_ref = schema.clone();
                            menu.min_w(px(200.0))
                                .item(
                                    PopupMenuItem::new(ExplorerMsg::NewTableMenuItem.get(locale))
                                        .icon(IconName::FolderPlus)
                                        .on_click(move |_, _, cx| {
                                            let sc = sc_new.clone();
                                            st_new.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::OpenCreateTable {
                                                    connection_id,
                                                    schema: sc,
                                                });
                                            });
                                        }),
                                )
                                .item(
                                    PopupMenuItem::new(
                                        ExplorerMsg::RefreshTablesMenuItem.get(locale),
                                    )
                                    .icon(IconName::RefreshCw)
                                    .on_click(
                                        move |_, _, cx| {
                                            let sc = sc_ref.clone();
                                            st_ref.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::MetadataInvalidated {
                                                    connection_id,
                                                    schema: sc,
                                                });
                                            });
                                        },
                                    ),
                                )
                        })
                        .into_any_element()
                } else {
                    group_header.into_any_element()
                }
            }
            ExplorerVirtualRow::EmptyGroupHint { kind } => div()
                .id(SharedString::from(format!("tree-empty-{kind:?}")))
                .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                .h(px(ROW_TREE))
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(ExplorerMsg::EmptyGroupHint.get(locale))
                .into_any_element(),
            ExplorerVirtualRow::FavoriteItem {
                seq,
                item,
                is_expanded,
            } => self
                .render_virtual_object_row(
                    seq,
                    item,
                    true,
                    is_expanded,
                    active_tab_id,
                    search_kw,
                    show_comments,
                    locale,
                    tokens,
                    cx,
                )
                .into_any_element(),
            ExplorerVirtualRow::ObjectItem {
                seq,
                kind,
                item_idx,
                is_fav,
                is_expanded,
            } => match kind.items(&self.cached_catalog).get(item_idx) {
                Some(item_ref) => self
                    .render_virtual_object_row(
                        seq,
                        Arc::new(item_ref.clone()),
                        is_fav,
                        is_expanded,
                        active_tab_id,
                        search_kw,
                        show_comments,
                        locale,
                        tokens,
                        cx,
                    )
                    .into_any_element(),
                None => div().h(px(ROW_TREE)).into_any_element(),
            },
            ExplorerVirtualRow::ColumnsLoading { seq } => div()
                .id(("exp-col-loading", seq))
                .ml(px(SPACE_2XL + SPACE_LG))
                .h(px(ROW_TREE))
                .pl(px(SPACE_SM))
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(ExplorerMsg::LoadingColumns.get(locale))
                .into_any_element(),
            ExplorerVirtualRow::ColumnsError { seq, message } => div()
                .id(("exp-col-error", seq))
                .ml(px(SPACE_2XL + SPACE_LG))
                .h(px(ROW_TREE))
                .pl(px(SPACE_SM))
                .pr(px(SPACE_SM))
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.danger))
                .truncate()
                .child(format_explorer_columns_error(&message, locale))
                .into_any_element(),
            ExplorerVirtualRow::ColumnsEmpty { seq } => div()
                .id(("exp-col-empty", seq))
                .ml(px(SPACE_2XL + SPACE_LG))
                .h(px(ROW_TREE))
                .pl(px(SPACE_SM))
                .flex()
                .items_center()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(ExplorerMsg::NoColumnMetadata.get(locale))
                .into_any_element(),
            ExplorerVirtualRow::ColumnItem {
                obj_seq,
                col_ix,
                table_name,
                col,
            } => self
                .render_virtual_column_row(obj_seq, col_ix, &table_name, col, locale, tokens, cx)
                .into_any_element(),
            ExplorerVirtualRow::LoadMore {
                connection_id,
                schema,
                loaded_keyword,
                next_page,
                remaining,
                loading_more,
            } => {
                let label = format_explorer_load_more(remaining, loading_more, locale);
                let more_hover = ThemeTokens::color(tokens.surface_hover);
                let mut load_more_row = div()
                    .id("explorer-load-more")
                    .h(px(ROW_TREE))
                    .mx(px(SPACE_SM))
                    .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                    .pr(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(if loading_more {
                        tokens.text_muted
                    } else {
                        tokens.primary
                    }))
                    .child(div().flex_shrink_0().child(if loading_more {
                        inline_spinner(tokens.text_muted).into_any_element()
                    } else {
                        Icon::new(IconName::ChevronDown)
                            .size(px(ICON_XS))
                            .into_any_element()
                    }))
                    .child(div().min_w_0().truncate().child(label));
                if !loading_more {
                    let more_press = ThemeTokens::color(tokens.surface_active);
                    load_more_row = load_more_row
                        .cursor_pointer()
                        .hover(move |s| s.bg(more_hover))
                        .active(move |s| s.bg(more_press))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                if let Some(c) = s.catalogs.get_mut(&connection_id) {
                                    Arc::make_mut(c).loading_more = true;
                                }
                                cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                    connection_id,
                                    schema: schema.clone(),
                                    keyword: loaded_keyword.clone(),
                                    page: next_page,
                                });
                                cx.notify();
                            });
                        }));
                }
                load_more_row.into_any_element()
            }
            ExplorerVirtualRow::ServerSearch {
                connection_id,
                schema,
                keyword,
            } => {
                let search_hover = ThemeTokens::color(tokens.surface_hover);
                let kw_display = keyword.clone();
                div()
                    .id("explorer-server-search")
                    .h(px(ROW_TREE))
                    .mx(px(SPACE_SM))
                    .pl(px(SPACE_LG + SPACE_XS + 16.0 + SPACE_SM))
                    .pr(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .cursor_pointer()
                    .hover(move |s| s.bg(search_hover))
                    .active({
                        let press_bg = ThemeTokens::color(tokens.surface_active);
                        move |s| s.bg(press_bg)
                    })
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.primary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.app_state.update(cx, |_, cx| {
                            cx.emit(WorkbenchEvent::LoadMoreExplorerObjects {
                                connection_id,
                                schema: schema.clone(),
                                keyword: keyword.clone(),
                                page: 0,
                            });
                        });
                    }))
                    .child(
                        Icon::new(IconName::Search)
                            .size(px(ICON_XS))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format_explorer_server_search(&kw_display, locale)),
                    )
                    .into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_virtual_object_row(
        &self,
        ix: usize,
        item: Arc<CatalogObjectItem>,
        is_fav: bool,
        is_expanded: bool,
        active_tab_id: Option<&DocumentTabId>,
        search_kw: &str,
        show_comments: bool,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_active = Self::is_item_active(&item, active_tab_id);
        let is_table = item.kind.is_none();

        let item_click = item.clone();
        let item_menu = item.clone();
        let item_struct_quick = item.clone();
        let item_sql_quick = item.clone();
        let item_fav_quick = item.clone();
        let app_state_menu = self.app_state.clone();
        let active_bg = tokens.selection_bg();
        let hover_bg = if is_active {
            active_bg
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        // Opaque blended color matching `active_bg` layered over `tokens.panel` so the hover
        // quick-action tray masks truncated text seamlessly without a hard-edged gray block.
        let quick_overlay_bg = if is_active {
            ThemeTokens::blend_over(tokens.primary, active_bg.a, tokens.panel)
        } else {
            ThemeTokens::color(tokens.surface_hover)
        };
        let row_bg = if is_active {
            active_bg
        } else {
            ThemeTokens::transparent()
        };
        let icon_color = object_icon_color(item.kind, tokens);
        let group_name = SharedString::from(format!("exp-row-g-{ix}"));
        let row_tooltip = match item
            .comment
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
        {
            Some(c) => format!("{} — {c}", item.name),
            None => item.name.clone(),
        };

        let mut left_content = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS + 1.0))
            .min_w_0()
            .flex_1()
            .overflow_hidden();

        if is_table {
            let item_exp = item.clone();
            let chev_hover = ThemeTokens::color(tokens.surface_active);
            left_content = left_content.child(
                div()
                    .id(("explorer-tbl-exp", ix))
                    .w(px(14.0))
                    .h(px(18.0))
                    .rounded(ThemeTokens::radius_sm())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(move |s| s.bg(chev_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_table_columns(
                            item_exp.connection_id,
                            item_exp.schema.clone(),
                            &item_exp.name,
                            cx,
                        );
                    }))
                    .child(
                        Icon::new(if is_expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size(px(ICON_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                    ),
            );
        } else {
            left_content = left_content.child(div().w(px(14.0)).flex_shrink_0());
        }

        left_content = left_content
            .child(
                Icon::new(Self::item_icon(&item))
                    .size(px(ICON_SM))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(icon_color)),
            )
            .child(matched_text(
                &item.name,
                search_kw,
                tokens.text,
                tokens,
                FONT_MD,
                is_active,
            ))
            .children(
                show_comments
                    .then(|| {
                        item.comment
                            .as_ref()
                            .map(|c| c.trim())
                            .filter(|c| !c.is_empty())
                    })
                    .flatten()
                    .map(|c| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(c.to_string())
                    }),
            );

        let mut row = div()
            .id(("explorer-obj-row", ix))
            .group(group_name.clone())
            .relative()
            .h(px(ROW_TREE))
            .mx(px(SPACE_SM))
            .pl(px(SPACE_MD + SPACE_XS))
            .pr(px(SPACE_XS))
            .rounded(ThemeTokens::radius_md())
            .bg(row_bg)
            .when(is_active, |d| d.child(selection_rail(tokens)))
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .overflow_hidden()
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::new(row_tooltip.clone()).build(window, cx))
            .hover(move |s| s.bg(hover_bg))
            .active({
                let press_bg = if is_active {
                    active_bg
                } else {
                    ThemeTokens::color(tokens.surface_active)
                };
                move |s| s.bg(press_bg)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_item_primary(&item_click, cx);
            }))
            .child(left_content);

        if is_fav {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .group_hover(group_name.clone(), |s| s.opacity(0.0))
                    .child(
                        Icon::new(IconName::Star)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.warning)),
                    ),
            );
        }

        let mut quick = div()
            .absolute()
            .right(px(SPACE_2XS))
            .top_0()
            .bottom_0()
            .pl(px(SPACE_SM))
            .rounded_r(ThemeTokens::radius_md())
            .flex()
            .items_center()
            .gap(px(0.0))
            .opacity(0.0)
            .group_hover(group_name, move |s| s.opacity(1.0).bg(quick_overlay_bg));

        if is_table {
            quick = quick
                .child(
                    zql_icon_button(("explorer-row-struct", ix), IconName::TableProperties)
                        .tooltip(ExplorerMsg::OpenTableStructureTooltip.get(locale))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            let tab = DocumentTab {
                                id: DocumentTabId::ObjectDetail {
                                    connection_id: item_struct_quick.connection_id,
                                    schema: item_struct_quick.schema.clone(),
                                    name: item_struct_quick.name.clone(),
                                    object_type: item_struct_quick.object_type.clone(),
                                },
                                title: format_table_structure_tab_title(
                                    &item_struct_quick.name,
                                    locale,
                                ),
                                connection_id: item_struct_quick.connection_id,
                                execution_schema: item_struct_quick.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            this.app_state
                                .update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        })),
                )
                .child(
                    zql_icon_button(("explorer-row-sql", ix), IconName::FileCode)
                        .tooltip(ExplorerMsg::NewSelectQueryTooltip.get(locale))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.app_state.update(cx, |s, cx| {
                                let db_type = s
                                    .connection_by_id(item_sql_quick.connection_id)
                                    .map(|c| c.db_type);
                                let sql = build_explorer_preview_select(
                                    db_type,
                                    item_sql_quick.schema.as_deref(),
                                    &item_sql_quick.name,
                                    100,
                                );
                                s.open_new_sql_tab(
                                    item_sql_quick.connection_id,
                                    item_sql_quick.schema.clone(),
                                    Some(format_table_query_tab_title(
                                        &item_sql_quick.name,
                                        locale,
                                    )),
                                    Some(sql),
                                    cx,
                                );
                            });
                        })),
                );
        }

        quick = quick.child(
            zql_icon_button(("explorer-row-fav", ix), IconName::Star)
                .text_color(ThemeTokens::color(if is_fav {
                    tokens.warning
                } else {
                    tokens.text_muted
                }))
                .tooltip(if is_fav {
                    ExplorerMsg::RemoveFavorite.get(locale)
                } else {
                    ExplorerMsg::AddFavorite.get(locale)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let obj = ObjectRef {
                        connection_id: item_fav_quick.connection_id,
                        schema_name: item_fav_quick.schema.clone(),
                        object_name: item_fav_quick.name.clone(),
                        object_type: item_fav_quick.object_type.clone(),
                    };
                    this.app_state
                        .update(cx, |s, cx| s.toggle_favorite_object(obj, cx));
                })),
        );
        row = row.child(quick);

        // 右键菜单闭包仅捕获单份 Arc<CatalogObjectItem>，在打开菜单时才克隆引用，消除每帧多份字符串拷贝。
        row.context_menu(move |mut menu: PopupMenu, _window, _cx| {
            let caps = explorer_context_menu_capabilities(item_menu.kind);
            if caps.can_open_data {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxOpenData.get(locale))
                        .icon(IconName::Table2)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::TableData {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    table: it.name.clone(),
                                },
                                title: it.name.clone(),
                                connection_id: it.connection_id,
                                execution_schema: it.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            if caps.can_open_table_design {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxTableDesign.get(locale))
                        .icon(IconName::TableProperties)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::ObjectDetail {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    name: it.name.clone(),
                                    object_type: it.object_type.clone(),
                                },
                                title: format_table_structure_tab_title(&it.name, locale),
                                connection_id: it.connection_id,
                                execution_schema: it.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            if caps.can_open_source
                && let Some(kind) = item_menu.kind
            {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxViewSource.get(locale))
                        .icon(IconName::FileCode)
                        .on_click(move |_, _, cx| {
                            let tab = DocumentTab {
                                id: DocumentTabId::SchemaObject {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    kind,
                                    name: it.name.clone(),
                                },
                                title: it.name.clone(),
                                connection_id: it.connection_id,
                                execution_schema: it.schema.clone(),
                                dirty: false,
                                initial_sql: None,
                            };
                            st.update(cx, |s, cx| s.open_or_activate_tab(tab, cx));
                        }),
                );
            }
            {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxGenerateDdl.get(locale))
                        .icon(IconName::FileCode)
                        .on_click(move |_, _, cx| {
                            st.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::GenerateDdl {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    object_name: it.name.clone(),
                                    object_type: it.object_type.clone(),
                                });
                            });
                        }),
                );
            }
            if caps.can_manage_table {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxRenameTable.get(locale))
                        .icon(IconName::Pencil)
                        .on_click(move |_, _, cx| {
                            st.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::OpenRenameTable {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    table: it.name.clone(),
                                });
                            });
                        }),
                );
            }
            {
                let it = item_menu.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(ExplorerMsg::CtxCopyName.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(it.name.clone()));
                        }),
                );
            }
            if caps.can_search_data {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.item(
                    PopupMenuItem::new(ExplorerMsg::CtxDataSearch.get(locale))
                        .icon(IconName::Search)
                        .on_click(move |_, _, cx| {
                            st.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::OpenDataSearch {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    table: Some(it.name.clone()),
                                });
                            });
                        }),
                );
            }
            {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(if is_fav {
                        ExplorerMsg::RemoveFavorite.get(locale)
                    } else {
                        ExplorerMsg::AddFavorite.get(locale)
                    })
                    .icon(IconName::Star)
                    .on_click(move |_, _, cx| {
                        let obj = ObjectRef {
                            connection_id: it.connection_id,
                            schema_name: it.schema.clone(),
                            object_name: it.name.clone(),
                            object_type: it.object_type.clone(),
                        };
                        st.update(cx, |s, cx| s.toggle_favorite_object(obj, cx));
                    }),
                );
            }
            if caps.can_manage_table {
                let it = item_menu.clone();
                let st = app_state_menu.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(ExplorerMsg::CtxDropTable.get(locale))
                        .icon(IconName::Trash)
                        .on_click(move |_, _, cx| {
                            st.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::OpenDropTable {
                                    connection_id: it.connection_id,
                                    schema: it.schema.clone(),
                                    table: it.name.clone(),
                                });
                            });
                        }),
                );
            }
            menu
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_virtual_column_row(
        &self,
        obj_seq: usize,
        col_ix: usize,
        table_name: &str,
        col: ExplorerColumnItem,
        locale: Locale,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let col_insert = col.name.clone();
        let col_copy = col.name.clone();
        let tbl_name = table_name.to_string();
        let col_hover = ThemeTokens::color(tokens.surface_hover);
        let mut col_row = div()
            .id(SharedString::from(format!("exp-col-{obj_seq}-{col_ix}")))
            .mr(px(SPACE_SM))
            .h(px(ROW_TREE))
            .pl(px(SPACE_SM))
            .pr(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_SM))
            .cursor_pointer()
            .hover(move |s| s.bg(col_hover))
            .active({
                let press_bg = ThemeTokens::color(tokens.surface_active);
                move |s| s.bg(press_bg)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let name = col_insert.clone();
                this.app_state.update(cx, |_, cx| {
                    cx.emit(WorkbenchEvent::InsertTextIntoActiveSql(name));
                });
            }));

        // Fixed-width leading slot so column names line up whether the mark is `PK`, `FK` or a dot.
        let mark = if col.primary_key {
            key_badge("PK", tokens)
        } else if col.foreign_key {
            key_badge("FK", tokens)
        } else {
            div()
                .size(px(5.0))
                .rounded(px(99.0))
                .bg(ThemeTokens::color(if col.nullable {
                    tokens.border_strong
                } else {
                    tokens.primary
                }))
                .flex_shrink_0()
        };
        let mut col_left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .w(px(SPACE_2XL))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark),
            );
        let type_accent = tokens.sql_type_accent(&col.type_name);
        col_left = col_left.child(
            div()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(if col.primary_key {
                    tokens.text
                } else {
                    tokens.text_secondary
                }))
                .child(col.name),
        );
        col_row = col_row.child(col_left).child(
            div()
                .max_w(px(88.0))
                .truncate()
                .flex_shrink_0()
                .font_family(active_mono_font())
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(type_accent))
                .child(col.type_name),
        );
        let st_col_menu = self.app_state.clone();
        let row_with_menu = col_row.context_menu(move |menu: PopupMenu, _, _| {
            let c1 = col_copy.clone();
            let c2 = format!("{tbl_name}.{col_copy}");
            let c3 = col_copy.clone();
            let st = st_col_menu.clone();
            menu.min_w(px(220.0))
                .item(
                    PopupMenuItem::new(ExplorerMsg::CtxInsertColumnToSql.get(locale))
                        .icon(IconName::FileCode)
                        .on_click(move |_, _, cx| {
                            let txt = c3.clone();
                            st.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::InsertTextIntoActiveSql(txt));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(ExplorerMsg::CtxCopyColumnName.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(c1.clone()));
                        }),
                )
                .item(
                    PopupMenuItem::new(ExplorerMsg::CtxCopyQualifiedColumnName.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(c2.clone()));
                        }),
                )
        });
        div()
            .ml(px(SPACE_LG + SPACE_MD + 3.0))
            .pl(px(SPACE_SM))
            .border_l_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(row_with_menu)
    }
}

/// Capabilities shown in the Resource Explorer context menu for each object kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExplorerContextMenuCapabilities {
    pub can_open_data: bool,
    pub can_open_table_design: bool,
    pub can_open_source: bool,
    pub can_manage_table: bool,
    pub can_search_data: bool,
}

pub fn explorer_context_menu_capabilities(
    kind: Option<SchemaObjectKind>,
) -> ExplorerContextMenuCapabilities {
    match kind {
        None => ExplorerContextMenuCapabilities {
            can_open_data: true,
            can_open_table_design: true,
            can_open_source: false,
            can_manage_table: true,
            can_search_data: true,
        },
        Some(SchemaObjectKind::View | SchemaObjectKind::MaterializedView) => {
            ExplorerContextMenuCapabilities {
                can_open_data: true,
                can_open_table_design: false,
                can_open_source: true,
                can_manage_table: false,
                can_search_data: true,
            }
        }
        Some(
            SchemaObjectKind::Function
            | SchemaObjectKind::Procedure
            | SchemaObjectKind::Trigger
            | SchemaObjectKind::Sequence,
        ) => ExplorerContextMenuCapabilities {
            can_open_data: false,
            can_open_table_design: false,
            can_open_source: true,
            can_manage_table: false,
            can_search_data: false,
        },
    }
}

fn object_type_to_kind(object_type: &str) -> Option<SchemaObjectKind> {
    match object_type.to_ascii_uppercase().as_str() {
        "VIEW" => Some(SchemaObjectKind::View),
        "MATERIALIZED VIEW" | "MATERIALIZED_VIEW" => Some(SchemaObjectKind::MaterializedView),
        "SEQUENCE" => Some(SchemaObjectKind::Sequence),
        "TRIGGER" => Some(SchemaObjectKind::Trigger),
        "PROCEDURE" => Some(SchemaObjectKind::Procedure),
        "FUNCTION" => Some(SchemaObjectKind::Function),
        _ => None,
    }
}

/// 6-object semantic icon spectrum (`None` = Table -> `object_table`).
fn object_icon_color(kind: Option<SchemaObjectKind>, tokens: &ThemeTokens) -> u32 {
    tokens.object_accent(kind)
}

fn kind_icon_color(kind: ExplorerObjectKind, tokens: &ThemeTokens) -> u32 {
    match kind {
        ExplorerObjectKind::Tables => tokens.object_table,
        ExplorerObjectKind::Views => tokens.object_view,
        ExplorerObjectKind::MaterializedViews => tokens.object_matview,
        ExplorerObjectKind::Sequences => tokens.object_sequence,
        ExplorerObjectKind::Triggers => tokens.object_trigger,
        ExplorerObjectKind::Procedures | ExplorerObjectKind::Functions => tokens.object_routine,
    }
}

/// Compact `CONTROL_SM` (24px) recessed sidebar filter input matching adjacent `CONTROL_SM` chips.
/// (`Input::h` in gpui-kit is multi-line only, so the 24px well is enforced on the outer wrapper.)
fn sidebar_filter_input(input: &Entity<InputState>, tokens: &ThemeTokens) -> gpui_kit::Div {
    div()
        .w_full()
        .h(px(CONTROL_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(ThemeTokens::color(tokens.surface_inset))
        .overflow_hidden()
        .flex()
        .items_center()
        .child(
            gpui_kit::Styled::h(Input::new(input).small(), px(CONTROL_SM))
                .w_full()
                .py_0()
                .appearance(false)
                .prefix(
                    Icon::new(IconName::Search)
                        .size(px(ICON_SM))
                        .text_color(ThemeTokens::color(tokens.text_muted)),
                )
                .cleanable(true),
        )
}

#[cfg(test)]
impl ResourceExplorerView {
    pub(crate) fn cached_rows_len(&self) -> usize {
        self.cached_rows.len()
    }

    pub(crate) fn has_load_more_or_server_search_row(&self) -> bool {
        self.cached_rows.iter().any(|r| {
            matches!(
                r,
                ExplorerVirtualRow::LoadMore { .. } | ExplorerVirtualRow::ServerSearch { .. }
            )
        })
    }

    pub(crate) fn debounced_keyword_for_test(&self) -> &str {
        &self.debounced_keyword
    }

    pub(crate) fn search_input_for_test(&self) -> Entity<InputState> {
        self.search_input.clone()
    }
}

#[cfg(test)]
mod filter_bar_responsive_tests {
    use super::*;

    #[test]
    fn stacks_when_narrow_or_long_schema_and_inlines_when_wide() {
        // Minimum sidebar width (200px) always stacks so "过滤对象..." / "Filter objects..." never clips.
        for &loc in Locale::ALL {
            assert!(
                should_stack_explorer_filter_bar(200.0, loc, "APP_BILLING"),
                "200px sidebar must stack in {loc:?}"
            );
            assert!(
                should_stack_explorer_filter_bar(200.0, loc, "public"),
                "200px sidebar must stack even for short schema in {loc:?}"
            );
        }

        // Default width (252px): long uppercase schema stacks, short schema fits inline in zh-CN.
        assert!(should_stack_explorer_filter_bar(
            252.0,
            Locale::ZhCn,
            "APP_BILLING"
        ));
        assert!(!should_stack_explorer_filter_bar(
            252.0,
            Locale::ZhCn,
            "public"
        ));
        assert!(should_stack_explorer_filter_bar(
            252.0,
            Locale::En,
            "APP_BILLING"
        ));

        // Wide sidebar always returns to compact single-row layout across all locales.
        for &loc in Locale::ALL {
            assert!(
                !should_stack_explorer_filter_bar(360.0, loc, "VERY_LONG_PRODUCTION_SCHEMA"),
                "360px sidebar should stay inline in {loc:?}"
            );
            assert!(
                !should_stack_explorer_filter_bar(560.0, loc, "VERY_LONG_PRODUCTION_SCHEMA"),
                "560px sidebar should stay inline in {loc:?}"
            );
        }
    }

    #[test]
    fn watch_fingerprint_tracks_filter_bar_stack_threshold_crossings() {
        let mut state = AppState::new_noop();
        state.explorer_schema = Some("APP_BILLING".into());
        state.explorer_width = 200.0;
        let fp_narrow = ResourceExplorerView::compute_watch_fingerprint(&state);
        assert!(fp_narrow.filter_bar_stacked);

        // Moving slightly within narrow range does NOT change fingerprint (zero drag churn).
        state.explorer_width = 220.0;
        let fp_still_narrow = ResourceExplorerView::compute_watch_fingerprint(&state);
        assert_eq!(fp_narrow, fp_still_narrow);

        // Crossing into wide range flips `filter_bar_stacked` and invalidates fingerprint.
        state.explorer_width = 340.0;
        let fp_wide = ResourceExplorerView::compute_watch_fingerprint(&state);
        assert!(!fp_wide.filter_bar_stacked);
        assert_ne!(fp_narrow, fp_wide);
    }
}
