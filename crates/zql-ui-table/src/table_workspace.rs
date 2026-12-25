use crate::{
    editable_table::{
        ConflictModalState, EditableTableEvent, EditableTableView, SMALL_IMPORT_STAGE_LIMIT_BYTES,
        StagedSnapshot, parse_small_csv_for_staging, parse_small_json_for_staging,
        render_conflict_resolution_modal_for,
    },
    i18n::{
        CommonMsg, TableWorkspaceMsg,
        object_detail::format_structure_tab_title,
        table_workspace::{
            format_badge_delete_count, format_badge_insert_count, format_badge_modify_count,
            format_badge_pending_delete_count, format_badge_total_sql, format_badge_update_count,
            format_commit_count, format_commit_error_source, format_commit_refresh_failed,
            format_committed_status, format_count_recalc_label, format_discard_prompt_title,
            format_dock_filter_count, format_export_modal_title, format_export_success,
            format_export_truncated, format_import_modal_title, format_import_preview_ok,
            format_import_staged_status, format_import_stream_done, format_loaded_page_status,
            format_page_size_label, format_page_summary, format_prod_commit_action,
            format_prod_commit_detail, format_prod_export_action, format_prod_export_detail,
            format_prod_import_action, format_prod_import_detail, format_read_file_err,
            format_short_filter_count, format_table_data_error_source, format_total_rows_status,
            format_validation_blocked_status,
        },
    },
    query_builder::TableQueryBuilderDrawer,
    runtime::{ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak},
    style::{action_bar, form_row, labeled_field, modal_header, workspace_toolbar},
};
use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        switch::Switch,
        tooltip::Tooltip,
    },
    div, px,
};
use zql_core::{
    CellValue, DataEditConflictDetail, DbType, ErrorCode, ExportFormat, FilterOperator,
    ImportConflictMode, StatusKind, TableFilterRule, TableQuery, WorkspaceStatus, i18n::Locale,
};
use zql_engine::{
    DataPreviewResponse, EngineHub, ImportFormat, ImportRequest, TableDataRequest,
    TableExportRequest,
};
use zql_ui_shell::{
    AppState, CONTROL_SM, ConfirmationPrompt, DockBadgeTone, DocumentTab, DocumentTabId,
    ErrorBanner, FONT_SM, FONT_XS, HeaderDockAction, HeaderDockState, ICON_XS, MODAL_FORM_WIDTH,
    MODAL_WIDE_WIDTH, OVERLAY_WORKSPACE_PRIORITY, PanelLoading, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent,
    active_mono_font, animate_modal_card, hairline_v, inline_feedback_banner, kbd_chip,
    segmented_text_item, segmented_trough,
    shortcuts::{CloseModal, SaveActiveTab, TableRedo, TableUndo},
    status_dot, tinted_badge, window_overlay, workspace_footer_bar,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

pub const PAGE_SIZE_OPTIONS: &[usize] = &[50, 100, 200, 500];

pub const ALL_EXPORT_FORMATS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV (.csv)"),
    (ExportFormat::Json, "JSON (.json)"),
    (ExportFormat::Sql, "SQL INSERT (.sql)"),
    (ExportFormat::Xml, "XML (.xml)"),
    (ExportFormat::Markdown, "Markdown (.md)"),
    (ExportFormat::Xlsx, "Excel (.xlsx)"),
];

pub const ALL_IMPORT_FORMATS: &[(ImportFormat, &str)] = &[
    (ImportFormat::Csv, "CSV"),
    (ImportFormat::Xlsx, "Excel (.xlsx)"),
    (ImportFormat::Json, "JSON"),
    (ImportFormat::Sql, "SQL (.sql)"),
];

type PendingQueryMap = HashMap<(i64, String, String), TableQuery>;

/// Pending FK navigation queries keyed by `(connection_id, schema, table_lowercase)` so opening
/// a `DocumentTabId::TableData` tab from FK navigation automatically applies the target filter.
static PENDING_FK_QUERIES: OnceLock<Mutex<PendingQueryMap>> = OnceLock::new();

pub fn stash_pending_table_query(
    connection_id: i64,
    schema: Option<&str>,
    table: &str,
    query: TableQuery,
) {
    let map = PENDING_FK_QUERIES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut guard) = map.lock() {
        guard.insert(
            (
                connection_id,
                schema.unwrap_or("").to_lowercase(),
                table.to_lowercase(),
            ),
            query,
        );
    }
}

pub fn take_pending_table_query(
    connection_id: i64,
    schema: Option<&str>,
    table: &str,
) -> Option<TableQuery> {
    let map = PENDING_FK_QUERIES.get_or_init(|| Mutex::new(HashMap::new()));
    map.lock().ok().and_then(|mut guard| {
        guard.remove(&(
            connection_id,
            schema.unwrap_or("").to_lowercase(),
            table.to_lowercase(),
        ))
    })
}

struct ConflictCandidate {
    row_idx: usize,
    row_locator: String,
    columns: Vec<String>,
    original: HashMap<String, CellValue>,
    mine: HashMap<String, CellValue>,
}

/// Returns true when the live DB row was deleted or any column value differs from `original`.
pub fn is_row_conflicting(
    original: &HashMap<String, CellValue>,
    latest: Option<&HashMap<String, CellValue>>,
) -> bool {
    let Some(latest_map) = latest else {
        return true;
    };
    original.iter().any(|(col, orig_val)| {
        let latest_val = latest_map.get(col).unwrap_or(&CellValue::Null);
        orig_val != latest_val
    })
}

/// Resolve the exact conflicting row locator from a structured `409 DATA_EDIT_CONFLICT` detail:
/// prefers `key_token` directly, falling back to mapping `change_index` across
/// `inserts` -> `updates` -> `deletes`.
pub fn resolve_conflict_locator(
    inserts_len: usize,
    update_locators: &[String],
    delete_locators: &[String],
    detail: Option<&DataEditConflictDetail>,
) -> Option<String> {
    let detail = detail?;
    if let Some(tok) = detail
        .key_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(tok.to_string());
    }
    let idx = detail.change_index?;
    if idx < inserts_len {
        return None;
    }
    let after_inserts = idx - inserts_len;
    if after_inserts < update_locators.len() {
        return Some(update_locators[after_inserts].clone());
    }
    let del_idx = after_inserts - update_locators.len();
    delete_locators.get(del_idx).cloned()
}

struct PageRequest {
    query: TableQuery,
    page_size: usize,
    cursor: Option<String>,
    page_index: usize,
}

fn can_stage_import(format: ImportFormat, conflict: ImportConflictMode) -> bool {
    conflict == ImportConflictMode::Insert
        && matches!(format, ImportFormat::Csv | ImportFormat::Json)
}

struct CommitPreviewModalState {
    snapshot: StagedSnapshot,
    preview: DataPreviewResponse,
    editor: Entity<EditorState>,
    committing: bool,
    error: Option<String>,
}

struct ExportModalState {
    format: ExportFormat,
    csv_bom: bool,
    max_rows_input: Entity<InputState>,
    exporting: bool,
    status_message: Option<String>,
    error: Option<String>,
}

fn filter_rule_syntax_parts(rule: &TableFilterRule) -> (&'static str, Option<(String, bool)>) {
    let op_str = match rule.operator {
        FilterOperator::Eq => "=",
        FilterOperator::Ne => "!=",
        FilterOperator::Contains => "LIKE",
        FilterOperator::NotContains => "NOT LIKE",
        FilterOperator::StartsWith => "PREFIX",
        FilterOperator::EndsWith => "SUFFIX",
        FilterOperator::Gt => ">",
        FilterOperator::Gte => ">=",
        FilterOperator::Lt => "<",
        FilterOperator::Lte => "<=",
        FilterOperator::Between => "BETWEEN",
        FilterOperator::In => "IN",
        FilterOperator::IsNull => "IS NULL",
        FilterOperator::IsNotNull => "IS NOT NULL",
    };
    let is_num = |s: &str| {
        let t = s.trim();
        !t.is_empty() && (t.parse::<i64>().is_ok() || t.parse::<f64>().is_ok())
    };
    let literal = match rule.operator {
        FilterOperator::IsNull | FilterOperator::IsNotNull => None,
        FilterOperator::Between => {
            let a = rule.value.as_deref().unwrap_or("");
            let b = rule.second_value.as_deref().unwrap_or("");
            let both_num = is_num(a) && is_num(b);
            if both_num {
                Some((format!("{a} .. {b}"), true))
            } else {
                Some((format!("'{a}' .. '{b}'"), false))
            }
        }
        FilterOperator::In => {
            let all_num = !rule.values.is_empty() && rule.values.iter().all(|v| is_num(v));
            Some((format!("({})", rule.values.join(", ")), all_num))
        }
        _ => rule.value.as_deref().map(|v| {
            if is_num(v) {
                (v.trim().to_string(), true)
            } else {
                (format!("'{v}'"), false)
            }
        }),
    };
    (op_str, literal)
}

enum ImportSource {
    FilePath(String),
    Inline(Vec<u8>),
}

async fn load_import_source(source: ImportSource, locale: Locale) -> zql_core::ZqlResult<Vec<u8>> {
    match source {
        ImportSource::Inline(bytes) => Ok(bytes),
        ImportSource::FilePath(path) => tokio::fs::read(&path).await.map_err(|e| {
            zql_core::ZqlError::bad_request(format_read_file_err(&path, &e.to_string(), locale))
        }),
    }
}

struct ImportModalState {
    format: ImportFormat,
    conflict_mode: ImportConflictMode,
    stage_small_locally: bool,
    file_path_input: Entity<InputState>,
    inline_text_editor: Entity<EditorState>,
    preview_statements: Vec<String>,
    importing: bool,
    status_message: Option<String>,
    error: Option<String>,
}

/// Full Table Data Workspace: cursor pagination, on-demand `COUNT(*)`, uneditable protection,
/// virtualized `EditableTableView`, `TableQueryBuilderDrawer`, `Cmd/Ctrl+S` SQL preview & commit,
/// optimistic conflict resolution modal, 6-format export modal, and staged/streamed import modal.
pub struct TableWorkspaceView {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    connection_id: i64,
    schema_name: Option<String>,
    table_name: String,
    focus_handle: FocusHandle,

    editable_table: Entity<EditableTableView>,
    query_builder: Entity<TableQueryBuilderDrawer>,

    page_size: usize,
    page_index: usize,
    current_cursor: Option<String>,
    prev_cursor: Option<String>,
    next_cursor: Option<String>,
    has_more: bool,
    elapsed_ms: u64,
    query: TableQuery,

