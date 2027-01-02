use crate::i18n::{ExportMsg, modals as i18n_export};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div, px,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zql_client::{ExportOutcome, ExportTarget, SaveOutcome, WorkbenchClient};
use zql_core::i18n::Locale;
use zql_core::{
    CellValue, ErrorCode, ExportFormat, QueryExportRequest, SqlResult, StatusKind, WorkspaceStatus,
    sql_export::{ExportOptions, export_result_with_dialect},
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ExportBoolToggleCallback, ExportConfirmCallback, ExportModalSpec,
    FONT_MD, FONT_SM, NotificationKind, OverlayCloseCallback, SPACE_LG, SPACE_SM, ThemeTokens,
    WorkbenchEvent, labeled_field, render_export_modal_for, status_beacon,
};

const FULL_EXPORT_LIMIT: usize = 100_000;
const EXPORT_SELECT_MENU_WIDTH: f32 = 278.0;

const SQL_EXPORT_FORMATS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV (.csv)"),
    (ExportFormat::Json, "JSON (.json)"),
    (ExportFormat::Sql, "SQL INSERT (.sql)"),
    (ExportFormat::Xml, "XML (.xml)"),
    (ExportFormat::Markdown, "Markdown (.md)"),
    (ExportFormat::Xlsx, "Excel (.xlsx)"),
];

#[derive(Clone, Debug)]
struct FormatSelectItem {
    format: ExportFormat,
    label: &'static str,
}

impl FormatSelectItem {
    fn all() -> Vec<Self> {
        SQL_EXPORT_FORMATS
            .iter()
            .map(|&(format, label)| Self { format, label })
            .collect()
    }

    fn index_of(format: ExportFormat) -> usize {
        SQL_EXPORT_FORMATS
            .iter()
            .position(|(fmt, _)| *fmt == format)
            .unwrap_or(0)
    }
}

impl SearchableListItem for FormatSelectItem {
    type Value = ExportFormat;

    fn title(&self) -> SharedString {
        self.label.into()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_MD))
            .text_color(cx.theme().foreground)
            .child(self.label)
    }

    fn value(&self) -> &Self::Value {
        &self.format
    }
}

#[derive(Clone, Debug)]
struct ScopeSelectItem {
    scope: SqlExportScope,
    label: SharedString,
}

impl ScopeSelectItem {
    fn for_selected_count(selected_count: usize, locale: Locale) -> Vec<Self> {
        let mut items = Vec::with_capacity(3);
        if selected_count > 0 {
            items.push(Self {
                scope: SqlExportScope::SelectedRows,
                label: i18n_export::format_scope_selected_rows(selected_count, locale).into(),
            });
        }
        items.push(Self {
            scope: SqlExportScope::LoadedBatch,
            label: ExportMsg::ScopeLoadedBatch.get(locale).into(),
        });
        items.push(Self {
            scope: SqlExportScope::FullQuery,
            label: ExportMsg::ScopeFullQuery.get(locale).into(),
        });
        items
    }

    fn index_of(items: &[Self], scope: SqlExportScope) -> usize {
        items
            .iter()
            .position(|item| item.scope == scope)
            .unwrap_or(0)
    }
}

impl SearchableListItem for ScopeSelectItem {
    type Value = SqlExportScope;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_size(px(FONT_MD))
            .text_color(cx.theme().foreground)
            .child(self.label.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.scope
    }
}

fn format_mime(fmt: ExportFormat) -> &'static str {
    match fmt {
        ExportFormat::Csv => "text/csv;charset=utf-8",
        ExportFormat::Json => "application/json;charset=utf-8",
        ExportFormat::Sql => "application/sql;charset=utf-8",
        ExportFormat::Xml => "application/xml;charset=utf-8",
        ExportFormat::Markdown => "text/markdown;charset=utf-8",
        ExportFormat::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    }
}

fn validate_complete_export_for(
    truncated: bool,
    row_limit: Option<usize>,
    locale: Locale,
) -> Result<(), String> {
    if truncated {
        return Err(i18n_export::format_full_export_limit_exceeded(
            row_limit.unwrap_or(FULL_EXPORT_LIMIT),
            locale,
        ));
    }
    Ok(())
}

