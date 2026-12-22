use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
    },
    div, px,
};
use zql_core::{
    CellValue, ErrorCode, ExportFormat, SqlResult, StatusKind, WorkspaceStatus,
    sql_export::{ExportOptions, export_result},
};
use zql_engine::{EngineHub, QueryExportRequest};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM, ICON_XS,
    MODAL_FORM_WIDTH, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    inline_feedback_banner, segmented_text_item, segmented_trough, shortcuts::CloseModal,
    status_beacon,
};
use std::path::PathBuf;
use std::sync::Arc;

const FULL_EXPORT_LIMIT: usize = 100_000;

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

    fn export_to_file(&mut self, cx: &mut Context<Self>) {
        let format = self.format;
        let csv_bom = self.csv_bom;
        let table_name = {
            let v = self.table_input.read(cx).value().trim().to_string();
            if v.is_empty() {
                "exported_table".to_string()
            } else {
                v
            }
        };
        let exports_dir = self.engine.store.home().exports_dir();
        let _ = std::fs::create_dir_all(&exports_dir);
        let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
        let ext = format_ext(format);
        let file_path = exports_dir.join(format!("sql_export_{stamp}.{ext}"));

        match self.scope {
            SqlExportScope::SelectedRows | SqlExportScope::LoadedBatch => {
                let Some(ref res) = self.loaded_result else {
                    return;
                };
                let rows = if self.scope == SqlExportScope::SelectedRows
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
                            let msg = format!(
                                "已导出 {} 行 ({} 字节) 到 {}",
                                rows.len(),
                                bytes.len(),
                                file_path.display()
                            );
                            self.last_message = Some(msg.clone());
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
                            let msg = format!(
                                "完整导出完成：{} 行 -> {}",
                                artifact.row_count,
                                file_path.display()
                            );
                            this.last_message = Some(msg.clone());
                            app_state.update(cx, |s, cx| {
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

    fn copy_text_export(&mut self, cx: &mut Context<Self>) {
        let Some(ref res) = self.loaded_result else {
            return;
        };
        if self.format == ExportFormat::Xlsx {
            self.last_message = Some("XLSX 为二进制格式，请使用「导出到文件」".to_string());
            cx.notify();
            return;
        }
        let rows = if self.scope == SqlExportScope::SelectedRows && !self.selected_rows.is_empty() {
            &self.selected_rows
        } else {
            &res.rows
        };
        let table_name = self.table_input.read(cx).value().trim().to_string();
        let opts = ExportOptions {
            target_table: (!table_name.is_empty()).then_some(table_name),
            csv_bom: false,
            sheet_name: None,
        };
        match export_result(self.format, &res.columns, rows, &opts) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).to_string();
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.last_message = Some(format!("已复制 {} 行到剪贴板", rows.len()));
            }
            Err(e) => self.last_message = Some(format!("复制失败: {}", e.message)),
        }
        cx.notify();
    }
}

impl Render for SqlExportModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let tokens = self.app_state.read(cx).tokens();
        let format_rows = [
            [
                (
                    ExportFormat::Csv,
                    "CSV",
                    ".csv",
                    IconName::FileText,
                    tokens.success,
                ),
                (
                    ExportFormat::Json,
                    "JSON",
                    ".json",
                    IconName::Braces,
                    tokens.data_json,
                ),
                (
                    ExportFormat::Sql,
                    "SQL INSERT",
                    ".sql",
                    IconName::FileCode,
                    tokens.primary,
                ),
            ],
            [
                (
                    ExportFormat::Xml,
                    "XML",
                    ".xml",
                    IconName::Code,
                    tokens.warning,
                ),
                (
                    ExportFormat::Markdown,
                    "Markdown",
                    ".md",
                    IconName::BookOpen,
                    tokens.object_view,
                ),
                (
                    ExportFormat::Xlsx,
                    "Excel",
                    ".xlsx",
                    IconName::Table2,
                    tokens.object_sequence,
                ),
            ],
        ];

        let format_grid = div()
            .flex()
            .flex_col()
            .gap(px(SPACE_SM))
            .children(format_rows.into_iter().map(|row_items| {
                div()
                    .flex()
                    .gap(px(SPACE_SM))
                    .children(row_items.into_iter().map(|(fmt, label, ext, icon, accent)| {
                        let active = self.format == fmt;
                        let (ic_fg, ic_bg, _) = tokens.badge_tint(accent);
                        let hover_bg = if active {
                            ThemeTokens::color(tokens.primary_soft)
                        } else {
                            ThemeTokens::color(tokens.surface_hover)
                        };
                        div()
                            .id(SharedString::from(format!("exp-fmt-{label}")))
                            .flex_1()
                            .min_w_0()
                            .h(px(40.0))
                            .px(px(SPACE_MD))
                            .rounded(ThemeTokens::radius_md())
                            .border_1()
                            .border_color(ThemeTokens::color(if active {
                                tokens.primary
                            } else {
                                tokens.border
                            }))
                            .bg(ThemeTokens::color(if active {
                                tokens.primary_soft
                            } else {
                                tokens.surface_subtle
                            }))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_XS))
                            .hover(move |s| s.bg(hover_bg))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.format = fmt;
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size(px(22.0))
                                            .rounded(ThemeTokens::radius_sm())
                                            .bg(ic_bg)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .flex_shrink_0()
                                            .child(
                                                Icon::new(icon)
                                                    .size(px(ICON_SM))
                                                    .text_color(ic_fg),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_2XS))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(if active {
                                                        gpui_kit::FontWeight::SEMIBOLD
                                                    } else {
                                                        gpui_kit::FontWeight::MEDIUM
                                                    })
                                                    .text_color(ThemeTokens::color(if active {
                                                        tokens.primary
                                                    } else {
                                                        tokens.text
                                                    }))
                                                    .child(label),
                                            ),
                                    ),
                            )
                            .child(if active {
                                Icon::new(IconName::Check)
                                    .size(px(ICON_XS))
                                    .flex_shrink_0()
                                    .text_color(ThemeTokens::color(tokens.primary))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_shrink_0()
                                    .font_family("monospace")
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(ext)
                                    .into_any_element()
                            })
                    }))
            }));

        let selected_count = self.selected_rows.len();
        let mut scope_control = segmented_trough(&tokens).w_full();
        if selected_count > 0 {
            scope_control = scope_control.child(
                segmented_text_item(
                    "exp-scope-selected",
                    format!("已选行 ({selected_count})"),
                    self.scope == SqlExportScope::SelectedRows,
                    false,
                    &tokens,
                )
                .flex_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.scope = SqlExportScope::SelectedRows;
                        cx.notify();
                    }),
                ),
            );
        }
        scope_control = scope_control
            .child(
                segmented_text_item(
                    "exp-scope-batch",
                    "当前已加载批次",
                    self.scope == SqlExportScope::LoadedBatch,
                    false,
                    &tokens,
                )
                .flex_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.scope = SqlExportScope::LoadedBatch;
                        cx.notify();
                    }),
                ),
            )
            .child(
                segmented_text_item(
                    "exp-scope-full",
                    "重新执行完整查询（最多 10 万行）",
                    self.scope == SqlExportScope::FullQuery,
                    false,
                    &tokens,
                )
                .flex_1()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.scope = SqlExportScope::FullQuery;
                        cx.notify();
                    }),
                ),
            );

        div()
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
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
                            .child(format_grid),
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
                            .child(scope_control),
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
                            .child(
                                segmented_trough(&tokens)
                                    .w_full()
                                    .child(
                                        segmented_text_item(
                                            "exp-csv-bom-on",
                                            "UTF-8 + BOM（Excel 兼容）",
                                            self.csv_bom,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.csv_bom = true;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        segmented_text_item(
                                            "exp-csv-bom-off",
                                            "纯 UTF-8（无 BOM）",
                                            !self.csv_bom,
                                            false,
                                            &tokens,
                                        )
                                        .flex_1()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.csv_bom = false;
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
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
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .children((self.format != ExportFormat::Xlsx).then(|| {
                                        Button::new("exp-copy")
                                            .secondary()
                                            .icon(IconName::Copy)
                                            .label("复制到剪贴板")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.copy_text_export(cx);
                                            }))
                                    }))
                                    .child(
                                        Button::new("exp-file")
                                            .primary()
                                            .icon(IconName::Download)
                                            .label("导出到文件")
                                            .loading(self.exporting)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.export_to_file(cx);
                                            })),
                                    ),
                            ),
                    ),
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