    loading: bool,
    page_revision: u64,
    load_error: Option<String>,

    counting_rows: bool,
    exact_row_count: Option<i64>,
    row_count_error: Option<String>,

    commit_modal: Option<CommitPreviewModalState>,
    conflict_modal: Option<ConflictModalState>,
    export_modal: Option<ExportModalState>,
    import_modal: Option<ImportModalState>,

    _subs: Vec<Subscription>,
}

impl TableWorkspaceView {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        table_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_query =
            take_pending_table_query(connection_id, schema_name.as_deref(), &table_name)
                .unwrap_or_default();
        Self::new_with_query(
            engine,
            app_state,
            connection_id,
            schema_name,
            table_name,
            initial_query,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_query(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        connection_id: i64,
        schema_name: Option<String>,
        table_name: String,
        initial_query: TableQuery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let editable_table = cx.new(|cx| EditableTableView::new(app_state.clone(), window, cx));
        let query_builder = cx.new(|cx| {
            let mut drawer = TableQueryBuilderDrawer::new(app_state.clone());
            drawer.ensure_app_state_observed(cx);
            drawer
        });

        let weak_self = cx.entity().downgrade();
        let weak_for_close = weak_self.clone();
        query_builder.update(cx, |drawer, _| {
            drawer.set_callbacks(
                Arc::new(move |new_query, window, cx| {
                    let _ = weak_self.update(cx, |this, cx| {
                        this.apply_query(new_query, window, cx);
                    });
                }),
                Arc::new(move |_, cx| {
                    let _ = weak_for_close.update(cx, |_, cx| cx.notify());
                }),
            );
        });

        let sub_table = cx.subscribe_in(
            &editable_table,
            window,
            |this, _, ev: &EditableTableEvent, window, cx| match ev {
                EditableTableEvent::StagedChanged => {
                    this.sync_dirty_flag(cx);
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                EditableTableEvent::SortChanged(sorts) => {
                    let mut q = this.query.clone();
                    q.sorts = sorts.clone();
                    this.apply_query(q, window, cx);
                }
                EditableTableEvent::FilterByValue { column, value } => {
                    let mut q = this.query.clone();
                    let rule = if value.is_null() {
                        TableFilterRule {
                            column: column.clone(),
                            operator: FilterOperator::IsNull,
                            value: None,
                            second_value: None,
                            values: Vec::new(),
                        }
                    } else {
                        TableFilterRule {
                            column: column.clone(),
                            operator: FilterOperator::Eq,
                            value: Some(value.as_display_string()),
                            second_value: None,
                            values: Vec::new(),
                        }
                    };
                    q.filters.push(rule);
                    this.apply_query(q, window, cx);
                }
                EditableTableEvent::NavigateForeignKey {
                    schema,
                    table,
                    query,
                } => {
                    this.open_fk_target_tab(schema.clone(), table.clone(), query.clone(), cx);
                }
                EditableTableEvent::StatusNotice(msg) => {
                    this.set_status(StatusKind::Success, msg.clone(), cx);
                }
            },
        );

        let sub_app = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(id) if *id == this.tab_id() => {
                    this.sync_header_dock(cx);
                    if let Some(q) = take_pending_table_query(
                        this.connection_id,
                        this.schema_name.as_deref(),
                        &this.table_name,
                    ) {
                        this.apply_query(q, window, cx);
                    }
                }
                WorkbenchEvent::LanguageChanged(locale) => {
                    if let Some(ref modal) = this.export_modal {
                        modal.max_rows_input.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                TableWorkspaceMsg::ExportMaxRowsPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                    }
                    if let Some(ref modal) = this.import_modal {
                        modal.file_path_input.update(cx, |inp, cx| {
                            inp.set_placeholder(
                                TableWorkspaceMsg::ImportPathPlaceholder.get(*locale),
                                window,
                                cx,
                            );
                        });
                    }
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if this.app_state.read(cx).active_tab_id.as_ref() == Some(&this.tab_id()) =>
                {
                    if this.commit_modal.is_some() || this.conflict_modal.is_some() {
                        return;
                    }
                    match action_id.as_str() {
                        "table.filter" => this.open_query_builder(window, cx),
                        "table.export" => this.open_export_modal(window, cx),
                        "table.refresh" => {
                            let cur = this.current_cursor.clone();
                            let idx = this.page_index;
                            this.load_page(cur, idx, window, cx);
                        }
                        "table.insert" => {
                            this.editable_table.update(cx, |et, cx| et.insert_blank_row(cx));
                        }
                        "table.import" => this.open_import_modal(window, cx),
                        "table.structure" => this.open_object_detail_tab(cx),
                        "table.undo" => {
                            this.editable_table.update(cx, |et, cx| et.undo(cx));
                        }
                        "table.redo" => {
                            this.editable_table.update(cx, |et, cx| et.redo(cx));
                        }
                        "table.rollback" => {
                            this.editable_table.update(cx, |et, cx| et.discard_all(cx));
                        }
                        "table.commit" => this.open_commit_preview(window, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        let sub_app_state = cx.observe(&app_state, |_, _, cx| cx.notify());

        let mut view = Self {
            engine,
            app_state,
            connection_id,
            schema_name,
            table_name,
            focus_handle,
            editable_table,
            query_builder,
            page_size: 100,
            page_index: 1,
            current_cursor: None,
            prev_cursor: None,
            next_cursor: None,
            has_more: false,
            elapsed_ms: 0,
            query: initial_query,
            loading: false,
            page_revision: 0,
            load_error: None,
            counting_rows: false,
            exact_row_count: None,
            row_count_error: None,
            commit_modal: None,
            conflict_modal: None,
            export_modal: None,
            import_modal: None,
            _subs: vec![sub_table, sub_app, sub_app_state],
        };
        view.sync_header_dock(cx);
        view.load_page(None, 1, window, cx);
        view
    }

    fn tab_id(&self) -> DocumentTabId {
        DocumentTabId::TableData {
            connection_id: self.connection_id,
            schema: self.schema_name.clone(),
            table: self.table_name.clone(),
        }
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        let locale = {
            let state = self.app_state.read(cx);
            if state.active_tab_id.as_ref() != Some(&self.tab_id()) {
                return;
            }
            state.locale()
        };
        let (editable, (ins_cnt, upd_cnt, del_cnt), can_undo, can_redo) =
            self.editable_table.read(cx).with_store(cx, |s| {
                (s.editable, s.pending_counts(), s.can_undo(), s.can_redo())
            });
        let total_changes = ins_cnt + upd_cnt + del_cnt;
        let query_rules = self.query.rule_count();

        let mut actions = vec![
            HeaderDockAction {
                id: "table.filter".into(),
                label: if query_rules > 0 {
                    format_dock_filter_count(query_rules, locale)
                } else {
                    TableWorkspaceMsg::DockFilter.get(locale).into()
                },
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "table.export".into(),
                label: TableWorkspaceMsg::ActionExport.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "table.refresh".into(),
                label: TableWorkspaceMsg::DockRefresh.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: self.loading,
            },
        ];
        if editable {
            actions.push(HeaderDockAction {
                id: "table.insert".into(),
                label: TableWorkspaceMsg::ActionAddRow.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "table.import".into(),
                label: TableWorkspaceMsg::ActionImport.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
        }
        actions.push(HeaderDockAction {
            id: "table.structure".into(),
            label: TableWorkspaceMsg::ActionStructure.get(locale).into(),
            shortcut: None,
            primary: false,
            danger: false,
            disabled: false,
        });
        if can_undo || can_redo {
            actions.push(HeaderDockAction {
                id: "table.undo".into(),
                label: TableWorkspaceMsg::ActionUndo.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: !can_undo,
            });
            actions.push(HeaderDockAction {
                id: "table.redo".into(),
                label: TableWorkspaceMsg::ActionRedo.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: !can_redo,
            });
        }
        if total_changes > 0 {
            actions.push(HeaderDockAction {
                id: "table.rollback".into(),
                label: TableWorkspaceMsg::ActionDiscardAll.get(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            });
            actions.push(HeaderDockAction {
                id: "table.commit".into(),
                label: format_commit_count(total_changes, locale),
                shortcut: Some("⌘S".into()),
                primary: true,
                danger: false,
                disabled: !editable,
            });
        }

        let (badge_text, badge_tone) = if !editable && !self.loading {
            (
                Some(TableWorkspaceMsg::BadgeNotEditable.get(locale).into()),
                DockBadgeTone::Warning,
            )
        } else {
            (None, DockBadgeTone::Default)
        };

        self.app_state.update(cx, |s, cx| {
            s.set_header_dock_with_tone(
                HeaderDockState {
                    actions,
                    badge_text,
                },
                badge_tone,
                cx,
            );
        });
    }

    fn sync_dirty_flag(&self, cx: &mut Context<Self>) {
        let dirty = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.has_pending_changes());
        let id = self.tab_id();
        self.app_state.update(cx, |s, cx| s.set_tab_dirty(&id, dirty, cx));
    }

    fn set_status(&self, kind: StatusKind, text: impl Into<String>, cx: &mut Context<Self>) {
        let msg = text.into();
        self.app_state.update(cx, |s, cx| {
            s.set_status(
                WorkspaceStatus {
                    kind,
                    text: msg,
                    detail: None,
                },
                cx,
            );
        });
    }

    fn db_type(&self, cx: &Context<Self>) -> DbType {
        self.app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type)
            .unwrap_or(DbType::Sqlite)
    }

    fn apply_query(&mut self, query: TableQuery, window: &mut Window, cx: &mut Context<Self>) {
        self.request_page(PageRequest {
            query, page_size: self.page_size, cursor: None, page_index: 1,
        }, window, cx);
    }

    pub fn load_page(
        &mut self,
        cursor: Option<String>,
        page_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_page(PageRequest {
            query: self.query.clone(), page_size: self.page_size, cursor, page_index,
        }, window, cx);
    }

    pub fn has_pending_edits(&self, cx: &gpui_kit::App) -> bool {
        let table = self.editable_table.read(cx);
        table.editing_cell(cx) || table.with_store(cx, |s| s.has_pending_changes())
    }

    pub fn is_committing(&self) -> bool {
        self.commit_modal.as_ref().is_some_and(|modal| modal.committing)
    }

    fn request_page(&mut self, request: PageRequest, window: &mut Window, cx: &mut Context<Self>) {
        if self.commit_modal.is_some() || self.conflict_modal.is_some() {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        self.editable_table.update(cx, |et, cx| et.commit_inline_edit(cx));
        if self.editable_table.read(cx).editing_cell(cx) {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusFinishInlineEditFirst.get(locale),
                cx,
            );
            return;
        }
        if !self.has_pending_edits(cx) {
            self.fetch_page(request, None, false, window, cx);
            return;
        }
        let pending = self.editable_table.read(cx).with_store(cx, |s| s.snapshot());
        let app_state = self.app_state.clone();
        let prompt = ConfirmationPrompt::NoticeConfirm {
            title: format_discard_prompt_title(&self.table_name, locale),
            description: TableWorkspaceMsg::DiscardStagedDesc.get(locale).into(),
            confirm_label: TableWorkspaceMsg::DiscardStagedConfirm.get(locale).into(),
            danger: false,
        };
        cx.spawn_in(window, async move |this, cx| {
            if request_confirmation(app_state, prompt, cx).await.is_some() {
                update_weak(&this, cx, |this, window, cx| {
                    this.fetch_page(request, Some(pending), false, window, cx);
                });
            }
        }).detach();
    }

    fn fetch_page(
        &mut self,
        request: PageRequest,
        discarded: Option<StagedSnapshot>,
        after_commit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let PageRequest { query, page_size, cursor, page_index } = request;
        self.loading = true;
        self.load_error = None;
        self.page_revision += 1;
        let revision = self.page_revision;
        self.sync_header_dock(cx);
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let next_cursor = cursor.clone();
        let next_query = query.clone();
        let db_type = self.db_type(cx);
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let page = engine
                    .data_edit
                    .browse_table_lazy(&TableDataRequest {
                        connection_id: conn_id,
                        schema_name: schema.clone(),
                        table_name: table.clone(),
                        page_size: Some(page_size),
                        cursor,
                        offset: None,
                        query,
                        actor: Some("desktop".into()),
                    })
                    .await?;
                let fks = engine
                    .metadata
                    .object_detail(conn_id, schema.as_deref(), &table)
                    .await
                    .map(|d| d.foreign_keys)
                    .unwrap_or_default();
                Ok::<_, zql_core::ZqlError>((page, fks))
            })
            .await;

            update_weak(&weak, cx, |this, _window, cx| {
                if this.page_revision != revision {
                    return;
                }
                this.loading = false;
                let table = this.editable_table.read(cx);
                let changed = table.editing_cell(cx)
                    || !table.with_store(cx, |s| s.can_replace_page(discarded.as_ref()));
                let status_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(_) if changed => {
                        this.set_status(
                            StatusKind::Info,
                            TableWorkspaceMsg::StatusKeptPendingOnLoad.get(status_locale),
                            cx,
                        );
                    }
                    Ok((page, fks)) => {
                        if this.query != next_query {
                            this.exact_row_count = None;
                            this.row_count_error = None;
                        }
                        this.query = next_query;
                        this.current_cursor = next_cursor;
                        this.page_index = page_index;
                        this.page_size = page_size;
                        this.prev_cursor = page.prev_cursor.clone();
                        this.next_cursor = page.next_cursor.clone();
                        this.has_more = page.has_more;
                        this.elapsed_ms = page.elapsed_ms;
                        let row_len = page.rows.len();
                        this.editable_table.update(cx, |et, cx| {
                            et.load_page(db_type, page, fks, cx);
                        });
                        this.set_status(
                            StatusKind::Success,
                            format_loaded_page_status(
                                &this.table_name,
                                this.page_index,
                                row_len,
                                this.elapsed_ms,
                                status_locale,
                            ),
                            cx,
                        );
                    }
                    Err(err) => {
                        let message = if after_commit {
                            format_commit_refresh_failed(&err.message, status_locale)
                        } else {
                            err.message
                        };
                        this.load_error = Some(message.clone());
                        let source_lbl =
                            format_table_data_error_source(&this.table_name, status_locale);
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(
                                source_lbl,
                                Some(format!("{:?}", err.code)),
                                message,
                                cx,
                            );
                        });
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// On-demand `COUNT(*)` — NEVER auto-runs on page navigation; handles `RowCountTimeout`.
    fn run_on_demand_count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.counting_rows {
            return;
        }
        self.counting_rows = true;
        self.row_count_error = None;
        cx.notify();

        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                engine
                    .data_edit
                    .count_rows(conn_id, schema.as_deref(), &table, 15)
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.counting_rows = false;
                let status_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(cnt) => {
                        this.exact_row_count = Some(cnt);
                        this.row_count_error = None;
                        this.set_status(
                            StatusKind::Info,
                            format_total_rows_status(&this.table_name, cnt, status_locale),
                            cx,
                        );
                    }
                    Err(err) => {
                        let msg = if err.code == ErrorCode::RowCountTimeout {
                            TableWorkspaceMsg::RowCountTimeoutErr
                                .get(status_locale)
                                .to_string()
                        } else {
                            err.message
                        };
                        this.row_count_error = Some(msg.clone());
                        this.set_status(StatusKind::Error, msg, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_query_builder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cols = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.columns.clone());
        let query = self.query.clone();
        self.query_builder.update(cx, |drawer, cx| {
            drawer.open_with(&cols, &query, window, cx);
        });
        cx.notify();
    }

    fn open_fk_target_tab(
        &self,
        schema: Option<String>,
        table: String,
        query: TableQuery,
        cx: &mut Context<Self>,
    ) {
        let target_schema = schema.or_else(|| self.schema_name.clone());
        stash_pending_table_query(self.connection_id, target_schema.as_deref(), &table, query);
        let tab = DocumentTab {
            id: DocumentTabId::TableData {
                connection_id: self.connection_id,
                schema: target_schema.clone(),
                table: table.clone(),
            },
            title: table,
            connection_id: self.connection_id,
            execution_schema: target_schema,
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
        });
    }

    fn open_object_detail_tab(&self, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let tab = DocumentTab {
            id: DocumentTabId::ObjectDetail {
                connection_id: self.connection_id,
                schema: self.schema_name.clone(),
                name: self.table_name.clone(),
                object_type: "TABLE".into(),
            },
            title: format_structure_tab_title(&self.table_name, locale),
            connection_id: self.connection_id,
            execution_schema: self.schema_name.clone(),
            dirty: false,
            initial_sql: None,
        };
        self.app_state.update(cx, |s, cx| {
            s.open_or_activate_tab(tab, cx);
        });
    }

    /// Preview staged changes (`Cmd/Ctrl+S`) via `EngineHub::data_edit.preview_changes`.
    pub fn open_commit_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.commit_modal.is_some() {
            return;
        }
        let conn_id_loc = self.connection_id;
        let eng_loc = self.engine.clone();
        let mut validation_violations = Vec::new();
        self.editable_table.update(cx, |et, cx| {
            et.update_store(cx, |s| {
                s.materialize_missing_locators(
                    conn_id_loc,
                    |cid, sc, tbl, row, pks| {
                        eng_loc
                            .data_edit
                            .encode_row_locator(cid, sc, tbl, row, pks)
                    },
                );
                validation_violations = s.validate_staged();
            });
        });
        if let Some(((r, _), msg)) = validation_violations.first() {
            let locale = self.app_state.read(cx).locale();
            self.set_status(
                StatusKind::Error,
                format_validation_blocked_status(r + 1, msg, validation_violations.len(), locale),
                cx,
            );
            return;
        }
        let (has_changes, editable, batch_res) = self.editable_table.read(cx).with_store(cx, |s| {
            (
                s.has_pending_changes(),
                s.editable,
                s.to_change_batch(self.connection_id, None),
            )
        });
        if !editable || !has_changes {
            return;
        }
        let batch = match batch_res {
            Ok(b) => b,
            Err(err) => {
                self.set_status(StatusKind::Error, err.message, cx);
                return;
            }
        };

        let snapshot = self.editable_table.read(cx).with_store(cx, |s| s.snapshot());
        let revision = self.page_revision;
        let engine = self.engine.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move { engine.data_edit.preview_changes(&batch).await }).await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(preview) => {
                    if revision != this.page_revision || this.commit_modal.is_some() {
                        return;
                    }
                    let sql_text = preview.statements.join("\n");
                    let db_type = this
                        .app_state
                        .read(cx)
                        .connection_by_id(this.connection_id)
                        .map(|c| c.db_type);
                    let editor = cx.new(|cx| {
                        zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), db_type)
                            .line_number(true)
                            .soft_wrap(true)
                            .default_value(sql_text)
                    });
                    this.commit_modal = Some(CommitPreviewModalState {
                        snapshot,
                        preview,
                        editor,
                        committing: false,
                        error: None,
                    });
                    cx.notify();
                }
                Err(err) => {
                    this.set_status(StatusKind::Error, err.message, cx);
                }
            });
        })
        .detach();
    }

    /// Execute commit via `EngineHub::data_edit.commit_changes` with production confirmation
    /// and automatic `DataEditConflict` -> `fetch_conflict_row` side-by-side modal.
    fn execute_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(modal) = self.commit_modal.as_mut() else { return };
        if modal.committing {
            return;
        }
        let submitted = self.editable_table.read(cx).with_store(cx, |s| s.snapshot());
        if modal.snapshot != submitted {
            modal.error = Some(
                TableWorkspaceMsg::ErrStagedChangedReopenPreview
                    .get(locale)
                    .into(),
            );
            cx.notify();
            return;
        }
        modal.committing = true;
        modal.error = None;
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let batch_res = self
            .editable_table
            .read(cx)
            .with_store(cx, |s| s.to_change_batch(self.connection_id, None));
        let mut batch = match batch_res {
            Ok(b) => b,
            Err(err) => {
                if let Some(ref mut m) = self.commit_modal {
                    m.committing = false;
                    m.error = Some(err.message);
                }
                cx.notify();
                return;
            }
        };

        let conflict_candidates: Vec<ConflictCandidate> =
            self.editable_table.read(cx).with_store(cx, |s| {
                let cols: Vec<String> = s.columns.iter().map(|c| c.name.clone()).collect();
                s.mutated_existing_rows()
                    .into_iter()
                    .map(|(row_idx, loc)| {
                        let mut orig = HashMap::new();
                        let mut mine = HashMap::new();
                        if let Some(r) = s.rows.get(row_idx) {
                            for (i, c) in s.columns.iter().enumerate() {
                                let ov = r.get(i).cloned().unwrap_or(CellValue::Null);
                                orig.insert(c.name.clone(), ov);
                                mine.insert(
                                    c.name.clone(),
                                    s.cell_value(s.inserts.len() + row_idx, i),
                                );
                            }
                        }
                        ConflictCandidate {
                            row_idx,
                            row_locator: loc,
                            columns: cols.clone(),
                            original: orig,
                            mine,
                        }
                    })
                    .collect()
            });

        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_commit_action(&table, locale),
                Some(format_prod_commit_detail(
                    &table,
                    batch.inserts.len(),
                    batch.updates.len(),
                    batch.deletes.len(),
                    locale,
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.commit_modal {
                            m.committing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };
            batch.production_confirmation = prod_confirm;

            let inserts_len = batch.inserts.len();
            let update_locators: Vec<String> = batch
                .updates
                .iter()
                .map(|u| u.row_locator.clone())
                .collect();
            let delete_locators: Vec<String> = batch
                .deletes
                .iter()
                .map(|d| d.row_locator.clone())
                .collect();

            let engine_commit = engine.clone();
            let commit_res =
                run_on_tokio(async move { engine_commit.data_edit.commit_changes(&batch).await })
                    .await;

            match commit_res {
                Ok(resp) => {
                    update_weak(&weak, cx, |this, window, cx| {
                        this.commit_modal = None;
                        this.conflict_modal = None;
                        this.editable_table.update(cx, |et, cx| {
                            et.update_store(cx, |s| s.acknowledge_commit(&submitted));
                        });
                        this.sync_dirty_flag(cx);
                        let status_locale = this.app_state.read(cx).locale();
                        this.set_status(
                            StatusKind::Success,
                            format_committed_status(
                                resp.inserted,
                                resp.updated,
                                resp.deleted,
                                resp.elapsed_ms,
                                status_locale,
                            ),
                            cx,
                        );
                        if !this.editable_table.read(cx).with_store(cx, |s| s.has_pending_changes()) {
                            let request = PageRequest {
                                query: this.query.clone(),
                                page_size: this.page_size,
                                cursor: this.current_cursor.clone(),
                                page_index: this.page_index,
                            };
                            this.fetch_page(request, None, true, window, cx);
                        }
                    });
                }
                Err(err) if err.code == ErrorCode::DataEditConflict => {
                    // Use structured `change_index` + `key_token` from `data_edit_conflict_detail()`
                    // to pinpoint the exact conflicting row first, falling back to full scan only
                    // when no structured conflict target was returned.
                    let conflict_detail = err.data_edit_conflict_detail();
                    let target_locator = resolve_conflict_locator(
                        inserts_len,
                        &update_locators,
                        &delete_locators,
                        conflict_detail.as_ref(),
                    );
                    let probed = run_on_tokio(async move {
                        if let Some(ref target_loc) = target_locator
                            && let Some(pos) = conflict_candidates
                                .iter()
                                .position(|c| &c.row_locator == target_loc)
                        {
                            let mut cands = conflict_candidates;
                            let cand = cands.swap_remove(pos);
                            let latest = engine
                                .data_edit
                                .fetch_conflict_row(
                                    conn_id,
                                    schema.as_deref(),
                                    &table,
                                    &cand.row_locator,
                                    "desktop",
                                )
                                .await
                                .ok()
                                .flatten();
                            return Some((cand, latest));
                        }
                        let mut fallback: Option<(ConflictCandidate, Option<HashMap<String, CellValue>>)> =
                            None;
                        for cand in conflict_candidates {
                            let latest = engine
                                .data_edit
                                .fetch_conflict_row(
                                    conn_id,
                                    schema.as_deref(),
                                    &table,
                                    &cand.row_locator,
                                    "desktop",
                                )
                                .await
                                .ok()
                                .flatten();
                            if is_row_conflicting(&cand.original, latest.as_ref()) {
                                return Some((cand, latest));
                            }
                            if fallback.is_none() {
                                fallback = Some((cand, latest));
                            }
                        }
                        fallback
                    })
                    .await;
                    update_weak(&weak, cx, |this, _, cx| {
                        this.commit_modal = None;
                        if let Some((cand, latest_row)) = probed {
                            this.conflict_modal = Some(ConflictModalState {
                                row_idx: cand.row_idx,
                                row_locator: cand.row_locator,
                                message: err.message,
                                columns: cand.columns,
                                original: cand.original,
                                mine: cand.mine,
                                latest: latest_row,
                            });
                        } else {
                            this.load_error = Some(err.message);
                        }
                        cx.notify();
                    });
                }
                Err(err) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.commit_modal {
                            m.committing = false;
                            m.error = Some(err.message.clone());
                        }
                        let status_locale = this.app_state.read(cx).locale();
                        let source_lbl =
                            format_commit_error_source(&this.table_name, status_locale);
                        this.app_state.update(cx, |s, cx| {
                            s.push_error(
                                source_lbl,
                                Some(format!("{:?}", err.code)),
                                err.message,
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn resolve_conflict(&mut self, keep_mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conflict) = self.conflict_modal.take() else {
            return;
        };
        let locale = self.app_state.read(cx).locale();
        self.editable_table.update(cx, |et, cx| {
            et.update_store(cx, |s| {
                s.resolve_conflict(conflict.row_idx, conflict.latest.as_ref(), keep_mine);
            });
        });
        if keep_mine {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusConflictRebaseMine.get(locale),
                cx,
            );
            self.open_commit_preview(window, cx);
        } else {
            self.set_status(
                StatusKind::Info,
                TableWorkspaceMsg::StatusConflictTookLatest.get(locale),
                cx,
            );
        }
        cx.notify();
    }

    // ------------------------------------------------------------------------
    // Export Modal (6 formats)
    // ------------------------------------------------------------------------

    fn open_export_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let max_rows_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableWorkspaceMsg::ExportMaxRowsPlaceholder.get(locale))
                .default_value("10000")
        });
        self.export_modal = Some(ExportModalState {
            format: ExportFormat::Csv,
            csv_bom: true,
            max_rows_input,
            exporting: false,
            status_message: None,
            error: None,
        });
        cx.notify();
    }

    fn set_export_format(&mut self, fmt: ExportFormat, cx: &mut Context<Self>) {
        if let Some(ref mut m) = self.export_modal {
            m.format = fmt;
            cx.notify();
        }
    }

    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ref modal) = self.export_modal else {
            return;
        };
        if modal.exporting {
            return;
        }
        let format = modal.format;
        let csv_bom = modal.csv_bom;
        let max_rows = modal
            .max_rows_input
            .read(cx)
            .value()
            .trim()
            .parse::<usize>()
            .ok();

        let locale = self.app_state.read(cx).locale();
        let default_dir = self.app_state.read(cx).default_export_dir();
        let suggested = format!("{}.{}", self.table_name, format.extension());
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let query = self.query.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(output_path))) = rx.await else {
                return;
            };
            update_weak(&weak, cx, |this, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.remember_export_dir(&output_path, cx));
                if let Some(ref mut m) = this.export_modal {
                    m.exporting = true;
                    m.error = None;
                    m.status_message = None;
                }
                cx.notify();
            });

            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_export_action(&table, locale),
                Some(format_prod_export_detail(&table, locale)),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.export_modal {
                            m.exporting = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let res = run_on_tokio(async move {
                let summary = engine
                    .data_edit
                    .export_table_to_file(
                        &TableExportRequest {
                            connection_id: conn_id,
                            schema_name: schema,
                            table_name: table,
                            format,
                            query,
                            csv_bom,
                            max_rows,
                            production_confirmation: prod_confirm,
                            actor: Some("desktop".into()),
                        },
                        &output_path,
                    )
                    .await?;
                Ok::<_, zql_core::ZqlError>((
                    summary.row_count,
                    summary.byte_len as usize,
                    output_path.display().to_string(),
                    summary.truncated,
                    summary.row_limit,
                ))
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                let status_locale = this.app_state.read(cx).locale();
                if let Some(ref mut m) = this.export_modal {
                    m.exporting = false;
                    match res {
                        Ok((rows, _, path, true, limit)) => {
                            let msg = format_export_truncated(
                                rows,
                                limit.unwrap_or(rows),
                                &path,
                                status_locale,
                            );
                            m.error = Some(msg.clone());
                            this.app_state.update(cx, |s, cx| {
                                s.push_notification(
                                    zql_ui_shell::NotificationKind::Warning,
                                    TableWorkspaceMsg::ExportNotifTitle.get(status_locale),
                                    msg,
                                    Some(path),
                                    cx,
                                );
                            });
                        }
                        Ok((rows, bytes, path, false, _)) => {
                            let msg = format_export_success(rows, bytes, &path, status_locale);
                            m.status_message = Some(msg.clone());
                            this.app_state.update(cx, |s, cx| {
                                s.push_notification(
                                    zql_ui_shell::NotificationKind::Success,
                                    TableWorkspaceMsg::ExportNotifTitle.get(status_locale),
                                    msg,
                                    Some(path),
                                    cx,
                                );
                            });
                        }
                        Err(err) => {
                            m.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------------
    // Import Modal (CSV / XLSX / JSON / SQL; <=10MB staging vs DataImportService)
    // ------------------------------------------------------------------------

    fn open_import_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let file_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TableWorkspaceMsg::ImportPathPlaceholder.get(locale))
        });
        let inline_text_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(true)
                .soft_wrap(false)
                .default_value("")
        });
        self.import_modal = Some(ImportModalState {
            format: ImportFormat::Csv,
            conflict_mode: ImportConflictMode::Insert,
            stage_small_locally: true,
            file_path_input,
            inline_text_editor,
            preview_statements: Vec::new(),
            importing: false,
            status_message: None,
            error: None,
        });
        cx.notify();
    }

    fn collect_import_source(
        &self,
        modal: &ImportModalState,
        cx: &Context<Self>,
    ) -> Result<ImportSource, String> {
        let path = modal.file_path_input.read(cx).value().trim().to_string();
        if !path.is_empty() {
            Ok(ImportSource::FilePath(path))
        } else {
            let text = modal.inline_text_editor.read(cx).value().to_string();
            if text.trim().is_empty() {
                let locale = self.app_state.read(cx).locale();
                return Err(TableWorkspaceMsg::ErrImportEmptySource.get(locale).into());
            }
            Ok(ImportSource::Inline(text.into_bytes()))
        }
    }

    fn preview_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(ref modal) = self.import_modal else {
            return;
        };
        let source = match self.collect_import_source(modal, cx) {
            Ok(s) => s,
            Err(e) => {
                if let Some(ref mut m) = self.import_modal {
                    m.error = Some(e);
                }
                cx.notify();
                return;
            }
        };
        let format = modal.format;
        let conflict_mode = modal.conflict_mode;
        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let payload = load_import_source(source, locale).await?;
                engine
                    .import
                    .generate_import_statements(&ImportRequest {
                        connection_id: conn_id,
                        schema_name: schema,
                        table_name: table,
                        format,
                        conflict_mode,
                        payload,
                        production_confirmation: None,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                let status_locale = this.app_state.read(cx).locale();
                if let Some(ref mut m) = this.import_modal {
                    match res {
                        Ok((stmts, rows)) => {
                            m.error = None;
                            m.preview_statements = stmts.into_iter().take(10).collect();
                            m.status_message = Some(format_import_preview_ok(rows, status_locale));
                        }
                        Err(err) => m.error = Some(err.message),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let Some(ref modal) = self.import_modal else {
            return;
        };
        let source = match self.collect_import_source(modal, cx) {
            Ok(s) => s,
            Err(e) => {
                if let Some(ref mut m) = self.import_modal {
                    m.error = Some(e);
                }
                cx.notify();
                return;
            }
        };
        let format = modal.format;
        let conflict_mode = modal.conflict_mode;
        let stage_small = modal.stage_small_locally;
        let table_editable = self.editable_table.read(cx).with_store(cx, |s| s.editable);

        if let Some(ref mut m) = self.import_modal {
            m.importing = true;
            m.error = None;
            m.status_message = None;
        }
        cx.notify();

        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .cloned();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let schema = self.schema_name.clone();
        let table = self.table_name.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let payload = match run_on_tokio(load_import_source(source, locale)).await {
                Ok(p) => p,
                Err(err) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.import_modal {
                            m.importing = false;
                            m.error = Some(err.message);
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            // Small (<=10MB) CSV or JSON can be staged directly into EditableTableView pending inserts!
            if stage_small
                && table_editable
                && can_stage_import(format, conflict_mode)
                && payload.len() <= SMALL_IMPORT_STAGE_LIMIT_BYTES
            {
                let parsed = run_on_tokio(async move {
                    match format {
                        ImportFormat::Csv => parse_small_csv_for_staging(&payload),
                        ImportFormat::Json => parse_small_json_for_staging(&payload),
                        _ => unreachable!(),
                    }
                })
                .await;
                update_weak(&weak, cx, |this, _, cx| {
                    let status_locale = this.app_state.read(cx).locale();
                    match parsed {
                        Ok(rows) => {
                            let count = rows.len();
                            this.editable_table.update(cx, |et, cx| {
                                et.update_store(cx, |s| {
                                    s.stage_import_rows(rows);
                                });
                            });
                            this.import_modal = None;
                            this.set_status(
                                StatusKind::Success,
                                format_import_staged_status(count, status_locale),
                                cx,
                            );
                        }
                        Err(err) => {
                            if let Some(ref mut m) = this.import_modal {
                                m.importing = false;
                                m.error = Some(err.message);
                            }
                        }
                    }
                    cx.notify();
                });
                return;
            }

            // Larger files (>10MB), XLSX, SQL, or direct streaming mode -> DataImportService
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_prod_import_action(&table, locale),
                Some(format_prod_import_detail(
                    &format!("{conflict_mode:?}"),
                    &format!("{format:?}"),
                    locale,
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        if let Some(ref mut m) = this.import_modal {
                            m.importing = false;
                        }
                        cx.notify();
                    });
                    return;
                }
            };

            let res = run_on_tokio(async move {
                engine
                    .import
                    .execute_import(&ImportRequest {
                        connection_id: conn_id,
                        schema_name: schema,
                        table_name: table,
                        format,
                        conflict_mode,
                        payload,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                let status_locale = this.app_state.read(cx).locale();
                if let Some(ref mut m) = this.import_modal {
                    m.importing = false;
                    match res {
                        Ok(result) => {
                            let msg = format_import_stream_done(
                                result.rows_imported,
                                result.statements_executed,
                                status_locale,
                            );
                            this.import_modal = None;
                            this.set_status(StatusKind::Success, msg, cx);
                            this.load_page(None, 1, window, cx);
                        }
                        Err(err) => {
                            m.error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_commit_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.commit_modal.as_ref()?;
        let ins_c = modal.preview.insert_count;
        let upd_c = modal.preview.update_count;
        let del_c = modal.preview.delete_count;
        let stmt_c = modal.preview.statements.len();
        let editor = modal.editor.clone();
        let committing = modal.committing;
        let err = modal.error.clone();

        let backdrop = div()
            .id("table-commit-preview-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.commit_modal.as_ref().is_some_and(|m| !m.committing) {
                    this.commit_modal = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && this.commit_modal.as_ref().is_some_and(|m| !m.committing)
                {
                    cx.stop_propagation();
                    this.commit_modal = None;
                    cx.notify();
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.commit_modal.as_ref().is_some_and(|m| !m.committing) {
                    this.commit_modal = None;
                    cx.notify();
                }
            }))
            .child(animate_modal_card(
                "table-commit-preview-anim",
                div()
                    .id("table-commit-preview-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .h(px(480.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                        .child(modal_header(
                            IconName::Save,
                            TableWorkspaceMsg::CommitModalTitle.get(locale),
                            Button::new("commit-modal-close")
                                .ghost()
                                .small()
                                .icon(ComponentIconName::Close)
                                .disabled(committing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_modal = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                            tokens,
                        ))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_SM))
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .child(tinted_badge(
                                    format_badge_insert_count(ins_c, locale),
                                    tokens.success,
                                    tokens,
                                ))
                                .child(tinted_badge(
                                    format_badge_update_count(upd_c, locale),
                                    tokens.warning,
                                    tokens,
                                ))
                                .child(tinted_badge(
                                    format_badge_delete_count(del_c, locale),
                                    tokens.danger,
                                    tokens,
                                ))
                                .child(tinted_badge(
                                    format_badge_total_sql(stmt_c, locale),
                                    tokens.primary,
                                    tokens,
                                )),
                        )
                        .when_some(err, |d, msg| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .mx(px(SPACE_XL))
                                    .mt(px(SPACE_SM))
                                    .child(inline_feedback_banner(false, msg, tokens)),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .bg(ThemeTokens::color(tokens.surface))
                                .overflow_hidden()
                                .child(
                                    Editor::new(&editor)
                                        .h_full()
                                        .appearance(false)
                                        .bordered(false)
                                        .readonly(true),
                                ),
                        )
                        .child(
                            action_bar(tokens)
                                .child(div())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Button::new("commit-cancel-btn")
                                                .ghost()
                                                .label(CommonMsg::Cancel.get(locale))
                                                .disabled(committing)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.commit_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("commit-exec-btn")
                                                .primary()
                                                .icon(IconName::Check)
                                                .label(
                                                    TableWorkspaceMsg::BtnConfirmCommit.get(locale),
                                                )
                                                .loading(committing)
                                                .disabled(committing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.execute_commit(window, cx);
                                                })),
                                        ),
                                ),
                        ),
            ));
        Some(window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop))
    }

    fn render_export_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.export_modal.as_ref()?;
        let format = modal.format;
        let format_label = ALL_EXPORT_FORMATS
            .iter()
            .find(|(f, _)| *f == format)
            .map(|(_, lbl)| *lbl)
            .unwrap_or("CSV (.csv)");
        let entity = cx.entity().clone();
        let entity_bom = cx.entity().clone();
        let csv_bom = modal.csv_bom;
        let bom_on_label = TableWorkspaceMsg::ExportBomOn.get(locale);
        let bom_off_label = TableWorkspaceMsg::ExportBomOff.get(locale);
        let bom_label = if csv_bom { bom_on_label } else { bom_off_label };
        let exporting = modal.exporting;
        let status_msg = modal.status_message.clone();
        let err = modal.error.clone();
        let max_rows_inp = modal.max_rows_input.clone();

        let backdrop = div()
            .id("table-export-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.export_modal.as_ref().is_some_and(|m| !m.exporting) {
                    this.export_modal = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && this.export_modal.as_ref().is_some_and(|m| !m.exporting)
                {
                    cx.stop_propagation();
                    this.export_modal = None;
                    cx.notify();
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.export_modal.as_ref().is_some_and(|m| !m.exporting) {
                    this.export_modal = None;
                    cx.notify();
                }
            }))
            .child(animate_modal_card(
                "table-export-anim",
                div()
                    .id("table-export-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                        .child(modal_header(
                            IconName::Download,
                            format_export_modal_title(&self.table_name, locale),
                            Button::new("export-close")
                                .ghost()
                                .small()
                                .icon(ComponentIconName::Close)
                                .disabled(exporting)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.export_modal = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                            tokens,
                        ))
                        .child(
                            div()
                                .p(px(SPACE_XL))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_LG))
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            TableWorkspaceMsg::ExportLabelFormat.get(locale),
                                            Button::new("exp-format-select")
                                                .outline()
                                                .w_full()
                                                .label(format_label)
                                                .dropdown_caret(true)
                                                .disabled(exporting)
                                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                                    menu = menu.min_w(px(220.0));
                                                    for &(fmt, lbl) in ALL_EXPORT_FORMATS {
                                                        let e = entity.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new(lbl)
                                                                .checked(format == fmt)
                                                                .on_click(move |_, _, cx| {
                                                                    e.update(cx, |this, cx| {
                                                                        this.set_export_format(
                                                                            fmt, cx,
                                                                        );
                                                                    });
                                                                }),
                                                        );
                                                    }
                                                    menu
                                                })
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .child(labeled_field(
                                            TableWorkspaceMsg::ExportLabelMaxRows.get(locale),
                                            Input::new(&max_rows_inp).into_any_element(),
                                            None,
                                            tokens,
                                        )),
                                )
                                .when(format == ExportFormat::Csv, |d| {
                                    d.child(labeled_field(
                                        TableWorkspaceMsg::ExportLabelEncoding.get(locale),
                                        Button::new("exp-csv-bom-select")
                                            .outline()
                                            .w_full()
                                            .label(bom_label)
                                            .dropdown_caret(true)
                                            .disabled(exporting)
                                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                                let e_on = entity_bom.clone();
                                                let e_off = entity_bom.clone();
                                                menu.min_w(px(260.0))
                                                    .item(
                                                        PopupMenuItem::new(bom_on_label)
                                                            .checked(csv_bom)
                                                            .on_click(move |_, _, cx| {
                                                                e_on.update(cx, |this, cx| {
                                                                    if let Some(ref mut m) =
                                                                        this.export_modal
                                                                    {
                                                                        m.csv_bom = true;
                                                                        cx.notify();
                                                                    }
                                                                });
                                                            }),
                                                    )
                                                    .item(
                                                        PopupMenuItem::new(bom_off_label)
                                                            .checked(!csv_bom)
                                                            .on_click(move |_, _, cx| {
                                                                e_off.update(cx, |this, cx| {
                                                                    if let Some(ref mut m) =
                                                                        this.export_modal
                                                                    {
                                                                        m.csv_bom = false;
                                                                        cx.notify();
                                                                    }
                                                                });
                                                            }),
                                                    )
                                            })
                                            .into_any_element(),
                                        None,
                                        tokens,
                                    ))
                                })
                                .when_some(status_msg, |d, msg| {
                                    d.child(inline_feedback_banner(true, msg, tokens))
                                })
                                .when_some(err, |d, msg| {
                                    d.child(inline_feedback_banner(false, msg, tokens))
                                }),
                        )
                        .child(
                            action_bar(tokens)
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(TableWorkspaceMsg::ExportFooterHint.get(locale)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Button::new("exp-cancel")
                                                .ghost()
                                                .label(CommonMsg::Cancel.get(locale))
                                                .disabled(exporting)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.export_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("exp-go")
                                                .primary()
                                                .icon(IconName::Download)
                                                .label(
                                                    TableWorkspaceMsg::BtnChoosePathAndExport
                                                        .get(locale),
                                                )
                                                .loading(exporting)
                                                .disabled(exporting)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.run_export(window, cx);
                                                })),
                                        ),
                                ),
                        ),
            ));
        Some(window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop))
    }

    fn render_import_modal(
        &self,
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.import_modal.as_ref()?;
        let format = modal.format;
        let conflict = modal.conflict_mode;
        let stage_small = modal.stage_small_locally;
        let importing = modal.importing;
        let file_inp = modal.file_path_input.clone();
        let text_ed = modal.inline_text_editor.clone();
        let previews = modal.preview_statements.clone();
        let status_msg = modal.status_message.clone();
        let err = modal.error.clone();

        let format_seg = segmented_trough(tokens).children(
            [
                (ImportFormat::Csv, "CSV"),
                (ImportFormat::Xlsx, "Excel"),
                (ImportFormat::Json, "JSON"),
                (ImportFormat::Sql, "SQL"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (fmt, lbl))| {
                let active = format == fmt;
                segmented_text_item(("imp-fmt", i), lbl, active, false, tokens)
                    .flex_1()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(ref mut m) = this.import_modal {
                                m.format = fmt;
                                cx.notify();
                            }
                        }),
                    )
            }),
        );

        let conflict_seg = segmented_trough(tokens).children(
            [
                (ImportConflictMode::Insert, "INSERT"),
                (ImportConflictMode::Skip, "SKIP"),
                (ImportConflictMode::Upsert, "UPSERT"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (cm, lbl))| {
                let active = conflict == cm;
                segmented_text_item(("imp-cm", i), lbl, active, false, tokens)
                    .flex_1()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(ref mut m) = this.import_modal {
                                m.conflict_mode = cm;
                                cx.notify();
                            }
                        }),
                    )
            }),
        );

        let file_picker_row = div()
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(div().flex_1().min_w_0().child(Input::new(&file_inp)))
            .child(
                Button::new("imp-browse-file")
                    .outline()
                    .icon(IconName::FolderOpen)
                    .label(TableWorkspaceMsg::BtnBrowseFile.get(locale))
                    .disabled(importing)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let loc = this.app_state.read(cx).locale();
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: false,
                            multiple: false,
                            prompt: Some(
                                TableWorkspaceMsg::PromptChooseImportFile.get(loc).into(),
                            ),
                        });
                        let weak = cx.entity().downgrade();
                        cx.spawn_in(window, async move |_, cx| {
                            if let Ok(Ok(Some(paths))) = rx.await
                                && let Some(first) = paths.into_iter().next()
                            {
                                let p = first.to_string_lossy().to_string();
                                let ext = first
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .map(|e| e.to_ascii_lowercase());
                                update_weak(&weak, cx, |this, window, cx| {
                                    if let Some(ref mut m) = this.import_modal {
                                        m.file_path_input.update(cx, |i, cx| {
                                            i.set_value(p, window, cx);
                                        });
                                        match ext.as_deref() {
                                            Some("csv") => m.format = ImportFormat::Csv,
                                            Some("xlsx") | Some("xls") => {
                                                m.format = ImportFormat::Xlsx
                                            }
                                            Some("json") => m.format = ImportFormat::Json,
                                            Some("sql") => m.format = ImportFormat::Sql,
                                            _ => {}
                                        }
                                        cx.notify();
                                    }
                                });
                            }
                        })
                        .detach();
                    })),
            );

        let backdrop = div()
            .id("table-import-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.import_modal.as_ref().is_some_and(|m| !m.importing) {
                    this.import_modal = None;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape"
                    && this.import_modal.as_ref().is_some_and(|m| !m.importing)
                {
                    cx.stop_propagation();
                    this.import_modal = None;
                    cx.notify();
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.import_modal.as_ref().is_some_and(|m| !m.importing) {
                    this.import_modal = None;
                    cx.notify();
                }
            }))
            .child(animate_modal_card(
                "table-import-anim",
                div()
                    .id("table-import-card")
                    .w(px(MODAL_WIDE_WIDTH))
                    .max_h(px(640.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                        .child(modal_header(
                            IconName::Upload,
                            format_import_modal_title(&self.table_name, locale),
                            Button::new("imp-close")
                                .ghost()
                                .small()
                                .icon(ComponentIconName::Close)
                                .disabled(importing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.import_modal = None;
                                    cx.notify();
                                }))
                                .into_any_element(),
                            tokens,
                        ))
                        .child(
                            div()
                                .id("imp-body-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scrollbar()
                                .p(px(SPACE_XL))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_LG))
                                        .child(
                                            form_row()
                                                .child(labeled_field(
                                                    TableWorkspaceMsg::ImportLabelFormat
                                                        .get(locale),
                                                    format_seg.into_any_element(),
                                                    None,
                                                    tokens,
                                                ))
                                                .child(labeled_field(
                                                    TableWorkspaceMsg::ImportLabelConflict
                                                        .get(locale),
                                                    conflict_seg.into_any_element(),
                                                    None,
                                                    tokens,
                                                )),
                                        )
                                        .child(labeled_field(
                                            TableWorkspaceMsg::ImportLabelLocalFile.get(locale),
                                            file_picker_row.into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .when(conflict != ImportConflictMode::Insert, |d| {
                                            d.child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.warning))
                                                    .child(
                                                        TableWorkspaceMsg::ImportDirectNotice
                                                            .get(locale),
                                                    ),
                                            )
                                        })
                                        .when(can_stage_import(format, conflict), |d| {
                                            d.child(
                                                Switch::new("imp-stage-toggle")
                                                    .checked(stage_small)
                                                    .label(
                                                        TableWorkspaceMsg::ImportStageSwitchLabel
                                                            .get(locale),
                                                    )
                                                    .on_change(cx.listener(
                                                        |this, checked: &bool, _, cx| {
                                                            if let Some(ref mut m) =
                                                                this.import_modal
                                                            {
                                                                m.stage_small_locally = *checked;
                                                                cx.notify();
                                                            }
                                                        },
                                                    )),
                                            )
                                        })
                                        .child(labeled_field(
                                            TableWorkspaceMsg::ImportLabelInlinePaste.get(locale),
                                            div()
                                                .h(px(136.0))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(ThemeTokens::color(tokens.surface))
                                                .border_1()
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
                                                .overflow_hidden()
                                                .child(
                                                    Editor::new(&text_ed)
                                                        .h_full()
                                                        .appearance(false)
                                                        .bordered(false),
                                                )
                                                .into_any_element(),
                                            None,
                                            tokens,
                                        ))
                                        .when(!previews.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .id("imp-sql-preview")
                                                    .min_h_0()
                                                    .max_h(px(110.0))
                                                    .p(px(SPACE_MD))
                                                    .rounded(ThemeTokens::radius_md())
                                                    .bg(ThemeTokens::color(tokens.surface_inset))
                                                    .border_1()
                                                    .border_color(ThemeTokens::color(
                                                        tokens.border_subtle,
                                                    ))
                                                    .overflow_y_scrollbar()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(SPACE_XS))
                                                            .children(previews.into_iter().map(
                                                                |s| {
                                                                    div()
                                                                        .text_size(px(FONT_SM))
                                                                        .text_color(
                                                                            ThemeTokens::color(
                                                                                tokens
                                                                                    .text_secondary,
                                                                            ),
                                                                        )
                                                                        .child(s)
                                                                },
                                                            )),
                                                    ),
                                            )
                                        })
                                        .when_some(status_msg, |d, msg| {
                                            d.child(inline_feedback_banner(true, msg, tokens))
                                        })
                                        .when_some(err, |d, msg| {
                                            d.child(inline_feedback_banner(false, msg, tokens))
                                        }),
                                ),
                        )
                        .child(
                            action_bar(tokens)
                                .child(
                                    Button::new("imp-preview-btn")
                                        .outline()
                                        .icon(IconName::Eye)
                                        .label(TableWorkspaceMsg::BtnPreviewImportSql.get(locale))
                                        .disabled(importing)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.preview_import(window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Button::new("imp-cancel")
                                                .ghost()
                                                .label(CommonMsg::Cancel.get(locale))
                                                .disabled(importing)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.import_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("imp-go")
                                                .primary()
                                                .icon(IconName::Upload)
                                                .label(TableWorkspaceMsg::BtnRunImport.get(locale))
                                                .loading(importing)
                                                .disabled(importing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.run_import(window, cx);
                                                })),
                                        ),
                                ),
                        ),
            ));
        Some(window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop))
    }
}

