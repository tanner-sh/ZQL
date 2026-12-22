use crate::runtime::{
    delete_scheduled_query, delete_schema_snapshot, delete_snapshot_target,
    ensure_production_confirmation, list_scheduled_queries, list_scheduled_query_runs,
    list_snapshot_targets, request_confirmation, run_on_tokio, update_weak,
};
use crate::style::{
    callout_box, callout_row, centered_content, control_well_bg, flat_row, form_cell, form_row,
    form_section, format_byte_size, full_width_content, group_header, inline_field, labeled_field,
    list_row, mono_code_pill, neutral_pill, panel_toolbar, progress_meter, section_card,
    settings_card, soft_pill, task_kind_badge,
};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, ElementId, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use zql_core::{
    ConnectionProfile, DbType, Environment, ErrorCode, ExportFormat, ImportConflictMode,
    StatusKind, WorkspaceStatus,
};
use zql_engine::TableRelationsView;
use zql_ops::{
    AppServices, DataDiffRequest, DataDiffResponse, DataSearchRequest, DataSearchResponse,
    DataTransferPreparedTask, DataTransferRequest, DataTransferResult,
    ScheduledQueryCreateRequest, SchemaDiffOptions, SchemaDiffRequest, SchemaDiffResponse,
    SchemaDriftResponse, SchemaExportResponse, preview_cron_schedule,
};
use zql_store::{
    ScheduledQueryRecord, ScheduledQueryRunRecord, SchemaSnapshotRecord,
    SchemaSnapshotTargetRecord, SqlFileExecutionRecord,
};
use zql_ui_shell::{
    AppState, CONTROL_SM, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, ICON_LG, ICON_SM,
    ROW_LIST, ROW_LIST_TWO_LINE, ROW_MENU, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, ThemeTokens, WorkbenchEvent, connection_avatar, connection_env_badge,
    inline_feedback_banner, null_pill, readonly_badge, segmented_text_item, segmented_trough,
    type_chip,
};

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
        return neutral_pill("未运行", tokens);
    };
    match s.to_ascii_uppercase().as_str() {
        "SUCCESS" | "COMPLETED" | "OK" => soft_pill("成功", tokens.success, tokens),
        "FAILED" | "ERROR" => soft_pill("失败", tokens.danger, tokens),
        "RUNNING" => soft_pill("执行中", tokens.primary, tokens),
        _ => neutral_pill(s.to_string(), tokens),
    }
}

fn render_relation_expr(
    lt: &str,
    lc: &str,
    rt: &str,
    rc: &str,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    div()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(SPACE_2XS))
        .font_family("monospace")
        .text_size(px(FONT_MD))
        .child(
            div()
                .truncate()
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.object_table))
                .child(lt.to_string()),
        )
        .child(
            div()
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child("."),
        )
        .child(
            div()
                .truncate()
                .text_color(ThemeTokens::color(tokens.code_keyword))
                .child(lc.to_string()),
        )
        .child(
            div()
                .px(px(SPACE_XS))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child("="),
        )
        .child(
            div()
                .truncate()
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.object_table))
                .child(rt.to_string()),
        )
        .child(
            div()
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child("."),
        )
        .child(
            div()
                .truncate()
                .text_color(ThemeTokens::color(tokens.code_keyword))
                .child(rc.to_string()),
        )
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

fn data_empty_block(
    icon: IconName,
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    div()
        .w_full()
        .py(px(SPACE_2XL))
        .px(px(SPACE_LG))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(SPACE_XS))
        .child(
            Icon::new(icon)
                .size(px(ICON_LG))
                .text_color(ThemeTokens::color(tokens.text_disabled)),
        )
        .child(
            div()
                .text_size(px(FONT_LG))
                .font_weight(gpui_kit::FontWeight::MEDIUM)
                .text_color(ThemeTokens::color(tokens.text))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(subtitle.into()),
        )
}

/// Compact `CONTROL_SM` (24px) segmented item so filter strips in `.small()` toolbars stay strictly
/// equal-height (`24px`) alongside `.small()` buttons and inputs.
fn toolbar_segmented_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    tokens: &ThemeTokens,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let hover_fg = ThemeTokens::color(tokens.text);
    let mut item = div()
        .id(id)
        .h(px(CONTROL_SM - SPACE_XS))
        .px(px(SPACE_MD))
        .rounded(ThemeTokens::radius_sm())
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .cursor_pointer()
        .whitespace_nowrap()
        .text_size(px(FONT_SM))
        .text_color(ThemeTokens::color(if selected {
            tokens.text
        } else {
            tokens.text_secondary
        }))
        .hover(move |s| s.text_color(hover_fg))
        .child(label.into());
    if selected {
        item = item
            .font_weight(gpui_kit::FontWeight::MEDIUM)
            .bg(ThemeTokens::color(tokens.surface_raised))
            .shadow(tokens.thumb_shadow());
    }
    item
}

