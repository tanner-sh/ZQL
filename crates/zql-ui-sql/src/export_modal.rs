use crate::i18n::{ExportMsg, modals as i18n_export};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window,
    component::{
        ActiveTheme as _, IndexPath,
        input::{Input, InputState},
        searchable_list::{SearchableListItem, SearchableVec},
        select::{Select, SelectEvent, SelectState},
    },
    div, px,
};
use zql_core::i18n::Locale;
use zql_core::{
    CellValue, ErrorCode, ExportFormat, SqlResult, StatusKind, WorkspaceStatus,
    sql_export::{ExportOptions, export_result_to_file},
};
use zql_engine::{EngineHub, QueryExportRequest};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ExportBoolToggleCallback, ExportConfirmCallback, ExportModalSpec,
    FONT_MD, FONT_SM, NotificationKind, OverlayCloseCallback, SPACE_LG, SPACE_SM, ThemeTokens,
    WorkbenchEvent, labeled_field, render_export_modal_for, status_beacon,
};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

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
    pub result: Arc<SqlResult>,
    pub selected_rows: Vec<Vec<CellValue>>,
}

/// 6-format SQL Result Export modal (CSV + BOM, JSON, SQL INSERT, XML, Markdown, XLSX)
/// supporting selected rows, current loaded batch, and full re-query export.
pub struct SqlExportModal {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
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
    loaded_result: Option<Arc<SqlResult>>,
    selected_rows: Vec<Vec<CellValue>>,
    phase: ExportPhase,
    _subscriptions: Vec<Subscription>,
}