impl Render for TableWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let (
            editable,
            edit_disabled_reason,
            (ins_cnt, upd_cnt, del_cnt),
            can_undo,
            can_redo,
            row_count_loaded,
        ) = self.editable_table.read(cx).with_store(cx, |s| {
            (
                s.editable,
                s.edit_disabled_reason.clone(),
                s.pending_counts(),
                s.can_undo(),
                s.can_redo(),
                s.rows.len(),
            )
        });
        let has_changes = ins_cnt + upd_cnt + del_cnt > 0;
        let query_rules = self.query.rule_count();
        let entity = cx.entity().clone();
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let total_changes = ins_cnt + upd_cnt + del_cnt;

        // Top toolbar (hidden on wide screens >= 1200px because actions dock into HeaderDock).
        // On narrow screens (< 1200px), secondary actions collapse to icon + tooltip and primary
        // labels stay ultra-compact so `overflow_hidden` never clips English or CJK controls.
        let toolbar = (!is_docked).then(|| {
            let ro_tooltip = edit_disabled_reason.clone().unwrap_or_else(|| {
                TableWorkspaceMsg::FallbackNotEditableReason
                    .get(locale)
                    .into()
            });
            workspace_toolbar(&tokens)
                // Left: compact browse/edit actions
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Button::new("tw-query-builder")
                                .ghost()
                                .small()
                                .icon(IconName::ListFilter)
                                .label(if query_rules > 0 {
                                    format_short_filter_count(query_rules, locale)
                                } else {
                                    TableWorkspaceMsg::ShortFilter.get(locale).to_string()
                                })
                                .tooltip(TableWorkspaceMsg::TooltipFilterSort.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_query_builder(window, cx);
                                })),
                        )
                        .child(
                            Button::new("tw-export")
                                .ghost()
                                .small()
                                .icon(IconName::Download)
                                .tooltip(TableWorkspaceMsg::ActionExport.get(locale))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_export_modal(window, cx);
                                })),
                        )
                        .child(
                            Button::new("tw-refresh")
                                .ghost()
                                .small()
                                .icon(IconName::RefreshCw)
                                .tooltip(TableWorkspaceMsg::DockRefresh.get(locale))
                                .disabled(self.loading)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let cur = this.current_cursor.clone();
                                    let idx = this.page_index;
                                    this.load_page(cur, idx, window, cx);
                                })),
                        )
                        .when(editable, |d| {
                            d.child(hairline_v(14.0, &tokens))
                                .child(
                                    Button::new("tw-add-row")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label(TableWorkspaceMsg::ShortAddRow.get(locale))
                                        .tooltip(TableWorkspaceMsg::ActionAddRow.get(locale))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editable_table
                                                .update(cx, |et, cx| et.insert_blank_row(cx));
                                        })),
                                )
                                .child(
                                    Button::new("tw-import")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Upload)
                                        .tooltip(TableWorkspaceMsg::ActionImport.get(locale))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_import_modal(window, cx);
                                        })),
                                )
                        })
                        .child(hairline_v(14.0, &tokens))
                        .child(
                            Button::new("tw-structure")
                                .ghost()
                                .small()
                                .icon(IconName::Settings)
                                .tooltip(TableWorkspaceMsg::ActionStructure.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_object_detail_tab(cx);
                                })),
                        )
                        .when(!editable && !self.loading, |d| {
                            d.child(
                                div()
                                    .id("tw-ro-badge")
                                    .flex_shrink_0()
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(ro_tooltip.clone()).build(window, cx)
                                    })
                                    .child(tinted_badge(
                                        TableWorkspaceMsg::BadgeNotEditable.get(locale),
                                        tokens.warning,
                                        &tokens,
                                    )),
                            )
                        }),
                )
                // Right: staged edit actions (only visible when undo/redo or pending changes exist)
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(can_undo || can_redo, |d| {
                            d.child(
                                Button::new("tw-undo")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Undo)
                                    .tooltip(TableWorkspaceMsg::ActionUndo.get(locale))
                                    .disabled(!can_undo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table.update(cx, |et, cx| et.undo(cx));
                                    })),
                            )
                            .child(
                                Button::new("tw-redo")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Redo)
                                    .tooltip(TableWorkspaceMsg::ActionRedo.get(locale))
                                    .disabled(!can_redo)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table.update(cx, |et, cx| et.redo(cx));
                                    })),
                            )
                        })
                        .when((can_undo || can_redo) && has_changes, |d| {
                            d.child(hairline_v(14.0, &tokens))
                        })
                        .when(has_changes, |d| {
                            d.child(
                                Button::new("tw-discard")
                                    .ghost()
                                    .small()
                                    .label(TableWorkspaceMsg::ActionDiscardAll.get(locale))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editable_table
                                            .update(cx, |et, cx| et.discard_all(cx));
                                    })),
                            )
                            .child(
                                Button::new("tw-commit")
                                    .primary()
                                    .small()
                                    .icon(IconName::Save)
                                    .label(format_commit_count(total_changes, locale))
                                    .tooltip(TableWorkspaceMsg::TooltipCommitChanges.get(locale))
                                    .disabled(!editable)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_commit_preview(window, cx);
                                    })),
                            )
                        }),
                )
        });

        // Pagination + on-demand COUNT(*) footer bar
        let count_label: SharedString = if self.counting_rows {
            TableWorkspaceMsg::CountingRows.get(locale).into()
        } else if let Some(cnt) = self.exact_row_count {
            format_count_recalc_label(cnt, locale).into()
        } else {
            TableWorkspaceMsg::BtnCountRows.get(locale).into()
        };

        let elapsed_dot_color = if self.elapsed_ms < 100 {
            tokens.success
        } else if self.elapsed_ms < 1000 {
            tokens.warning
        } else {
            tokens.danger
        };

        let footer = workspace_footer_bar(
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .child(
                    Button::new("tw-first-page")
                        .ghost()
                        .small()
                        .label(TableWorkspaceMsg::BtnFirstPage.get(locale))
                        .disabled(self.page_index <= 1 || self.loading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.load_page(None, 1, window, cx);
                        })),
                )
                .child(
                    Button::new("tw-prev-page")
                        .ghost()
                        .small()
                        .icon(IconName::ChevronLeft)
                        .label(TableWorkspaceMsg::BtnPrevPage.get(locale))
                        .disabled(self.prev_cursor.is_none() || self.loading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(prev) = this.prev_cursor.clone() {
                                let idx = this.page_index.saturating_sub(1).max(1);
                                this.load_page(Some(prev), idx, window, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(format_page_summary(
                            self.page_index,
                            row_count_loaded,
                            locale,
                        ))
                        .child(
                            div()
                                .px(px(SPACE_SM))
                                .py(px(1.0))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_XS))
                                .font_family(active_mono_font())
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(status_dot(elapsed_dot_color))
                                .child(format!("{} ms", self.elapsed_ms)),
                        ),
                )
                .child(
                    Button::new("tw-next-page")
                        .ghost()
                        .small()
                        .icon(IconName::ChevronRight)
                        .label(TableWorkspaceMsg::BtnNextPage.get(locale))
                        .disabled(!self.has_more || self.next_cursor.is_none() || self.loading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if let Some(next) = this.next_cursor.clone() {
                                let idx = this.page_index + 1;
                                this.load_page(Some(next), idx, window, cx);
                            }
                        })),
                )
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_MD))
                .when_some(self.row_count_error.clone(), |d, err| {
                    d.child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.warning))
                            .child(err),
                    )
                })
                .child(
                    Button::new("tw-count-rows")
                        .ghost()
                        .small()
                        .icon(IconName::Hash)
                        .label(count_label)
                        .loading(self.counting_rows)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run_on_demand_count(window, cx);
                        })),
                )
                .child(hairline_v(12.0, &tokens))
                .child(
                    Button::new("tw-page-size")
                        .ghost()
                        .small()
                        .label(format_page_size_label(self.page_size, locale))
                        .dropdown_caret(true)
                        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                            for &sz in PAGE_SIZE_OPTIONS {
                                let e = entity.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format_page_size_label(sz, locale))
                                        .on_click(move |_, window, cx| {
                                            e.update(cx, |this, cx| {
                                                this.request_page(
                                                    PageRequest {
                                                        query: this.query.clone(),
                                                        page_size: sz,
                                                        cursor: None,
                                                        page_index: 1,
                                                    },
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .into_any_element(),
            &tokens,
        );

        // 28px status-only Staging Strip (no duplicate primary button — honors wide HeaderDock contract)
        let staging_strip = has_changes.then(|| {
            let rail_accent = if del_cnt > 0 {
                tokens.danger
            } else if upd_cnt > 0 {
                tokens.warning
            } else {
                tokens.success
            };
            div()
                .id("tw-staging-strip")
                .relative()
                .w_full()
                .min_w_0()
                .h(px(28.0))
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(SPACE_LG))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(rail_accent)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .when(ins_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_insert_count(ins_cnt, locale),
                                tokens.success,
                                &tokens,
                            ))
                        })
                        .when(upd_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_modify_count(upd_cnt, locale),
                                tokens.warning,
                                &tokens,
                            ))
                        })
                        .when(del_cnt > 0, |d| {
                            d.child(tinted_badge(
                                format_badge_pending_delete_count(del_cnt, locale),
                                tokens.danger,
                                &tokens,
                            ))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .child(TableWorkspaceMsg::StagingStripHint.get(locale)),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Button::new("tw-staging-preview-link")
                                .ghost()
                                .small()
                                .icon(IconName::Eye)
                                .label(TableWorkspaceMsg::BtnSqlChangePreview.get(locale))
                                .disabled(!editable)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_commit_preview(window, cx);
                                })),
                        )
                        .child(kbd_chip("⌘S", &tokens)),
                )
        });

        // Syntax-highlighted active WHERE / ORDER BY pill strip (`CONTROL_SM = 24px` equal-height chips)
        let active_query_strip = (!self.query.filters.is_empty() || !self.query.sorts.is_empty())
            .then(|| {
                let hover_bg = ThemeTokens::color(tokens.surface_hover);
                let is_or = self.query.filter_logic == zql_core::FilterLogic::Or;
                let logic_label = if is_or { "OR" } else { "AND" };
                let logic_color = if is_or {
                    tokens.warning
                } else {
                    tokens.code_keyword
                };

                let mut pills = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_1()
                    .min_w_0();

                if !self.query.filters.is_empty() {
                    pills = pills.child(tinted_badge("WHERE", tokens.object_trigger, &tokens));
                }
                for (ix, rule) in self.query.filters.iter().enumerate() {
                    if ix > 0 {
                        pills = pills.child(tinted_badge(logic_label, logic_color, &tokens));
                    }
                    let (op_str, lit_opt) = filter_rule_syntax_parts(rule);
                    let is_null_op = matches!(
                        rule.operator,
                        FilterOperator::IsNull | FilterOperator::IsNotNull
                    );

                    let mut chip_content = div()
                        .max_w(px(280.0))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(rule.column.clone()),
                        )
                        .child({
                            let mut op_el = div()
                                .flex_shrink_0()
                                .font_family(active_mono_font())
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(if is_null_op {
                                    tokens.warning
                                } else {
                                    tokens.code_keyword
                                }))
                                .child(op_str);
                            if is_null_op {
                                op_el = op_el.italic();
                            }
                            op_el
                        });

                    if let Some((lit, is_num)) = lit_opt {
                        chip_content = chip_content.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(active_mono_font())
                                .text_color(ThemeTokens::color(if is_num {
                                    tokens.code_number
                                } else {
                                    tokens.code_string
                                }))
                                .child(lit),
                        );
                    }

                    pills = pills.child(
                        div()
                            .h(px(CONTROL_SM))
                            .pl(px(SPACE_MD))
                            .pr(px(SPACE_2XS))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_inset))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(chip_content)
                            .child(
                                div()
                                    .id(("tw-rm-filter", ix))
                                    .size(px(18.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .hover(move |s| {
                                        s.bg(hover_bg)
                                            .text_color(ThemeTokens::color(tokens.text))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            if ix < this.query.filters.len() {
                                                let mut query = this.query.clone();
                                                query.filters.remove(ix);
                                                this.apply_query(query, window, cx);
                                            }
                                        }),
                                    )
                                    .child(
                                        Icon::new(ComponentIconName::Close).size(px(ICON_XS)),
                                    ),
                            ),
                    );
                }

                if !self.query.sorts.is_empty() {
                    if !self.query.filters.is_empty() {
                        pills = pills.child(hairline_v(14.0, &tokens));
                    }
                    pills =
                        pills.child(tinted_badge("ORDER BY", tokens.object_sequence, &tokens));
                }
                for (ix, sort) in self.query.sorts.iter().enumerate() {
                    let (dir_str, dir_accent) = match sort.direction {
                        zql_core::SortDirection::Asc => ("↑ ASC", tokens.primary),
                        zql_core::SortDirection::Desc => ("↓ DESC", tokens.object_routine),
                    };
                    let (dfg, dbg, dborder) = tokens.badge_tint(dir_accent);
                    pills = pills.child(
                        div()
                            .h(px(CONTROL_SM))
                            .pl(px(SPACE_MD))
                            .pr(px(SPACE_2XS))
                            .rounded(ThemeTokens::radius_md())
                            .bg(dbg)
                            .border_1()
                            .border_color(dborder)
                            .flex()
                            .items_center()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .max_w(px(220.0))
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .text_size(px(FONT_SM))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(sort.column.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(active_mono_font())
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(dfg)
                                            .child(dir_str),
                                    ),
                            )
                            .child(
                                div()
                                    .id(("tw-rm-sort", ix))
                                    .size(px(18.0))
                                    .rounded(ThemeTokens::radius_sm())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(dfg)
                                    .hover(move |s| {
                                        s.bg(hover_bg)
                                            .text_color(ThemeTokens::color(tokens.text))
                                    })
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            if ix < this.query.sorts.len() {
                                                let mut query = this.query.clone();
                                                query.sorts.remove(ix);
                                                this.apply_query(query, window, cx);
                                            }
                                        }),
                                    )
                                    .child(
                                        Icon::new(ComponentIconName::Close).size(px(ICON_XS)),
                                    ),
                            ),
                    );
                }
                div()
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px(px(SPACE_LG))
                    .py(px(SPACE_SM))
                    .bg(ThemeTokens::color(tokens.surface))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(pills)
                    .child(
                        Button::new("tw-clear-all-query")
                            .ghost()
                            .small()
                            .label(TableWorkspaceMsg::BtnClearAllQuery.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let mut query = this.query.clone();
                                query.filters.clear();
                                query.sorts.clear();
                                this.apply_query(query, window, cx);
                            })),
                    )
            });

        let body = if self.loading {
            PanelLoading::render(TableWorkspaceMsg::LoadingTableData.get(locale), &tokens)
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .when_some(self.load_error.clone(), |d, err| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .p(px(SPACE_MD))
                            .child(ErrorBanner::render_for(
                                "tw-retry-load",
                                err,
                                Some(cx.listener(|this, _, window, cx| {
                                    let cur = this.current_cursor.clone();
                                    let idx = this.page_index;
                                    this.load_page(cur, idx, window, cx);
                                })),
                                locale,
                                &tokens,
                            )),
                    )
                })
                .child(div().flex_1().min_w_0().min_h_0().overflow_hidden().child(self.editable_table.clone()))
                .into_any_element()
        };

        let commit_modal = self.render_commit_modal(window, &tokens, locale, cx);
        let export_modal = self.render_export_modal(window, &tokens, locale, cx);
        let import_modal = self.render_import_modal(window, &tokens, locale, cx);
        let conflict_modal = self.conflict_modal.as_ref().map(|c| {
            let weak_cancel = cx.weak_entity();
            window_overlay(
                window,
                OVERLAY_WORKSPACE_PRIORITY,
                render_conflict_resolution_modal_for(
                    c,
                    &self.focus_handle,
                    &tokens,
                    locale,
                    cx.listener(|this, _, window, cx| this.resolve_conflict(true, window, cx)),
                    cx.listener(|this, _, window, cx| this.resolve_conflict(false, window, cx)),
                    Rc::new(move |_, cx| {
                        let _ = weak_cancel.update(cx, |this, cx| {
                            this.conflict_modal = None;
                            cx.notify();
                        });
                    }),
                ),
            )
        });

        div()
            .id("table-workspace-root")
            .key_context("EditableTable")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SaveActiveTab, window, cx| {
                this.open_commit_preview(window, cx);
            }))
            .on_action(cx.listener(|this, _: &TableUndo, _, cx| {
                if this.commit_modal.is_none() && this.conflict_modal.is_none() {
                    this.editable_table.update(cx, |et, cx| et.undo(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &TableRedo, _, cx| {
                if this.commit_modal.is_none() && this.conflict_modal.is_none() {
                    this.editable_table.update(cx, |et, cx| et.redo(cx));
                }
            }))
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                if this.import_modal.as_ref().is_some_and(|m| !m.importing) {
                    this.import_modal = None;
                    cx.notify();
                } else if this.export_modal.as_ref().is_some_and(|m| !m.exporting) {
                    this.export_modal = None;
                    cx.notify();
                } else if this.conflict_modal.is_some() {
                    this.conflict_modal = None;
                    cx.notify();
                } else if this.commit_modal.as_ref().is_some_and(|m| !m.committing) {
                    this.commit_modal = None;
                    cx.notify();
                } else {
                    cx.propagate();
                }
            }))
            .flex()
            .flex_col()
            .bg(ThemeTokens::color(tokens.surface))
            .when_some(toolbar, |d, tb| d.child(tb))
            .when_some(staging_strip, |d, strip| d.child(strip))
            .when_some(active_query_strip, |d, strip| d.child(strip))
            .child(body)
            .child(footer)
            .child(self.query_builder.clone())
            .when_some(commit_modal, |d, m| d.child(m))
            .when_some(conflict_modal, |d, m| d.child(m))
            .when_some(export_modal, |d, m| d.child(m))
            .when_some(import_modal, |d, m| d.child(m))
    }
}