/// Full-width `CONTROL_MD` (32px) connection dropdown selector for two-column form cells.
fn conn_select_control<V: 'static>(
    id: &'static str,
    selected_id: Option<i64>,
    connections: &[ConnectionProfile],
    tokens: &ThemeTokens,
    entity: Entity<V>,
    on_pick: impl Fn(i64, &mut V, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let selected = selected_id.and_then(|cid| connections.iter().find(|c| c.id == cid));
    let trigger = div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .child(connection_avatar(
            selected.map(|c| c.db_type),
            selected.map(|c| c.environment),
            18.0,
            tokens,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(FONT_MD))
                .text_color(ThemeTokens::color(if selected.is_some() {
                    tokens.text
                } else {
                    tokens.text_muted
                }))
                .child(
                    selected
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| "请选择数据库连接".to_string()),
                ),
        )
        .when_some(selected, |d, c| {
            d.child(connection_env_badge(c.environment, &c.tags, tokens))
                .when(c.readonly, |d2| d2.child(readonly_badge(tokens)))
        });

    let list = connections.to_vec();
    Button::new(id)
        .outline()
        .w_full()
        .dropdown_caret(true)
        .child(trigger)
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.min_w(px(280.0)).max_h(px(320.0)).scrollable(true);
            if list.is_empty() {
                menu = menu.item(PopupMenuItem::new("暂无可用连接").disabled(true));
            } else {
                for c in &list {
                    let cid = c.id;
                    let checked = selected_id == Some(cid);
                    let is_staging = c.environment == Environment::Test
                        && c.tags.iter().any(|t| {
                            matches!(
                                t.trim().to_ascii_lowercase().as_str(),
                                "staging" | "stage" | "pre" | "preprod" | "pre-prod" | "uat"
                            )
                        });
                    let env_tag = match c.environment {
                        Environment::Prod => " [PROD]",
                        Environment::Test if is_staging => " [STAGING]",
                        Environment::Test => " [TEST]",
                        Environment::Dev => "",
                    };
                    let ro_tag = if c.readonly { " [只读]" } else { "" };
                    let lbl = format!("{} · {}{}{}", c.name, c.db_type.label(), env_tag, ro_tag);
                    let ent = entity.clone();
                    let cb = on_pick.clone();
                    menu = menu.item(PopupMenuItem::new(lbl).checked(checked).on_click(
                        move |_, window, cx| {
                            ent.update(cx, |this, cx| {
                                cb(cid, this, window, cx);
                            });
                        },
                    ));
                }
            }
            menu
        })
        .into_any_element()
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
                            Some(cx.new(|cx| {
                                EditorState::new(window, cx)
                                    .language("sql")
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
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "sd-src-conn",
            self.source_conn_id,
            &connections,
            &tokens,
            entity.clone(),
            |id, this: &mut Self, _, cx| {
                this.source_conn_id = Some(id);
                cx.notify();
            },
        );
        let dst_picker = conn_select_control(
            "sd-dst-conn",
            self.target_conn_id,
            &connections,
            &tokens,
            entity,
            |id, this: &mut Self, _, cx| {
                this.target_conn_id = Some(id);
                cx.notify();
            },
        );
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
                                            .small()
                                            .checked(self.include_drops)
                                            .label("包含删表 / 删列语句 (DROP，默认关闭)")
                                            .on_click(cx.listener(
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
                                        .child(soft_pill(
                                            format!("新增 {}", res.added_tables),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(soft_pill(
                                            format!("修改 {}", res.modified_tables),
                                            tokens.warning,
                                            &tokens,
                                        ))
                                        .child(soft_pill(
                                            format!("删除 {}", res.removed_tables),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .child(neutral_pill(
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
                                data_empty_block(
                                    IconName::CircleCheck,
                                    "源库与目标库表结构完全一致",
                                    format!(
                                        "共比对 {} 张表，未检测到表、列或索引差异",
                                        res.identical_tables
                                    ),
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
                                            .min_h(px(ROW_LIST))
                                            .px(px(SPACE_LG))
                                            .py(px(SPACE_MD))
                                            .rounded(ThemeTokens::radius_md())
                                            .bg(ThemeTokens::color(row_bg))
                                            .border_l_2()
                                            .border_b_1()
                                            .border_color(ThemeTokens::color_alpha(
                                                rail_color, 0.28,
                                            ))
                                            .flex()
                                            .flex_col()
                                            .justify_center()
                                            .gap(px(SPACE_XS))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(soft_pill(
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
                        data_empty_block(
                            IconName::Layers,
                            "选择源库与目标库后开始结构对比",
                            "支持跨连接或跨 Schema 比对表、列、主键与索引差异，并自动生成增量迁移 DDL",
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
                                            .child(neutral_pill(
                                                format!("{} 份快照", self.snapshots.len()),
                                                &tokens,
                                            ))
                                            .child(neutral_pill(
                                                format!("{} 个定时策略", self.targets.len()),
                                                &tokens,
                                            ))
                                            .when_some(a_opt, |d, aid| {
                                                d.child(soft_pill(
                                                    format!("基线 A: #{aid}"),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                            })
                                            .when_some(b_opt, |d, bid| {
                                                d.child(soft_pill(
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
                                                        soft_pill("已启用", tokens.success, &tokens)
                                                    } else {
                                                        neutral_pill("已停用", &tokens)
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
                                                    .child(mono_code_pill(
                                                        format!(
                                                            "{} ({})",
                                                            t.cron, t.schedule_zone
                                                        ),
                                                        &tokens,
                                                    ))
                                                    .child(neutral_pill(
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
                                                        Button::new(("snap-tmore", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Ellipsis)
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
                                        .child(soft_pill(t.status, c, &tokens))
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
                                data_empty_block(
                                    IconName::Clock,
                                    "暂无结构快照记录",
                                    "确认上方 Schema 名称后点击右上角「捕获当前快照」，即可保存去重结构基线并诊断漂移",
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
                                                            .child(soft_pill(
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
                                                            .child(neutral_pill(
                                                                format!("{} 张表", s.table_count),
                                                                &tokens,
                                                            ))
                                                            .when_some(
                                                                s.label.clone().filter(|l| !l.is_empty()),
                                                                |d, lbl| {
                                                                    d.child(soft_pill(
                                                                        lbl,
                                                                        tokens.success,
                                                                        &tokens,
                                                                    ))
                                                                },
                                                            )
                                                            .when(is_a, |d| {
                                                                d.child(soft_pill(
                                                                    "基线 A",
                                                                    tokens.primary,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .when(is_b, |d| {
                                                                d.child(soft_pill(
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
                                                        Button::new(("snap-more", sid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Ellipsis)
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
    visible_limit: usize,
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
            visible_limit: 150,
            result: None,
            sync_editor: None,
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
                            Some(cx.new(|cx| {
                                EditorState::new(window, cx)
                                    .language("sql")
                                    .line_number(true)
                                    .default_value(sql)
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

impl Render for DataDiffPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "dd-src-conn",
            self.source_conn_id,
            &connections,
            &tokens,
            entity.clone(),
            |id, this: &mut Self, _, cx| {
                this.source_conn_id = Some(id);
                cx.notify();
            },
        );
        let dst_picker = conn_select_control(
            "dd-dst-conn",
            self.target_conn_id,
            &connections,
            &tokens,
            entity,
            |id, this: &mut Self, _, cx| {
                this.target_conn_id = Some(id);
                cx.notify();
            },
        );
        let sync_script_opt = self
            .result
            .as_ref()
            .map(|r| r.sync_script.clone())
            .filter(|s| !s.trim().is_empty());
        let dst_cid = self.target_conn_id.unwrap_or(0);

        div()
            .id("dd-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                full_width_content()
                    // Grouped Source vs Target data diff configuration card
                    .child(
                        settings_card(&tokens)
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_SM))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .child(
                                        Checkbox::new("dd-inc-del")
                                            .small()
                                            .checked(self.include_delete)
                                            .label("同步脚本包含 DELETE 语句（默认关闭防误删）")
                                            .on_click(cx.listener(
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
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .child(if let Some(res) = self.result.clone() {
                        let filtered_changes: Vec<_> = res
                            .changes
                            .iter()
                            .filter(|ch| {
                                self.kind_filter
                                    .is_none_or(|f| ch.kind.eq_ignore_ascii_case(f))
                            })
                            .collect();
                        let total_filtered = filtered_changes.len();
                        let shown_changes: Vec<_> = filtered_changes
                            .into_iter()
                            .take(self.visible_limit)
                            .cloned()
                            .collect();
                        let compared_cols = res.compared_columns.clone();

                        let filter_trough = segmented_trough(&tokens).children(
                            [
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
                                let active = self.kind_filter == f_val;
                                toolbar_segmented_item(("dd-flt", ix), lbl, active, &tokens)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.kind_filter = f_val;
                                        this.visible_limit = 150;
                                        cx.notify();
                                    }))
                            }),
                        );

                        section_card(&tokens)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(filter_trough)
                                    .child(neutral_pill(
                                        format!("一致 {} 行", res.identical_count),
                                        &tokens,
                                    )),
                            )
                            .when(res.truncated, |d2| {
                                d2.child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.warning,
                                    format!(
                                        "差异结果已达单次展示阈值：仅展示前 {} 条明细与同步语句，上方计数仍为全量统计。",
                                        res.changes.len()
                                    ),
                                ))
                            })
                            .when(!res.warnings.is_empty(), |d2| {
                                d2.child(
                                    callout_box(tokens.warning)
                                        .gap(px(SPACE_XS))
                                        .children(res.warnings.iter().map(|w| {
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.warning))
                                                .child(format!("• {w}"))
                                        })),
                                )
                            })
                            .when(!res.skipped_columns.is_empty(), |d2| {
                                d2.child(callout_row(
                                    IconName::Info,
                                    tokens.warning,
                                    format!(
                                        "已跳过二进制/LOB 列：{}",
                                        res.skipped_columns.join(", ")
                                    ),
                                ))
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .h(px(ROW_MENU))
                                            .px(px(SPACE_MD))
                                            .border_t_1()
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border))
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_LG))
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(div().w(px(96.0)).flex_shrink_0().child("差异类型"))
                                            .child(
                                                div()
                                                    .w(px(180.0))
                                                    .flex_shrink_0()
                                                    .truncate()
                                                    .child(format!(
                                                        "主键 ({})",
                                                        res.key_columns.join(", ")
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .child("逐列值对比（源值 → 目标值，变更列高亮）"),
                                            ),
                                    )
                                    .child(if shown_changes.is_empty() {
                                        data_empty_block(
                                            IconName::CircleCheck,
                                            "当前筛选条件下无差异行",
                                            "源表与目标表在所选维度的数据完全一致",
                                            &tokens,
                                        )
                                        .into_any_element()
                                    } else {
                                        div()
                                            .id("dd-changes-scroll")
                                            .max_h(px(320.0))
                                            .overflow_y_scrollbar()
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .children(shown_changes.into_iter().map(|ch| {
                                                        let (badge_txt, badge_color, row_bg) =
                                                            match ch.kind.as_str() {
                                                                "SOURCE_ONLY" => (
                                                                    "仅源表",
                                                                    tokens.success,
                                                                    tokens.diff_add_bg,
                                                                ),
                                                                "TARGET_ONLY" => (
                                                                    "仅目标",
                                                                    tokens.danger,
                                                                    tokens.diff_del_bg,
                                                                ),
                                                                _ => (
                                                                    "已修改",
                                                                    tokens.warning,
                                                                    tokens.row_update_bg,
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

                                                        let display_cols: Vec<String> =
                                                            if ch.kind == "MODIFIED"
                                                                && !ch.changed_columns.is_empty()
                                                            {
                                                                ch.changed_columns.clone()
                                                            } else {
                                                                compared_cols
                                                                    .iter()
                                                                    .take(12)
                                                                    .cloned()
                                                                    .collect()
                                                            };

                                                        div()
                                                            .min_h(px(ROW_LIST))
                                                            .px(px(SPACE_LG))
                                                            .py(px(SPACE_SM))
                                                            .bg(ThemeTokens::color(row_bg))
                                                            .border_l_2()
                                                            .border_b_1()
                                                            .border_color(ThemeTokens::color_alpha(
                                                                badge_color,
                                                                0.24,
                                                            ))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_LG))
                                                            .child(
                                                                div()
                                                                    .w(px(96.0))
                                                                    .flex_shrink_0()
                                                                    .child(soft_pill(
                                                                        badge_txt,
                                                                        badge_color,
                                                                        &tokens,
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
                                                                        tokens.text,
                                                                    ))
                                                                    .truncate()
                                                                    .child(pk_text),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .flex()
                                                                    .flex_wrap()
                                                                    .gap(px(SPACE_SM))
                                                                    .children(
                                                                        display_cols
                                                                            .into_iter()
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
                                                                                        m.get(&col)
                                                                                    })
                                                                                    .map(
                                                                                        ToString::to_string,
                                                                                    );
                                                                                let dst_v = ch
                                                                                    .target_values
                                                                                    .as_ref()
                                                                                    .and_then(|m| {
                                                                                        m.get(&col)
                                                                                    })
                                                                                    .map(
                                                                                        ToString::to_string,
                                                                                    );
                                                                                let chip_base = div()
                                                                                    .px(px(SPACE_SM))
                                                                                    .py(px(SPACE_2XS))
                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                    .bg(control_well_bg(&tokens))
                                                                                    .border_1()
                                                                                    .border_color(ThemeTokens::color(
                                                                                        if is_changed {
                                                                                            tokens.border
                                                                                        } else {
                                                                                            tokens.border_subtle
                                                                                        },
                                                                                    ))
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap(px(SPACE_XS))
                                                                                    .text_size(px(FONT_SM));

                                                                                match (src_v, dst_v) {
                                                                                    (Some(s), Some(t)) if is_changed => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(tokens.diff_del_bg))
                                                                                                    .font_family("monospace")
                                                                                                    .text_color(ThemeTokens::color(tokens.danger))
                                                                                                    .child(s),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                                                                                    .child("→"),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(tokens.diff_add_bg))
                                                                                                    .font_family("monospace")
                                                                                                    .text_color(ThemeTokens::color(tokens.success))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (Some(s), None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(tokens.diff_add_bg))
                                                                                                    .font_family("monospace")
                                                                                                    .text_color(ThemeTokens::color(tokens.success))
                                                                                                    .child(s),
                                                                                            )
                                                                                    }
                                                                                    (None, Some(t)) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .px(px(SPACE_XS))
                                                                                                    .rounded(ThemeTokens::radius_xs())
                                                                                                    .bg(ThemeTokens::color(tokens.diff_del_bg))
                                                                                                    .font_family("monospace")
                                                                                                    .text_color(ThemeTokens::color(tokens.danger))
                                                                                                    .child(t),
                                                                                            )
                                                                                    }
                                                                                    (None, None) => {
                                                                                        chip_base
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                                                                    .child(format!("{col}:")),
                                                                                            )
                                                                                            .child(null_pill(false, &tokens))
                                                                                    }
                                                                                    (Some(s), Some(_)) => {
                                                                                        chip_base
                                                                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                                                                            .child(format!("{col}: {s}"))
                                                                                    }
                                                                                }
                                                                            }),
                                                                    ),
                                                            )
                                                    })),
                                            )
                                            .into_any_element()
                                    })
                                    .when(total_filtered > self.visible_limit, |d2| {
                                        d2.child(
                                            div()
                                                .p(px(SPACE_SM))
                                                .border_t_1()
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
                                                .flex()
                                                .justify_center()
                                                .child(
                                                    Button::new("dd-load-more-rows")
                                                        .ghost()
                                                        .small()
                                                        .label(format!(
                                                            "加载更多差异行（已显示 {} / {}）",
                                                            self.visible_limit, total_filtered
                                                        ))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.visible_limit += 150;
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                    }),
                            )
                            .into_any_element()
                    } else {
                        data_empty_block(
                            IconName::Table2,
                            "配置源表与目标表后执行主键哈希对比",
                            "支持跨数据库方言按主键比对新增、修改与缺失行，并一键生成同步 DML 脚本",
                            &tokens,
                        )
                        .into_any_element()
                    })
                    .when_some(self.sync_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header("数据同步脚本预览", None, None, &tokens))
                                .child(
                                    div().h(px(210.0)).child(
                                        Editor::new(&ed).h_full().bordered(true).readonly(true),
                                    ),
                                ),
                        )
                    }),
            )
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
    candidates: Vec<(String, String)>, // (name, object_type)
    selected: HashSet<String>,
    result: Option<SchemaExportResponse>,
    ddl_editor: Option<Entity<EditorState>>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl SchemaExportPanelView {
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
            candidates: Vec::new(),
            selected: HashSet::new(),
            result: None,
            ddl_editor: None,
            busy: false,
            status_msg: None,
            _subscriptions: vec![search_sub, app_state_sub],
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
            update_weak(&weak, cx, |this, _, cx| {
                this.candidates = objs
                    .into_iter()
                    .map(|o| (o.name, o.object_type.to_ascii_uppercase()))
                    .collect();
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
                        this.ddl_editor = Some(cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("sql")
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
                                                        let default_dir = std::env::var("HOME")
                                                            .map(|h| {
                                                                PathBuf::from(h).join("Downloads")
                                                            })
                                                            .unwrap_or_else(|_| {
                                                                std::env::temp_dir()
                                                            });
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
                                                                            this.status_msg = Some((
                                                                                true,
                                                                                format!(
                                                                                    "已保存至 {}",
                                                                                    p.display()
                                                                                ),
                                                                            ))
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
                        data_empty_block(
                            IconName::Database,
                            "当前 Schema 暂无可导出对象",
                            "确认上方 Schema 名称后点击「刷新对象」即可加载表、视图与可编程对象",
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        let type_selector: AnyElement = if available_types.len() <= 3 {
                            segmented_trough(&tokens)
                                .child(
                                    toolbar_segmented_item(
                                        "se-ty-all",
                                        format!("全部 ({total_count})"),
                                        self.type_filter.is_none(),
                                        &tokens,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.type_filter = None;
                                        cx.notify();
                                    })),
                                )
                                .children(available_types.into_iter().enumerate().map(|(i, ty)| {
                                    let active = self.type_filter.as_deref() == Some(ty.as_str());
                                    let ty_click = ty.clone();
                                    toolbar_segmented_item(("se-ty", i), ty, active, &tokens)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.type_filter = Some(ty_click.clone());
                                            cx.notify();
                                        }))
                                }))
                                .into_any_element()
                        } else {
                            let cur_label = self
                                .type_filter
                                .clone()
                                .unwrap_or_else(|| format!("全部类型 ({total_count})"));
                            let cur_flt = self.type_filter.clone();
                            Button::new("se-ty-dropdown")
                                .outline()
                                .small()
                                .label(cur_label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    let e_all = entity.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(format!("全部类型 ({total_count})"))
                                            .checked(cur_flt.is_none())
                                            .on_click(move |_, _, cx| {
                                                e_all.update(cx, |this, cx| {
                                                    this.type_filter = None;
                                                    cx.notify();
                                                });
                                            }),
                                    );
                                    for ty in &available_types {
                                        let ty_v = ty.clone();
                                        let ent = entity.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(ty.clone())
                                                .checked(cur_flt.as_deref() == Some(ty.as_str()))
                                                .on_click(move |_, _, cx| {
                                                    ent.update(cx, |this, cx| {
                                                        this.type_filter = Some(ty_v.clone());
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }
                                    menu
                                })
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
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, _, cx| {
                                                        if !this.selected.remove(&nm_row) {
                                                            this.selected.insert(nm_row.clone());
                                                        }
                                                        cx.notify();
                                                    }),
                                                )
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
                                                                .on_click(cx.listener(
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
    cron_preview: Vec<String>,
    sql_editor: Entity<EditorState>,
    format: ExportFormat,
    tasks: Vec<ScheduledQueryRecord>,
    runs: Vec<ScheduledQueryRunRecord>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl ScheduledExportsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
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
            cron_preview: Vec::new(),
            sql_editor: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .line_number(true)
                    .default_value("SELECT * FROM orders LIMIT 1000")
            }),
            format: ExportFormat::Csv,
            tasks: Vec::new(),
            runs: Vec::new(),
            busy: false,
            status_msg: None,
            _app_state_sub,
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
        let fmts = [
            (ExportFormat::Csv, "CSV · 逗号分隔表格 (.csv)"),
            (ExportFormat::Json, "JSON · 结构化数组 (.json)"),
            (ExportFormat::Sql, "SQL · INSERT 脚本 (.sql)"),
            (ExportFormat::Xml, "XML · 标记文档 (.xml)"),
            (ExportFormat::Markdown, "Markdown · 文本表格 (.md)"),
            (ExportFormat::Xlsx, "Excel · 工作簿 (.xlsx)"),
        ];
        let cur_fmt = self.format;
        let cur_fmt_label = fmts
            .iter()
            .find(|(f, _)| *f == cur_fmt)
            .map(|(_, l)| *l)
            .unwrap_or("CSV");
        let entity = cx.entity().clone();
        let ent_fmt = entity.clone();
        let ent_tz = entity.clone();

        let fmt_dropdown = Button::new("sq-fmt-select")
            .outline()
            .w_full()
            .dropdown_caret(true)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(cur_fmt_label),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(240.0));
                for (f, lbl) in fmts {
                    let ent = ent_fmt.clone();
                    menu = menu.item(
                        PopupMenuItem::new(lbl)
                            .checked(cur_fmt == f)
                            .on_click(move |_, _, cx| {
                                ent.update(cx, |this, cx| {
                                    this.format = f;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let cur_tz = self.tz_input.read(cx).value().trim().to_string();
        let tz_dropdown = Button::new("sq-tz-preset")
            .outline()
            .label("常用时区")
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(196.0));
                for tz in [
                    "Asia/Shanghai",
                    "UTC",
                    "Asia/Tokyo",
                    "America/New_York",
                    "Europe/London",
                ] {
                    let ent = ent_tz.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tz)
                            .checked(cur_tz == tz)
                            .on_click(move |_, window, cx| {
                                ent.update(cx, |this, cx| {
                                    this.tz_input.update(cx, |inp, cx| {
                                        inp.set_value(tz, window, cx);
                                    });
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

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
                                data_empty_block(
                                    IconName::Clock,
                                    "暂无定时查询导出任务",
                                    "配置上方 Cron 周期、导出格式与只读查询后点击右上角「创建定时导出」",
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
                                                                soft_pill(
                                                                    "已启用",
                                                                    tokens.success,
                                                                    &tokens,
                                                                )
                                                            } else {
                                                                neutral_pill("已停用", &tokens)
                                                            })
                                                            .child(soft_pill(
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
                                                            .child(mono_code_pill(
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
                                                                    .font_family("monospace")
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
                                                        Button::new(("sq-more", tid as usize))
                                                            .ghost()
                                                            .small()
                                                            .icon(IconName::Ellipsis)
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
                                                .child(neutral_pill(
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
                                                        .font_family("monospace")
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
                                                                move |_this, _, window, cx| {
                                                                    let src =
                                                                        PathBuf::from(&fp_save);
                                                                    let default_dir =
                                                                        std::env::var("HOME")
                                                                            .map(|h| {
                                                                                PathBuf::from(h)
                                                                                    .join("Downloads")
                                                                            })
                                                                            .unwrap_or_else(|_| {
                                                                                std::env::temp_dir()
                                                                            });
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
                                                                                            this.status_msg = Some((
                                                                                                true,
                                                                                                format!(
                                                                                                    "已下载保存至 {}",
                                                                                                    p.display()
                                                                                                ),
                                                                                            ))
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
                                                    Button::new(("sqr-cp", r.id as usize))
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Copy)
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
                EditorState::new(window, cx)
                    .language("sql")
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
        let (tokens, connections, active_transfer) = {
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
            (st.tokens(), st.connections.clone(), active_op)
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "dt-src-conn",
            self.source_conn_id,
            &connections,
            &tokens,
            entity.clone(),
            |id, this: &mut Self, window, cx| {
                this.source_conn_id = Some(id);
                this.load_metadata(true, id, None, window, cx);
                cx.notify();
            },
        );
        let dst_picker = conn_select_control(
            "dt-dst-conn",
            self.target_conn_id,
            &connections,
            &tokens,
            entity.clone(),
            |id, this: &mut Self, window, cx| {
                this.target_conn_id = Some(id);
                this.load_metadata(false, id, None, window, cx);
                cx.notify();
            },
        );

        let src_schemas_menu = self.src_schemas.clone();
        let src_tables_menu = self.src_tables.clone();
        let dst_schemas_menu = self.dst_schemas.clone();
        let dst_tables_menu = self.dst_tables.clone();
        let ent_src_sc = entity.clone();
        let ent_src_tbl = entity.clone();
        let ent_dst_sc = entity.clone();
        let ent_dst_tbl = entity;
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
                                            let ent = ent_src_sc.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(sc.clone()).on_click(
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
                                            let ent = ent_src_tbl.clone();
                                            menu = menu.item(
                                                PopupMenuItem::new(tbl.clone()).on_click(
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
                                        let ent = ent_dst_sc.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(sc.clone()).on_click(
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
                                        let ent = ent_dst_tbl.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(tbl.clone()).on_click(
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
                                        segmented_trough(&tokens)
                                            .w_full()
                                            .child(
                                                segmented_text_item(
                                                    "dt-mode-tbl",
                                                    "源表直传",
                                                    !self.use_sql_source,
                                                    false,
                                                    &tokens,
                                                )
                                                .flex_1()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.use_sql_source = false;
                                                    cx.notify();
                                                })),
                                            )
                                            .child(
                                                segmented_text_item(
                                                    "dt-mode-sql",
                                                    "自定义 SELECT 查询",
                                                    self.use_sql_source,
                                                    false,
                                                    &tokens,
                                                )
                                                .flex_1()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.use_sql_source = true;
                                                    cx.notify();
                                                })),
                                            )
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "目标写入冲突策略",
                                        segmented_trough(&tokens)
                                            .w_full()
                                            .children(
                                                [
                                                    (ImportConflictMode::Insert, "INSERT"),
                                                    (ImportConflictMode::Skip, "SKIP"),
                                                    (ImportConflictMode::Upsert, "UPSERT"),
                                                ]
                                                .into_iter()
                                                .enumerate()
                                                .map(|(i, (cm, lbl))| {
                                                    let active = self.conflict_mode == cm;
                                                    segmented_text_item(
                                                        ("dt-cm", i),
                                                        lbl,
                                                        active,
                                                        false,
                                                        &tokens,
                                                    )
                                                    .flex_1()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.conflict_mode = cm;
                                                        cx.notify();
                                                    }))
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
                                                .child(soft_pill(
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
                                        .font_family("monospace")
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
                                                .map(|c| soft_pill(c.clone(), tokens.success, &tokens)),
                                        )
                                        .when(extra_matched > 0, |d2| {
                                            d2.child(neutral_pill(
                                                format!("+{extra_matched} 匹配列"),
                                                &tokens,
                                            ))
                                        })
                                        .children(prep.skipped_source_columns.iter().take(8).map(
                                            |c| {
                                                soft_pill(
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
                        let pct = op.progress_pct.unwrap_or(15) as f32;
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
                                .child(progress_meter(
                                    pct.clamp(5.0, 100.0),
                                    tokens.primary,
                                    6.0,
                                    &tokens,
                                )),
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
// 7. Table Relations Panel (`ManagementSection::TableRelations`)
// ---------------------------------------------------------------------------

pub struct TableRelationsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    left_table_input: Entity<InputState>,
    left_col_input: Entity<InputState>,
    right_table_input: Entity<InputState>,
    right_col_input: Entity<InputState>,
    view_data: Option<TableRelationsView>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl TableRelationsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            left_table_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 orders")),
            left_col_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 customer_id")),
            right_table_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 customers")),
            right_col_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 id")),
            view_data: None,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            self.view_data = None;
            cx.notify();
            return;
        };
        match self.services.engine.table_relations_view(cid) {
            Ok(v) => self.view_data = Some(v),
            Err(e) => self.status_msg = Some((false, e.message)),
        }
        cx.notify();
    }

    fn broadcast_relations_changed(&self, cid: i64, cx: &mut Context<Self>) {
        self.app_state.update(cx, |_, cx| {
            cx.emit(WorkbenchEvent::TableRelationsChanged { connection_id: cid });
        });
    }

    fn add_custom_relation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lt = self.left_table_input.read(cx).value().trim().to_string();
        let lc = self.left_col_input.read(cx).value().trim().to_string();
        let rt = self.right_table_input.read(cx).value().trim().to_string();
        let rc = self.right_col_input.read(cx).value().trim().to_string();
        if lt.is_empty() || lc.is_empty() || rt.is_empty() || rc.is_empty() {
            self.status_msg = Some((false, "请完整填写源表、源列、目标表与目标列。".into()));
            cx.notify();
            return;
        }
        self.decide(&lt, &lc, &rt, &rc, "CONFIRMED", cx);
        self.left_table_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.left_col_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.right_table_input
            .update(cx, |i, cx| i.set_value("", window, cx));
        self.right_col_input
            .update(cx, |i, cx| i.set_value("", window, cx));
    }

    fn decide(
        &mut self,
        lt: &str,
        lc: &str,
        rt: &str,
        rc: &str,
        status: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        match self
            .services
            .engine
            .decide_table_relation(cid, lt, lc, rt, rc, status, "desktop")
        {
            Ok(_) => {
                self.status_msg = Some((
                    true,
                    format!(
                        "已标记关系 {lt}.{lc} = {rt}.{rc} 为 {status}，已同步刷新编辑器智能补全"
                    ),
                ));
                self.broadcast_relations_changed(cid, cx);
                self.reload(cx);
            }
            Err(e) => {
                self.status_msg = Some((false, e.message));
                cx.notify();
            }
        }
    }
}

impl Render for TableRelationsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let Some(data) = self.view_data.clone() else {
            return data_empty_block(
                IconName::Link,
                "暂无表关系数据",
                "请先选择一个活动数据库连接以管理自定义关联与候选挖掘",
                &tokens,
            )
            .into_any_element();
        };

        div()
            .id("tr-scroll")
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
                                        .child(neutral_pill(
                                            format!(
                                                "已扫描 {} 条历史 SQL",
                                                data.scanned_statements
                                            ),
                                            &tokens,
                                        ))
                                        .child(neutral_pill(
                                            format!("已决策 {}", data.decided.len()),
                                            &tokens,
                                        ))
                                        .child(soft_pill(
                                            format!("候选 {}", data.mined.len()),
                                            tokens.primary,
                                            &tokens,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .flex_shrink_0()
                                        .child(
                                            Button::new("tr-refresh")
                                                .outline()
                                                .small()
                                                .icon(IconName::RefreshCw)
                                                .label("重新挖掘")
                                                .on_click(
                                                    cx.listener(|this, _, _, cx| this.reload(cx)),
                                                ),
                                        )
                                        .child(
                                            Button::new("tr-add-custom")
                                                .primary()
                                                .small()
                                                .icon(IconName::Plus)
                                                .label("保存自定义关系")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.add_custom_relation(window, cx);
                                                })),
                                        ),
                                ),
                        ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    // Two-column CONTROL_MD form (zero placeholder clipping)
                    .child(
                        form_section(
                            "手动新增自定义表关系",
                            Some("保存后立即生效于 SQL 编辑器智能 JOIN 关联补全".into()),
                            &tokens,
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    "源表名 *",
                                    Input::new(&self.left_table_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(labeled_field(
                                    "目标表名 *",
                                    Input::new(&self.right_table_input).into_any_element(),
                                    None,
                                    &tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    "源关联列名 *",
                                    Input::new(&self.left_col_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(labeled_field(
                                    "目标关联列名 *",
                                    Input::new(&self.right_col_input).into_any_element(),
                                    None,
                                    &tokens,
                                )),
                        ),
                    )
                    // Decided relations
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                format!("已决策关系 ({})", data.decided.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if data.decided.is_empty() {
                                div()
                                    .py(px(SPACE_MD))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("暂无已确认或已忽略的表关联记录")
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(data.decided.into_iter().map(|r| {
                                        let rid = r.id;
                                        let cid = r.connection_id;
                                        list_row(("tr-dec-row", rid as usize), false, &tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(if r.status == "CONFIRMED" {
                                                        soft_pill("已确认", tokens.success, &tokens)
                                                    } else {
                                                        neutral_pill("已忽略", &tokens)
                                                    })
                                                    .child(render_relation_expr(
                                                        &r.left_table,
                                                        &r.left_column,
                                                        &r.right_table,
                                                        &r.right_column,
                                                        &tokens,
                                                    )),
                                            )
                                            .child(
                                                Button::new(("tr-rm", rid as usize))
                                                    .ghost()
                                                    .small()
                                                    .icon(IconName::Trash)
                                                    .label("移除")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = this
                                                            .services
                                                            .engine
                                                            .remove_table_relation(
                                                                cid, rid, "desktop",
                                                            );
                                                        this.broadcast_relations_changed(cid, cx);
                                                        this.reload(cx);
                                                    })),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    )
                    // Mined candidates
                    .child(
                        section_card(&tokens)
                            .child(group_header(
                                format!("从 SQL 历史挖掘的候选关联 ({})", data.mined.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if data.mined.is_empty() {
                                data_empty_block(
                                    IconName::Link,
                                    "暂无待审核的候选 JOIN 关联",
                                    "在 SQL 工作台执行包含 JOIN 的查询后，点击右上角「重新挖掘」即可自动提取候选关联",
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(data.mined.into_iter().enumerate().map(|(i, m)| {
                                        let (lt, lc, rt, rc) = (
                                            m.left_table.clone(),
                                            m.left_column.clone(),
                                            m.right_table.clone(),
                                            m.right_column.clone(),
                                        );
                                        let (lt2, lc2, rt2, rc2) =
                                            (lt.clone(), lc.clone(), rt.clone(), rc.clone());
                                        list_row(("tr-mined-row", i), false, &tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .child(soft_pill(
                                                        format!("命中 {} 次", m.hits),
                                                        tokens.primary,
                                                        &tokens,
                                                    ))
                                                    .child(render_relation_expr(
                                                        &lt, &lc, &rt, &rc, &tokens,
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .flex_shrink_0()
                                                    .child(
                                                        Button::new(("tr-conf", i))
                                                            .secondary()
                                                            .small()
                                                            .label("确认关联")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.decide(
                                                                        &lt,
                                                                        &lc,
                                                                        &rt,
                                                                        &rc,
                                                                        "CONFIRMED",
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("tr-rej", i))
                                                            .ghost()
                                                            .small()
                                                            .label("忽略")
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.decide(
                                                                        &lt2,
                                                                        &lc2,
                                                                        &rt2,
                                                                        &rc2,
                                                                        "REJECTED",
                                                                        cx,
                                                                    );
                                                                },
                                                            )),
                                                    ),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
            .into_any_element()
    }
}

// ---------------------------------------------------------------------------
// 8. Full-Schema Data Search Panel (`ManagementSection::DataSearch`)
// ---------------------------------------------------------------------------

pub struct DataSearchPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    keyword_input: Entity<InputState>,
    schema_input: Entity<InputState>,
    max_tables_input: Entity<InputState>,
    max_rows_input: Entity<InputState>,
    time_budget_input: Entity<InputState>,
    response: Option<DataSearchResponse>,
    busy: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl DataSearchPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_sc = app_state.read(cx).explorer_schema.clone().unwrap_or_default();
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            keyword_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("输入要检索的字段值关键字...")),
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("留空使用默认 Schema")
                    .default_value(default_sc)
            }),
            max_tables_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("100").default_value("100")),
            max_rows_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("20").default_value("20")),
            time_budget_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("30").default_value("30")),
            response: None,
            busy: false,
            error: None,
            _app_state_sub,
        }
    }

    fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cid) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let keyword = self.keyword_input.read(cx).value().trim().to_string();
        if keyword.is_empty() {
            self.error = Some("检索关键字不能为空。".into());
            cx.notify();
            return;
        }
        let schema = {
            let v = self.schema_input.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let max_tables = self.max_tables_input.read(cx).value().trim().parse().ok();
        let max_rows = self.max_rows_input.read(cx).value().trim().parse().ok();
        let time_budget = self.time_budget_input.read(cx).value().trim().parse().ok();
        let profile = self.app_state.read(cx).connection_by_id(cid).cloned();

        self.busy = true;
        self.error = None;
        self.response = None;
        cx.notify();

        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format!("全库数据检索 ({keyword})"),
                Some("将在目标 Schema 下扫描多张基础表以检索匹配值。".into()),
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

            let res = run_on_tokio(async move {
                services
                    .ops
                    .data_search
                    .search(&DataSearchRequest {
                        connection_id: cid,
                        schema_name: schema,
                        keyword,
                        max_tables,
                        max_rows_per_table: max_rows,
                        time_budget_secs: time_budget,
                        production_confirmation: prod_confirm,
                        actor: Some("desktop".into()),
                    })
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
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
        let tokens = self.app_state.read(cx).tokens();
        let cid = self.app_state.read(cx).active_connection_id.unwrap_or(0);
        let summary_txt = match &self.response {
            Some(resp) => format!(
                "已扫描 {}/{} 张表 · 命中 {} 张表（{} ms）",
                resp.scanned_tables,
                resp.total_tables,
                resp.hits.len(),
                resp.elapsed_ms
            ),
            None => "自动跳过视图与二进制/LOB 列，在预算阈值保护下检索匹配行".to_string(),
        };

        div()
            .id("ds-scroll")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    // Grouped full-schema search configuration card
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
                                            .child(summary_txt),
                                    )
                                    .child(
                                        Button::new("ds-go")
                                            .primary()
                                            .small()
                                            .icon(IconName::Search)
                                            .label("开始检索")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_search(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "检索关键字 *",
                                        Input::new(&self.keyword_input)
                                            .cleanable(true)
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "限定 Schema（可选）",
                                        Input::new(&self.schema_input).into_any_element(),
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
                        d.child(inline_feedback_banner(false, e, &tokens))
                    })
                    .child(if let Some(resp) = self.response.clone() {
                        section_card(&tokens)
                            .when(!resp.complete, |d2| {
                                d2.child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.warning,
                                    format!(
                                        "检索已触达保护预算上限：{}",
                                        resp.stop_reason
                                            .as_deref()
                                            .unwrap_or("已达到表数或时间阈值")
                                    ),
                                ))
                            })
                            .child(group_header(
                                format!("检索结果（命中 {} 张表）", resp.hits.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if resp.hits.is_empty() {
                                data_empty_block(
                                    IconName::Search,
                                    "未检索到包含该关键字的数据行",
                                    format!(
                                        "已在预算范围内扫描 {}/{} 张表（耗时 {} ms）",
                                        resp.scanned_tables, resp.total_tables, resp.elapsed_ms
                                    ),
                                    &tokens,
                                )
                                .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(resp.hits.into_iter().enumerate().map(|(i, hit)| {
                                        let sql = hit.drill_down_sql.clone();
                                        let tbl_title = format!("检索命中: {}", hit.table_name);
                                        list_row(("ds-hit-row", i), false, &tokens)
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
                                                                    .child(hit.table_name),
                                                            )
                                                            .child(soft_pill(
                                                                format!(
                                                                    "{} 样本行",
                                                                    hit.sample_rows.len()
                                                                ),
                                                                tokens.primary,
                                                                &tokens,
                                                            )),
                                                    )
                                                    .child({
                                                        let extra_cols =
                                                            hit.matched_columns.len().saturating_sub(10);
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
                                                                    .child("命中列："),
                                                            )
                                                            .children(
                                                                hit.matched_columns
                                                                    .iter()
                                                                    .take(10)
                                                                    .map(|c| {
                                                                        soft_pill(
                                                                            c.clone(),
                                                                            tokens.primary,
                                                                            &tokens,
                                                                        )
                                                                    }),
                                                            )
                                                            .when(extra_cols > 0, |d2| {
                                                                d2.child(neutral_pill(
                                                                    format!("+{extra_cols}"),
                                                                    &tokens,
                                                                ))
                                                            })
                                                    }),
                                            )
                                            .child(
                                                Button::new(("ds-open-sql", i))
                                                    .secondary()
                                                    .small()
                                                    .icon(IconName::FileCode)
                                                    .label("打开钻取查询")
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        send_sql_to_workbench(
                                                            &this.app_state,
                                                            cid,
                                                            None,
                                                            tbl_title.clone(),
                                                            sql.clone(),
                                                            cx,
                                                        );
                                                    })),
                                            )
                                    }))
                                    .into_any_element()
                            })
                            .into_any_element()
                    } else {
                        data_empty_block(
                            IconName::Search,
                            "输入关键字开始全库数据检索",
                            "命中目标表后可一键跳转至 SQL 工作台执行钻取查询",
                            &tokens,
                        )
                        .into_any_element()
                    }),
            )
    }
}

trait DataWhenExt: Sized {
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

impl DataWhenExt for gpui_kit::Div {}
impl DataWhenExt for Button {}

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
}