/// Detect driver/agent cell truncation markers (e.g. `... (123456 bytes)`, `... (65536 chars)`,
/// `...[truncated]`, `[truncated]`, `... (truncated)`) so SQL `INSERT` exports never write
/// silently truncated payloads back into a database.
pub fn cell_value_looks_truncated(val: &CellValue) -> bool {
    let CellValue::String(raw) = val else {
        return false;
    };
    let s = raw.trim_end();
    if s.is_empty() {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.ends_with("[truncated]")
        || lower.ends_with("...(truncated)")
        || lower.ends_with("... (truncated)")
    {
        return true;
    }
    if let Some(pos) = lower.rfind("... (")
        && let Some(tail) = lower.get(pos + 5..)
        && let Some(inner) = tail.strip_suffix(')')
    {
        let mut parts = inner.split_whitespace();
        if let (Some(num), Some(unit), None) = (parts.next(), parts.next(), parts.next())
            && !num.is_empty()
            && num.bytes().all(|b| b.is_ascii_digit())
            && matches!(unit, "byte" | "bytes" | "char" | "chars" | "truncated")
        {
            return true;
        }
    }
    false
}

/// Returns `true` when any exported cell or result warning indicates cell-level truncation.
pub fn result_has_truncated_cells<R: zql_core::CellRowSource + ?Sized>(
    rows: &R,
    warnings: &[String],
) -> bool {
    if warnings
        .iter()
        .any(|w| crate::i18n::modals::warning_mentions_cell_truncation(w))
    {
        return true;
    }
    (0..rows.row_len()).any(|i| {
        rows.row_at(i)
            .is_some_and(|row| row.iter().any(cell_value_looks_truncated))
    })
}

/// Structured lifecycle phase for [`SqlExportModal`] status banners (eliminating localized
/// substring inspection on message strings).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
enum ExportPhase {
    #[default]
    Idle,
    Running(String),
    AwaitingConfirm(String),
    Success(String),
    Error(String),
}

impl ExportPhase {
    fn is_running(&self) -> bool {
        matches!(self, Self::Running(_))
    }

    fn is_busy(&self) -> bool {
        matches!(self, Self::Running(_) | Self::AwaitingConfirm(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlExportScope {
    SelectedRows,
    LoadedBatch,
    FullQuery,
}

/// Payload passed when opening [`SqlExportModal`] from the SQL workbench.
pub struct SqlExportContext {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub sql: String,
    pub params: HashMap<String, CellValue>,
    pub result: Arc<SqlResult>,
    pub selected_rows: Vec<Vec<CellValue>>,
}

/// 6-format SQL Result Export modal (CSV + BOM, JSON, SQL INSERT, XML, Markdown, XLSX)
/// supporting selected rows, current loaded batch, and full re-query export.
pub struct SqlExportModal {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    overlay_key: String,
    focus_handle: FocusHandle,
    open: bool,
    format: ExportFormat,
    format_select: Entity<SelectState<SearchableVec<FormatSelectItem>>>,
    scope: SqlExportScope,
    scope_select: Entity<SelectState<SearchableVec<ScopeSelectItem>>>,
    csv_bom: bool,
    table_input: Entity<InputState>,
    connection_id: i64,
    schema_name: Option<String>,
    sql: String,
    params: HashMap<String, CellValue>,
    loaded_result: Option<Arc<SqlResult>>,
    selected_rows: Vec<Vec<CellValue>>,
    phase: ExportPhase,
    prompting_path: bool,
    cancelling: bool,
    export_generation: u64,
    active_cancel_id: Option<String>,
    active_batch_cancel: Option<Arc<AtomicBool>>,
    _subscriptions: Vec<Subscription>,
}

impl SqlExportModal {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let overlay_key = format!("sql-export:{:?}", cx.entity_id());
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(FormatSelectItem::all()),
                Some(IndexPath::new(FormatSelectItem::index_of(
                    ExportFormat::Csv,
                ))),
                window,
                cx,
            )
        });
        let scope_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(ScopeSelectItem::for_selected_count(0, initial_locale)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(ExportMsg::TargetTablePlaceholder.get(initial_locale))
        });
        let sub_format = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<FormatSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.format = *fmt;
                    if matches!(this.phase, ExportPhase::Error(_)) {
                        this.phase = ExportPhase::Idle;
                    }
                    cx.notify();
                }
            },
        );
        let sub_scope = cx.subscribe_in(
            &scope_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<ScopeSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(scope)) = ev {
                    this.scope = *scope;
                    if matches!(this.phase, ExportPhase::Error(_)) {
                        this.phase = ExportPhase::Idle;
                    }
                    cx.notify();
                }
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.table_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            ExportMsg::TargetTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    let items = ScopeSelectItem::for_selected_count(this.selected_rows.len(), loc);
                    let sel_ix = ScopeSelectItem::index_of(&items, this.scope);
                    this.scope_select.update(cx, |s, cx| {
                        s.set_items(SearchableVec::new(items), window, cx);
                        s.set_selected_index(Some(IndexPath::new(sel_ix)), window, cx);
                    });
                    cx.notify();
                }
            },
        );
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            client,
            app_state,
            overlay_key,
            focus_handle: cx.focus_handle(),
            open: false,
            format: ExportFormat::Csv,
            format_select,
            scope: SqlExportScope::LoadedBatch,
            scope_select,
            csv_bom: true,
            table_input,
            connection_id: 0,
            schema_name: None,
            sql: String::new(),
            params: HashMap::new(),
            loaded_result: None,
            selected_rows: Vec::new(),
            phase: ExportPhase::Idle,
            prompting_path: false,
            cancelling: false,
            export_generation: 0,
            active_cancel_id: None,
            active_batch_cancel: None,
            _subscriptions: vec![sub_format, sub_scope, lang_sub, obs],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn current_target_rows_truncated(&self) -> bool {
        if self.format != ExportFormat::Sql || self.scope == SqlExportScope::FullQuery {
            return false;
        }
        let Some(ref res) = self.loaded_result else {
            return false;
        };
        if self.scope == SqlExportScope::SelectedRows && !self.selected_rows.is_empty() {
            result_has_truncated_cells(self.selected_rows.as_slice(), &res.warnings)
        } else {
            result_has_truncated_cells(&res.rows, &res.warnings)
        }
    }

    pub fn open_for(
        &mut self,
        export_ctx: SqlExportContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.export_generation = self.export_generation.wrapping_add(1);
        self.prompting_path = false;
        self.cancelling = false;
        self.active_cancel_id = None;
        self.active_batch_cancel = None;
        self.connection_id = export_ctx.connection_id;
        self.schema_name = export_ctx.schema_name;
        self.sql = export_ctx.sql;
        self.params = export_ctx.params;
        // Always reset target table input so `edit_table == None` never leaks a stale table name.
        let next_table = export_ctx
            .result
            .edit_table
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        self.table_input
            .update(cx, |i, cx| i.set_value(next_table, window, cx));
        let selected_count = export_ctx.selected_rows.len();
        self.scope = if selected_count > 0 {
            SqlExportScope::SelectedRows
        } else {
            SqlExportScope::LoadedBatch
        };
        let locale = self.app_state.read(cx).locale();
        let scope_items = ScopeSelectItem::for_selected_count(selected_count, locale);
        self.scope_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(scope_items), window, cx);
            s.set_selected_index(Some(IndexPath::new(0)), window, cx);
        });
        let fmt_ix = FormatSelectItem::index_of(self.format);
        self.format_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(fmt_ix)), window, cx);
        });
        self.selected_rows = export_ctx.selected_rows;
        self.loaded_result = Some(export_ctx.result);
        self.phase = ExportPhase::Idle;
        self.open = true;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, true);
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.phase.is_running() {
            self.cancel_export(cx);
        }
        self.export_generation = self.export_generation.wrapping_add(1);
        self.prompting_path = false;
        self.cancelling = false;
        self.active_cancel_id = None;
        self.active_batch_cancel = None;
        self.open = false;
        // 关闭弹窗即释放结果集引用与选中行缓冲，避免历史大结果集长期驻留内存。
        self.loaded_result = None;
        self.selected_rows.clear();
        self.sql.clear();
        if !self.phase.is_running() {
            self.phase = ExportPhase::Idle;
        }
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, false);
        });
        cx.notify();
    }

    pub fn cancel_export(&mut self, cx: &mut Context<Self>) {
        if !self.phase.is_running() || self.cancelling {
            return;
        }
        self.cancelling = true;
        if let Some(ref flag) = self.active_batch_cancel {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(cancel_id) = self.active_cancel_id.clone() {
            let client = self.client.clone();
            cx.spawn(async move |_, _| {
                let _ = client.sql().cancel(cancel_id.clone()).await;
                let _ = client.ops().cancel_operation(cancel_id).await;
            })
            .detach();
        }
        cx.notify();
    }

    fn export_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase.is_busy() || self.prompting_path {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let format = self.format;
        let scope = self.scope;
        let csv_bom = self.csv_bom;
        let raw_table = self.table_input.read(cx).value().trim().to_string();
        if format == ExportFormat::Sql {
            if raw_table.is_empty() {
                self.phase =
                    ExportPhase::Error(ExportMsg::TargetTableRequired.get(locale).to_string());
                cx.notify();
                return;
            }
            if self.current_target_rows_truncated() {
                self.phase =
                    ExportPhase::Error(ExportMsg::SqlTruncatedCellsBlocked.get(locale).to_string());
                cx.notify();
                return;
            }
        }
        let target_table = if format == ExportFormat::Sql {
            Some(raw_table)
        } else {
            (!raw_table.is_empty()).then_some(raw_table)
        };
        let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let ext = format_ext(format);
        let stem = self
            .loaded_result
            .as_ref()
            .and_then(|r| r.edit_table.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("sql_export");
        let suggested = format!("{stem}_{stamp}.{ext}");

        self.export_generation = self.export_generation.wrapping_add(1);
        let generation = self.export_generation;

        match scope {
            SqlExportScope::SelectedRows | SqlExportScope::LoadedBatch => {
                self.export_batch_via_platform(
                    format,
                    scope,
                    csv_bom,
                    target_table,
                    suggested,
                    generation,
                    cx,
                );
            }
            SqlExportScope::FullQuery => {
                self.prompting_path = true;
                cx.notify();
                let platform = self.app_state.read(cx).platform().clone();
                cx.spawn_in(window, async move |this, cx| {
                    let outcome = platform.choose_export_target(&suggested).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.export_generation != generation {
                            return;
                        }
                        this.prompting_path = false;
                        match outcome {
                            Ok(Some(target)) => {
                                if let ExportTarget::LocalFile(ref file_path) = target {
                                    this.app_state
                                        .update(cx, |s, cx| s.remember_export_dir(file_path, cx));
                                }
                                this.export_full_query(
                                    format,
                                    csv_bom,
                                    target_table,
                                    target,
                                    None,
                                    generation,
                                    cx,
                                );
                            }
                            Ok(None) => {
                                cx.notify();
                            }
                            Err(e) => {
                                let cur_locale = this.app_state.read(cx).locale();
                                this.phase = ExportPhase::Error(
                                    i18n_export::format_export_failed(&e.message, cur_locale),
                                );
                                cx.notify();
                            }
                        }
                    });
                })
                .detach();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn export_batch_via_platform(
        &mut self,
        format: ExportFormat,
        scope: SqlExportScope,
        csv_bom: bool,
        target_table: Option<String>,
        suggested_name: String,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(res) = self.loaded_result.clone() else {
            return;
        };
        let locale = self.app_state.read(cx).locale();
        let selected_override =
            if scope == SqlExportScope::SelectedRows && !self.selected_rows.is_empty() {
                Some(self.selected_rows.clone())
            } else {
                None
            };
        let is_truncated = if let Some(ref selected) = selected_override {
            result_has_truncated_cells(selected.as_slice(), &res.warnings)
        } else {
            result_has_truncated_cells(&res.rows, &res.warnings)
        };
        if format == ExportFormat::Sql && is_truncated {
            self.phase =
                ExportPhase::Error(ExportMsg::SqlTruncatedCellsBlocked.get(locale).to_string());
            cx.notify();
            return;
        }
        let db_type = self
            .app_state
            .read(cx)
            .connection_by_id(self.connection_id)
            .map(|c| c.db_type);
        let row_count = selected_override
            .as_ref()
            .map_or(res.rows.len(), Vec::len);
        let opts = ExportOptions {
            target_table,
            csv_bom,
            sheet_name: Some("Results".to_string()),
        };
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.active_batch_cancel = Some(cancel_flag.clone());
        self.active_cancel_id = None;
        self.cancelling = false;
        self.phase = ExportPhase::Running(ExportMsg::RunningBatchExport.get(locale).to_string());
        cx.notify();

        let app_state = self.app_state.clone();
        let platform = app_state.read(cx).platform().clone();
        cx.spawn(async move |this, cx| {
            let flag_bg = cancel_flag.clone();
            let encoded = cx
                .background_executor()
                .spawn(async move {
                    zql_core::i18n::with_locale(locale, || {
                        if flag_bg.load(Ordering::SeqCst) {
                            return Ok(None);
                        }
                        let bytes = if let Some(ref selected) = selected_override {
                            export_result_with_dialect(
                                format,
                                &res.columns,
                                selected.as_slice(),
                                &opts,
                                db_type,
                            )?
                        } else {
                            export_result_with_dialect(
                                format,
                                &res.columns,
                                &res.rows,
                                &opts,
                                db_type,
                            )?
                        };
                        if flag_bg.load(Ordering::SeqCst) {
                            return Ok(None);
                        }
                        Ok::<_, zql_core::ZqlError>(Some(bytes))
                    })
                })
                .await;

            let save_outcome = match encoded {
                Ok(Some(bytes)) => {
                    let byte_len = bytes.len();
                    match platform
                        .save_bytes(&suggested_name, format_mime(format), bytes)
                        .await
                    {
                        Ok(outcome) => Ok(Some((outcome, byte_len))),
                        Err(e) => Err(e),
                    }
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };

            let _ = this.update(cx, |this, cx| {
                if this.export_generation != generation {
                    return;
                }
                this.active_batch_cancel = None;
                this.cancelling = false;
                let cur_locale = app_state.read(cx).locale();
                match save_outcome {
                    Ok(Some((SaveOutcome::SavedToPath(path), byte_len))) => {
                        app_state.update(cx, |s, cx| s.remember_export_dir(&path, cx));
                        let path_str = path.display().to_string();
                        let msg = i18n_export::format_exported_rows(
                            row_count,
                            byte_len as u64,
                            &path_str,
                            cur_locale,
                        );
                        this.phase = ExportPhase::Success(msg.clone());
                        app_state.update(cx, |s, cx| {
                            s.push_notification(
                                NotificationKind::Success,
                                ExportMsg::NotifExportTitle.get(cur_locale),
                                msg,
                                Some(path_str),
                                cx,
                            );
                        });
                    }
                    Ok(Some((SaveOutcome::TriggeredBrowserDownload { file_name }, byte_len))) => {
                        let msg = i18n_export::format_exported_rows(
                            row_count,
                            byte_len as u64,
                            &file_name,
                            cur_locale,
                        );
                        this.phase = ExportPhase::Success(msg.clone());
                        app_state.update(cx, |s, cx| {
                            s.push_notification(
                                NotificationKind::Success,
                                ExportMsg::NotifExportTitle.get(cur_locale),
                                msg,
                                None,
                                cx,
                            );
                        });
                    }
                    Ok(Some((SaveOutcome::Cancelled, _))) | Ok(None) => {
                        let msg = ExportMsg::ExportCancelled.get(cur_locale).to_string();
                        this.phase = ExportPhase::Idle;
                        app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                    }
                    Err(e) => {
                        this.phase = ExportPhase::Error(i18n_export::format_export_failed(
                            &e.message, cur_locale,
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn export_full_query(
        &mut self,
        format: ExportFormat,
        csv_bom: bool,
        target_table: Option<String>,
        target: ExportTarget,
        prod_confirm: Option<String>,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let cancel_id = format!("sql-export-{}", uuid::Uuid::new_v4().simple());
        self.active_cancel_id = Some(cancel_id.clone());
        self.active_batch_cancel = None;
        self.cancelling = false;
        self.phase = ExportPhase::Running(ExportMsg::RunningFullExport.get(locale).to_string());
        cx.notify();

        let client = self.client.clone();
        let app_state = self.app_state.clone();
        let platform = app_state.read(cx).platform().clone();
        let conn_id = self.connection_id;
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let params_snapshot = (!self.params.is_empty()).then(|| self.params.clone());
        let req = QueryExportRequest {
            connection_id: conn_id,
            schema_name: self.schema_name.clone(),
            sql: self.sql.clone(),
            format,
            csv_bom,
            target_table: target_table.clone(),
            max_rows: Some(FULL_EXPORT_LIMIT),
            production_confirmation: prod_confirm,
            actor: None,
        };
        let target_for_retry = target.clone();
        cx.spawn(async move |this, cx| {
            let result = client
                .sql()
                .export_query_cancellable(req, params_snapshot, target, Some(cancel_id))
                .await;
            match result {
                Ok(ExportOutcome::SavedToFile { path, summary }) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.export_generation != generation {
                            return;
                        }
                        this.active_cancel_id = None;
                        this.cancelling = false;
                        let cur_locale = app_state.read(cx).locale();
                        if let Err(msg) = validate_complete_export_for(
                            summary.truncated,
                            summary.row_limit,
                            cur_locale,
                        ) {
                            this.phase = ExportPhase::Error(msg.clone());
                            app_state.update(cx, |s, cx| {
                                s.set_status(
                                    WorkspaceStatus {
                                        kind: StatusKind::Error,
                                        text: msg,
                                        detail: None,
                                    },
                                    cx,
                                );
                            });
                        } else {
                            let path_str = path.display().to_string();
                            let msg = i18n_export::format_full_export_done(
                                summary.row_count,
                                &path_str,
                                cur_locale,
                            );
                            this.phase = ExportPhase::Success(msg.clone());
                            app_state.update(cx, |s, cx| {
                                s.push_notification(
                                    NotificationKind::Success,
                                    ExportMsg::NotifFullExportTitle.get(cur_locale),
                                    msg,
                                    Some(path_str),
                                    cx,
                                );
                            });
                        }
                        cx.notify();
                    });
                }
                Ok(ExportOutcome::Artifact(artifact)) => {
                    let cur_locale = app_state.read_with(cx, |s, _| s.locale());
                    if let Err(msg) = validate_complete_export_for(
                        artifact.truncated,
                        artifact.row_limit,
                        cur_locale,
                    ) {
                        let _ = this.update(cx, |this, cx| {
                            if this.export_generation != generation {
                                return;
                            }
                            this.active_cancel_id = None;
                            this.cancelling = false;
                            this.phase = ExportPhase::Error(msg.clone());
                            app_state.update(cx, |s, cx| {
                                s.set_status(
                                    WorkspaceStatus {
                                        kind: StatusKind::Error,
                                        text: msg,
                                        detail: None,
                                    },
                                    cx,
                                );
                            });
                            cx.notify();
                        });
                        return;
                    }
                    let row_count = artifact.row_count;
                    let save_res = platform
                        .save_bytes(&artifact.file_name, &artifact.content_type, artifact.bytes)
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.export_generation != generation {
                            return;
                        }
                        this.active_cancel_id = None;
                        this.cancelling = false;
                        let cur_locale = app_state.read(cx).locale();
                        match save_res {
                            Ok(SaveOutcome::SavedToPath(path)) => {
                                let path_str = path.display().to_string();
                                let msg = i18n_export::format_full_export_done(
                                    row_count, &path_str, cur_locale,
                                );
                                this.phase = ExportPhase::Success(msg.clone());
                                app_state.update(cx, |s, cx| {
                                    s.push_notification(
                                        NotificationKind::Success,
                                        ExportMsg::NotifFullExportTitle.get(cur_locale),
                                        msg,
                                        Some(path_str),
                                        cx,
                                    );
                                });
                            }
                            Ok(SaveOutcome::TriggeredBrowserDownload { file_name }) => {
                                let msg = i18n_export::format_full_export_done(
                                    row_count, &file_name, cur_locale,
                                );
                                this.phase = ExportPhase::Success(msg.clone());
                                app_state.update(cx, |s, cx| {
                                    s.push_notification(
                                        NotificationKind::Success,
                                        ExportMsg::NotifFullExportTitle.get(cur_locale),
                                        msg,
                                        None,
                                        cx,
                                    );
                                });
                            }
                            Ok(SaveOutcome::Cancelled) => {
                                this.phase = ExportPhase::Idle;
                            }
                            Err(e) => {
                                this.phase = ExportPhase::Error(
                                    i18n_export::format_export_failed(&e.message, cur_locale),
                                );
                            }
                        }
                        cx.notify();
                    });
                }
                Err(e) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = zql_ui_shell::confirmation_oneshot::channel();
                    let still_current = this
                        .update(cx, |this, cx| {
                            if this.export_generation != generation {
                                return false;
                            }
                            this.active_cancel_id = None;
                            this.cancelling = false;
                            let cur_locale = app_state.read(cx).locale();
                            let prompt = ConfirmationPrompt::Production {
                                connection_name: e
                                    .confirmation_text
                                    .clone()
                                    .unwrap_or_else(|| conn_name.clone()),
                                action_label: ExportMsg::ConfirmFullExportAction
                                    .get(cur_locale)
                                    .to_string(),
                                detail: Some(e.message.clone()),
                            };
                            this.phase = ExportPhase::AwaitingConfirm(
                                ExportMsg::AwaitingProdConfirm.get(cur_locale).to_string(),
                            );
                            app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !still_current {
                        return;
                    }
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            if this.export_generation != generation {
                                return;
                            }
                            this.export_full_query(
                                format,
                                csv_bom,
                                target_table,
                                target_for_retry,
                                Some(confirmed.typed_text),
                                generation,
                                cx,
                            );
                        });
                    } else {
                        let _ = this.update(cx, |this, cx| {
                            if this.export_generation != generation {
                                return;
                            }
                            if matches!(this.phase, ExportPhase::AwaitingConfirm(_)) {
                                this.phase = ExportPhase::Idle;
                                cx.notify();
                            }
                        });
                    }
                }
                Err(e) if e.code == ErrorCode::SqlCancelled => {
                    let _ = this.update(cx, |this, cx| {
                        if this.export_generation != generation {
                            return;
                        }
                        this.active_cancel_id = None;
                        this.cancelling = false;
                        let cur_locale = app_state.read(cx).locale();
                        let msg = ExportMsg::ExportCancelled.get(cur_locale).to_string();
                        this.phase = ExportPhase::Idle;
                        app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: msg,
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.export_generation != generation {
                            return;
                        }
                        this.active_cancel_id = None;
                        this.cancelling = false;
                        let cur_locale = app_state.read(cx).locale();
                        this.phase =
                            ExportPhase::Error(i18n_export::format_export_failed_with_code(
                                &e.code.to_string(),
                                &e.message,
                                cur_locale,
                            ));
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }
}

impl Render for SqlExportModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let (tokens, locale) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale())
        };
        let exporting = self.phase.is_busy() || self.prompting_path;
        let truncated_sql_blocked = self.current_target_rows_truncated();
        let format_control = Select::new(&self.format_select)
            .id("sql-exp-format-select")
            .menu_width(px(EXPORT_SELECT_MENU_WIDTH))
            .disabled(exporting)
            .into_any_element();
        let scope_control = Select::new(&self.scope_select)
            .id("sql-exp-scope-select")
            .menu_width(px(EXPORT_SELECT_MENU_WIDTH))
            .disabled(exporting)
            .into_any_element();

        let mut extra_fields = Vec::new();
        if self.format == ExportFormat::Sql {
            extra_fields.push(
                labeled_field(
                    ExportMsg::LabelTargetTable.get(locale),
                    Input::new(&self.table_input)
                        .disabled(exporting)
                        .into_any_element(),
                    None,
                    &tokens,
                )
                .into_any_element(),
            );
        }

        let mut status_message = None;
        let mut error_message = None;
        if self.prompting_path {
            let (fg, bg, border) = tokens.badge_tint(tokens.primary);
            extra_fields.push(
                div()
                    .px(px(SPACE_LG))
                    .py(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(status_beacon(tokens.primary, 12.0, &tokens))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(FONT_SM))
                            .text_color(fg)
                            .child(ExportMsg::AwaitingSavePath.get(locale)),
                    )
                    .into_any_element(),
            );
        } else {
            match &self.phase {
                ExportPhase::Idle => {}
                ExportPhase::Running(msg) => {
                    let (fg, bg, border) = tokens.badge_tint(tokens.primary);
                    let cancelling = self.cancelling;
                    extra_fields.push(
                        div()
                            .px(px(SPACE_LG))
                            .py(px(SPACE_SM))
                            .rounded(ThemeTokens::radius_md())
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(status_beacon(tokens.primary, 12.0, &tokens))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(fg)
                                            .child(msg.clone()),
                                    ),
                            )
                            .child(
                                Button::new("sql-exp-cancel-running")
                                    .danger()
                                    .small()
                                    .icon(IconName::Square)
                                    .label(if cancelling {
                                        ExportMsg::CancellingExport.get(locale)
                                    } else {
                                        ExportMsg::CancelExport.get(locale)
                                    })
                                    .disabled(cancelling)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_export(cx);
                                    })),
                            )
                            .into_any_element(),
                    );
                }
                ExportPhase::AwaitingConfirm(msg) => {
                    let (fg, bg, border) = tokens.badge_tint(tokens.primary);
                    extra_fields.push(
                        div()
                            .px(px(SPACE_LG))
                            .py(px(SPACE_SM))
                            .rounded(ThemeTokens::radius_md())
                            .bg(bg)
                            .border_1()
                            .border_color(border)
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(status_beacon(tokens.primary, 12.0, &tokens))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(fg)
                                    .child(msg.clone()),
                            )
                            .into_any_element(),
                    );
                }
                ExportPhase::Success(msg) => {
                    status_message = Some(msg.clone().into());
                }
                ExportPhase::Error(msg) => {
                    error_message = Some(msg.clone().into());
                }
            }
        }
        if truncated_sql_blocked && error_message.is_none() {
            error_message = Some(ExportMsg::SqlTruncatedCellsBlocked.get(locale).into());
        }

        let footer_hint: Option<SharedString> = match self.scope {
            SqlExportScope::SelectedRows => Some(
                i18n_export::format_footer_selected_rows(self.selected_rows.len(), locale).into(),
            ),
            SqlExportScope::LoadedBatch => self
                .loaded_result
                .as_ref()
                .map(|r| i18n_export::format_footer_loaded_batch(r.rows.len(), locale).into()),
            SqlExportScope::FullQuery => Some(ExportMsg::FooterFullQueryLimit.get(locale).into()),
        };

        let weak_bom = cx.weak_entity();
        let on_toggle_csv_bom: ExportBoolToggleCallback = Rc::new(move |checked, _, cx| {
            let _ = weak_bom.update(cx, |this, cx| {
                this.csv_bom = checked;
                cx.notify();
            });
        });

        let weak_close = cx.weak_entity();
        let on_close: OverlayCloseCallback = Rc::new(move |_, cx| {
            let _ = weak_close.update(cx, |this, cx| this.close(cx));
        });

        let weak_confirm = cx.weak_entity();
        let on_confirm: ExportConfirmCallback = Rc::new(move |_, window, cx| {
            let _ = weak_confirm.update(cx, |this, cx| this.export_to_file(window, cx));
        });

        render_export_modal_for(
            ExportModalSpec {
                id: "sql-export".into(),
                title: ExportMsg::ModalTitle.get(locale).into(),
                format_label: ExportMsg::LabelFormat.get(locale).into(),
                format_control,
                secondary_field: Some((
                    ExportMsg::LabelScope.get(locale).into(),
                    scope_control,
                    None,
                )),
                show_csv_bom: self.format == ExportFormat::Csv,
                csv_bom: self.csv_bom,
                on_toggle_csv_bom: Some(on_toggle_csv_bom),
                extra_fields,
                status_message,
                error_message,
                footer_hint,
                confirm_label: ExportMsg::ChoosePathAndExport.get(locale).into(),
                exporting,
                can_export: self.loaded_result.is_some() && !truncated_sql_blocked,
                focus_handle: Some(self.focus_handle.clone()),
                on_close,
                on_confirm,
            },
            locale,
            window,
            &tokens,
        )
        .into_any_element()
    }
}