trait UiWhenExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
}

impl UiWhenExt for gpui_kit::Div {}
impl UiWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}
impl UiWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_pending_query_stash_and_take_roundtrip() {
        let q = TableQuery {
            filters: vec![TableFilterRule {
                column: "id".into(),
                operator: FilterOperator::Eq,
                value: Some("7".into()),
                second_value: None,
                values: vec![],
            }],
            sorts: vec![],
            filter_logic: zql_core::FilterLogic::And,
        };
        stash_pending_table_query(5, Some("public"), "Users", q.clone());
        let taken = take_pending_table_query(5, Some("PUBLIC"), "users").unwrap();
        assert_eq!(taken, q);
        assert!(take_pending_table_query(5, Some("public"), "users").is_none());
    }

    #[test]
    fn staging_does_not_replace_skip_or_upsert_with_inserts() {
        for format in [ImportFormat::Csv, ImportFormat::Json] {
            assert!(can_stage_import(format, ImportConflictMode::Insert));
            assert!(!can_stage_import(format, ImportConflictMode::Skip));
            assert!(!can_stage_import(format, ImportConflictMode::Upsert));
        }
        assert!(!can_stage_import(ImportFormat::Sql, ImportConflictMode::Insert));
    }

    #[test]
    fn page_sizes_and_export_formats_match_spec() {
        assert_eq!(PAGE_SIZE_OPTIONS, &[50, 100, 200, 500]);
        assert_eq!(ALL_EXPORT_FORMATS.len(), 6);
        assert_eq!(ALL_IMPORT_FORMATS.len(), 4);
    }

    #[test]
    fn multi_row_conflict_detector_identifies_changed_or_deleted_row() {
        let mut orig = HashMap::new();
        orig.insert("id".into(), CellValue::Int(1));
        orig.insert("name".into(), CellValue::String("Alice".into()));

        assert!(!is_row_conflicting(&orig, Some(&orig)));
        assert!(is_row_conflicting(&orig, None));

        let mut modified = orig.clone();
        modified.insert("name".into(), CellValue::String("Bob".into()));
        assert!(is_row_conflicting(&orig, Some(&modified)));
    }

    #[test]
    fn resolves_conflict_locator_from_key_token_and_change_index() {
        let updates = vec!["loc_u0".to_string(), "loc_u1".to_string()];
        let deletes = vec!["loc_d0".to_string()];

        // key_token takes direct precedence
        let by_token = DataEditConflictDetail {
            change_index: Some(0),
            key_token: Some("loc_u1".into()),
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_token)).as_deref(),
            Some("loc_u1")
        );

        // change_index maps across inserts -> updates -> deletes
        let by_upd_idx = DataEditConflictDetail {
            change_index: Some(2),
            key_token: None,
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_upd_idx)).as_deref(),
            Some("loc_u1")
        );

        let by_del_idx = DataEditConflictDetail {
            change_index: Some(3),
            key_token: None,
            ..Default::default()
        };
        assert_eq!(
            resolve_conflict_locator(1, &updates, &deletes, Some(&by_del_idx)).as_deref(),
            Some("loc_d0")
        );

        assert_eq!(resolve_conflict_locator(1, &updates, &deletes, None), None);
    }
}