impl SqlExportModal {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(FormatSelectItem::all()),
                Some(IndexPath::new(FormatSelectItem::index_of(ExportFormat::Csv))),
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
                .default_value("exported_table")
        });
        let sub_format = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<FormatSelectItem>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.format = *fmt;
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
            engine,
            app_state,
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
            loaded_result: None,
            selected_rows: Vec::new(),
            phase: ExportPhase::Idle,
            _subscriptions: vec![sub_format, sub_scope, lang_sub, obs],
        }
    }

    pub fn open_for(
        &mut self,
        export_ctx: SqlExportContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_id = export_ctx.connection_id;
        self.schema_name = export_ctx.schema_name;
        self.sql = export_ctx.sql;
        if let Some(ref tbl) = export_ctx.result.edit_table {
            self.table_input
                .update(cx, |i, cx| i.set_value(tbl.clone(), window, cx));
        }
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
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        // 关闭弹窗即释放结果集引用与选中行缓冲，避免历史大结果集长期驻留内存。
        self.loaded_result = None;
        self.selected_rows.clear();
        self.sql.clear();
        if !self.phase.is_running() {
            self.phase = ExportPhase::Idle;
        }
        cx.notify();
    }

    fn export_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase.is_running() {
            return;
        }
        let format = self.format;
        let scope = self.scope;
        let csv_bom = self.csv_bom;
        let table_name = {
            let v = self.table_input.read(cx).value().trim().to_string();
            if v.is_empty() {
                "exported_table".to_string()
            } else {
                v
            }
        };
        let default_dir = self.app_state.read(cx).default_export_dir();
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
        let rx = cx.prompt_for_new_path(&default_dir, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(file_path))) = rx.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.app_state
                    .update(cx, |s, cx| s.remember_export_dir(&file_path, cx));
                this.write_export_to_path(format, scope, csv_bom, table_name, file_path, cx);
            });
        })
        .detach();
    }

    fn write_export_to_path(
        &mut self,
        format: ExportFormat,
        scope: SqlExportScope,
        csv_bom: bool,
        table_name: String,
        file_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match scope {
            SqlExportScope::SelectedRows | SqlExportScope::LoadedBatch => {
                let Some(res) = self.loaded_result.clone() else {
                    return;
                };
                let selected_override = if scope == SqlExportScope::SelectedRows
                    && !self.selected_rows.is_empty()
                {
                    Some(self.selected_rows.clone())
                } else {
                    None
                };
                let opts = ExportOptions {
                    target_table: Some(table_name),
                    csv_bom,
                    sheet_name: Some("Results".to_string()),
                };
                let locale = self.app_state.read(cx).locale();
                self.phase =
                    ExportPhase::Running(ExportMsg::RunningFullExport.get(locale).to_string());
                cx.notify();

                let app_state = self.app_state.clone();
                let bg_path = file_path.clone();
                cx.spawn(async move |this, cx| {
                    let export_outcome = cx
                        .background_executor()
                        .spawn(async move {
                            zql_core::i18n::with_locale(locale, || {
                                if let Some(parent) = bg_path.parent() {
                                    let _ = std::fs::create_dir_all(parent);
                                }
                                if let Some(ref selected) = selected_override {
                                    let row_count = selected.len();
                                    export_result_to_file(
                                        &bg_path,
                                        format,
                                        &res.columns,
                                        selected.as_slice(),
                                        &opts,
                                    )
                                    .map(|byte_len| (row_count, byte_len))
                                } else {
                                    let row_count = res.rows.len();
                                    export_result_to_file(
                                        &bg_path,
                                        format,
                                        &res.columns,
                                        &res.rows,
                                        &opts,
                                    )
                                    .map(|byte_len| (row_count, byte_len))
                                }
                            })
                        })
                        .await;

                    let _ = this.update(cx, |this, cx| {
                        let done_locale = app_state.read(cx).locale();
                        match export_outcome {
                            Ok((row_count, byte_len)) => {
                                let path_str = file_path.display().to_string();
                                let msg = i18n_export::format_exported_rows(
                                    row_count,
                                    byte_len,
                                    &path_str,
                                    done_locale,
                                );
                                this.phase = ExportPhase::Success(msg.clone());
                                app_state.update(cx, |s, cx| {
                                    s.push_notification(
                                        NotificationKind::Success,
                                        ExportMsg::NotifExportTitle.get(done_locale),
                                        msg,
                                        Some(path_str),
                                        cx,
                                    );
                                });
                            }
                            Err(e) => {
                                this.phase = ExportPhase::Error(i18n_export::format_export_failed(
                                    &e.message,
                                    done_locale,
                                ));
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            SqlExportScope::FullQuery => {
                if let Some(parent) = file_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                self.export_full_query(format, csv_bom, table_name, file_path, None, cx);
            }
        }
    }

    fn export_full_query(
        &mut self,
        format: ExportFormat,
        csv_bom: bool,
        table_name: String,
        file_path: PathBuf,
        prod_confirm: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        self.phase = ExportPhase::Running(ExportMsg::RunningFullExport.get(locale).to_string());
        cx.notify();
        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let conn_id = self.connection_id;
        let conn_name = app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let req = QueryExportRequest {
            connection_id: conn_id,
            schema_name: self.schema_name.clone(),
            sql: self.sql.clone(),
            format,
            csv_bom,
            target_table: Some(table_name.clone()),
            max_rows: Some(FULL_EXPORT_LIMIT),
            production_confirmation: prod_confirm,
            actor: Some("desktop".to_string()),
        };
        cx.spawn(async move |this, cx| {
            let target_path = file_path.clone();
            let result = tokio::runtime::Handle::current()
                .spawn(async move {
                    engine
                        .data_edit
                        .export_query_to_file(&req, &target_path, true)
                        .await
                })
                .await;
            match result {
                Ok(Ok(summary)) => {
                    let _ = this.update(cx, |this, cx| {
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
                            let path_str = file_path.display().to_string();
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
                Ok(Err(e)) if e.code == ErrorCode::ProductionConfirmationRequired => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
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
                    });
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            this.export_full_query(
                                format,
                                csv_bom,
                                table_name,
                                file_path,
                                Some(confirmed.typed_text),
                                cx,
                            );
                        });
                    } else {
                        let _ = this.update(cx, |this, cx| {
                            if matches!(this.phase, ExportPhase::AwaitingConfirm(_)) {
                                this.phase = ExportPhase::Idle;
                                cx.notify();
                            }
                        });
                    }
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        this.phase = ExportPhase::Error(
                            i18n_export::format_export_failed_with_code(
                                &e.code.to_string(),
                                &e.message,
                                cur_locale,
                            ),
                        );
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        let cur_locale = app_state.read(cx).locale();
                        this.phase = ExportPhase::Error(i18n_export::format_task_exception(
                            &e.to_string(),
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
        let exporting = self.phase.is_running();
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
                    Input::new(&self.table_input).disabled(exporting).into_any_element(),
                    None,
                    &tokens,
                )
                .into_any_element(),
            );
        }

        let mut status_message = None;
        let mut error_message = None;
        match &self.phase {
            ExportPhase::Idle => {}
            ExportPhase::Running(msg) | ExportPhase::AwaitingConfirm(msg) => {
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
                        .child(div().text_size(px(FONT_SM)).text_color(fg).child(msg.clone()))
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

        let footer_hint: Option<SharedString> = match self.scope {
            SqlExportScope::SelectedRows => {
                Some(i18n_export::format_footer_selected_rows(self.selected_rows.len(), locale).into())
            }
            SqlExportScope::LoadedBatch => self
                .loaded_result
                .as_ref()
                .map(|r| i18n_export::format_footer_loaded_batch(r.rows.len(), locale).into()),
            SqlExportScope::FullQuery => {
                Some(ExportMsg::FooterFullQueryLimit.get(locale).into())
            }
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
                can_export: self.loaded_result.is_some(),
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
            assert_eq!(validate_complete_export_for(false, Some(100_000), locale), Ok(()));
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
        assert!(!ExportPhase::Success("Exported 10 rows".into()).is_running());
        assert!(!ExportPhase::Error("Permission denied".into()).is_running());
    }
}