fn format_ext(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Csv => "csv",
        ExportFormat::Json => "json",
        ExportFormat::Sql => "sql",
        ExportFormat::Xml => "xml",
        ExportFormat::Markdown => "md",
        ExportFormat::Xlsx => "xlsx",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::i18n::contains_cjk;

    #[test]
    fn exact_limit_is_complete_but_overflow_blocks_writing() {
        for &locale in Locale::ALL {
            assert_eq!(
                validate_complete_export_for(false, Some(100_000), locale),
                Ok(())
            );
            let error = validate_complete_export_for(true, Some(100_000), locale).unwrap_err();
            assert!(error.contains("100000"));
            match locale {
                Locale::ZhCn => assert!(error.contains("未写入文件")),
                Locale::ZhTw => assert!(error.contains("未寫入檔案")),
                Locale::En => {
                    assert!(error.contains("no file was written"));
                    assert!(!contains_cjk(&error));
                }
            }
        }
    }

    #[test]
    fn export_phase_distinguishes_running_confirm_success_and_error_without_substring_checks() {
        assert!(!ExportPhase::Idle.is_running());
        assert!(ExportPhase::Running("Running".into()).is_running());
        assert!(!ExportPhase::AwaitingConfirm("Waiting".into()).is_running());
        assert!(ExportPhase::AwaitingConfirm("Waiting".into()).is_busy());
        assert!(!ExportPhase::Success("Exported 10 rows".into()).is_running());
        assert!(!ExportPhase::Error("Permission denied".into()).is_running());
    }

    #[test]
    fn ui11_truncation_detector_catches_markers_and_warnings() {
        assert!(!cell_value_looks_truncated(&CellValue::String(
            "normal text".into()
        )));
        assert!(cell_value_looks_truncated(&CellValue::String(
            "payload ... (1048576 bytes)".into()
        )));
        assert!(cell_value_looks_truncated(&CellValue::String(
            "text [truncated]".into()
        )));
        assert!(result_has_truncated_cells(
            &[vec![CellValue::String("ok".into())]],
            &["LOB value truncated at 65536 bytes".into()]
        ));
        assert!(!result_has_truncated_cells(
            &[vec![CellValue::Int(1), CellValue::String("hello".into())]],
            &[]
        ));
    }

    #[cfg(not(target_family = "wasm"))]
    #[gpui_kit::test]
    fn p1_8_p2_15_p09_ui11_export_modal_resets_table_blocks_truncated_sql_and_exports_with_params(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::{base::Root, px, size};
        use std::sync::Mutex;
        use zql_client::box_client_future;
        use zql_client_local::{DesktopPlatformBridge, DesktopPlatformHooks};
        use zql_core::{
            ConnectionRequest, DriverMode, Environment, ResultColumn, SqlExecuteRequest,
        };
        use zql_store::Store;

        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let dir = std::env::temp_dir().join(format!(
            "zql-ui-sql-export-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("export.sqlite");
        let jdbc_url = format!("jdbc:sqlite:{}", db_path.display());

        let store = Arc::new(Store::open_in_memory("export-modal-regression-test").unwrap());
        let conn = store
            .create_connection(&ConnectionRequest {
                name: "exp-sqlite".into(),
                db_type: zql_core::DbType::Sqlite,
                jdbc_url,
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let pg_conn = store
            .create_connection(&ConnectionRequest {
                name: "exp-pg".into(),
                db_type: zql_core::DbType::PostgreSql,
                jdbc_url: "jdbc:postgresql://localhost:5432/demo".into(),
                username: String::new(),
                password: None,
                environment: Environment::Dev,
                readonly: false,
                driver_mode: DriverMode::Auto,
                group_name: None,
                tags: None,
                default_schema: None,
                init_sql: None,
                description: None,
                ssh: None,
            })
            .unwrap();
        let (_services, client) =
            crate::test_support::client_from_store_with_handle(store, rt.handle().clone());

        rt.block_on(async {
            client
                .sql()
                .execute(SqlExecuteRequest {
                    connection_id: conn.id,
                    sql: "CREATE TABLE orders (id INT, label TEXT);".into(),
                    ..Default::default()
                })
                .await
                .unwrap();
            for (id, label) in [(1, "alpha"), (2, "beta"), (3, "gamma")] {
                client
                    .sql()
                    .execute(SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: format!("INSERT INTO orders VALUES ({id}, '{label}');"),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
            }
        });

        let scripted_save_path: Arc<Mutex<Option<std::path::PathBuf>>> =
            Arc::new(Mutex::new(None));
        let path_hook_slot = scripted_save_path.clone();
        let platform = Arc::new(DesktopPlatformBridge::new().with_hooks(DesktopPlatformHooks {
            choose_save_path: Some(Arc::new(move |_| {
                let next = path_hook_slot.lock().unwrap().clone();
                box_client_future(async move { Ok(next) })
            })),
            ..Default::default()
        }));

        let mut modal_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(960.), px(640.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new_noop_with_platform(platform.clone(), None);
                s.connections = vec![conn.clone(), pg_conn.clone()];
                s
            });
            let modal = cx.new(|cx| SqlExportModal::new(client.clone(), state.clone(), window, cx));
            modal_slot = Some(modal.clone());
            state_slot = Some(state);
            Root::new(modal, window, cx)
        });
        let modal = modal_slot.unwrap();
        let state = state_slot.unwrap();

        let make_col = |name: &str| ResultColumn {
            key: name.into(),
            label: name.into(),
            type_name: None,
            nullable: true,
            source_table: None,
            source_column: Some(name.into()),
            editable: false,
            remarks: None,
        };

        let make_res =
            |columns: Vec<ResultColumn>, rows: Vec<Vec<CellValue>>, edit_table: Option<String>| {
                Arc::new(SqlResult {
                    columns,
                    rows: rows.into(),
                    row_locators: Vec::new(),
                    edit_pk_columns: Vec::new(),
                    affected_rows: 0,
                    elapsed_ms: 1,
                    has_more: false,
                    offset: 0,
                    page_size: 100,
                    pageable: false,
                    editable: false,
                    edit_schema: None,
                    edit_table,
                    warnings: Vec::new(),
                    compilation_errors: Vec::new(),
                    binary_cells: None,
                })
            };

        // 1. P2-15: open_for with edit_table == Some sets table_input; next open_for with edit_table == None clears it!
        let res_with_table = make_res(
            vec![make_col("id"), make_col("label")],
            vec![vec![CellValue::Int(1), CellValue::String("alpha".into())]],
            Some("orders".into()),
        );
        let res_without_table = make_res(
            vec![make_col("id"), make_col("label")],
            vec![vec![CellValue::Int(1), CellValue::String("alpha".into())]],
            None,
        );

        cx.update_window(window.into(), |_, window, cx| {
            modal.update(cx, |m, cx| {
                m.open_for(
                    SqlExportContext {
                        connection_id: pg_conn.id,
                        schema_name: Some("public".into()),
                        sql: "SELECT id, label FROM orders".into(),
                        params: HashMap::new(),
                        result: res_with_table.clone(),
                        selected_rows: Vec::new(),
                    },
                    window,
                    cx,
                );
                assert!(m.is_open());
                assert!(state.read(cx).has_blocking_overlay());
                assert_eq!(m.table_input.read(cx).value().as_ref(), "orders");

                m.open_for(
                    SqlExportContext {
                        connection_id: pg_conn.id,
                        schema_name: Some("public".into()),
                        sql: "SELECT 1".into(),
                        params: HashMap::new(),
                        result: res_without_table.clone(),
                        selected_rows: Vec::new(),
                    },
                    window,
                    cx,
                );
                assert_eq!(
                    m.table_input.read(cx).value().as_ref(),
                    "",
                    "edit_table == None must clear stale table_input"
                );
            });
        })
        .unwrap();

        // 2. UI-11: Truncated cell blocks SQL INSERT export
        let truncated_res = make_res(
            vec![make_col("id"), make_col("body")],
            vec![vec![
                CellValue::Int(1),
                CellValue::String("abc ... (4096 bytes)".into()),
            ]],
            Some("docs".into()),
        );
        let blocked_sql_path = dir.join("blocked.sql");
        *scripted_save_path.lock().unwrap() = Some(blocked_sql_path.clone());
        cx.update_window(window.into(), |_, window, cx| {
            modal.update(cx, |m, cx| {
                m.open_for(
                    SqlExportContext {
                        connection_id: pg_conn.id,
                        schema_name: None,
                        sql: "SELECT id, body FROM docs".into(),
                        params: HashMap::new(),
                        result: truncated_res,
                        selected_rows: Vec::new(),
                    },
                    window,
                    cx,
                );
                let g = m.export_generation;
                m.export_batch_via_platform(
                    ExportFormat::Sql,
                    SqlExportScope::LoadedBatch,
                    false,
                    Some("docs".into()),
                    "blocked.sql".into(),
                    g,
                    cx,
                );
                assert!(matches!(m.phase, ExportPhase::Error(_)));
            });
        })
        .unwrap();
        assert!(
            !blocked_sql_path.exists(),
            "truncated SQL INSERT must not write a file"
        );

        // 3. P1-8 + UI-11: LoadedBatch writes dialect-quoted PostgreSQL INSERT off the UI thread
        let pg_sql_path = dir.join("pg_batch.sql");
        *scripted_save_path.lock().unwrap() = Some(pg_sql_path.clone());
        cx.update_window(window.into(), |_, window, cx| {
            modal.update(cx, |m, cx| {
                m.open_for(
                    SqlExportContext {
                        connection_id: pg_conn.id,
                        schema_name: None,
                        sql: "SELECT id, label FROM orders".into(),
                        params: HashMap::new(),
                        result: res_with_table.clone(),
                        selected_rows: Vec::new(),
                    },
                    window,
                    cx,
                );
                let g = m.export_generation;
                m.export_batch_via_platform(
                    ExportFormat::Sql,
                    SqlExportScope::LoadedBatch,
                    false,
                    Some("public.orders".into()),
                    "pg_batch.sql".into(),
                    g,
                    cx,
                );
            });
        })
        .unwrap();
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < std::time::Duration::from_secs(5) {
            cx.run_until_parked();
            if cx.update(|cx| matches!(modal.read(cx).phase, ExportPhase::Success(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let written_sql = std::fs::read_to_string(&pg_sql_path).unwrap();
        assert!(
            written_sql.contains(
                "INSERT INTO \"public\".\"orders\" (\"id\", \"label\") VALUES (1, 'alpha');"
            ),
            "batch export must quote identifiers using target db dialect, got: {written_sql}"
        );

        // 4. P-09: FullQuery export forwards `:min_id` parameter via SqlApi::export_query
        let param_csv_path = dir.join("params_full.csv");
        let mut params = HashMap::new();
        params.insert("min_id".to_string(), CellValue::Int(2));
        cx.update_window(window.into(), |_, window, cx| {
            modal.update(cx, |m, cx| {
                m.open_for(
                    SqlExportContext {
                        connection_id: conn.id,
                        schema_name: None,
                        sql: "SELECT id, label FROM orders WHERE id >= :min_id ORDER BY id".into(),
                        params,
                        result: res_with_table.clone(),
                        selected_rows: Vec::new(),
                    },
                    window,
                    cx,
                );
                let g = m.export_generation;
                m.export_full_query(
                    ExportFormat::Csv,
                    false,
                    None,
                    ExportTarget::LocalFile(param_csv_path.clone()),
                    None,
                    g,
                    cx,
                );
            });
        })
        .unwrap();
        let wait_start = std::time::Instant::now();
        while wait_start.elapsed() < std::time::Duration::from_secs(5) {
            cx.run_until_parked();
            if cx.update(|cx| matches!(modal.read(cx).phase, ExportPhase::Success(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let csv_out = std::fs::read_to_string(&param_csv_path).unwrap();
        assert!(
            !csv_out.contains("alpha"),
            "id=1 must be filtered out by :min_id=2"
        );
        assert!(
            csv_out.contains("beta") && csv_out.contains("gamma"),
            "expected rows >=2, got: {csv_out}"
        );

        // 5. Closing clears blocking overlay
        cx.update_window(window.into(), |_, window, cx| {
            modal.update(cx, |m, cx| m.close(cx));
            assert!(!state.read(cx).has_blocking_overlay());
            window.remove_window();
        })
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
