use crate::runtime::{
    delete_scheduled_query, delete_schema_snapshot, delete_snapshot_target,
    ensure_production_confirmation, list_scheduled_queries, list_scheduled_query_runs,
    list_snapshot_targets, request_confirmation, run_on_tokio, update_weak,
};
use crate::select_item::PlainSelectItem;
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        select::{SearchableVec, Select, SelectEvent, SelectState},
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use zql_core::{DbType, ErrorCode, ExportFormat, ImportConflictMode, StatusKind, WorkspaceStatus};
use zql_ops::{
    AppServices, CancellationToken, DataDiffRequest, DataDiffResponse, DataSearchRequest,
    DataSearchResponse, DataTransferPreparedTask, DataTransferRequest, DataTransferResult,
    ScheduledQueryCreateRequest, SchemaDiffOptions, SchemaDiffRequest, SchemaDiffResponse,
    SchemaDriftResponse, SchemaExportResponse, preview_cron_schedule,
};
use zql_store::{
    ScheduledQueryRecord, ScheduledQueryRunRecord, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SqlFileExecutionRecord,
};
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ConnectionSelectOptions, FONT_MD, FONT_SM, ICON_SM,
    MGMT_CONTENT_MAX_W, PanelEmpty, ROW_LIST, ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XS, SegmentedControl, SegmentedOption, ThemeTokens, WorkbenchEvent,
    active_mono_font, callout_box, callout_row, centered_content, connection_select_trigger,
    control_well_bg, flat_row, form_cell, form_row, format_byte_size, group_header,
    inline_feedback_banner, inline_field, labeled_field, list_row, mono_code_badge, neutral_badge,
    null_pill, panel_toolbar, progress_bar, section_card, settings_card, table_head_strip,
    task_kind_badge, tinted_badge, type_chip, zql_icon_button,
};

const EXPORT_FORMAT_OPTIONS: &[(ExportFormat, &str)] = &[
    (ExportFormat::Csv, "CSV · 逗号分隔表格 (.csv)"),
    (ExportFormat::Json, "JSON · 结构化数组 (.json)"),
    (ExportFormat::Sql, "SQL · INSERT 脚本 (.sql)"),
    (ExportFormat::Xml, "XML · 标记文档 (.xml)"),
    (ExportFormat::Markdown, "Markdown · 文本表格 (.md)"),
    (ExportFormat::Xlsx, "Excel · 工作簿 (.xlsx)"),
];

const TZ_PRESET_OPTIONS: &[&str] = &[
    "Asia/Shanghai",
    "UTC",
    "Asia/Tokyo",
    "America/New_York",
    "Europe/London",
];

fn export_format_accent(raw: &str, tokens: &ThemeTokens) -> u32 {
    match raw.trim().to_ascii_uppercase().as_str() {
        "SQL" => tokens.code_keyword,
        "CSV" | "XLSX" => tokens.success,
        "JSON" => tokens.data_json,
        "XML" => tokens.object_trigger,
        "MARKDOWN" | "MD" => tokens.object_matview,
        _ => tokens.primary,
    }
}

fn export_run_status_pill(status: Option<&str>, tokens: &ThemeTokens) -> gpui_kit::Div {
    let raw = status.map(str::trim).filter(|s| !s.is_empty());
    let Some(s) = raw else {
        return neutral_badge("未运行", tokens);
    };
    match s.to_ascii_uppercase().as_str() {
        "SUCCESS" | "COMPLETED" | "OK" => tinted_badge("成功", tokens.success, tokens),
        "FAILED" | "ERROR" => tinted_badge("失败", tokens.danger, tokens),
        "RUNNING" => tinted_badge("执行中", tokens.primary, tokens),
        _ => neutral_badge(s.to_string(), tokens),
    }
}

