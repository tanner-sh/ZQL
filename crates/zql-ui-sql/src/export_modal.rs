use gpui_kit::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    div, px,
};
use zql_core::{
    CellValue, ErrorCode, ExportFormat, SqlResult, StatusKind, WorkspaceStatus,
    sql_export::{ExportOptions, export_result},
};
use zql_engine::{EngineHub, QueryExportRequest};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, FONT_LG, FONT_SM, ICON_MD, MODAL_FORM_WIDTH, NotificationKind,
    OVERLAY_WORKSPACE_PRIORITY, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    animate_modal_card, inline_feedback_banner, shortcuts::CloseModal, status_beacon,
    window_overlay,
};
use std::path::PathBuf;
use std::sync::Arc;

const FULL_EXPORT_LIMIT: usize = 100_000;

const SQL_EXPORT_FORMATS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV (.csv)"),
    (ExportFormat::Json, "JSON (.json)"),
    (ExportFormat::Sql, "SQL INSERT (.sql)"),
    (ExportFormat::Xml, "XML (.xml)"),
    (ExportFormat::Markdown, "Markdown (.md)"),
    (ExportFormat::Xlsx, "Excel (.xlsx)"),
];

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
    pub result: SqlResult,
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
    scope: SqlExportScope,
    csv_bom: bool,
    table_input: Entity<InputState>,
    connection_id: i64,
    schema_name: Option<String>,
    sql: String,
    loaded_result: Option<SqlResult>,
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
        let table_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("目标表名 (SQL INSERT 模式)")
                .default_value("exported_table")
        });
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            focus_handle: cx.focus_handle(),
            open: false,
            format: ExportFormat::Csv,
            scope: SqlExportScope::LoadedBatch,
            csv_bom: true,
            table_input,
            connection_id: 0,
            schema_name: None,
            sql: String::new(),
            loaded_result: None,
            selected_rows: Vec::new(),
            exporting: false,
            last_message: None,
            _subscriptions: vec![obs],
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
        self.scope = if !export_ctx.selected_rows.is_empty() {
            SqlExportScope::SelectedRows
        } else {
            SqlExportScope::LoadedBatch
        };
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
                match export_result(format, &res.columns, rows, &opts) {
                    Ok(bytes) => {
                        if let Err(e) = std::fs::write(&file_path, &bytes) {
                            self.last_message = Some(format!("写入文件失败: {e}"));
                        } else {
                            let path_str = file_path.display().to_string();
                            let msg = format!(
                                "已导出 {} 行 ({} 字节) 到 {path_str}",
                                rows.len(),
                                bytes.len()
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
            let result = tokio::runtime::Handle::current()
                .spawn(async move { engine.data_edit.export_query(&req).await })
                .await;
            match result {
                Ok(Ok(artifact)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = false;
                        if let Err(msg) = validate_complete_export(artifact.truncated, artifact.row_limit) {
                            this.last_message = Some(msg.clone());
                            app_state.update(cx, |s, cx| {
                                s.set_status(WorkspaceStatus {
                                    kind: StatusKind::Error,
                                    text: msg,
                                    detail: None,
                                }, cx);
                            });
                        } else if let Err(e) = std::fs::write(&file_path, &artifact.bytes) {
                            this.last_message = Some(format!("写入文件失败: {e}"));
                        } else {
                            let path_str = file_path.display().to_string();
                            let msg = format!(
                                "完整导出完成：{} 行 -> {path_str}",
                                artifact.row_count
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
        let current_format = self.format;
        let current_format_label = SQL_EXPORT_FORMATS
            .iter()
            .find(|(fmt, _)| *fmt == current_format)
            .map(|(_, lbl)| *lbl)
            .unwrap_or("CSV (.csv)");
        let entity = cx.entity().clone();
        let format_dropdown = Button::new("sql-exp-format-select")
            .outline()
            .w_full()
            .label(current_format_label)
            .dropdown_caret(true)
            .disabled(self.exporting)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(240.0));
                for &(fmt, lbl) in SQL_EXPORT_FORMATS {
                    let e = entity.clone();
                    menu = menu.item(
                        PopupMenuItem::new(lbl)
                            .checked(current_format == fmt)
                            .on_click(move |_, _, cx| {
                                e.update(cx, |this, cx| {
                                    this.format = fmt;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let selected_count = self.selected_rows.len();
        let current_scope = self.scope;
        let current_scope_label = match current_scope {
            SqlExportScope::SelectedRows => format!("已选行 ({selected_count})"),
            SqlExportScope::LoadedBatch => "当前已加载批次".to_string(),
            SqlExportScope::FullQuery => "重新执行完整查询（最多 10 万行）".to_string(),
        };
        let entity_scope = cx.entity().clone();
        let scope_dropdown = Button::new("sql-exp-scope-select")
            .outline()
            .w_full()
            .label(current_scope_label)
            .dropdown_caret(true)
            .disabled(self.exporting)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(280.0));
                if selected_count > 0 {
                    let e = entity_scope.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("已选行 ({selected_count})"))
                            .checked(current_scope == SqlExportScope::SelectedRows)
                            .on_click(move |_, _, cx| {
                                e.update(cx, |this, cx| {
                                    this.scope = SqlExportScope::SelectedRows;
                                    cx.notify();
                                });
                            }),
                    );
                }
                let e_batch = entity_scope.clone();
                let e_full = entity_scope.clone();
                menu.item(
                    PopupMenuItem::new("当前已加载批次")
                        .checked(current_scope == SqlExportScope::LoadedBatch)
                        .on_click(move |_, _, cx| {
                            e_batch.update(cx, |this, cx| {
                                this.scope = SqlExportScope::LoadedBatch;
                                cx.notify();
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("重新执行完整查询（最多 10 万行）")
                        .checked(current_scope == SqlExportScope::FullQuery)
                        .on_click(move |_, _, cx| {
                            e_full.update(cx, |this, cx| {
                                this.scope = SqlExportScope::FullQuery;
                                cx.notify();
                            });
                        }),
                )
            });

        let current_bom = self.csv_bom;
        let current_bom_label = if current_bom {
            "UTF-8 + BOM（Excel 兼容）"
        } else {
            "纯 UTF-8（无 BOM）"
        };
        let entity_bom = cx.entity().clone();
        let bom_dropdown = Button::new("sql-exp-bom-select")
            .outline()
            .w_full()
            .label(current_bom_label)
            .dropdown_caret(true)
            .disabled(self.exporting)
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let e_on = entity_bom.clone();
                let e_off = entity_bom.clone();
                menu.min_w(px(260.0))
                    .item(
                        PopupMenuItem::new("UTF-8 + BOM（Excel 兼容）")
                            .checked(current_bom)
                            .on_click(move |_, _, cx| {
                                e_on.update(cx, |this, cx| {
                                    this.csv_bom = true;
                                    cx.notify();
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("纯 UTF-8（无 BOM）")
                            .checked(!current_bom)
                            .on_click(move |_, _, cx| {
                                e_off.update(cx, |this, cx| {
                                    this.csv_bom = false;
                                    cx.notify();
                                });
                            }),
                    )
            });

        let backdrop = div()
            .id("sql-export-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(animate_modal_card(
                "sql-export-anim",
                div()
                    .id("sql-export-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .p(px(SPACE_XL))
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::Download)
                                            .size(px(ICON_MD))
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("导出查询结果"),
                                    ),
                            )
                            .child(
                                Button::new("sql-export-close")
                                    .ghost()
                                    .small()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("导出格式"),
                            )
                            .child(format_dropdown),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("导出范围"),
                            )
                            .child(scope_dropdown),
                    )
                    .children((self.format == ExportFormat::Csv).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("字符编码"),
                            )
                            .child(bom_dropdown)
                    }))
                    .children((self.format == ExportFormat::Sql).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_XS))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child("目标表名"),
                            )
                            .child(Input::new(&self.table_input))
                    }))
                    .children(self.last_message.clone().map(|msg| {
                        if self.exporting || msg.starts_with("正在") || msg.starts_with("等待") {
                            let (fg, bg, border) = tokens.badge_tint(tokens.primary);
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
                                .into_any_element()
                        } else {
                            let is_err = msg.contains("失败")
                                || msg.contains("异常")
                                || msg.contains("二进制格式")
                                || msg.starts_with('[');
                            inline_feedback_banner(!is_err, msg, &tokens).into_any_element()
                        }
                    }))
                    .child(
                        div()
                            .pt(px(SPACE_MD))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .child(
                                Button::new("exp-cancel")
                                    .ghost()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            )
                            .child(
                                Button::new("exp-file")
                                    .primary()
                                    .icon(IconName::Download)
                                    .label("选择路径并导出…")
                                    .loading(self.exporting)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_to_file(window, cx);
                                    })),
                            ),
                    ),
            ));

        window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop).into_any_element()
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
