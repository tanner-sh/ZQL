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
use zql_core::{
    CellValue, ErrorCode, ExportFormat, SqlResult, StatusKind, WorkspaceStatus,
    sql_export::{ExportOptions, export_result_to_file},
};
use zql_engine::{EngineHub, QueryExportRequest};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ExportBoolToggleCallback, ExportConfirmCallback, ExportModalSpec,
    FONT_MD, FONT_SM, NotificationKind, OverlayCloseCallback, SPACE_LG, SPACE_SM, ThemeTokens,
    labeled_field, render_export_modal, status_beacon,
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
    fn for_selected_count(selected_count: usize) -> Vec<Self> {
        let mut items = Vec::with_capacity(3);
        if selected_count > 0 {
            items.push(Self {
                scope: SqlExportScope::SelectedRows,
                label: format!("已选行 ({selected_count})").into(),
            });
        }
        items.push(Self {
            scope: SqlExportScope::LoadedBatch,
            label: "当前已加载批次".into(),
        });
        items.push(Self {
            scope: SqlExportScope::FullQuery,
            label: "重新执行完整查询（最多 10 万行）".into(),
        });
        items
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

fn validate_complete_export(truncated: bool, row_limit: Option<usize>) -> Result<(), String> {
    if truncated {
        return Err(format!(
            "完整导出失败：查询结果超过 {} 行上限，未写入文件。请缩小查询范围。",
            row_limit.unwrap_or(FULL_EXPORT_LIMIT)
        ));
    }
    Ok(())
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
    exporting: bool,
    last_message: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SqlExportModal {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
                SearchableVec::new(ScopeSelectItem::for_selected_count(0)),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("目标表名 (SQL INSERT 模式)")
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
            exporting: false,
            last_message: None,
            _subscriptions: vec![sub_format, sub_scope, obs],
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
        let scope_items = ScopeSelectItem::for_selected_count(selected_count);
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
        self.exporting = false;
        self.last_message = None;
        self.open = true;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn export_to_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting {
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
        if let Some(parent) = file_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        match scope {
            SqlExportScope::SelectedRows | SqlExportScope::LoadedBatch => {
                let Some(ref res) = self.loaded_result else {
                    return;
                };
                let rows = if scope == SqlExportScope::SelectedRows
                    && !self.selected_rows.is_empty()
                {
                    &self.selected_rows
                } else {
                    &res.rows
                };
                let opts = ExportOptions {
                    target_table: Some(table_name),
                    csv_bom,
                    sheet_name: Some("Results".to_string()),
                };
                match export_result_to_file(&file_path, format, &res.columns, rows, &opts) {
                    Ok(byte_len) => {
                        let path_str = file_path.display().to_string();
                        let msg = format!(
                            "已导出 {} 行 ({byte_len} 字节) 到 {path_str}",
                            rows.len(),
                        );
                        self.last_message = Some(msg.clone());
                        self.app_state.update(cx, |s, cx| {
                            s.push_notification(
                                NotificationKind::Success,
                                "导出查询结果",
                                msg,
                                Some(path_str),
                                cx,
                            );
                        });
                    }
                    Err(e) => {
                        self.last_message = Some(format!("导出失败: {}", e.message));
                    }
                }
                cx.notify();
            }
            SqlExportScope::FullQuery => {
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
        self.exporting = true;
        self.last_message = Some("正在执行完整查询导出...".to_string());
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
                        this.exporting = false;
                        if let Err(msg) =
                            validate_complete_export(summary.truncated, summary.row_limit)
                        {
                            this.last_message = Some(msg.clone());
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
                            let msg = format!(
                                "完整导出完成：{} 行 -> {path_str}",
                                summary.row_count
                            );
                            this.last_message = Some(msg.clone());
                            app_state.update(cx, |s, cx| {
                                s.push_notification(
                                    NotificationKind::Success,
                                    "完整查询导出",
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
                    let prompt = ConfirmationPrompt::Production {
                        connection_name: e
                            .confirmation_text
                            .clone()
                            .unwrap_or_else(|| conn_name.clone()),
                        action_label: "完整查询导出".to_string(),
                        detail: Some(e.message.clone()),
                    };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = false;
                        this.last_message = Some("等待生产环境确认...".to_string());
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
                    }
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = false;
                        this.last_message = Some(format!("[{}] 导出失败: {}", e.code, e.message));
                        cx.notify();
                    });
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = false;
                        this.last_message = Some(format!("任务异常: {e}"));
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
        let tokens = self.app_state.read(cx).tokens();
        let format_control = Select::new(&self.format_select)
            .id("sql-exp-format-select")
            .menu_width(px(EXPORT_SELECT_MENU_WIDTH))
            .disabled(self.exporting)
            .into_any_element();
        let scope_control = Select::new(&self.scope_select)
            .id("sql-exp-scope-select")
            .menu_width(px(EXPORT_SELECT_MENU_WIDTH))
            .disabled(self.exporting)
            .into_any_element();

        let mut extra_fields = Vec::new();
        if self.format == ExportFormat::Sql {
            extra_fields.push(
                labeled_field(
                    "目标表名",
                    Input::new(&self.table_input).disabled(self.exporting).into_any_element(),
                    None,
                    &tokens,
                )
                .into_any_element(),
            );
        }

        let mut status_message = None;
        let mut error_message = None;
        if let Some(msg) = self.last_message.clone() {
            if self.exporting || msg.starts_with("正在") || msg.starts_with("等待") {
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
                        .child(div().text_size(px(FONT_SM)).text_color(fg).child(msg))
                        .into_any_element(),
                );
            } else {
                let is_err = msg.contains("失败")
                    || msg.contains("异常")
                    || msg.contains("二进制格式")
                    || msg.starts_with('[');
                if is_err {
                    error_message = Some(msg.into());
                } else {
                    status_message = Some(msg.into());
                }
            }
        }

        let footer_hint: Option<SharedString> = match self.scope {
            SqlExportScope::SelectedRows => {
                Some(format!("将导出已选 {} 行", self.selected_rows.len()).into())
            }
            SqlExportScope::LoadedBatch => self
                .loaded_result
                .as_ref()
                .map(|r| format!("当前批次 {} 行", r.rows.len()).into()),
            SqlExportScope::FullQuery => Some("完整查询上限 100,000 行".into()),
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

        render_export_modal(
            ExportModalSpec {
                id: "sql-export".into(),
                title: "导出查询结果".into(),
                format_label: "导出格式".into(),
                format_control,
                secondary_field: Some(("导出范围".into(), scope_control, None)),
                show_csv_bom: self.format == ExportFormat::Csv,
                csv_bom: self.csv_bom,
                on_toggle_csv_bom: Some(on_toggle_csv_bom),
                extra_fields,
                status_message,
                error_message,
                footer_hint,
                confirm_label: "选择路径并导出…".into(),
                exporting: self.exporting,
                can_export: self.loaded_result.is_some(),
                focus_handle: Some(self.focus_handle.clone()),
                on_close,
                on_confirm,
            },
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

    #[test]
    fn exact_limit_is_complete_but_overflow_blocks_writing() {
        assert_eq!(validate_complete_export(false, Some(100_000)), Ok(()));
        let error = validate_complete_export(true, Some(100_000)).unwrap_err();
        assert!(error.contains("100000"));
        assert!(error.contains("未写入文件"));
    }
}