fn truncate_diff_value(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn send_sql_to_workbench(
    app_state: &Entity<AppState>,
    conn_id: i64,
    schema: Option<String>,
    title: String,
    sql: String,
    cx: &mut gpui_kit::App,
) {
    app_state.update(cx, |s, cx| {
        s.close_management(cx);
        cx.emit(WorkbenchEvent::OpenSqlWithScript {
            connection_id: conn_id,
            schema,
            title,
            sql,
        });
    });
}

// ---------------------------------------------------------------------------
// 1. Schema Diff Panel (`ManagementSection::SchemaDiff`)
// ---------------------------------------------------------------------------

pub struct SchemaDiffPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    source_schema_input: Entity<InputState>,
    target_schema_input: Entity<InputState>,
    include_drops: bool,
    result: Option<SchemaDiffResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl SchemaDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            source_schema_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("留空使用源连接默认 Schema")),
            target_schema_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("留空使用目标连接默认 Schema")),
            include_drops: false,
            result: None,
            ddl_editor: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some("请选择源连接和目标连接。".into());
            cx.notify();
            return;
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let req = SchemaDiffRequest {
            source_connection_id: src,
            source_schema: opt(&self.source_schema_input),
            target_connection_id: dst,
            target_schema: opt(&self.target_schema_input),
            actor: Some("desktop".into()),
        };
        let options = SchemaDiffOptions {
            include_drops: self.include_drops,
            tables: None,
        };
        self.busy = true;
        self.error = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .schema_diff
                    .compare_with_options(&req, &options)
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let script = resp.migration_script.clone();
                        this.ddl_editor = if script.trim().is_empty() {
                            None
                        } else {
                            let db_type = this.target_conn_id.and_then(|id| {
                                this.app_state
                                    .read(cx)
                                    .connection_by_id(id)
                                    .map(|c| c.db_type)
                            });
                            Some(cx.new(|cx| {
                                zql_ui_shell::configure_sql_editor(
                                    EditorState::new(window, cx),
                                    db_type,
                                )
                                .line_number(true)
                                .default_value(script)
                            }))
                        };
                        this.result = Some(resp);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections, favorites) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "sd-src-conn",
            ConnectionSelectOptions::new(self.source_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let dst_picker = connection_select_trigger(
            "sd-dst-conn",
            ConnectionSelectOptions::new(self.target_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                entity.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let script_opt = self
            .result
            .as_ref()
            .map(|r| r.migration_script.clone())
            .filter(|s| !s.trim().is_empty());
        let dst_cid = self.target_conn_id.unwrap_or(0);

        div()
            .id("sd-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        Checkbox::new("sd-include-drops")
                                            .checked(self.include_drops)
                                            .label("包含删表 / 删列语句 (DROP，默认关闭)")
                                            .on_change(cx.listener(
                                                |this, checked: &bool, _, cx| {
                                                    this.include_drops = *checked;
                                                    cx.notify();
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when_some(script_opt, |d, script| {
                                                let copy_sql = script.clone();
                                                d.child(
                                                    Button::new("sd-copy-ddl")
                                                        .outline()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label("复制 DDL")
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    copy_sql.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("sd-send-sql")
                                                        .secondary()
                                                        .small()
                                                        .icon(IconName::FileCode)
                                                        .label("发送到 SQL 工作台")
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let sc = {
                                                                    let v = this
                                                                        .target_schema_input
                                                                        .read(cx)
                                                                        .value()
                                                                        .trim()
                                                                        .to_string();
                                                                    if v.is_empty() {
                                                                        None
                                                                    } else {
                                                                        Some(v)
                                                                    }
                                                                };
                                                                send_sql_to_workbench(
                                                                    &this.app_state,
                                                                    dst_cid,
                                                                    sc,
                                                                    "结构差异迁移 DDL".into(),
                                                                    script.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("sd-compare-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Play)
                                                    .label("开始结构对比")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.compare(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            // Symmetric 2-column Source vs Target grid
                            .child(
                                form_row()
                                    .child(labeled_field("源数据库连接 *", src_picker, None, &tokens))
                                    .child(labeled_field(
                                        "目标数据库连接 *",
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "源 Schema（可选）",
                                        Input::new(&self.source_schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "目标 Schema（可选）",
                                        Input::new(&self.target_schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .child(if let Some(res) = self.result.clone() {
                        let diff_items: Vec<_> = res
                            .items
                            .into_iter()
                            .filter(|i| i.status != "IDENTICAL")
                            .collect();
                        section_card(&tokens)
                            .child(group_header(
                                "结构差异结果",
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(tinted_badge(
                                            format!("新增 {}", res.added_tables),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            format!("修改 {}", res.modified_tables),
                                            tokens.warning,
                                            &tokens,
                                        ))
                                        .child(tinted_badge(
                                            format!("删除 {}", res.removed_tables),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .child(neutral_badge(
                                            format!("一致 {}", res.identical_tables),
                                            &tokens,
                                        ))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .when(!res.warnings.is_empty(), |d2| {
                                d2.child(
                                    callout_box(tokens.warning)
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    Icon::new(IconName::TriangleAlert)
                                                        .size(px(ICON_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.warning,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.warning,
                                                        ))
                                                        .child(format!(
                                                            "结构对比告警 ({})",
                                                            res.warnings.len()
                                                        )),
                                                ),
                                        )
                                        .children(res.warnings.iter().map(|w| {
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(format!("• {w}"))
                                        })),
                                )
                            })
                            .child(if diff_items.is_empty() {
                                PanelEmpty::render(
                                    IconName::CircleCheck,
                                    "源库与目标库表结构完全一致",
                                    Some(SharedString::from(format!(
                                        "共比对 {} 张表，未检测到表、列或索引差异",
                                        res.identical_tables
                                    ))),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_SM))
                                    .children(diff_items.into_iter().map(|item| {
                                        let (status_lbl, badge_fg, row_bg, rail_color) =
                                            match item.status.as_str() {
                                                "ADDED" | "ONLY_IN_SOURCE" => (
                                                    "新增表",
                                                    tokens.success,
                                                    tokens.diff_add_bg,
                                                    tokens.success,
                                                ),
                                                "REMOVED" | "ONLY_IN_TARGET" => (
                                                    "目标多余表",
                                                    tokens.danger,
                                                    tokens.diff_del_bg,
                                                    tokens.danger,
                                                ),
                                                _ => (
                                                    "结构变更",
                                                    tokens.warning,
                                                    tokens.row_update_bg,
                                                    tokens.warning,
                                                ),
                                            };
                                        div()
                                            .relative()
                                            .overflow_hidden()
                                            .min_h(px(ROW_LIST))
                                            .px(px(SPACE_LG))
                                            .py(px(SPACE_MD))
                                            .rounded(ThemeTokens::radius_md())
                                            .bg(ThemeTokens::color(row_bg))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .gap(px(SPACE_XS))
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left_0()
                                                    .top_0()
                                                    .bottom_0()
                                                    .w(px(2.5))
                                                    .bg(ThemeTokens::color(rail_color)),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(tinted_badge(
                                                        status_lbl, badge_fg, &tokens,
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::SEMIBOLD,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .truncate()
                                                            .child(item.table_name),
                                                    ),
                                            )
                                            .children(
                                                item.column_diffs
                                                    .into_iter()
                                                    .chain(item.index_diffs)
                                                    .map(|diff| {
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .child(format!("• {diff}"))
                                                    }),
                                            )
                                    }))
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        PanelEmpty::render(
                            IconName::Layers,
                            "选择源库与目标库后开始结构对比",
                            Some(
                                "支持跨连接或跨 Schema 比对表、列、主键与索引差异，并自动生成增量迁移 DDL"
                                    .into(),
                            ),
                            &tokens,
                        )
                        .into_any_element()
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header("迁移 DDL 脚本预览", None, None, &tokens))
                                .child(
                                    div().h(px(220.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 2. Schema Snapshots & Drift Panel (`ManagementSection::SchemaSnapshots`)
// ---------------------------------------------------------------------------

pub fn infer_default_snapshot_schema(state: &AppState) -> String {
    if let Some(sc) = state
        .explorer_schema
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sc.to_string();
    }
    if let Some(sc) = state
        .active_catalog()
        .and_then(|c| {
            c.active_schema
                .as_deref()
                .or_else(|| c.schemas.first().map(String::as_str))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return sc.to_string();
    }
    if let Some(conn) = state.active_connection() {
        if let Some(sc) = conn
            .default_schema
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return sc.to_string();
        }
        return match conn.db_type {
            DbType::Sqlite => "main".to_string(),
            DbType::SqlServer => "dbo".to_string(),
            DbType::PostgreSql => "public".to_string(),
            DbType::ClickHouse => "default".to_string(),
            _ => String::new(),
        };
    }
    String::new()
}

pub struct SchemaSnapshotsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    label_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    keep_input: Entity<InputState>,
    last_connection_id: Option<i64>,
    last_auto_schema: String,
    snapshots: Vec<SchemaSnapshotRecord>,
    targets: Vec<SchemaSnapshotTargetRecord>,
    compare_baseline_id: Option<i64>,
    compare_target_id: Option<i64>,
    drift: Option<SchemaDriftResponse>,
    drift_target_id: Option<i64>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl SchemaSnapshotsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_connection_id, default_sc) = {
            let state = app_state.read(cx);
            (state.active_connection_id, infer_default_snapshot_schema(state))
        };
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Schema / 数据库名称")
                    .default_value(default_sc.clone())
            }),
            label_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("例如 v1.2 发布前基线（可选）")
            }),
            cron_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("0 3 * * *").default_value("0 3 * * *")),
            tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Asia/Shanghai")
                    .default_value("Asia/Shanghai")
            }),
            keep_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("30").default_value("30")),
            last_connection_id,
            last_auto_schema: default_sc,
            snapshots: Vec::new(),
            targets: Vec::new(),
            compare_baseline_id: None,
            compare_target_id: None,
            drift: None,
            drift_target_id: None,
            busy: false,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        self.snapshots = self
            .services
            .ops
            .snapshots
            .timeline(cid, None, 100)
            .unwrap_or_default();
        self.targets = list_snapshot_targets(&self.services.store, cid).unwrap_or_default();
        cx.notify();
    }

    fn capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let schema = self.schema_input.read(cx).value().trim().to_string();
        let label = {
            let v = self.label_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .snapshots
                    .capture(cid, &schema, label.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok((cap, _)) => {
                        this.status_msg = Some((
                            true,
                            if cap.deduplicated {
                                format!(
                                    "结构未变化，已推进快照 #{} 最近观测时间 (last_seen_at)",
                                    cap.snapshot.id
                                )
                            } else {
                                format!(
                                    "已捕获新快照 #{}（{} 张表）",
                                    cap.snapshot.id, cap.snapshot.table_count
                                )
                            },
                        ));
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_target(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let schema = self.schema_input.read(cx).value().trim().to_string();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = {
            let v = self.tz_input.read(cx).value().trim().to_string();
            if v.is_empty() {
                "Asia/Shanghai".to_string()
            } else {
                v
            }
        };
        let keep = self
            .keep_input
            .read(cx)
            .value()
            .trim()
            .parse::<i32>()
            .unwrap_or(30);
        match self
            .services
            .ops
            .snapshots
            .save_target(cid, &schema, &cron, &tz, true, keep, "desktop")
        {
            Ok(_) => {
                self.status_msg =
                    Some((true, format!("已保存定时快照策略：{schema} ({cron} · {tz})")));
                self.reload(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn toggle_target_enabled(
        &mut self,
        target: &SchemaSnapshotTargetRecord,
        cx: &mut Context<Self>,
    ) {
        match self.services.ops.snapshots.save_target(
            target.connection_id,
            &target.schema_name,
            &target.cron,
            &target.schedule_zone,
            !target.enabled,
            target.keep_snapshots,
            "desktop",
        ) {
            Ok(updated) => {
                self.status_msg = Some((
                    true,
                    format!(
                        "已{}定时快照策略「{}」",
                        if updated.enabled { "启用" } else { "停用" },
                        updated.schema_name
                    ),
                ));
                self.reload(cx);
            }
            Err(err) => {
                self.status_msg = Some((false, err.message));
                cx.notify();
            }
        }
    }

    fn edit_target(
        &mut self,
        target: &SchemaSnapshotTargetRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schema_input.update(cx, |i, cx| {
            i.set_value(target.schema_name.clone(), window, cx);
        });
        self.cron_input
            .update(cx, |i, cx| i.set_value(target.cron.clone(), window, cx));
        self.tz_input.update(cx, |i, cx| {
            i.set_value(target.schedule_zone.clone(), window, cx);
        });
        self.keep_input.update(cx, |i, cx| {
            i.set_value(target.keep_snapshots.to_string(), window, cx);
        });
        self.status_msg = Some((
            true,
            format!(
                "已载入定时快照目标「{}」，修改后点击「保存定时策略」即可更新",
                target.schema_name
            ),
        ));
        cx.notify();
    }

    fn compare_drift(
        &mut self,
        baseline_id: i64,
        target_id: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        self.busy = true;
        self.drift = None;
        self.drift_target_id = target_id;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .snapshots
                    .drift_to(cid, baseline_id, target_id, "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(dr) => this.drift = Some(dr),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaSnapshotsPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, cid, inferred) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.active_connection_id,
                infer_default_snapshot_schema(state),
            )
        };
        let conn_changed = cid != self.last_connection_id;
        if conn_changed || (!inferred.is_empty() && inferred != self.last_auto_schema) {
            let cur = self.schema_input.read(cx).value().trim().to_string();
            if conn_changed || cur.is_empty() || cur == self.last_auto_schema {
                let next_val = inferred.clone();
                self.schema_input
                    .update(cx, |st, cx| st.set_value(next_val, window, cx));
            }
            self.last_connection_id = cid;
            self.last_auto_schema = inferred;
            if conn_changed {
                self.reload(cx);
            }
        }

        let entity = cx.entity().clone();
        let a_opt = self.compare_baseline_id;
        let b_opt = self.compare_target_id;
        let ab_ready = a_opt.is_some() && b_opt.is_some() && a_opt != b_opt;

        div()
            .id("snap-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped capture & comparison sub-category card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .min_w_0()
                                            .flex_wrap()
                                            .child(neutral_badge(
                                                format!("{} 份快照", self.snapshots.len()),
                                                &tokens,
                                            ))
                                            .child(neutral_badge(
                                                format!("{} 个定时策略", self.targets.len()),
                                                &tokens,
                                            ))
                                            .when_some(a_opt, |d, aid| {
                                                d.child(tinted_badge(
                                                    format!("基线 A: #{aid}"),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                            })
                                            .when_some(b_opt, |d, bid| {
                                                d.child(tinted_badge(
                                                    format!("目标 B: #{bid}"),
                                                    tokens.warning,
                                                    &tokens,
                                                ))
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when(ab_ready, |d| {
                                                let aid = a_opt.unwrap();
                                                let bid = b_opt.unwrap();
                                                d.child(
                                                    Button::new("snap-compare-ab")
                                                        .secondary()
                                                        .small()
                                                        .label("对比快照 A ↔ B")
                                                        .loading(self.busy)
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.compare_drift(
                                                                    aid,
                                                                    Some(bid),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("snap-refresh")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::RefreshCw)
                                                    .label("刷新")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.reload(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("snap-capture-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Save)
                                                    .label("捕获当前快照")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.capture(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "Schema / 数据库名称 *",
                                        Input::new(&self.schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "快照备注标签（可选）",
                                        Input::new(&self.label_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    // Scheduled baseline strategy section
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                "定时基线策略",
                                Some("按 Cron 周期自动采集结构快照并按 SHA-256 去重归档".into()),
                                Some(
                                    Button::new("snap-save-target")
                                        .secondary()
                                        .small()
                                        .icon(IconName::Clock)
                                        .label("保存定时策略")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.save_target(cx);
                                        }))
                                        .into_any_element(),
                                ),
                                &tokens,
                            ))
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "Cron 表达式",
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "调度时区",
                                        Input::new(&self.tz_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(
                                        div().w(px(140.0)).flex_shrink_0().child(labeled_field(
                                            "保留份数",
                                            Input::new(&self.keep_input).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                    ),
                            )
                            .when(!self.targets.is_empty(), |d| {
                                d.child(div().flex().flex_col().children(
                                    self.targets.iter().map(|t| {
                                        let tid = t.id;
                                        let t_edit = t.clone();
                                        let t_toggle = t.clone();
                                        let enabled = t.enabled;
                                        let ent_menu = entity.clone();
                                        list_row(("snap-tgt-row", tid as usize), false, &tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(if enabled {
                                                        tinted_badge("已启用", tokens.success, &tokens)
                                                    } else {
                                                        neutral_badge("已停用", &tokens)
                                                    })
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(t.schema_name.clone()),
                                                    )
                                                    .child(mono_code_badge(
                                                        format!(
                                                            "{} ({})",
                                                            t.cron, t.schedule_zone
                                                        ),
                                                        &tokens,
                                                    ))
                                                    .child(neutral_badge(
                                                        format!("最多保留 {} 份", t.keep_snapshots),
                                                        &tokens,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("snap-tedit", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label("编辑")
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.edit_target(
                                                                        &t_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("snap-tmore", tid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip("定时策略操作")
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let t1 = t_toggle.clone();
                                                                    menu.min_w(px(176.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    "停用定时策略"
                                                                                } else {
                                                                                    "启用定时策略"
                                                                                },
                                                                            )
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.toggle_target_enabled(&t1, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                "删除定时策略",
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            let _ = delete_snapshot_target(&this.services.store, tid);
                                                                                            this.reload(cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }),
                                ))
                            }),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .when_some(self.drift.clone(), |d, dr| {
                        let cmp_title = match self.drift_target_id {
                            Some(tid) => format!(
                                "双快照对比（基线 #{} ↔ 目标 #{} · 新增 {} / 修改 {} / 删除 {}）",
                                dr.baseline_id,
                                tid,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables
                            ),
                            None => format!(
                                "结构漂移诊断（基线 #{} ↔ 当前实时库 · 新增 {} / 修改 {} / 删除 {}）",
                                dr.baseline_id,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables
                            ),
                        };
                        let changed_tables: Vec<_> = dr
                            .diff
                            .items
                            .iter()
                            .filter(|t| t.status != "IDENTICAL")
                            .cloned()
                            .collect();
                        d.child(
                            callout_box(tokens.primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(cmp_title),
                                        )
                                        .child(
                                            Button::new("snap-close-drift")
                                                .ghost()
                                                .small()
                                                .label("收起")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.drift = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .children(changed_tables.into_iter().take(20).map(|t| {
                                    let (c, row_bg) = match t.status.as_str() {
                                        "ADDED" => (tokens.success, tokens.diff_add_bg),
                                        "REMOVED" => (tokens.danger, tokens.diff_del_bg),
                                        _ => (tokens.warning, tokens.row_update_bg),
                                    };
                                    div()
                                        .px(px(SPACE_MD))
                                        .py(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color(row_bg))
                                        .border_l_2()
                                        .border_color(ThemeTokens::color(c))
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .text_size(px(FONT_SM))
                                        .child(tinted_badge(t.status, c, &tokens))
                                        .child(
                                            div()
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(t.table_name),
                                        )
                                }))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(dr.audit_notice),
                                )
                                .children(dr.audit_events.into_iter().take(5).map(|ev| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "[{}] {} — {}",
                                            ev.created_at, ev.action, ev.actor
                                        ))
                                })),
                        )
                    })
                    // Snapshot timeline list (hairline list_row, restrained destructive delete in `...` menu)
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                format!("去重快照时间线 ({})", self.snapshots.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.snapshots.is_empty() {
                                PanelEmpty::render(
                                    IconName::Clock,
                                    "暂无结构快照记录",
                                    Some(
                                        "确认上方 Schema 名称后点击右上角「捕获当前快照」，即可保存去重结构基线并诊断漂移"
                                            .into(),
                                    ),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(self.snapshots.iter().map(|s| {
                                        let sid = s.id;
                                        let is_a = self.compare_baseline_id == Some(sid);
                                        let is_b = self.compare_target_id == Some(sid);
                                        let ent_menu = entity.clone();
                                        list_row(("snap-row", sid as usize), is_a || is_b, &tokens)
                                            .min_h(px(ROW_LIST_TWO_LINE))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .flex_wrap()
                                                            .child(tinted_badge(
                                                                format!("#{sid}"),
                                                                tokens.primary,
                                                                &tokens,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(s.schema_name.clone()),
                                                            )
                                                            .child(neutral_badge(
                                                                format!("{} 张表", s.table_count),
                                                                &tokens,
                                                            ))
                                                            .when_some(
                                                                s.label.clone().filter(|l| !l.is_empty()),
                                                                |d, lbl| {
                                                                    d.child(tinted_badge(
                                                                        lbl,
                                                                        tokens.success,
                                                                        &tokens,
                                                                    ))
                                                                },
                                                            )
                                                            .when(is_a, |d| {
                                                                d.child(tinted_badge(
                                                                    "基线 A",
                                                                    tokens.primary,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .when(is_b, |d| {
                                                                d.child(tinted_badge(
                                                                    "目标 B",
                                                                    tokens.warning,
                                                                    &tokens,
                                                                ))
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .truncate()
                                                            .child(format!(
                                                                "首次捕获：{} · 最近观测：{} · SHA-256：{}",
                                                                s.captured_at,
                                                                s.last_seen_at,
                                                                &s.checksum_sha256[..s
                                                                    .checksum_sha256
                                                                    .len()
                                                                    .min(12)]
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("snap-drift", sid as usize))
                                                            .secondary()
                                                            .small()
                                                            .label("与当前漂移")
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.compare_drift(
                                                                        sid, None, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("snap-more", sid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip("基线选择与管理")
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let e3 = ent_menu.clone();
                                                                    menu.min_w(px(184.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if is_a {
                                                                                    "取消基线 A"
                                                                                } else {
                                                                                    "设为对比基线 A"
                                                                                },
                                                                            )
                                                                            .checked(is_a)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.compare_baseline_id = if is_a { None } else { Some(sid) };
                                                                                            cx.notify();
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if is_b {
                                                                                    "取消目标 B"
                                                                                } else {
                                                                                    "设为对比目标 B"
                                                                                },
                                                                            )
                                                                            .checked(is_b)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.compare_target_id = if is_b { None } else { Some(sid) };
                                                                                            cx.notify();
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                "删除历史快照",
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e3.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            if let Err(e) = delete_schema_snapshot(&this.services.store, sid) {
                                                                                                this.status_msg = Some((false, e.message));
                                                                                            } else {
                                                                                                if this.compare_baseline_id == Some(sid) {
                                                                                                    this.compare_baseline_id = None;
                                                                                                }
                                                                                                if this.compare_target_id == Some(sid) {
                                                                                                    this.compare_target_id = None;
                                                                                                }
                                                                                                this.status_msg = Some((true, format!("已删除历史快照 #{sid}")));
                                                                                            }
                                                                                            this.reload(cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// 3. Data Diff Panel (`ManagementSection::DataDiff`)
// ---------------------------------------------------------------------------

pub struct DataDiffPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    include_delete: bool,
    kind_filter: Option<&'static str>,
    filtered_indices: Vec<usize>,
    changes_scroll_handle: UniformListScrollHandle,
    sync_script_expanded: bool,
    result: Option<DataDiffResponse>,
    sync_editor: Option<Entity<EditorState>>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            src_schema: cx.new(|cx| InputState::new(window, cx).placeholder("默认 Schema")),
            src_table: cx.new(|cx| InputState::new(window, cx).placeholder("例如 orders")),
            dst_schema: cx.new(|cx| InputState::new(window, cx).placeholder("默认 Schema")),
            dst_table: cx.new(|cx| InputState::new(window, cx).placeholder("例如 orders")),
            include_delete: false,
            kind_filter: None,
            filtered_indices: Vec::new(),
            changes_scroll_handle: UniformListScrollHandle::new(),
            sync_script_expanded: true,
            result: None,
            sync_editor: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn rebuild_filtered_indices(&mut self) {
        self.filtered_indices.clear();
        if let Some(res) = &self.result {
            self.filtered_indices.extend(
                res.changes
                    .iter()
                    .enumerate()
                    .filter(|(_, ch)| {
                        self.kind_filter
                            .is_none_or(|f| ch.kind.eq_ignore_ascii_case(f))
                    })
                    .map(|(ix, _)| ix),
            );
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some("请选择源连接和目标连接。".into());
            cx.notify();
            return;
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let st = self.src_table.read(cx).value().trim().to_string();
        let dt = self.dst_table.read(cx).value().trim().to_string();
        if st.is_empty() || dt.is_empty() {
            self.error = Some("请填写源表名和目标表名。".into());
            cx.notify();
            return;
        }
        let req = DataDiffRequest {
            source_connection_id: src,
            source_schema: opt(&self.src_schema),
            source_table: st,
            target_connection_id: dst,
            target_schema: opt(&self.dst_schema),
            target_table: dt,
            include_delete: self.include_delete,
            max_rows: Some(50_000),
            actor: Some("desktop".into()),
        };
        self.busy = true;
        self.error = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.ops.data_diff.compare_data(&req).await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let sql = resp.sync_script.clone();
                        this.sync_editor = if sql.trim().is_empty() {
                            None
                        } else {
                            let db_type = this.target_conn_id.and_then(|id| {
                                this.app_state
                                    .read(cx)
                                    .connection_by_id(id)
                                    .map(|c| c.db_type)
                            });
                            Some(cx.new(|cx| {
                                zql_ui_shell::configure_sql_editor(
                                    EditorState::new(window, cx),
                                    db_type,
                                )
                                .line_number(true)
                                .default_value(sql)
                            }))
                        };
                        this.result = Some(resp);
                        this.rebuild_filtered_indices();
                        this.changes_scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections, favorites) = {
            let st = self.app_state.read(cx);
            (
                st.tokens(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "dd-src-conn",
            ConnectionSelectOptions::new(self.source_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let ent_dst = entity.clone();
        let dst_picker = connection_select_trigger(
            "dd-dst-conn",
            ConnectionSelectOptions::new(self.target_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, _, cx| {
                ent_dst.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let sync_script_opt = self
            .result
            .as_ref()
            .map(|r| r.sync_script.clone())
            .filter(|s| !s.trim().is_empty());
        let dst_cid = self.target_conn_id.unwrap_or(0);

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            // Grouped Source vs Target data diff configuration card
            .child(
                settings_card(&tokens)
                    .flex_shrink_0()
                    .child(
                        panel_toolbar()
                            .pb(px(SPACE_SM))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .child(
                                Checkbox::new("dd-inc-del")
                                    .checked(self.include_delete)
                                    .label("同步脚本包含 DELETE 语句（默认关闭防误删）")
                                    .on_change(cx.listener(
                                        |this, checked: &bool, _, cx| {
                                            this.include_delete = *checked;
                                            cx.notify();
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_shrink_0()
                                    .when_some(sync_script_opt, |d, script| {
                                        d.child(
                                            Button::new("dd-send-sql")
                                                .secondary()
                                                .small()
                                                .icon(IconName::FileCode)
                                                .label("发送到 SQL 工作台")
                                                .on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        send_sql_to_workbench(
                                                            &this.app_state,
                                                            dst_cid,
                                                            None,
                                                            "数据差异同步脚本".into(),
                                                            script.clone(),
                                                            cx,
                                                        );
                                                    },
                                                )),
                                        )
                                    })
                                    .child(
                                        Button::new("dd-go")
                                            .primary()
                                            .small()
                                            .icon(IconName::Play)
                                            .label("开始数据对比")
                                            .loading(self.busy)
                                            .on_click(cx.listener(
                                                |this, _, window, cx| {
                                                    this.compare(window, cx);
                                                },
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        form_row()
                            .child(labeled_field("源数据库连接 *", src_picker, None, &tokens))
                            .child(labeled_field(
                                "目标数据库连接 *",
                                dst_picker,
                                None,
                                &tokens,
                            )),
                    )
                    .child(
                        form_row()
                            .child(
                                form_cell().child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div().w(px(156.0)).flex_shrink_0().child(
                                                labeled_field(
                                                    "源 Schema（可选）",
                                                    Input::new(&self.src_schema)
                                                        .into_any_element(),
                                                    None,
                                                    &tokens,
                                                ),
                                            ),
                                        )
                                        .child(labeled_field(
                                            "源表名 *",
                                            Input::new(&self.src_table).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            )
                            .child(
                                form_cell().child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_start()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div().w(px(156.0)).flex_shrink_0().child(
                                                labeled_field(
                                                    "目标 Schema（可选）",
                                                    Input::new(&self.dst_schema)
                                                        .into_any_element(),
                                                    None,
                                                    &tokens,
                                                ),
                                            ),
                                        )
                                        .child(labeled_field(
                                            "目标表名 *",
                                            Input::new(&self.dst_table).into_any_element(),
                                            None,
                                            &tokens,
                                        )),
                                ),
                            ),
                    ),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().flex_shrink_0().child(inline_feedback_banner(false, e, &tokens)))
            })
            .child(if let Some(res) = &self.result {
                let total_filtered = self.filtered_indices.len();
                let filter_options = [
                    (None, format!("全部 ({})", res.changes.len())),
                    (
                        Some("SOURCE_ONLY"),
                        format!("仅源表 ({})", res.source_only_count),
                    ),
                    (Some("MODIFIED"), format!("差异行 ({})", res.modified_count)),
                    (
                        Some("TARGET_ONLY"),
                        format!("仅目标 ({})", res.target_only_count),
                    ),
                ]
                .into_iter()
                .enumerate()
                .map(|(ix, (f_val, lbl))| {
                    let ent = entity.clone();
                    SegmentedOption::new(("dd-flt", ix), lbl)
                        .selected(self.kind_filter == f_val)
                        .on_select(move |_, cx| {
                            ent.update(cx, |this, cx| {
                                this.kind_filter = f_val;
                                this.rebuild_filtered_indices();
                                this.changes_scroll_handle
                                    .scroll_to_item(0, ScrollStrategy::Top);
                                cx.notify();
                            });
                        })
                });
                let filter_trough = SegmentedControl::new("dd-flt-ctrl")
                    .sm()
                    .items(filter_options);

                let key_cols_label = format!("主键 ({})", res.key_columns.join(", "));
                let truncated = res.truncated;
                let total_changes = res.changes.len();
                let warnings = res.warnings.clone();
                let skipped_columns = res.skipped_columns.clone();
                let identical_count = res.identical_count;

                section_card(&tokens)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_MD))
                            .flex_wrap()
                            .child(filter_trough)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(neutral_badge(
                                        format!("当前视图 {total_filtered} 条"),
                                        &tokens,
                                    ))
                                    .child(neutral_badge(
                                        format!("一致 {identical_count} 行"),
                                        &tokens,
                                    )),
                            ),
                    )
                    .when(truncated, |d2| {
                        d2.child(div().flex_shrink_0().child(callout_row(
                            IconName::TriangleAlert,
                            tokens.warning,
                            format!(
                                "差异结果已达单次展示阈值：已虚拟加载全部 {total_changes} 条明细与同步语句，上方计数为全量统计。"
                            ),
                        )))
                    })
                    .when(!warnings.is_empty(), |d2| {
                        d2.child(
                            callout_box(tokens.warning)
                                .flex_shrink_0()
                                .gap(px(SPACE_XS))
                                .children(warnings.iter().map(|w| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(format!("• {w}"))
                                })),
                        )
                    })
                    .when(!skipped_columns.is_empty(), |d2| {
                        d2.child(div().flex_shrink_0().child(callout_row(
                            IconName::Info,
                            tokens.warning,
                            format!(
                                "已跳过二进制/LOB 列：{}",
                                skipped_columns.join(", ")
                            ),
                        )))
                    })
                    .child(
                        div()
                            .flex_1()
                            .w_full()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(
                                table_head_strip(&tokens)
                                    .flex_shrink_0()
                                    .gap(px(SPACE_LG))
                                    .child(div().w(px(96.0)).flex_shrink_0().child("差异类型"))
                                    .child(
                                        div()
                                            .w(px(180.0))
                                            .flex_shrink_0()
                                            .truncate()
                                            .child(key_cols_label),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child("逐列值对比（源值 → 目标值，变更列高亮）"),
                                    ),
                            )
                            .child(if total_filtered == 0 {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(PanelEmpty::render(
                                        IconName::CircleCheck,
                                        "当前筛选条件下无差异行",
                                        Some("源表与目标表在所选维度的数据完全一致".into()),
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                let row_tokens = tokens.clone();
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(
                                        uniform_list(
                                            "dd-changes-list",
                                            total_filtered,
                                            cx.processor(move |this, range: std::ops::Range<usize>, _window, _cx| {
                                                let Some(res) = &this.result else {
                                                    return Vec::new();
                                                };
                                                let mut items = Vec::with_capacity(range.len());
                                                for row_ix in range {
                                                    let Some(&change_ix) =
                                                        this.filtered_indices.get(row_ix)
                                                    else {
                                                        continue;
                                                    };
                                                    let Some(ch) = res.changes.get(change_ix) else {
                                                        continue;
                                                    };
                                                    let (badge_txt, badge_color, row_bg) =
                                                        match ch.kind.as_str() {
                                                            "SOURCE_ONLY" => (
                                                                "仅源表",
                                                                row_tokens.success,
                                                                row_tokens.diff_add_bg,
                                                            ),
                                                            "TARGET_ONLY" => (
                                                                "仅目标",
                                                                row_tokens.danger,
                                                                row_tokens.diff_del_bg,
                                                            ),
                                                            _ => (
                                                                "已修改",
                                                                row_tokens.warning,
                                                                row_tokens.row_update_bg,
                                                            ),
                                                        };
                                                    let pk_text = ch
                                                        .key
                                                        .iter()
                                                        .map(|(k, v)| format!("{k}={v}"))
                                                        .collect::<Vec<_>>()
                                                        .join(", ");
                                                    let changed_set: HashSet<String> = ch
                                                        .changed_columns
                                                        .iter()
                                                        .map(|c| c.to_ascii_lowercase())
                                                        .collect();
                                                    let all_cols: &[String] =
                                                        if ch.kind == "MODIFIED"
                                                            && !ch.changed_columns.is_empty()
                                                        {
                                                            &ch.changed_columns
                                                        } else {
                                                            &res.compared_columns
                                                        };
                                                    let max_inline_cols = 5;
                                                    let extra_cols = all_cols
                                                        .len()
                                                        .saturating_sub(max_inline_cols);

                                                    items.push(
                                                        div()
                                                            .id(("dd-chg-row", row_ix))
                                                            .relative()
                                                            .w_full()
                                                            .h(px(ROW_LIST + SPACE_XS))
                                                            .overflow_hidden()
                                                            .px(px(SPACE_LG))
                                                            .bg(ThemeTokens::color(row_bg))
                                                            .border_b_1()
                                                            .border_color(ThemeTokens::color(
                                                                row_tokens.border_subtle,
                                                            ))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_LG))
                                                            .child(
                                                                div()
                                                                    .absolute()
                                                                    .left_0()
                                                                    .top_0()
                                                                    .bottom_0()
                                                                    .w(px(2.5))
                                                                    .bg(ThemeTokens::color(
                                                                        badge_color,
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(96.0))
                                                                    .flex_shrink_0()
                                                                    .child(tinted_badge(
                                                                        badge_txt,
                                                                        badge_color,
                                                                        &row_tokens,
                                                                    )),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w(px(180.0))
                                                                    .flex_shrink_0()
                                                                    .text_size(px(FONT_SM))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        row_tokens.text,
                                                                    ))
                                                                    .truncate()
                                                                    .child(pk_text),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .overflow_hidden()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(SPACE_SM))
                                                                    .children(
                                                                        all_cols
                                                                            .iter()
                                                                            .take(max_inline_cols)
                                                                            .map(|col| {
                                                                                let is_changed =
                                                                                    changed_set
                                                                                        .contains(
                                                                                            &col.to_ascii_lowercase(),
                                                                                        );
                                                                                let src_v = ch
                                                                                    .source_values
                                                                                    .as_ref()
                                                                                    .and_then(|m| {
                                                                                        m.get(col)
                                                                                    })
                                                                                    .map(|v| {
                                                                                        truncate_diff_value(
                                                                                            &v.to_string(),
                                                                                            28,
                                                                                        )
                                                                                    });
                                                                                let dst_v = ch
                                                                                    .target_values
                                                                                    .as_ref()
                                                                                    .and_then(|m| {
                                                                                        m.get(col)
                                                                                    })
                                                                                    .map(|v| {
                                                                                        truncate_diff_value(
                                                                                            &v.to_string(),
                                                                                            28,
                                                                                        )
                                                                                    });
                                                                                let chip_base = div()
                                                                                    .flex_shrink_0()
                                                                                    .px(px(SPACE_SM))
                                                                                    .py(px(SPACE_2XS))
                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                    .bg(control_well_bg(&row_tokens))
                                                                                    .border_1()
                                                                                    .border_color(ThemeTokens::color(
                                                                                        if is_changed {
                                                                                            row_tokens.border
                                                                                        } else {
                                                                                            row_tokens.border_subtle
                                                                                        },
                                                                                    ))
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap(px(SPACE_XS))
                                                                                    .whitespace_nowrap()
                                                                                    .text_size(px(FONT_SM));

                                                                                match (src_v, dst_v) {
                                                                                    (Some(s), Some(t)) if is_changed => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_del_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.danger))
                                                                                                    .child(s),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_muted))
                                                                                                    .child("→"),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_add_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.success))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (Some(s), None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_add_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.success))
                                                                                                    .child(s),
                                                                                            )
                                                                                    }
                                                                                    (None, Some(t)) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(row_tokens.diff_del_bg))
                                                                                                    .font_family(active_mono_font())
                                                                                                    .text_color(ThemeTokens::color(row_tokens.danger))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (None, None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(null_pill(false, &row_tokens))
                                                                                    }
                                                                                    (Some(s), Some(_)) => {
                                                                                        chip_base
                                                                                            .text_color(ThemeTokens::color(row_tokens.text_secondary))
                                                                                            .child(format!("{col}: {s}"))
                                                                                    }
                                                                                }
                                                                            }),
                                                                    )
                                                                    .when(extra_cols > 0, |d2| {
                                                                        d2.child(neutral_badge(
                                                                            format!("+{extra_cols} 列"),
                                                                            &row_tokens,
                                                                        ))
                                                                    }),
                                                            )
                                                            .into_any_element(),
                                                    );
                                                }
                                                items
                                            }),
                                        )
                                        .size_full()
                                        .track_scroll(&self.changes_scroll_handle),
                                    )
                                    .vertical_scrollbar(&self.changes_scroll_handle)
                                    .into_any_element()
                            }),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .child(PanelEmpty::render(
                        IconName::Table2,
                        "配置源表与目标表后执行主键哈希对比",
                        Some(
                            "支持跨数据库方言按主键比对新增、修改与缺失行，并一键生成同步 DML 脚本"
                                .into(),
                        ),
                        &tokens,
                    ))
                    .into_any_element()
            })
            .when_some(self.sync_editor.clone(), |d, ed| {
                let expanded = self.sync_script_expanded;
                d.child(
                    section_card(&tokens)
                        .flex_shrink_0()
                        .child(group_header(
                            "数据同步脚本预览",
                            None,
                            Some(
                                Button::new("dd-toggle-sync-script")
                                    .ghost()
                                    .small()
                                    .label(if expanded { "收起脚本" } else { "展开脚本" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_script_expanded = !this.sync_script_expanded;
                                        cx.notify();
                                    }))
                                    .into_any_element(),
                            ),
                            &tokens,
                        ))
                        .when(expanded, |card| {
                            card.child(
                                div().h(px(164.0)).child(
                                    Editor::new(&ed).h_full().bordered(true).readonly(true),
                                ),
                            )
                        }),
                )
            })
    }
}

// ---------------------------------------------------------------------------
// 4. Schema Export Panel (`ManagementSection::SchemaExport`)
// ---------------------------------------------------------------------------

pub struct SchemaExportPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    schema_input: Entity<InputState>,
    search_input: Entity<InputState>,
    type_filter: Option<String>,
    type_filter_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    candidates: Vec<(String, String)>, // (name, object_type)
    selected: HashSet<String>,
    result: Option<SchemaExportResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaExportPanelView {
    fn type_filter_items(
        candidates: &[(String, String)],
    ) -> Vec<PlainSelectItem<Option<String>>> {
        let mut available_types: Vec<String> =
            candidates.iter().map(|(_, ty)| ty.clone()).collect();
        available_types.sort();
        available_types.dedup();
        let mut items = Vec::with_capacity(available_types.len() + 1);
        items.push(PlainSelectItem::new(
            None,
            format!("全部类型 ({})", candidates.len()),
        ));
        for ty in available_types {
            items.push(PlainSelectItem::new(Some(ty.clone()), ty));
        }
        items
    }

    fn sync_type_filter_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::type_filter_items(&self.candidates);
        let cur = self.type_filter.clone();
        self.type_filter_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&cur, window, cx);
        });
    }

    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_sc = app_state.read(cx).explorer_schema.clone().unwrap_or_default();
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("过滤对象名...")
                .clean_on_escape()
        });
        let search_sub = cx.subscribe_in(&search_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let type_filter_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Self::type_filter_items(&[])),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let type_filter_sub = cx.subscribe_in(
            &type_filter_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(val)) = ev {
                    this.type_filter = val.clone();
                    cx.notify();
                }
            },
        );
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("默认 Schema")
                    .default_value(default_sc)
            }),
            search_input,
            type_filter: None,
            type_filter_select,
            candidates: Vec::new(),
            selected: HashSet::new(),
            result: None,
            ddl_editor: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![search_sub, type_filter_sub, app_state_sub],
        };
        view.load_candidates(window, cx);
        view
    }

    fn load_candidates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let objs = run_on_tokio(async move {
                services
                    .engine
                    .metadata
                    .list_all_objects(cid, sc.as_deref())
                    .await
                    .unwrap_or_default()
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.candidates = objs
                    .into_iter()
                    .map(|o| (o.name, o.object_type.to_ascii_uppercase()))
                    .collect();
                this.sync_type_filter_select(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let sc = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let sel: Option<Vec<String>> = if self.selected.is_empty() {
            None
        } else {
            Some(self.selected.iter().cloned().collect())
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services
                    .ops
                    .schema_export
                    .export_schema_ddl(cid, sc.as_deref(), sel.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(resp) => {
                        let script = resp.script.clone();
                        this.status_msg = Some((
                            true,
                            format!(
                                "已按外键拓扑序导出 {} 个对象（循环依赖组 {}）",
                                resp.items.len(),
                                resp.cycles.len()
                            ),
                        ));
                        let db_type = this
                            .app_state
                            .read(cx)
                            .connection_by_id(cid)
                            .map(|c| c.db_type);
                        this.ddl_editor = Some(cx.new(|cx| {
                            zql_ui_shell::configure_sql_editor(
                                EditorState::new(window, cx),
                                db_type,
                            )
                            .line_number(true)
                            .default_value(script)
                        }));
                        this.result = Some(resp);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for SchemaExportPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let cid = self.app_state.read(cx).active_connection_id.unwrap_or(0);
        let export_script_opt = self.result.as_ref().map(|r| r.script.clone());

        let kw = self.search_input.read(cx).value().trim().to_ascii_lowercase();
        let mut available_types: Vec<String> =
            self.candidates.iter().map(|(_, ty)| ty.clone()).collect();
        available_types.sort();
        available_types.dedup();

        let filtered: Vec<(String, String)> = self
            .candidates
            .iter()
            .filter(|(name, ty)| {
                let kw_ok = kw.is_empty() || name.to_ascii_lowercase().contains(&kw);
                let ty_ok = self
                    .type_filter
                    .as_ref()
                    .is_none_or(|f| ty.eq_ignore_ascii_case(f));
                kw_ok && ty_ok
            })
            .cloned()
            .collect();
        let filtered_names_all: Vec<String> = filtered.iter().map(|(n, _)| n.clone()).collect();
        let filtered_count = filtered.len();
        let total_count = self.candidates.len();
        let sel_count = self.selected.len();
        let entity = cx.entity().clone();

        div()
            .id("se-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Row 1: grouped CONTROL_SM panel_toolbar card
                    .child(
                        settings_card(&tokens).py(px(SPACE_MD)).child(
                            panel_toolbar()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .flex_wrap()
                                        .child(inline_field(
                                            "Schema",
                                            div()
                                                .w(px(148.0))
                                                .child(Input::new(&self.schema_input).small())
                                                .into_any_element(),
                                            &tokens,
                                        ))
                                    .child(
                                        Button::new("se-load-cands")
                                            .outline()
                                            .small()
                                            .icon(IconName::RefreshCw)
                                            .label("刷新对象")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.load_candidates(window, cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .w(px(176.0))
                                            .child(
                                                Input::new(&self.search_input)
                                                    .small()
                                                    .cleanable(true),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_shrink_0()
                                    .when_some(export_script_opt, |d, script| {
                                        let script_save = script.clone();
                                        d.child(
                                            Button::new("se-save-file")
                                                .outline()
                                                .small()
                                                .icon(IconName::Download)
                                                .label("另存为 .sql…")
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        let data = script_save.clone();
                                                        let sc_name = this
                                                            .schema_input
                                                            .read(cx)
                                                            .value()
                                                            .trim()
                                                            .to_string();
                                                        let suggested = if sc_name.is_empty() {
                                                            "schema-export.sql".to_string()
                                                        } else {
                                                            format!("{sc_name}-schema.sql")
                                                        };
                                                        let default_dir =
                                                            this.app_state
                                                                .read(cx)
                                                                .default_export_dir();
                                                        let rx = cx.prompt_for_new_path(
                                                            &default_dir,
                                                            Some(&suggested),
                                                        );
                                                        let weak = cx.entity().downgrade();
                                                        cx.spawn_in(window, async move |_, cx| {
                                                            let Ok(Ok(Some(path))) = rx.await
                                                            else {
                                                                return;
                                                            };
                                                            let res = run_on_tokio(async move {
                                                                if let Some(parent) = path.parent()
                                                                {
                                                                    let _ =
                                                                        tokio::fs::create_dir_all(
                                                                            parent,
                                                                        )
                                                                        .await;
                                                                }
                                                                tokio::fs::write(&path, data)
                                                                    .await
                                                                    .map(|_| path)
                                                            })
                                                            .await;
                                                            update_weak(
                                                                &weak,
                                                                cx,
                                                                |this, _, cx| {
                                                                    match res {
                                                                        Ok(p) => {
                                                                            let ps = p.display().to_string();
                                                                            let msg = format!("已保存至 {ps}");
                                                                            this.status_msg = Some((true, msg.clone()));
                                                                            this.app_state.update(cx, |s, cx| {
                                                                                s.remember_export_dir(&p, cx);
                                                                                s.push_notification(
                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                    "导出 Schema DDL",
                                                                                    msg,
                                                                                    Some(ps),
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        }
                                                                        Err(e) => {
                                                                            this.status_msg = Some((
                                                                                false,
                                                                                e.to_string(),
                                                                            ))
                                                                        }
                                                                    }
                                                                    cx.notify();
                                                                },
                                                            );
                                                        })
                                                        .detach();
                                                    },
                                                )),
                                        )
                                        .child(
                                            Button::new("se-open-sql")
                                                .secondary()
                                                .small()
                                                .icon(IconName::FileCode)
                                                .label("在 SQL 工作台打开")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    send_sql_to_workbench(
                                                        &this.app_state,
                                                        cid,
                                                        None,
                                                        "Schema 批量导出 DDL".into(),
                                                        script.clone(),
                                                        cx,
                                                    );
                                                })),
                                        )
                                    })
                                    .child(
                                        Button::new("se-export-btn")
                                            .primary()
                                            .small()
                                            .icon(IconName::Download)
                                            .label("生成拓扑序 DDL")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_export(window, cx);
                                            })),
                                    ),
                            ),
                        ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    // Candidate list section (hairline rows, NO nested subtle_card!)
                    .child(if self.candidates.is_empty() {
                        PanelEmpty::render(
                            IconName::Database,
                            "当前 Schema 暂无可导出对象",
                            Some(
                                "确认上方 Schema 名称后点击「刷新对象」即可加载表、视图与可编程对象"
                                    .into(),
                            ),
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        let type_selector: AnyElement = if available_types.len() <= 3 {
                            let ent_all = entity.clone();
                            let mut opts = Vec::with_capacity(available_types.len() + 1);
                            opts.push(
                                SegmentedOption::new("se-ty-all", format!("全部 ({total_count})"))
                                    .selected(self.type_filter.is_none())
                                    .on_select(move |window, cx| {
                                        ent_all.update(cx, |this, cx| {
                                            this.type_filter = None;
                                            this.sync_type_filter_select(window, cx);
                                            cx.notify();
                                        });
                                    }),
                            );
                            for (i, ty) in available_types.into_iter().enumerate() {
                                let active = self.type_filter.as_deref() == Some(ty.as_str());
                                let ty_click = ty.clone();
                                let ent = entity.clone();
                                opts.push(
                                    SegmentedOption::new(("se-ty", i), ty)
                                        .selected(active)
                                        .on_select(move |window, cx| {
                                            let next = ty_click.clone();
                                            ent.update(cx, |this, cx| {
                                                this.type_filter = Some(next);
                                                this.sync_type_filter_select(window, cx);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            SegmentedControl::new("se-ty-seg")
                                .sm()
                                .items(opts)
                                .into_any_element()
                        } else {
                            div()
                                .w(px(196.0))
                                .child(
                                    Select::new(&self.type_filter_select)
                                        .id("se-ty-select")
                                        .small()
                                        .menu_width(px(220.0)),
                                )
                                .into_any_element()
                        };

                        section_card(&tokens)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(type_selector)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_secondary,
                                                    ))
                                                    .child(format!(
                                                        "已选 {sel_count} / 匹配 {filtered_count}（不选默认导出全部）"
                                                    )),
                                            )
                                            .child(
                                                Button::new("se-sel-all")
                                                    .ghost()
                                                    .small()
                                                    .label("全选当前")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        for n in &filtered_names_all {
                                                            this.selected.insert(n.clone());
                                                        }
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("se-sel-clear")
                                                    .ghost()
                                                    .small()
                                                    .label("清空选择")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected.clear();
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .id("se-candidates-scroll")
                                    .max_h(px(230.0))
                                    .overflow_y_scrollbar()
                                    .child(div().flex().flex_col().children(
                                        filtered.into_iter().enumerate().map(|(i, (name, ty))| {
                                            let nm_row = name.clone();
                                            let nm_chk = name.clone();
                                            let sel = self.selected.contains(&name);
                                            list_row(("se-obj-row", i), sel, &tokens)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this.selected.remove(&nm_row) {
                                                        this.selected.insert(nm_row.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .min_w_0()
                                                        .flex_1()
                                                        .child(
                                                            Checkbox::new(("se-obj-chk", i))
                                                                .checked(sel)
                                                                .on_change(cx.listener(
                                                                    move |this,
                                                                          checked: &bool,
                                                                          _,
                                                                          cx| {
                                                                        if *checked {
                                                                            this.selected.insert(
                                                                                nm_chk.clone(),
                                                                            );
                                                                        } else {
                                                                            this.selected
                                                                                .remove(&nm_chk);
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(FONT_MD))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(name),
                                                        ),
                                                )
                                                .child(type_chip(ty, &tokens))
                                        }),
                                    )),
                            )
                            .into_any_element()
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header("导出拓扑序 DDL 预览", None, None, &tokens))
                                .child(
                                    div().h(px(240.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 5. Scheduled Exports Panel (`ManagementSection::ScheduledExports`)
// ---------------------------------------------------------------------------

pub struct ScheduledExportsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    editing_task_id: Option<i64>,
    task_enabled: bool,
    name_input: Entity<InputState>,
    cron_input: Entity<InputState>,
    tz_input: Entity<InputState>,
    format_select: Entity<SelectState<SearchableVec<PlainSelectItem<ExportFormat>>>>,
    tz_preset_select: Entity<SelectState<SearchableVec<PlainSelectItem<String>>>>,
    cron_preview: Vec<String>,
    sql_editor: Entity<EditorState>,
    format: ExportFormat,
    tasks: Vec<ScheduledQueryRecord>,
    runs: Vec<ScheduledQueryRunRecord>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl ScheduledExportsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let format_items: Vec<PlainSelectItem<ExportFormat>> = EXPORT_FORMAT_OPTIONS
            .iter()
            .map(|&(fmt, label)| PlainSelectItem::new(fmt, label))
            .collect();
        let format_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(format_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let format_sub = cx.subscribe_in(
            &format_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<ExportFormat>>>, _, cx| {
                if let SelectEvent::Confirm(Some(fmt)) = ev {
                    this.format = *fmt;
                    cx.notify();
                }
            },
        );

        let tz_items: Vec<PlainSelectItem<String>> = TZ_PRESET_OPTIONS
            .iter()
            .map(|&tz| PlainSelectItem::new(tz.to_string(), tz))
            .collect();
        let tz_preset_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(tz_items),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
        });
        let tz_sub = cx.subscribe_in(
            &tz_preset_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<String>>>, window, cx| {
                if let SelectEvent::Confirm(Some(tz)) = ev {
                    let val = tz.clone();
                    this.tz_input.update(cx, |inp, cx| {
                        inp.set_value(val, window, cx);
                    });
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            services,
            app_state,
            editing_task_id: None,
            task_enabled: true,
            name_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 每日订单汇总报表")),
            cron_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("0 8 * * *").default_value("0 8 * * *")),
            tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Asia/Shanghai")
                    .default_value("Asia/Shanghai")
            }),
            format_select,
            tz_preset_select,
            cron_preview: Vec::new(),
            sql_editor: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(true)
                    .default_value("SELECT * FROM orders LIMIT 1000")
            }),
            format: ExportFormat::Csv,
            tasks: Vec::new(),
            runs: Vec::new(),
            busy: false,
            status_msg: None,
            _subscriptions: vec![app_state_sub, format_sub, tz_sub],
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let cid = self.app_state.read(cx).active_connection_id;
        self.tasks = list_scheduled_queries(&self.services.store, cid).unwrap_or_default();
        self.runs = list_scheduled_query_runs(&self.services.store, None, 50).unwrap_or_default();
        cx.notify();
    }

    fn preview_cron(&mut self, cx: &mut Context<Self>) {
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = self.tz_input.read(cx).value().trim().to_string();
        match preview_cron_schedule(&cron, (!tz.is_empty()).then_some(tz.as_str()), 5) {
            Ok(runs) => {
                self.cron_preview = runs;
                self.status_msg = Some((true, "Cron 表达式有效，已计算最近 5 次触发时间".into()));
            }
            Err(e) => {
                self.cron_preview.clear();
                self.status_msg = Some((false, e.message));
            }
        }
        cx.notify();
    }

    fn begin_edit_task(
        &mut self,
        task: &ScheduledQueryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_task_id = Some(task.id);
        self.task_enabled = task.enabled;
        self.format = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        let fmt = self.format;
        self.format_select
            .update(cx, |s, cx| s.set_selected_value(&fmt, window, cx));
        self.tz_preset_select
            .update(cx, |s, cx| s.set_selected_value(&task.schedule_zone, window, cx));
        self.name_input
            .update(cx, |i, cx| i.set_value(task.name.clone(), window, cx));
        self.cron_input
            .update(cx, |i, cx| i.set_value(task.cron.clone(), window, cx));
        self.tz_input.update(cx, |i, cx| {
            i.set_value(task.schedule_zone.clone(), window, cx);
        });
        self.sql_editor
            .update(cx, |e, cx| e.set_value(task.sql_text.clone(), window, cx));
        self.status_msg = Some((true, format!("正在编辑定时导出「{}」", task.name)));
        cx.notify();
    }

    fn reset_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_task_id = None;
        self.task_enabled = true;
        self.format = ExportFormat::Csv;
        self.format_select
            .update(cx, |s, cx| s.set_selected_value(&ExportFormat::Csv, window, cx));
        self.name_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn toggle_task_enabled(
        &mut self,
        task: ScheduledQueryRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile = self
            .app_state
            .read(cx)
            .connection_by_id(task.connection_id)
            .cloned();
        let next_enabled = !task.enabled;
        let fmt = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!(
                    "{}定时导出任务 ({})",
                    if next_enabled { "启用" } else { "停用" },
                    task.name
                ),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };
            let tid = task.id;
            let res = run_on_tokio(async move {
                services.ops.scheduled_query.save(
                    Some(tid),
                    &ScheduledQueryCreateRequest {
                        connection_id: task.connection_id,
                        name: task.name,
                        sql_text: task.sql_text,
                        export_format: fmt,
                        cron: task.cron,
                        schedule_zone: Some(task.schedule_zone),
                        enabled: next_enabled,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    },
                )
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            format!(
                                "已{}定时导出「{}」",
                                if rec.enabled { "启用" } else { "停用" },
                                rec.name
                            ),
                        ));
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let name = self.name_input.read(cx).value().trim().to_string();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = {
            let v = self.tz_input.read(cx).value().trim().to_string();
            if v.is_empty() { "UTC".to_string() } else { v }
        };
        let sql_text = self.sql_editor.read(cx).value().trim().to_string();
        if name.is_empty() || sql_text.is_empty() {
            self.status_msg = Some((false, "任务名称和只读 SELECT 语句不能为空。".into()));
            cx.notify();
            return;
        }
        if let Err(e) = preview_cron_schedule(&cron, Some(&tz), 1) {
            self.status_msg = Some((false, e.message));
            cx.notify();
            return;
        }
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();
        let format = self.format;
        let editing_id = self.editing_task_id;
        let enabled = self.task_enabled;
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!(
                    "{}定时导出任务 ({name})",
                    if editing_id.is_some() { "更新" } else { "创建" }
                ),
                Some("生产环境定时导出需在保存时完成名称确认。".into()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };

            let res = run_on_tokio(async move {
                services.ops.scheduled_query.save(
                    editing_id,
                    &ScheduledQueryCreateRequest {
                        connection_id: cid,
                        name,
                        sql_text,
                        export_format: format,
                        cron,
                        schedule_zone: Some(tz),
                        enabled,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    },
                )
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                match res {
                    Ok(rec) => {
                        let verb = if editing_id.is_some() {
                            "已更新"
                        } else {
                            "已创建"
                        };
                        this.status_msg = Some((true, format!("{verb}定时导出「{}」", rec.name)));
                        this.reset_form(window, cx);
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_now(&mut self, task: ScheduledQueryRecord, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services.ops.scheduled_query.run_now(&task, "desktop").await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(run) => {
                        this.status_msg = Some((
                            run.status == "SUCCESS",
                            format!(
                                "导出完成：{}（{}）",
                                run.file_path.as_deref().unwrap_or("-"),
                                run.status
                            ),
                        ));
                        this.reload(cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ScheduledExportsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let entity = cx.entity().clone();

        let fmt_dropdown = Select::new(&self.format_select)
            .id("sq-fmt-select")
            .menu_width(px(260.0));

        let tz_dropdown = div().w(px(148.0)).flex_shrink_0().child(
            Select::new(&self.tz_preset_select)
                .id("sq-tz-preset")
                .placeholder("常用时区")
                .menu_width(px(196.0)),
        );

        div()
            .id("sq-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped scheduled query export configuration card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(if self.editing_task_id.is_some() {
                                                "正在编辑定时导出任务（仅允许只读 SELECT 查询）"
                                                    .to_string()
                                            } else {
                                                format!(
                                                    "共 {} 个定时任务 · 单任务自动保留最近 30 份导出产物",
                                                    self.tasks.len()
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when(self.editing_task_id.is_some(), |d| {
                                                d.child(
                                                    Button::new("sq-cancel-edit")
                                                        .ghost()
                                                        .small()
                                                        .label("取消编辑")
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.reset_form(window, cx);
                                                            },
                                                        )),
                                                )
                                            })
                                            .child(
                                                Button::new("sq-cron-preview")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::Clock)
                                                    .label("Cron 预览")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.preview_cron(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("sq-create")
                                                    .primary()
                                                    .small()
                                                    .icon(if self.editing_task_id.is_some() {
                                                        IconName::Save
                                                    } else {
                                                        IconName::Plus
                                                    })
                                                    .label(if self.editing_task_id.is_some() {
                                                        "更新定时导出"
                                                    } else {
                                                        "创建定时导出"
                                                    })
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.save_task(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "任务名称 *",
                                        Input::new(&self.name_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "导出文件格式",
                                        fmt_dropdown.into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "Cron 调度表达式 *",
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "调度时区",
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child(Input::new(&self.tz_input)),
                                            )
                                            .child(tz_dropdown)
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .when(!self.cron_preview.is_empty(), |d| {
                                d.child(callout_row(
                                    IconName::Clock,
                                    tokens.primary,
                                    format!("后续 5 次触发：{}", self.cron_preview.join("  ·  ")),
                                ))
                            })
                            .child(labeled_field(
                                "只读查询 SQL (SELECT) *",
                                div()
                                    .h(px(108.0))
                                    .child(Editor::new(&self.sql_editor).h_full().bordered(true))
                                    .into_any_element(),
                                None,
                                &tokens,
                            )),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    // Tasks list
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                format!("定时导出任务 ({})", self.tasks.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.tasks.is_empty() {
                                PanelEmpty::render(
                                    IconName::Clock,
                                    "暂无定时查询导出任务",
                                    Some(
                                        "配置上方 Cron 周期、导出格式与只读查询后点击右上角「创建定时导出」"
                                            .into(),
                                    ),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(self.tasks.iter().map(|t| {
                                        let tid = t.id;
                                        let task_run = t.clone();
                                        let task_edit = t.clone();
                                        let task_toggle = t.clone();
                                        let enabled = t.enabled;
                                        let ent_menu = entity.clone();
                                        list_row(("sq-task-row", tid as usize), false, &tokens)
                                            .min_h(px(ROW_LIST_TWO_LINE))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(t.name.clone()),
                                                            )
                                                            .child(if enabled {
                                                                tinted_badge(
                                                                    "已启用",
                                                                    tokens.success,
                                                                    &tokens,
                                                                )
                                                            } else {
                                                                neutral_badge("已停用", &tokens)
                                                            })
                                                            .child(tinted_badge(
                                                                t.export_format.to_uppercase(),
                                                                export_format_accent(
                                                                    &t.export_format,
                                                                    &tokens,
                                                                ),
                                                                &tokens,
                                                            ))
                                                            .child(export_run_status_pill(
                                                                t.last_status.as_deref(),
                                                                &tokens,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .min_w_0()
                                                            .child(mono_code_badge(
                                                                format!(
                                                                    "{} ({})",
                                                                    t.cron, t.schedule_zone
                                                                ),
                                                                &tokens,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .font_family(active_mono_font())
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_secondary,
                                                                    ))
                                                                    .child(t.sql_text.clone()),
                                                            ),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("sq-run", tid as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::Play)
                                                            .label("立即执行")
                                                            .loading(self.busy)
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.run_now(
                                                                        task_run.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("sq-edit", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Pencil)
                                                            .label("编辑")
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.begin_edit_task(
                                                                        &task_edit, window, cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        zql_icon_button(
                                                            ("sq-more", tid as usize),
                                                            IconName::Ellipsis,
                                                        )
                                                        .tooltip("定时任务操作")
                                                        .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let t1 = task_toggle.clone();
                                                                    menu.min_w(px(168.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    "停用定时任务"
                                                                                } else {
                                                                                    "启用定时任务"
                                                                                },
                                                                            )
                                                                            .on_click(
                                                                                move |_, window, cx| {
                                                                                    e1.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            this.toggle_task_enabled(t1.clone(), window, cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                        .separator()
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                "删除定时任务",
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e2.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            let _ = delete_scheduled_query(&this.services.store, tid);
                                                                                            this.reload(cx);
                                                                                        },
                                                                                    );
                                                                                },
                                                                            ),
                                                                        )
                                                                },
                                                            ),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    )
                    .when(!self.runs.is_empty(), |d| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    format!("最近导出产物 ({})", self.runs.len()),
                                    None,
                                    None,
                                    &tokens,
                                ))
                                .children(self.runs.iter().take(15).map(|r| {
                                    let fp = r.file_path.clone().unwrap_or_default();
                                    let has_file = !fp.is_empty();
                                    let fp_copy = fp.clone();
                                    let fp_open = fp.clone();
                                    let fp_save = fp.clone();
                                    let fname_save = r
                                        .file_name
                                        .clone()
                                        .unwrap_or_else(|| "scheduled-export.dat".into());
                                    flat_row(&tokens)
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(r.task_name.clone()),
                                                )
                                                .child(export_run_status_pill(
                                                    Some(&r.status),
                                                    &tokens,
                                                ))
                                                .child(neutral_badge(
                                                    format_byte_size(
                                                        r.file_size.unwrap_or(0).max(0) as u64,
                                                    ),
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .flex_1()
                                                        .truncate()
                                                        .font_family(active_mono_font())
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(fp),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .flex_shrink_0()
                                                .when(has_file, |d2| {
                                                    d2.child(
                                                        Button::new(("sqr-open", r.id as usize))
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::ExternalLink)
                                                            .label("打开文件")
                                                            .on_click(move |_, _, cx| {
                                                                cx.open_with_system(&PathBuf::from(
                                                                    &fp_open,
                                                                ));
                                                            }),
                                                    )
                                                    .child(
                                                        Button::new(("sqr-save", r.id as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Download)
                                                            .label("下载另存")
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    let src =
                                                                        PathBuf::from(&fp_save);
                                                                    let default_dir = this
                                                                        .app_state
                                                                        .read(cx)
                                                                        .default_export_dir();
                                                                    let rx =
                                                                        cx.prompt_for_new_path(
                                                                            &default_dir,
                                                                            Some(&fname_save),
                                                                        );
                                                                    let weak =
                                                                        cx.entity().downgrade();
                                                                    cx.spawn_in(
                                                                        window,
                                                                        async move |_, cx| {
                                                                            let Ok(Ok(Some(dst))) =
                                                                                rx.await
                                                                            else {
                                                                                return;
                                                                            };
                                                                            let res = run_on_tokio(
                                                                                async move {
                                                                                    tokio::fs::copy(
                                                                                        &src, &dst,
                                                                                    )
                                                                                    .await
                                                                                    .map(|_| dst)
                                                                                },
                                                                            )
                                                                            .await;
                                                                            update_weak(
                                                                                &weak,
                                                                                cx,
                                                                                |this, _, cx| {
                                                                                    match res {
                                                                                        Ok(p) => {
                                                                                            let ps = p.display().to_string();
                                                                                            let msg = format!("已下载保存至 {ps}");
                                                                                            this.status_msg = Some((true, msg.clone()));
                                                                                            this.app_state.update(cx, |s, cx| {
                                                                                                s.remember_export_dir(&p, cx);
                                                                                                s.push_notification(
                                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                                    "下载导出产物",
                                                                                                    msg,
                                                                                                    Some(ps),
                                                                                                    cx,
                                                                                                );
                                                                                            });
                                                                                        }
                                                                                        Err(e) => {
                                                                                            this.status_msg = Some((
                                                                                                false,
                                                                                                format!(
                                                                                                    "保存失败：{e}"
                                                                                                ),
                                                                                            ))
                                                                                        }
                                                                                    }
                                                                                    cx.notify();
                                                                                },
                                                                            );
                                                                        },
                                                                    )
                                                                    .detach();
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    zql_icon_button(
                                                        ("sqr-cp", r.id as usize),
                                                        IconName::Copy,
                                                    )
                                                    .tooltip("复制产物路径")
                                                    .on_click(move |_, _, cx| {
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                fp_copy.clone(),
                                                            ),
                                                        );
                                                    }),
                                                ),
                                        )
                                })),
                        )
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 6. Data Transfer Panel (`ManagementSection::DataTransfer`)
// ---------------------------------------------------------------------------

pub struct DataTransferPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    source_conn_id: Option<i64>,
    target_conn_id: Option<i64>,
    use_sql_source: bool,
    src_schema: Entity<InputState>,
    src_table: Entity<InputState>,
    src_sql: Entity<EditorState>,
    dst_schema: Entity<InputState>,
    dst_table: Entity<InputState>,
    src_schemas: Vec<String>,
    src_tables: Vec<String>,
    dst_schemas: Vec<String>,
    dst_tables: Vec<String>,
    conflict_mode: ImportConflictMode,
    prepared_task: Option<DataTransferPreparedTask>,
    execution_result: Option<SqlFileExecutionRecord>,
    result: Option<DataTransferResult>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataTransferPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            use_sql_source: false,
            src_schema: cx.new(|cx| InputState::new(window, cx).placeholder("留空使用默认 Schema")),
            src_table: cx.new(|cx| InputState::new(window, cx).placeholder("输入或从右侧选表")),
            src_sql: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(true)
                    .default_value("SELECT * FROM orders")
            }),
            dst_schema: cx.new(|cx| InputState::new(window, cx).placeholder("留空使用默认 Schema")),
            dst_table: cx.new(|cx| InputState::new(window, cx).placeholder("输入或从右侧选表")),
            src_schemas: Vec::new(),
            src_tables: Vec::new(),
            dst_schemas: Vec::new(),
            dst_tables: Vec::new(),
            conflict_mode: ImportConflictMode::Insert,
            prepared_task: None,
            execution_result: None,
            result: None,
            busy: false,
            error: None,
            _app_state_sub,
        };
        if let Some(cid) = active {
            view.load_metadata(true, cid, None, window, cx);
            view.load_metadata(false, cid, None, window, cx);
        }
        view
    }

    fn load_metadata(
        &mut self,
        is_source: bool,
        conn_id: i64,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let (schemas, tables) = run_on_tokio(async move {
                let schemas = services
                    .engine
                    .metadata
                    .list_namespaces(conn_id)
                    .await
                    .unwrap_or_default();
                let eff_sc = schema
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| schemas.first().cloned());
                let objs = services
                    .engine
                    .metadata
                    .list_all_objects(conn_id, eff_sc.as_deref())
                    .await
                    .unwrap_or_default();
                let tables = objs
                    .into_iter()
                    .filter(|o| {
                        o.object_type.eq_ignore_ascii_case("TABLE")
                            || o.object_type.eq_ignore_ascii_case("VIEW")
                    })
                    .map(|o| o.name)
                    .collect::<Vec<_>>();
                (schemas, tables)
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                if is_source && this.source_conn_id == Some(conn_id) {
                    this.src_schemas = schemas;
                    this.src_tables = tables;
                } else if !is_source && this.target_conn_id == Some(conn_id) {
                    this.dst_schemas = schemas;
                    this.dst_tables = tables;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn build_request(&self, cx: &Context<Self>) -> Result<DataTransferRequest, String> {
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            return Err("请选择源连接和目标连接。".into());
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let dst_table = self.dst_table.read(cx).value().trim().to_string();
        if dst_table.is_empty() {
            return Err("目标表名不能为空。".into());
        }
        let source_table = if self.use_sql_source {
            None
        } else {
            opt(&self.src_table)
        };
        let source_sql = if self.use_sql_source {
            let s = self.src_sql.read(cx).value().trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        } else {
            None
        };
        Ok(DataTransferRequest {
            source_connection_id: src,
            source_schema: opt(&self.src_schema),
            source_table,
            source_sql,
            target_connection_id: dst,
            target_schema: opt(&self.dst_schema),
            target_table: dst_table,
            conflict_mode: self.conflict_mode,
            source_production_confirmation: None,
            target_production_confirmation: None,
            actor: Some("desktop".into()),
        })
    }

    fn prepare_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let src_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.source_connection_id)
            .cloned();
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.target_connection_id)
            .cloned();

        self.busy = true;
        self.error = None;
        self.prepared_task = None;
        self.execution_result = None;
        self.result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        let dst_table = req.target_table.clone();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                "跨连接数据传输（准备脚本 — 读取生产源库）".to_string(),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };
            let dst_prod_confirm = match ensure_production_confirmation(
                app_state,
                dst_profile,
                format!("跨连接数据传输（准备脚本 → {dst_table}）"),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };
            req.source_production_confirmation = src_prod_confirm;
            req.target_production_confirmation = dst_prod_confirm;

            let res =
                run_on_tokio(async move { services.ops.data_transfer.prepare_transfer(&req).await })
                    .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(prep) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: format!(
                                        "传输脚本已准备就绪（任务 #{}，暂存 {} 行），可确认后启动后台执行",
                                        prep.execution.id, prep.rows_staged
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.prepared_task = Some(prep);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_prepared(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prep) = self.prepared_task.clone() else {
            return;
        };
        let exec_id = prep.execution.id;
        let dst_conn_id = prep.execution.connection_id;
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(dst_conn_id)
            .cloned();
        let dst_name = dst_profile
            .as_ref()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("conn#{dst_conn_id}"));

        self.busy = true;
        self.error = None;
        self.execution_result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                dst_profile,
                format!("执行跨连接传输脚本（任务 #{exec_id}）"),
                Some(format!(
                    "即将流式执行已落盘传输脚本 {}。",
                    prep.execution.file_name
                )),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };

            let svc_first = services.clone();
            let prod_first = prod_confirm.clone();
            let first_res = run_on_tokio(async move {
                svc_first
                    .ops
                    .sql_file
                    .execute_existing(exec_id, prod_first.as_deref(), false, Some("desktop"))
                    .await
            })
            .await;

            let res = match first_res {
                Err(err) if err.code == ErrorCode::UnscopedMutationConfirmationRequired => {
                    let confirmed = request_confirmation(
                        app_state.clone(),
                        ConfirmationPrompt::UnscopedMutation {
                            connection_name: dst_name,
                            statements: if err.statements.is_empty() {
                                vec![err.message.clone()]
                            } else {
                                err.statements.clone()
                            },
                        },
                        cx,
                    )
                    .await;
                    if confirmed.is_some() {
                        run_on_tokio(async move {
                            services
                                .ops
                                .sql_file
                                .execute_existing(
                                    exec_id,
                                    prod_confirm.as_deref(),
                                    true,
                                    Some("desktop"),
                                )
                                .await
                        })
                        .await
                    } else {
                        update_weak(&weak, cx, |this, _, cx| {
                            this.busy = false;
                            cx.notify();
                        });
                        return;
                    }
                }
                other => other,
            };

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(rec) => {
                        let ok = rec.status == "SUCCESS";
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: if ok {
                                        StatusKind::Success
                                    } else {
                                        StatusKind::Error
                                    },
                                    text: format!(
                                        "两阶段传输任务 #{} 完成（{}）：已执行 {} 条语句",
                                        rec.id, rec.status, rec.statement_done
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.execution_result = Some(rec);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut req = match self.build_request(cx) {
            Ok(r) => r,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let src_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.source_connection_id)
            .cloned();
        let dst_profile = self
            .app_state
            .read(cx)
            .connection_by_id(req.target_connection_id)
            .cloned();
        let dst_table = req.target_table.clone();

        self.busy = true;
        self.error = None;
        self.result = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let src_prod_confirm = match ensure_production_confirmation(
                app_state.clone(),
                src_profile,
                "跨连接数据传输（读取生产源库）".to_string(),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };
            let dst_prod_confirm = match ensure_production_confirmation(
                app_state,
                dst_profile,
                format!("跨连接数据传输 → {dst_table}"),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        cx.notify();
                    });
                    return;
                }
            };
            req.source_production_confirmation = src_prod_confirm;
            req.target_production_confirmation = dst_prod_confirm;

            let res =
                run_on_tokio(async move { services.ops.data_transfer.transfer(&req).await }).await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(r) => this.result = Some(r),
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataTransferPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prepared_op_id = self
            .prepared_task
            .as_ref()
            .map(|p| format!("sqlfile:{}", p.execution.id));
        let (tokens, connections, favorites, active_transfer) = {
            let st = self.app_state.read(cx);
            let active_op = st
                .active_operations
                .tasks
                .iter()
                .find(|t| {
                    t.kind == "DATA_TRANSFER"
                        || prepared_op_id
                            .as_deref()
                            .is_some_and(|op| t.task_id == op)
                })
                .cloned();
            (
                st.tokens(),
                st.connections.clone(),
                st.favorite_connection_ids.clone(),
                active_op,
            )
        };
        let entity = cx.entity().clone();
        let ent_src = entity.clone();
        let src_picker = connection_select_trigger(
            "dt-src-conn",
            ConnectionSelectOptions::new(self.source_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, window, cx| {
                ent_src.update(cx, |this, cx| {
                    this.source_conn_id = Some(id);
                    this.load_metadata(true, id, None, window, cx);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
        let ent_dst = entity.clone();
        let dst_picker = connection_select_trigger(
            "dt-dst-conn",
            ConnectionSelectOptions::new(self.target_conn_id, &connections).favorites(&favorites),
            &tokens,
            Rc::new(move |id, window, cx| {
                ent_dst.update(cx, |this, cx| {
                    this.target_conn_id = Some(id);
                    this.load_metadata(false, id, None, window, cx);
                    cx.notify();
                });
            }),
        )
        .into_any_element();

        let src_schemas_menu = self.src_schemas.clone();
        let src_tables_menu = self.src_tables.clone();
        let dst_schemas_menu = self.dst_schemas.clone();
        let dst_tables_menu = self.dst_tables.clone();
        let cur_src_sc = self.src_schema.read(cx).value().trim().to_string();
        let cur_src_tbl = self.src_table.read(cx).value().trim().to_string();
        let cur_dst_sc = self.dst_schema.read(cx).value().trim().to_string();
        let cur_dst_tbl = self.dst_table.read(cx).value().trim().to_string();
        let ent_src_sc = entity.clone();
        let ent_src_tbl = entity.clone();
        let ent_dst_sc = entity.clone();
        let ent_dst_tbl = entity.clone();
        let src_cid_opt = self.source_conn_id;
        let dst_cid_opt = self.target_conn_id;

        // Ensure strictly single `.primary()` across the view: when Stage 1 prepared task is ready
        // and waiting for Stage 2 execution, Stage 2 becomes the sole `.primary()`.
        let stage2_pending = self.prepared_task.as_ref().is_some_and(|prep| {
            !self
                .execution_result
                .as_ref()
                .is_some_and(|r| r.id == prep.execution.id)
        });

        let source_object_cell = if self.use_sql_source {
            form_cell().child(labeled_field(
                "自定义源查询 SQL (SELECT) *",
                div()
                    .h(px(136.0))
                    .child(Editor::new(&self.src_sql).h_full().bordered(true))
                    .into_any_element(),
                None,
                &tokens,
            ))
        } else {
            form_cell()
                .gap(px(SPACE_LG))
                .child(labeled_field(
                    "源 Schema（可选）",
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.src_schema)))
                        .child(
                            Button::new("dt-src-sc-pick")
                                .outline()
                                .icon(IconName::ChevronDown)
                                .tooltip("选择源 Schema")
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu =
                                        menu.min_w(px(180.0)).max_h(px(260.0)).scrollable(true);
                                    if src_schemas_menu.is_empty() {
                                        menu = menu
                                            .item(PopupMenuItem::new("暂无 Schema").disabled(true));
                                    } else {
                                        for sc in &src_schemas_menu {
                                            let sc_v = sc.clone();
                                            let checked = cur_src_sc.eq_ignore_ascii_case(sc);
                                            let ent = ent_src_sc.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(sc.clone())
                                                    .checked(checked)
                                                    .on_click(
                                                    move |_, window, cx| {
                                                        ent.update(cx, |this, cx| {
                                                            this.src_schema.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    sc_v.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                            if let Some(cid) = src_cid_opt {
                                                                this.load_metadata(
                                                                    true,
                                                                    cid,
                                                                    Some(sc_v.clone()),
                                                                    window,
                                                                    cx,
                                                                );
                                                            }
                                                        });
                                                    },
                                                ),
                                            );
                                        }
                                    }
                                    menu
                                }),
                        )
                        .into_any_element(),
                    None,
                    &tokens,
                ))
                .child(labeled_field(
                    "源表名 *",
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(div().flex_1().min_w_0().child(Input::new(&self.src_table)))
                        .child(
                            Button::new("dt-src-tbl-pick")
                                .outline()
                                .label("选表")
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu =
                                        menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                    if src_tables_menu.is_empty() {
                                        menu = menu
                                            .item(PopupMenuItem::new("暂无可选表").disabled(true));
                                    } else {
                                        for tbl in &src_tables_menu {
                                            let tbl_v = tbl.clone();
                                            let checked = cur_src_tbl.eq_ignore_ascii_case(tbl);
                                            let ent = ent_src_tbl.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(tbl.clone())
                                                    .checked(checked)
                                                    .on_click(
                                                    move |_, window, cx| {
                                                        ent.update(cx, |this, cx| {
                                                            this.src_table.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    tbl_v.clone(),
                                                                    window,
                                                                    cx,
                                                                )
                                                            });
                                                        });
                                                    },
                                                ),
                                            );
                                        }
                                    }
                                    menu
                                }),
                        )
                        .into_any_element(),
                    None,
                    &tokens,
                ))
        };

        let target_object_cell = form_cell()
            .gap(px(SPACE_LG))
            .child(labeled_field(
                "目标 Schema（可选）",
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.dst_schema)))
                    .child(
                        Button::new("dt-dst-sc-pick")
                            .outline()
                            .icon(IconName::ChevronDown)
                            .tooltip("选择目标 Schema")
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(180.0)).max_h(px(260.0)).scrollable(true);
                                if dst_schemas_menu.is_empty() {
                                    menu =
                                        menu.item(PopupMenuItem::new("暂无 Schema").disabled(true));
                                } else {
                                    for sc in &dst_schemas_menu {
                                        let sc_v = sc.clone();
                                        let checked = cur_dst_sc.eq_ignore_ascii_case(sc);
                                        let ent = ent_dst_sc.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(sc.clone())
                                                .checked(checked)
                                                .on_click(
                                                move |_, window, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.dst_schema.update(cx, |i, cx| {
                                                            i.set_value(sc_v.clone(), window, cx)
                                                        });
                                                        if let Some(cid) = dst_cid_opt {
                                                            this.load_metadata(
                                                                false,
                                                                cid,
                                                                Some(sc_v.clone()),
                                                                window,
                                                                cx,
                                                            );
                                                        }
                                                    });
                                                },
                                            ),
                                        );
                                    }
                                }
                                menu
                            }),
                    )
                    .into_any_element(),
                None,
                &tokens,
            ))
            .child(labeled_field(
                "目标表名 *",
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.dst_table)))
                    .child(
                        Button::new("dt-dst-tbl-pick")
                            .outline()
                            .label("选表")
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                if dst_tables_menu.is_empty() {
                                    menu =
                                        menu.item(PopupMenuItem::new("暂无可选表").disabled(true));
                                } else {
                                    for tbl in &dst_tables_menu {
                                        let tbl_v = tbl.clone();
                                        let checked = cur_dst_tbl.eq_ignore_ascii_case(tbl);
                                        let ent = ent_dst_tbl.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(tbl.clone())
                                                .checked(checked)
                                                .on_click(
                                                move |_, window, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.dst_table.update(cx, |i, cx| {
                                                            i.set_value(tbl_v.clone(), window, cx)
                                                        });
                                                    });
                                                },
                                            ),
                                        );
                                    }
                                }
                                menu
                            }),
                    )
                    .into_any_element(),
                None,
                &tokens,
            ));

        div()
            .id("dt-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped 2-stage streaming data transfer configuration card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(
                                                "支持两阶段流式落盘预检（推荐）或在线直接流式传输",
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .child(
                                                Button::new("dt-go")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::Play)
                                                    .label("直接传输")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.execute(window, cx);
                                                        },
                                                    )),
                                            )
                                            .child(
                                                Button::new("dt-prepare")
                                                    .small()
                                                    .when(!stage2_pending, |b| b.primary())
                                                    .when(stage2_pending, |b| b.secondary())
                                                    .icon(IconName::FileCode)
                                                    .label(if stage2_pending {
                                                        "重新生成脚本"
                                                    } else {
                                                        "准备流式脚本 (阶段 1)"
                                                    })
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.prepare_transfer(window, cx);
                                                        },
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field("源数据库连接 *", src_picker, None, &tokens))
                                    .child(labeled_field(
                                        "目标数据库连接 *",
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "源数据读取方式",
                                        {
                                            let ent_tbl = entity.clone();
                                            let ent_sql = entity.clone();
                                            SegmentedControl::new("dt-mode-seg")
                                                .md()
                                                .full_width()
                                                .item(
                                                    SegmentedOption::new("dt-mode-tbl", "源表直传")
                                                        .selected(!self.use_sql_source)
                                                        .on_select(move |_, cx| {
                                                            ent_tbl.update(cx, |this, cx| {
                                                                this.use_sql_source = false;
                                                                cx.notify();
                                                            });
                                                        }),
                                                )
                                                .item(
                                                    SegmentedOption::new(
                                                        "dt-mode-sql",
                                                        "自定义 SELECT 查询",
                                                    )
                                                    .selected(self.use_sql_source)
                                                    .on_select(move |_, cx| {
                                                        ent_sql.update(cx, |this, cx| {
                                                            this.use_sql_source = true;
                                                            cx.notify();
                                                        });
                                                    }),
                                                )
                                                .into_any_element()
                                        },
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "目标写入冲突策略",
                                        SegmentedControl::new("dt-cm-seg")
                                            .md()
                                            .full_width()
                                            .items(
                                                [
                                                    (ImportConflictMode::Insert, "INSERT"),
                                                    (ImportConflictMode::Skip, "SKIP"),
                                                    (ImportConflictMode::Upsert, "UPSERT"),
                                                ]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(i, (cm, lbl))| {
                                                    let ent = entity.clone();
                                                    SegmentedOption::new(("dt-cm", i), lbl)
                                                        .selected(self.conflict_mode == cm)
                                                        .on_select(move |_, cx| {
                                                            ent.update(cx, |this, cx| {
                                                                this.conflict_mode = cm;
                                                                cx.notify();
                                                            });
                                                        })
                                                }),
                                            )
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(form_row().child(source_object_cell).child(target_object_cell)),
                    )
                    .when_some(self.prepared_task.clone(), |d, prep| {
                        let already_done = self
                            .execution_result
                            .as_ref()
                            .is_some_and(|r| r.id == prep.execution.id);
                        let path_copy = prep.file_path.clone();
                        d.child(
                            callout_box(tokens.primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_MD))
                                        .flex_wrap()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(tinted_badge(
                                                    format!("任务 #{}", prep.execution.id),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!(
                                                            "阶段 1 脚本已落盘（{} 行 · {} · {} ms）",
                                                            prep.rows_staged,
                                                            format_byte_size(
                                                                prep.file_size.max(0) as u64,
                                                            ),
                                                            prep.elapsed_ms
                                                        )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .child(
                                                    Button::new("dt-copy-script-path")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label("复制路径")
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    path_copy.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                                .child(
                                                    Button::new("dt-exec-prepared")
                                                        .small()
                                                        .when(!already_done, |b| b.primary())
                                                        .when(already_done, |b| b.secondary())
                                                        .icon(IconName::Play)
                                                        .label(if already_done {
                                                            "已执行"
                                                        } else {
                                                            "启动后台执行 (阶段 2)"
                                                        })
                                                        .disabled(self.busy || already_done)
                                                        .loading(self.busy)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.execute_prepared(window, cx);
                                                            },
                                                        )),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(format!("脚本文件：{}", prep.file_path)),
                                )
                                .child({
                                    let extra_matched = prep.matched_columns.len().saturating_sub(14);
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child("列映射："),
                                        )
                                        .children(
                                            prep.matched_columns
                                                .iter()
                                                .take(14)
                                                .map(|c| {
                                                    tinted_badge(c.clone(), tokens.success, &tokens)
                                                }),
                                        )
                                        .when(extra_matched > 0, |d2| {
                                            d2.child(neutral_badge(
                                                format!("+{extra_matched} 匹配列"),
                                                &tokens,
                                            ))
                                        })
                                        .children(prep.skipped_source_columns.iter().take(8).map(
                                            |c| {
                                                tinted_badge(
                                                    format!("跳过 {c}"),
                                                    tokens.warning,
                                                    &tokens,
                                                )
                                            },
                                        ))
                                }),
                        )
                    })
                    .when_some(self.execution_result.clone(), |d, rec| {
                        let ok = rec.status == "SUCCESS";
                        d.child(inline_feedback_banner(
                            ok,
                            format!(
                                "后台传输任务 #{} 结束（{}）：已执行 {} 条语句（{}）{}",
                                rec.id,
                                rec.status,
                                rec.statement_done,
                                rec.file_name,
                                rec.message
                                    .as_deref()
                                    .map(|e| format!(" · {e}"))
                                    .unwrap_or_default()
                            ),
                            &tokens,
                        ))
                    })
                    .when_some(active_transfer, |d, op| {
                        let pct_opt = op.progress_pct.map(|p| (p as f32).clamp(0.0, 100.0));
                        let pct_lbl = op
                            .progress_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| "传输中".into());
                        let tid = op.task_id.clone();
                        d.child(
                            callout_box(tokens.primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .min_w_0()
                                                .child(task_kind_badge(&op.kind, &tokens))
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!(
                                                            "{} — {} ({pct_lbl})",
                                                            op.title, op.status_text
                                                        )),
                                                ),
                                        )
                                        .child(
                                            Button::new("dt-cancel-active")
                                                .danger()
                                                .small()
                                                .icon(IconName::Square)
                                                .label("取消传输")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.app_state.update(cx, |_, cx| {
                                                        cx.emit(
                                                            WorkbenchEvent::CancelBackgroundTask(
                                                                tid.clone(),
                                                            ),
                                                        );
                                                    });
                                                })),
                                        ),
                                )
                                .child(progress_bar("dt-active-prog", pct_opt, tokens.primary, 6.0)),
                        )
                    })
                    .when_some(self.error.clone(), |d, e| {
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .when_some(self.result.clone(), |d, r| {
                        d.child(inline_feedback_banner(
                            true,
                            format!(
                                "传输完成：共写入 {} 行（耗时 {} ms）· 匹配列: {} · 跳过列: {}",
                                r.rows_transferred,
                                r.elapsed_ms,
                                r.matched_columns.join(", "),
                                if r.skipped_source_columns.is_empty() {
                                    "无".into()
                                } else {
                                    r.skipped_source_columns.join(", ")
                                }
                            ),
                            &tokens,
                        ))
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 7. Full-Schema Data Search Panel (`ManagementSection::DataSearch`)
// ---------------------------------------------------------------------------

pub struct DataSearchPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    selected_connection_id: Option<i64>,
    selected_schema: Option<String>,
    available_schemas: Vec<String>,
    schema_select: Entity<SelectState<SearchableVec<PlainSelectItem<Option<String>>>>>,
    schemas_loading: bool,
    last_search_connection_id: Option<i64>,
    last_search_schema: Option<String>,
    keyword_input: Entity<InputState>,
    max_tables_input: Entity<InputState>,
    max_rows_input: Entity<InputState>,
    time_budget_input: Entity<InputState>,
    cancel_token: Option<CancellationToken>,
    response: Option<DataSearchResponse>,
    hits_scroll_handle: UniformListScrollHandle,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn parse_optional_positive_usize(raw: &str, label: &str) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<usize>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| format!("{label}需填写正整数，或留空表示不限制。"))
}

fn parse_optional_positive_u64(raw: &str, label: &str) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<u64>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| format!("{label}需填写正整数，或留空表示不限制。"))
}

impl DataSearchPanelView {
    fn schema_select_items(schemas: &[String]) -> Vec<PlainSelectItem<Option<String>>> {
        let mut items = Vec::with_capacity(schemas.len() + 1);
        items.push(PlainSelectItem::new(None, "默认 Schema（不限定）"));
        for sc in schemas {
            items.push(PlainSelectItem::new(Some(sc.clone()), sc.clone()));
        }
        items
    }

    fn sync_schema_select(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::schema_select_items(&self.available_schemas);
        let cur = self
            .selected_schema
            .as_ref()
            .and_then(|s| {
                self.available_schemas
                    .iter()
                    .find(|cand| cand.eq_ignore_ascii_case(s))
                    .cloned()
                    .or_else(|| Some(s.clone()))
            });
        self.schema_select.update(cx, |s, cx| {
            s.set_items(SearchableVec::new(items), window, cx);
            s.set_selected_value(&cur, window, cx);
        });
    }

    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pending_target = app_state.update(cx, |s, _| s.pending_data_search_target.take());
        let (initial_cid, initial_schema) = {
            let s = app_state.read(cx);
            if let Some((cid, sc)) = pending_target {
                (Some(cid), sc.filter(|v| !v.trim().is_empty()))
            } else {
                let cid = s
                    .active_connection_id
                    .or_else(|| s.connections.first().map(|c| c.id));
                let sc = if cid == s.active_connection_id {
                    s.explorer_schema
                        .clone()
                        .filter(|v| !v.trim().is_empty())
                } else {
                    None
                };
                (cid, sc)
            }
        };

        let app_state_sub = cx.observe_in(&app_state, window, |this, app_state, window, cx| {
            let pending = app_state.update(cx, |s, _| s.pending_data_search_target.take());
            if let Some((cid, sc)) = pending {
                this.apply_target(cid, sc.filter(|v| !v.trim().is_empty()), window, cx);
                return;
            }
            if this.selected_connection_id.is_none() {
                let fallback = {
                    let s = app_state.read(cx);
                    s.active_connection_id
                        .or_else(|| s.connections.first().map(|c| c.id))
                };
                if let Some(cid) = fallback {
                    this.select_connection(cid, window, cx);
                    return;
                }
            }
            cx.notify();
        });

        let schema_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Self::schema_select_items(&[])),
                Some(IndexPath::new(0)),
                window,
                cx,
            )
            .searchable(true)
        });
        let schema_sub = cx.subscribe_in(
            &schema_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<Option<String>>>>, _, cx| {
                if let SelectEvent::Confirm(Some(val)) = ev {
                    this.selected_schema = val.clone();
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            services,
            app_state,
            selected_connection_id: initial_cid,
            selected_schema: initial_schema,
            available_schemas: Vec::new(),
            schema_select,
            schemas_loading: false,
            last_search_connection_id: initial_cid,
            last_search_schema: None,
            keyword_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("输入要检索的字段值关键字...")),
            max_tables_input: cx.new(|cx| InputState::new(window, cx).placeholder("不限制")),
            max_rows_input: cx.new(|cx| InputState::new(window, cx).placeholder("不限制")),
            time_budget_input: cx.new(|cx| InputState::new(window, cx).placeholder("不限制")),
            cancel_token: None,
            response: None,
            hits_scroll_handle: UniformListScrollHandle::new(),
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, schema_sub],
        };
        if let Some(cid) = initial_cid {
            view.load_schemas(cid, window, cx);
        }
        view
    }

    fn apply_target(
        &mut self,
        cid: i64,
        schema: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn_changed = self.selected_connection_id != Some(cid);
        self.selected_connection_id = Some(cid);
        self.selected_schema = schema;
        self.error = None;
        if conn_changed || self.available_schemas.is_empty() {
            self.available_schemas.clear();
            self.sync_schema_select(window, cx);
            self.load_schemas(cid, window, cx);
        } else {
            self.sync_schema_select(window, cx);
        }
        cx.notify();
    }

    fn select_connection(&mut self, cid: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_connection_id == Some(cid) {
            return;
        }
        self.selected_connection_id = Some(cid);
        self.selected_schema = None;
        self.available_schemas.clear();
        self.sync_schema_select(window, cx);
        self.error = None;
        self.load_schemas(cid, window, cx);
        cx.notify();
    }

    fn load_schemas(&mut self, cid: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.schemas_loading = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let schemas = run_on_tokio(async move {
                services
                    .engine
                    .metadata
                    .list_namespaces(cid)
                    .await
                    .unwrap_or_default()
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                if this.selected_connection_id == Some(cid) {
                    this.schemas_loading = false;
                    this.available_schemas = schemas;
                    if let Some(cur) = &this.selected_schema
                        && !this.available_schemas.is_empty()
                        && !this
                            .available_schemas
                            .iter()
                            .any(|s| s.eq_ignore_ascii_case(cur))
                    {
                        this.selected_schema = None;
                    }
                    this.sync_schema_select(window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn stop_search(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = &self.cancel_token {
            token.cancel();
            self.app_state.update(cx, |s, cx| {
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: "正在停止全库数据检索...".into(),
                        detail: None,
                    },
                    cx,
                );
            });
            cx.notify();
        }
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(cid) = self.selected_connection_id else {
            self.error = Some("请先选择要检索的数据库连接。".into());
            cx.notify();
            return;
        };
        let keyword = self.keyword_input.read(cx).value().trim().to_string();
        if keyword.is_empty() {
            self.error = Some("检索关键字不能为空。".into());
            cx.notify();
            return;
        }
        let max_tables = match parse_optional_positive_usize(
            &self.max_tables_input.read(cx).value(),
            "扫描表数上限",
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let max_rows = match parse_optional_positive_usize(
            &self.max_rows_input.read(cx).value(),
            "每表采样行数",
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };
        let time_budget = match parse_optional_positive_u64(
            &self.time_budget_input.read(cx).value(),
            "时间预算（秒）",
        ) {
            Ok(v) => v,
            Err(msg) => {
                self.error = Some(msg);
                cx.notify();
                return;
            }
        };

        let schema = self
            .selected_schema
            .clone()
            .filter(|v| !v.trim().is_empty());
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();
        let cancel_token = CancellationToken::new();

        self.busy = true;
        self.error = None;
        self.response = None;
        self.last_search_connection_id = Some(cid);
        self.last_search_schema = schema.clone();
        self.cancel_token = Some(cancel_token.clone());
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("全库数据检索 ({keyword})"),
                Some("将在目标连接 / Schema 下扫描基础表以检索匹配值。".into()),
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => {
                    update_weak(&weak, cx, |this, _, cx| {
                        this.busy = false;
                        this.cancel_token = None;
                        cx.notify();
                    });
                    return;
                }
            };

            let res = run_on_tokio(async move {
                services
                    .ops
                    .data_search
                    .search_with_cancel(
                        &DataSearchRequest {
                            connection_id: cid,
                            schema_name: schema,
                            keyword,
                            max_tables,
                            max_rows_per_table: max_rows,
                            time_budget_secs: time_budget,
                            production_confirmation: prod_confirm,
                            actor: Some("desktop".into()),
                        },
                        false,
                        cancel_token,
                    )
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                this.cancel_token = None;
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: format!(
                                        "数据检索完成：扫描 {}/{} 张表，命中 {} 张表（{} ms）",
                                        resp.scanned_tables,
                                        resp.total_tables,
                                        resp.hits.len(),
                                        resp.elapsed_ms
                                    ),
                                    detail: None,
                                },
                                cx,
                            );
                        });
                        this.response = Some(resp);
                        this.hits_scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for DataSearchPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections, favorites) = {
            let s = self.app_state.read(cx);
            (
                s.tokens(),
                s.connections.clone(),
                s.favorite_connection_ids.clone(),
            )
        };
        let drill_cid = self
            .last_search_connection_id
            .or(self.selected_connection_id)
            .unwrap_or(0);
        let drill_schema = self.last_search_schema.clone();
        let summary_txt = match &self.response {
            Some(resp) => format!(
                "已扫描 {}/{} 张表 · 命中 {} 张表（{} ms）",
                resp.scanned_tables,
                resp.total_tables,
                resp.hits.len(),
                resp.elapsed_ms
            ),
            None => "自动跳过视图与二进制/LOB 列，默认不限制表数、行数与时间预算，可随时停止"
                .to_string(),
        };

        let entity = cx.entity().clone();
        let ent_conn = entity.clone();
        let conn_picker = connection_select_trigger(
            "ds-conn-pick",
            ConnectionSelectOptions::new(self.selected_connection_id, &connections)
                .favorites(&favorites),
            &tokens,
            Rc::new(move |cid, window, cx| {
                ent_conn.update(cx, |this, cx| this.select_connection(cid, window, cx));
            }),
        )
        .into_any_element();

        let schema_picker = Select::new(&self.schema_select)
            .id("ds-schema-pick")
            .placeholder(if self.schemas_loading {
                "加载 Schema 中..."
            } else {
                "默认 Schema（不限定）"
            })
            .search_placeholder("搜索 Schema…")
            .disabled(self.selected_connection_id.is_none() || self.schemas_loading)
            .menu_width(px(280.0))
            .into_any_element();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(MGMT_CONTENT_MAX_W))
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    // Grouped full-schema search configuration card
                    .child(
                        settings_card(&tokens)
                            .flex_shrink_0()
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(summary_txt),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .flex_shrink_0()
                                            .when(self.busy, |d| {
                                                d.child(
                                                    Button::new("ds-stop")
                                                        .danger()
                                                        .small()
                                                        .icon(IconName::Square)
                                                        .label("停止检索")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.stop_search(cx);
                                                        })),
                                                )
                                            })
                                            .child(
                                                Button::new("ds-go")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Search)
                                                    .label("开始检索")
                                                    .loading(self.busy)
                                                    .disabled(self.selected_connection_id.is_none())
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.run_search(window, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "数据库连接 *",
                                        conn_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "限定 Schema（可选）",
                                        schema_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row().child(labeled_field(
                                    "检索关键字 *",
                                    Input::new(&self.keyword_input)
                                        .cleanable(true)
                                        .into_any_element(),
                                    None,
                                    &tokens,
                                )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "扫描表数上限",
                                        Input::new(&self.max_tables_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "每表采样行数",
                                        Input::new(&self.max_rows_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "时间预算（秒）",
                                        Input::new(&self.time_budget_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().flex_shrink_0().child(inline_feedback_banner(false, e, &tokens)))
                    })
                    .child(if let Some(resp) = &self.response {
                        let complete = resp.complete;
                        let stop_reason = resp.stop_reason.clone();
                        let hit_count = resp.hits.len();
                        let scanned_tables = resp.scanned_tables;
                        let total_tables = resp.total_tables;
                        let elapsed_ms = resp.elapsed_ms;
                        section_card(&tokens)
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .when(!complete, |d2| {
                                d2.child(div().flex_shrink_0().child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.warning,
                                    stop_reason
                                        .unwrap_or_else(|| "本次检索未完整覆盖所有基础表。".into()),
                                )))
                            })
                            .child(div().flex_shrink_0().child(group_header(
                                format!("检索结果（命中 {hit_count} 张表）"),
                                None,
                                None,
                                &tokens,
                            )))
                            .child(if hit_count == 0 {
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .child(PanelEmpty::render(
                                        IconName::Search,
                                        "未检索到包含该关键字的数据行",
                                        Some(SharedString::from(format!(
                                            "已扫描 {scanned_tables}/{total_tables} 张表（耗时 {elapsed_ms} ms）"
                                        ))),
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                let row_tokens = tokens.clone();
                                let drill_schema_base = drill_schema.clone();
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .child(
                                        uniform_list(
                                            "ds-hits-list",
                                            hit_count,
                                            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                                                let Some(resp) = &this.response else {
                                                    return Vec::new();
                                                };
                                                let mut items = Vec::with_capacity(range.len());
                                                for i in range {
                                                    let Some(hit) = resp.hits.get(i) else {
                                                        continue;
                                                    };
                                                    let sql = hit.drill_down_sql.clone();
                                                    let tbl_title =
                                                        format!("检索命中: {}", hit.table_name);
                                                    let drill_schema_row =
                                                        drill_schema_base.clone();
                                                    let extra_cols = hit
                                                        .matched_columns
                                                        .len()
                                                        .saturating_sub(6);

                                                    items.push(
                                                        list_row(("ds-hit-row", i), false, &row_tokens)
                                                            .h(px(ROW_LIST_TWO_LINE + SPACE_SM))
                                                            .overflow_hidden()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .flex_col()
                                                                    .justify_center()
                                                                    .gap(px(SPACE_2XS))
                                                                    .min_w_0()
                                                                    .flex_1()
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(SPACE_SM))
                                                                            .min_w_0()
                                                                            .child(
                                                                                div()
                                                                                    .truncate()
                                                                                    .text_size(px(
                                                                                        FONT_MD,
                                                                                    ))
                                                                                    .font_weight(
                                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                                    )
                                                                                    .text_color(
                                                                                        ThemeTokens::color(
                                                                                            row_tokens.text,
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        hit.table_name
                                                                                            .clone(),
                                                                                    ),
                                                                            )
                                                                            .child(tinted_badge(
                                                                                format!(
                                                                                    "{} 命中行",
                                                                                    hit.sample_rows
                                                                                        .len()
                                                                                ),
                                                                                row_tokens.primary,
                                                                                &row_tokens,
                                                                            )),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap(px(SPACE_XS))
                                                                            .overflow_hidden()
                                                                            .child(
                                                                                div()
                                                                                    .flex_shrink_0()
                                                                                    .text_size(px(
                                                                                        FONT_SM,
                                                                                    ))
                                                                                    .text_color(
                                                                                        ThemeTokens::color(
                                                                                            row_tokens
                                                                                                .text_secondary,
                                                                                        ),
                                                                                    )
                                                                                    .child("命中列："),
                                                                            )
                                                                            .children(
                                                                                hit.matched_columns
                                                                                    .iter()
                                                                                    .take(6)
                                                                                    .map(|c| {
                                                                                        tinted_badge(
                                                                                            c.clone(),
                                                                                            row_tokens
                                                                                                .primary,
                                                                                            &row_tokens,
                                                                                        )
                                                                                    }),
                                                                            )
                                                                            .when(
                                                                                extra_cols > 0,
                                                                                |d2| {
                                                                                    d2.child(
                                                                                        neutral_badge(
                                                                                            format!(
                                                                                                "+{extra_cols}"
                                                                                            ),
                                                                                            &row_tokens,
                                                                                        ),
                                                                                    )
                                                                                },
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                Button::new(("ds-open-sql", i))
                                                                    .secondary()
                                                                    .small()
                                                                    .icon(IconName::FileCode)
                                                                    .label("打开钻取查询")
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            send_sql_to_workbench(
                                                                                &this.app_state,
                                                                                drill_cid,
                                                                                drill_schema_row
                                                                                    .clone(),
                                                                                tbl_title.clone(),
                                                                                sql.clone(),
                                                                                cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            )
                                                            .into_any_element(),
                                                    );
                                                }
                                                items
                                            }),
                                        )
                                        .size_full()
                                        .track_scroll(&self.hits_scroll_handle),
                                    )
                                    .vertical_scrollbar(&self.hits_scroll_handle)
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(PanelEmpty::render(
                                IconName::Search,
                                "选择数据库连接并输入关键字开始检索",
                                Some(
                                    "默认不限制表数、行数与时间预算，命中目标表后可一键跳转至 SQL 工作台执行钻取查询"
                                        .into(),
                                ),
                                &tokens,
                            ))
                            .into_any_element()
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zql_core::{ConnectionProfile, Environment, SshTunnelSummary};

    fn conn(id: i64, db_type: DbType, default_schema: Option<&str>) -> ConnectionProfile {
        ConnectionProfile {
            id,
            name: format!("c-{id}"),
            db_type,
            jdbc_url: "jdbc:sqlite::memory:".into(),
            username: String::new(),
            environment: Environment::Dev,
            readonly: false,
            driver_mode: zql_core::DriverMode::Auto,
            group_name: None,
            tags: vec![],
            default_schema: default_schema.map(Into::into),
            init_sql: None,
            description: None,
            ssh: SshTunnelSummary::default(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn f12_infers_default_snapshot_schema_without_hardcoding_public() {
        let mut state = AppState::new(None);
        state.connections = vec![
            conn(1, DbType::Sqlite, None),
            conn(2, DbType::SqlServer, None),
            conn(3, DbType::MySql, Some("shop")),
            conn(4, DbType::PostgreSql, None),
        ];

        // SQLite with unloaded explorer catalog -> "main", not "public"
        state.active_connection_id = Some(1);
        assert_eq!(infer_default_snapshot_schema(&state), "main");

        // SQL Server with unloaded catalog -> "dbo"
        state.active_connection_id = Some(2);
        assert_eq!(infer_default_snapshot_schema(&state), "dbo");

        // Connection default_schema takes precedence over dialect fallback
        state.active_connection_id = Some(3);
        assert_eq!(infer_default_snapshot_schema(&state), "shop");

        // Explicit explorer_schema takes highest precedence
        state.active_connection_id = Some(4);
        assert_eq!(infer_default_snapshot_schema(&state), "public");
        state.explorer_schema = Some("analytics".into());
        assert_eq!(infer_default_snapshot_schema(&state), "analytics");
    }

    #[test]
    fn truncate_diff_value_preserves_short_text_and_caps_unicode_cleanly() {
        assert_eq!(truncate_diff_value("short", 10), "short");
        assert_eq!(truncate_diff_value("0123456789", 10), "0123456789");
        assert_eq!(truncate_diff_value("你好世界这是一段很长的字段值", 4), "你好世界…");
    }

    #[test]
    fn schema_export_type_filter_items_dedupes_and_includes_all_option() {
        let cands = vec![
            ("orders".into(), "TABLE".into()),
            ("users".into(), "TABLE".into()),
            ("v_orders".into(), "VIEW".into()),
            ("trg_audit".into(), "TRIGGER".into()),
        ];
        let items = SchemaExportPanelView::type_filter_items(&cands);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].value, None);
        assert_eq!(items[0].label.as_ref(), "全部类型 (4)");
        assert_eq!(items[1].value.as_deref(), Some("TABLE"));
        assert_eq!(items[2].value.as_deref(), Some("TRIGGER"));
        assert_eq!(items[3].value.as_deref(), Some("VIEW"));
    }

    #[test]
    fn data_search_schema_select_items_prepends_default_namespace() {
        let items = DataSearchPanelView::schema_select_items(&["public".into(), "sales".into()]);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].value, None);
        assert_eq!(items[1].value.as_deref(), Some("public"));
        assert_eq!(items[2].value.as_deref(), Some("sales"));
    }
}
