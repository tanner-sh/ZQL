use crate::i18n::data::{self as i18n, DataMsg};
use crate::runtime::{
    delete_scheduled_query, delete_schema_snapshot, delete_snapshot_target,
    ensure_production_confirmation, list_scheduled_queries, list_scheduled_query_runs,
    list_snapshot_targets, request_confirmation, run_on_tokio, update_weak,
};
use crate::style::{
    callout_box, callout_row, centered_content, control_well_bg, flat_row, form_cell, form_row,
    format_byte_size, full_width_content, group_header, inline_field, labeled_field, list_row,
    mono_code_pill, neutral_pill, panel_toolbar, progress_meter, section_card, settings_card,
    soft_pill, task_kind_badge,
};
use gpui_kit::{
    AnyElement, AppContext as _, ClipboardItem, Context, ElementId, Entity,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Side, Sizable as _,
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
    ConnectionProfile, DbType, ErrorCode, ExportFormat, ImportConflictMode, StatusKind,
    WorkspaceStatus, i18n::Locale,
};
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
    AppState, CONTROL_SM, ConfirmationPrompt, FONT_LG, FONT_MD, FONT_SM, ICON_LG, ICON_SM,
    ROW_LIST, ROW_LIST_TWO_LINE, ROW_MENU, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, ThemeTokens, WorkbenchEvent, active_mono_font, connection_avatar,
    connection_env_badge, connection_menu_item_for, inline_feedback_banner, null_pill,
    readonly_badge_for, segmented_text_item, segmented_trough, type_chip,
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

fn export_run_status_pill(
    status: Option<&str>,
    locale: Locale,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    let raw = status.map(str::trim).filter(|s| !s.is_empty());
    let Some(s) = raw else {
        return neutral_pill(DataMsg::StatusNotRun.get(locale), tokens);
    };
    match s.to_ascii_uppercase().as_str() {
        "SUCCESS" | "COMPLETED" | "OK" => {
            soft_pill(DataMsg::StatusSuccess.get(locale), tokens.success, tokens)
        }
        "FAILED" | "ERROR" => soft_pill(DataMsg::StatusFailed.get(locale), tokens.danger, tokens),
        "RUNNING" => soft_pill(DataMsg::StatusRunning.get(locale), tokens.primary, tokens),
        _ => neutral_pill(s.to_string(), tokens),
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
    locale: Locale,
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
                        .unwrap_or_else(|| {
                            DataMsg::SelectConnectionPlaceholder.get(locale).to_string()
                        }),
                ),
        )
        .when_some(selected, |d, c| {
            d.child(connection_env_badge(c.environment, &c.tags, tokens))
                .when(c.readonly, |d2| d2.child(readonly_badge_for(locale, tokens)))
        });

    let list = connections.to_vec();
    Button::new(id)
        .outline()
        .w_full()
        .dropdown_caret(true)
        .child(trigger)
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu
                .min_w(px(296.0))
                .max_h(px(320.0))
                .scrollable(true)
                .check_side(Side::Right);
            if list.is_empty() {
                menu = menu.item(
                    PopupMenuItem::new(DataMsg::NoConnectionsAvailable.get(locale)).disabled(true),
                );
            } else {
                for c in &list {
                    let cid = c.id;
                    let checked = selected_id == Some(cid);
                    let ent = entity.clone();
                    let cb = on_pick.clone();
                    menu = menu.item(
                        connection_menu_item_for(c, false, checked, locale).on_click(
                            move |_, window, cx| {
                                ent.update(cx, |this, cx| {
                                    cb(cid, this, window, cx);
                                });
                            },
                        ),
                    );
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
    _subscriptions: Vec<Subscription>,
}

impl SchemaDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.source_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaDiffSrcSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.target_schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaDiffDstSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            source_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SchemaDiffSrcSchemaPlaceholder.get(locale))
            }),
            target_schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SchemaDiffDstSchemaPlaceholder.get(locale))
            }),
            include_drops: false,
            result: None,
            ddl_editor: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub],
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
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
        let (tokens, locale, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.connections.clone())
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "sd-src-conn",
            self.source_conn_id,
            &connections,
            locale,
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
            locale,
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
                                            .label(DataMsg::SchemaDiffIncludeDrops.get(locale))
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
                                                        .label(
                                                            DataMsg::SchemaDiffBtnCopyDdl
                                                                .get(locale),
                                                        )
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
                                                        .label(
                                                            DataMsg::BtnSendToSqlWorkbench
                                                                .get(locale),
                                                        )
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
                                                                let loc =
                                                                    this.app_state.read(cx).locale();
                                                                send_sql_to_workbench(
                                                                    &this.app_state,
                                                                    dst_cid,
                                                                    sc,
                                                                    DataMsg::SchemaDiffMigrationTabTitle
                                                                        .get(loc)
                                                                        .to_string(),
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
                                                    .label(DataMsg::SchemaDiffBtnCompare.get(locale))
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
                                    .child(labeled_field(
                                        DataMsg::LabelSourceConnRequired.get(locale),
                                        src_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetConnRequired.get(locale),
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::LabelSourceSchemaOptional.get(locale),
                                        Input::new(&self.source_schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetSchemaOptional.get(locale),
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
                                DataMsg::SchemaDiffResultHeading.get(locale),
                                None,
                                Some(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(soft_pill(
                                            i18n::format_schema_diff_added(
                                                res.added_tables,
                                                locale,
                                            ),
                                            tokens.success,
                                            &tokens,
                                        ))
                                        .child(soft_pill(
                                            i18n::format_schema_diff_modified(
                                                res.modified_tables,
                                                locale,
                                            ),
                                            tokens.warning,
                                            &tokens,
                                        ))
                                        .child(soft_pill(
                                            i18n::format_schema_diff_removed(
                                                res.removed_tables,
                                                locale,
                                            ),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                        .child(neutral_pill(
                                            i18n::format_schema_diff_identical(
                                                res.identical_tables,
                                                locale,
                                            ),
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
                                                        .child(
                                                            i18n::format_schema_diff_warnings_heading(
                                                                res.warnings.len(),
                                                                locale,
                                                            ),
                                                        ),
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
                                    DataMsg::SchemaDiffIdenticalTitle.get(locale),
                                    i18n::format_schema_diff_identical_subtitle(
                                        res.identical_tables,
                                        locale,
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
                                                    DataMsg::SchemaDiffStatusAdded.get(locale),
                                                    tokens.success,
                                                    tokens.diff_add_bg,
                                                    tokens.success,
                                                ),
                                                "REMOVED" | "ONLY_IN_TARGET" => (
                                                    DataMsg::SchemaDiffStatusRemoved.get(locale),
                                                    tokens.danger,
                                                    tokens.diff_del_bg,
                                                    tokens.danger,
                                                ),
                                                _ => (
                                                    DataMsg::SchemaDiffStatusModified.get(locale),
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
                            DataMsg::SchemaDiffEmptyTitle.get(locale),
                            DataMsg::SchemaDiffEmptySubtitle.get(locale),
                            &tokens,
                        )
                        .into_any_element()
                    })
                    .when_some(self.ddl_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    DataMsg::SchemaDiffDdlPreviewHeading.get(locale),
                                    None,
                                    None,
                                    &tokens,
                                ))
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
    _subscriptions: Vec<Subscription>,
}

impl SchemaSnapshotsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (last_connection_id, default_sc, locale) = {
            let state = app_state.read(cx);
            (
                state.active_connection_id,
                infer_default_snapshot_schema(state),
                state.locale(),
            )
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SnapshotsSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.label_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SnapshotsLabelPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SnapshotsSchemaPlaceholder.get(locale))
                    .default_value(default_sc.clone())
            }),
            label_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SnapshotsLabelPlaceholder.get(locale))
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
            _subscriptions: vec![app_state_sub, lang_sub],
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
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok((cap, _)) => {
                        this.status_msg = Some((
                            true,
                            if cap.deduplicated {
                                i18n::format_snapshot_deduplicated(cap.snapshot.id, locale)
                            } else {
                                i18n::format_snapshot_captured(
                                    cap.snapshot.id,
                                    cap.snapshot.table_count,
                                    locale,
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
        let (cid_opt, locale) = {
            let st = self.app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let Some(cid) = cid_opt else {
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
                self.status_msg = Some((
                    true,
                    i18n::format_snapshot_target_saved(&schema, &cron, &tz, locale),
                ));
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
        let locale = self.app_state.read(cx).locale();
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
                    i18n::format_snapshot_target_toggled(
                        updated.enabled,
                        &updated.schema_name,
                        locale,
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
        let locale = self.app_state.read(cx).locale();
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
            i18n::format_snapshot_target_loaded(&target.schema_name, locale),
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
        let (tokens, locale, cid, inferred) = {
            let state = self.app_state.read(cx);
            (
                state.tokens(),
                state.locale(),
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
                                                i18n::format_snapshot_count_pill(
                                                    self.snapshots.len(),
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                            .child(neutral_pill(
                                                i18n::format_snapshot_target_count_pill(
                                                    self.targets.len(),
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                            .when_some(a_opt, |d, aid| {
                                                d.child(soft_pill(
                                                    i18n::format_snapshot_baseline_a_pill(
                                                        aid, locale,
                                                    ),
                                                    tokens.primary,
                                                    &tokens,
                                                ))
                                            })
                                            .when_some(b_opt, |d, bid| {
                                                d.child(soft_pill(
                                                    i18n::format_snapshot_target_b_pill(
                                                        bid, locale,
                                                    ),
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
                                                        .label(
                                                            DataMsg::SnapshotsBtnCompareAb
                                                                .get(locale),
                                                        )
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
                                                    .label(DataMsg::BtnRefresh.get(locale))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.reload(cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("snap-capture-btn")
                                                    .primary()
                                                    .small()
                                                    .icon(IconName::Save)
                                                    .label(
                                                        DataMsg::SnapshotsBtnCapture.get(locale),
                                                    )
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
                                        DataMsg::SnapshotsLabelSchemaRequired.get(locale),
                                        Input::new(&self.schema_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SnapshotsLabelNoteOptional.get(locale),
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
                                DataMsg::SnapshotsScheduleHeading.get(locale),
                                Some(DataMsg::SnapshotsScheduleSubtitle.get(locale).into()),
                                Some(
                                    Button::new("snap-save-target")
                                        .secondary()
                                        .small()
                                        .icon(IconName::Clock)
                                        .label(DataMsg::SnapshotsBtnSaveTarget.get(locale))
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
                                        DataMsg::SnapshotsLabelCron.get(locale),
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTimezone.get(locale),
                                        Input::new(&self.tz_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(
                                        div().w(px(140.0)).flex_shrink_0().child(labeled_field(
                                            DataMsg::SnapshotsLabelKeepCount.get(locale),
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
                                                        soft_pill(
                                                            DataMsg::StatusEnabled.get(locale),
                                                            tokens.success,
                                                            &tokens,
                                                        )
                                                    } else {
                                                        neutral_pill(
                                                            DataMsg::StatusDisabled.get(locale),
                                                            &tokens,
                                                        )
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
                                                        i18n::format_snapshot_keep_pill(
                                                            t.keep_snapshots,
                                                            locale,
                                                        ),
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
                                                            .label(DataMsg::BtnEdit.get(locale))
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
                                                                    menu.min_w(px(196.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    DataMsg::SnapshotsMenuDisableTarget
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuEnableTarget
                                                                                        .get(locale)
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
                                                                                DataMsg::SnapshotsMenuDeleteTarget
                                                                                    .get(locale),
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
                            Some(tid) => i18n::format_snapshot_pair_diff_title(
                                dr.baseline_id,
                                tid,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables,
                                locale,
                            ),
                            None => i18n::format_snapshot_live_drift_title(
                                dr.baseline_id,
                                dr.diff.added_tables,
                                dr.diff.modified_tables,
                                dr.diff.removed_tables,
                                locale,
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
                                                .label(DataMsg::BtnCollapse.get(locale))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.drift = None;
                                                    cx.notify();
                                                })),
                                        ),
                                )
                                .children(changed_tables.into_iter().take(20).map(|t| {
                                    let (status_lbl, c, row_bg) = match t.status.as_str() {
                                        "ADDED" => (
                                            DataMsg::DriftStatusAdded.get(locale).to_string(),
                                            tokens.success,
                                            tokens.diff_add_bg,
                                        ),
                                        "REMOVED" => (
                                            DataMsg::DriftStatusRemoved.get(locale).to_string(),
                                            tokens.danger,
                                            tokens.diff_del_bg,
                                        ),
                                        "MODIFIED" => (
                                            DataMsg::DriftStatusModified.get(locale).to_string(),
                                            tokens.warning,
                                            tokens.row_update_bg,
                                        ),
                                        _ => (t.status, tokens.warning, tokens.row_update_bg),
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
                                        .child(soft_pill(status_lbl, c, &tokens))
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
                                i18n::format_snapshot_timeline_heading(
                                    self.snapshots.len(),
                                    locale,
                                ),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.snapshots.is_empty() {
                                data_empty_block(
                                    IconName::Clock,
                                    DataMsg::SnapshotsEmptyTitle.get(locale),
                                    DataMsg::SnapshotsEmptySubtitle.get(locale),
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
                                                                i18n::format_table_count_pill(
                                                                    s.table_count,
                                                                    locale,
                                                                ),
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
                                                                    DataMsg::SnapshotsBadgeBaselineA
                                                                        .get(locale),
                                                                    tokens.primary,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .when(is_b, |d| {
                                                                d.child(soft_pill(
                                                                    DataMsg::SnapshotsBadgeTargetB
                                                                        .get(locale),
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
                                                            .child(i18n::format_snapshot_meta_line(
                                                                &s.captured_at,
                                                                &s.last_seen_at,
                                                                &s.checksum_sha256[..s
                                                                    .checksum_sha256
                                                                    .len()
                                                                    .min(12)],
                                                                locale,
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
                                                            .label(
                                                                DataMsg::SnapshotsBtnDriftLive
                                                                    .get(locale),
                                                            )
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
                                                            .tooltip(
                                                                DataMsg::SnapshotsTooltipMore
                                                                    .get(locale),
                                                            )
                                                            .dropdown_menu(
                                                                move |menu: PopupMenu, _, _| {
                                                                    let e1 = ent_menu.clone();
                                                                    let e2 = ent_menu.clone();
                                                                    let e3 = ent_menu.clone();
                                                                    menu.min_w(px(200.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if is_a {
                                                                                    DataMsg::SnapshotsMenuClearA
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuSetA
                                                                                        .get(locale)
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
                                                                                    DataMsg::SnapshotsMenuClearB
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::SnapshotsMenuSetB
                                                                                        .get(locale)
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
                                                                                DataMsg::SnapshotsMenuDeleteSnapshot
                                                                                    .get(locale),
                                                                            )
                                                                            .icon(IconName::Trash)
                                                                            .on_click(
                                                                                move |_, _, cx| {
                                                                                    e3.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            let loc = this.app_state.read(cx).locale();
                                                                                            if let Err(e) = delete_schema_snapshot(&this.services.store, sid) {
                                                                                                this.status_msg = Some((false, e.message));
                                                                                            } else {
                                                                                                if this.compare_baseline_id == Some(sid) {
                                                                                                    this.compare_baseline_id = None;
                                                                                                }
                                                                                                if this.compare_target_id == Some(sid) {
                                                                                                    this.compare_target_id = None;
                                                                                                }
                                                                                                this.status_msg = Some((
                                                                                                    true,
                                                                                                    i18n::format_snapshot_deleted(sid, loc),
                                                                                                ));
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
    _subscriptions: Vec<Subscription>,
}

impl DataDiffPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.src_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.src_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffSchemaPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::DataDiffTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            src_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffSchemaPlaceholder.get(locale))
            }),
            src_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffTablePlaceholder.get(locale))
            }),
            dst_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffSchemaPlaceholder.get(locale))
            }),
            dst_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::DataDiffTablePlaceholder.get(locale))
            }),
            include_delete: false,
            kind_filter: None,
            visible_limit: 150,
            result: None,
            sync_editor: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub],
        }
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            self.error = Some(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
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
            self.error = Some(DataMsg::ErrDataDiffTablesRequired.get(locale).into());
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
        let (tokens, locale, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.connections.clone())
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "dd-src-conn",
            self.source_conn_id,
            &connections,
            locale,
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
            locale,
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
                                            .label(DataMsg::DataDiffIncludeDelete.get(locale))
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
                                                        .label(
                                                            DataMsg::BtnSendToSqlWorkbench
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                let loc =
                                                                    this.app_state.read(cx).locale();
                                                                send_sql_to_workbench(
                                                                    &this.app_state,
                                                                    dst_cid,
                                                                    None,
                                                                    DataMsg::DataDiffSyncTabTitle
                                                                        .get(loc)
                                                                        .to_string(),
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
                                                    .label(DataMsg::DataDiffBtnCompare.get(locale))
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
                                    .child(labeled_field(
                                        DataMsg::LabelSourceConnRequired.get(locale),
                                        src_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetConnRequired.get(locale),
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
                                                    div().w(px(196.0)).flex_shrink_0().child(
                                                        labeled_field(
                                                            DataMsg::DataDiffSourceSchemaLabel
                                                                .get(locale),
                                                            Input::new(&self.src_schema)
                                                                .into_any_element(),
                                                            None,
                                                            &tokens,
                                                        ),
                                                    ),
                                                )
                                                .child(labeled_field(
                                                    DataMsg::LabelSourceTableRequired.get(locale),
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
                                                    div().w(px(196.0)).flex_shrink_0().child(
                                                        labeled_field(
                                                            DataMsg::DataDiffTargetSchemaLabel
                                                                .get(locale),
                                                            Input::new(&self.dst_schema)
                                                                .into_any_element(),
                                                            None,
                                                            &tokens,
                                                        ),
                                                    ),
                                                )
                                                .child(labeled_field(
                                                    DataMsg::LabelTargetTableRequired.get(locale),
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
                                (None, i18n::format_filter_all(res.changes.len(), locale)),
                                (
                                    Some("SOURCE_ONLY"),
                                    i18n::format_data_diff_source_only_tab(
                                        res.source_only_count,
                                        locale,
                                    ),
                                ),
                                (
                                    Some("MODIFIED"),
                                    i18n::format_data_diff_modified_tab(res.modified_count, locale),
                                ),
                                (
                                    Some("TARGET_ONLY"),
                                    i18n::format_data_diff_target_only_tab(
                                        res.target_only_count,
                                        locale,
                                    ),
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
                                        i18n::format_data_diff_identical_pill(
                                            res.identical_count,
                                            locale,
                                        ),
                                        &tokens,
                                    )),
                            )
                            .when(res.truncated, |d2| {
                                d2.child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.warning,
                                    i18n::format_data_diff_truncated_notice(
                                        res.changes.len(),
                                        locale,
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
                                    i18n::format_data_diff_skipped_lob(
                                        &res.skipped_columns.join(", "),
                                        locale,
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
                                            .child(
                                                div()
                                                    .w(px(108.0))
                                                    .flex_shrink_0()
                                                    .child(DataMsg::DataDiffColDiffType.get(locale)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(180.0))
                                                    .flex_shrink_0()
                                                    .truncate()
                                                    .child(i18n::format_data_diff_pk_header(
                                                        &res.key_columns.join(", "),
                                                        locale,
                                                    )),
                                            )
                                            .child(
                                                div().flex_1().min_w_0().child(
                                                    DataMsg::DataDiffColValuesCompare.get(locale),
                                                ),
                                            ),
                                    )
                                    .child(if shown_changes.is_empty() {
                                        data_empty_block(
                                            IconName::CircleCheck,
                                            DataMsg::DataDiffFilteredEmptyTitle.get(locale),
                                            DataMsg::DataDiffFilteredEmptySubtitle.get(locale),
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
                                                                    DataMsg::DataDiffKindSourceOnly
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    tokens.diff_add_bg,
                                                                ),
                                                                "TARGET_ONLY" => (
                                                                    DataMsg::DataDiffKindTargetOnly
                                                                        .get(locale),
                                                                    tokens.danger,
                                                                    tokens.diff_del_bg,
                                                                ),
                                                                _ => (
                                                                    DataMsg::DataDiffKindModified
                                                                        .get(locale),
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
                                                                    .w(px(108.0))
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
                                                                                                    .font_family(active_mono_font())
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
                                                                                                    .font_family(active_mono_font())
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
                                                                                                    .font_family(active_mono_font())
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
                                                                                                    .font_family(active_mono_font())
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
                                                        .label(i18n::format_data_diff_load_more(
                                                            self.visible_limit,
                                                            total_filtered,
                                                            locale,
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
                            DataMsg::DataDiffEmptyTitle.get(locale),
                            DataMsg::DataDiffEmptySubtitle.get(locale),
                            &tokens,
                        )
                        .into_any_element()
                    })
                    .when_some(self.sync_editor.clone(), |d, ed| {
                        d.child(
                            section_card(&tokens)
                                .child(group_header(
                                    DataMsg::DataDiffSyncPreviewHeading.get(locale),
                                    None,
                                    None,
                                    &tokens,
                                ))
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
        let (default_sc, locale) = {
            let st = app_state.read(cx);
            (st.explorer_schema.clone().unwrap_or_default(), st.locale())
        };
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DataMsg::SchemaExportFilterPlaceholder.get(locale))
                .clean_on_escape()
        });
        let search_sub = cx.subscribe_in(&search_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.search_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SchemaExportFilterPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.schema_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            services,
            app_state,
            schema_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderDefaultSchema.get(locale))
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
            _subscriptions: vec![search_sub, app_state_sub, lang_sub],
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
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        let script = resp.script.clone();
                        this.status_msg = Some((
                            true,
                            i18n::format_schema_export_done(
                                resp.items.len(),
                                resp.cycles.len(),
                                locale,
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
        let (tokens, locale, cid) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.active_connection_id.unwrap_or(0))
        };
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
                                            DataMsg::LabelSchema.get(locale),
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
                                            .label(
                                                DataMsg::SchemaExportBtnRefreshObjects.get(locale),
                                            )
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
                                                .label(
                                                    DataMsg::SchemaExportBtnSaveSql.get(locale),
                                                )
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
                                                                    let loc = this
                                                                        .app_state
                                                                        .read(cx)
                                                                        .locale();
                                                                    match res {
                                                                        Ok(p) => {
                                                                            let ps = p.display().to_string();
                                                                            let msg = i18n::format_saved_to_path(&ps, loc);
                                                                            this.status_msg = Some((true, msg.clone()));
                                                                            this.app_state.update(cx, |s, cx| {
                                                                                s.remember_export_dir(&p, cx);
                                                                                s.push_notification(
                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                    DataMsg::SchemaExportNotifTitle.get(loc),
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
                                                .label(
                                                    DataMsg::SchemaExportBtnOpenSql.get(locale),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let loc = this.app_state.read(cx).locale();
                                                    send_sql_to_workbench(
                                                        &this.app_state,
                                                        cid,
                                                        None,
                                                        DataMsg::SchemaExportTabTitle
                                                            .get(loc)
                                                            .to_string(),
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
                                            .label(DataMsg::SchemaExportBtnGenerate.get(locale))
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
                            DataMsg::SchemaExportEmptyTitle.get(locale),
                            DataMsg::SchemaExportEmptySubtitle.get(locale),
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        let type_selector: AnyElement = if available_types.len() <= 3 {
                            segmented_trough(&tokens)
                                .child(
                                    toolbar_segmented_item(
                                        "se-ty-all",
                                        i18n::format_filter_all(total_count, locale),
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
                                .unwrap_or_else(|| {
                                    i18n::format_all_types_count(total_count, locale)
                                });
                            let cur_flt = self.type_filter.clone();
                            Button::new("se-ty-dropdown")
                                .outline()
                                .small()
                                .label(cur_label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    let e_all = entity.clone();
                                    menu = menu.min_w(px(180.0)).item(
                                        PopupMenuItem::new(i18n::format_all_types_count(
                                            total_count,
                                            locale,
                                        ))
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
                                                    .child(
                                                        i18n::format_schema_export_selection_summary(
                                                            sel_count,
                                                            filtered_count,
                                                            locale,
                                                        ),
                                                    ),
                                            )
                                            .child(
                                                Button::new("se-sel-all")
                                                    .ghost()
                                                    .small()
                                                    .label(
                                                        DataMsg::SchemaExportBtnSelectAll
                                                            .get(locale),
                                                    )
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
                                                    .label(
                                                        DataMsg::SchemaExportBtnClearSelection
                                                            .get(locale),
                                                    )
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
                                .child(group_header(
                                    DataMsg::SchemaExportDdlPreviewHeading.get(locale),
                                    None,
                                    None,
                                    &tokens,
                                ))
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
    _subscriptions: Vec<Subscription>,
}

impl ScheduledExportsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::ScheduledNamePlaceholder.get(loc),
                            window,
                            cx,
                        );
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
            name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::ScheduledNamePlaceholder.get(locale))
            }),
            cron_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("0 8 * * *").default_value("0 8 * * *")),
            tz_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Asia/Shanghai")
                    .default_value("Asia/Shanghai")
            }),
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
            _subscriptions: vec![app_state_sub, lang_sub],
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
        let locale = self.app_state.read(cx).locale();
        let cron = self.cron_input.read(cx).value().trim().to_string();
        let tz = self.tz_input.read(cx).value().trim().to_string();
        match preview_cron_schedule(&cron, (!tz.is_empty()).then_some(tz.as_str()), 5) {
            Ok(runs) => {
                self.cron_preview = runs;
                self.status_msg = Some((true, DataMsg::ScheduledCronValidMsg.get(locale).into()));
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
        let locale = self.app_state.read(cx).locale();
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
        self.status_msg = Some((
            true,
            i18n::format_scheduled_editing_status(&task.name, locale),
        ));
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
        let (profile, locale) = {
            let st = self.app_state.read(cx);
            (st.connection_by_id(task.connection_id).cloned(), st.locale())
        };
        let next_enabled = !task.enabled;
        let fmt = ExportFormat::from_str(&task.export_format).unwrap_or(ExportFormat::Csv);
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                i18n::format_scheduled_export_toggle_action(next_enabled, &task.name, locale),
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
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_scheduled_export_toggled(rec.enabled, &rec.name, loc),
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
        let (cid_opt, locale) = {
            let st = self.app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let Some(cid) = cid_opt else {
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
            self.status_msg = Some((false, DataMsg::ErrScheduledNameOrSqlEmpty.get(locale).into()));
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
                i18n::format_scheduled_export_save_action(editing_id.is_some(), &name, locale),
                Some(DataMsg::ScheduledProdSaveDetail.get(locale).to_string()),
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
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(rec) => {
                        this.status_msg = Some((
                            true,
                            i18n::format_scheduled_export_saved(
                                editing_id.is_some(),
                                &rec.name,
                                loc,
                            ),
                        ));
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
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(run) => {
                        this.status_msg = Some((
                            run.status == "SUCCESS",
                            i18n::format_scheduled_run_done(
                                run.file_path.as_deref().unwrap_or("-"),
                                &run.status,
                                loc,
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
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let fmts = [
            (ExportFormat::Csv, DataMsg::ExportFmtCsv.get(locale)),
            (ExportFormat::Json, DataMsg::ExportFmtJson.get(locale)),
            (ExportFormat::Sql, DataMsg::ExportFmtSql.get(locale)),
            (ExportFormat::Xml, DataMsg::ExportFmtXml.get(locale)),
            (
                ExportFormat::Markdown,
                DataMsg::ExportFmtMarkdown.get(locale),
            ),
            (ExportFormat::Xlsx, DataMsg::ExportFmtXlsx.get(locale)),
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
                menu = menu.min_w(px(260.0));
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
            .label(DataMsg::ScheduledBtnCommonTimezones.get(locale))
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
                                                DataMsg::ScheduledToolbarEditingHint
                                                    .get(locale)
                                                    .to_string()
                                            } else {
                                                i18n::format_scheduled_toolbar_summary(
                                                    self.tasks.len(),
                                                    locale,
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
                                                        .label(
                                                            DataMsg::ScheduledBtnCancelEdit
                                                                .get(locale),
                                                        )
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
                                                    .label(
                                                        DataMsg::ScheduledBtnCronPreview
                                                            .get(locale),
                                                    )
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
                                                        DataMsg::ScheduledBtnUpdate.get(locale)
                                                    } else {
                                                        DataMsg::ScheduledBtnCreate.get(locale)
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
                                        DataMsg::ScheduledLabelTaskNameRequired.get(locale),
                                        Input::new(&self.name_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::ScheduledLabelExportFormat.get(locale),
                                        fmt_dropdown.into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::ScheduledLabelCronRequired.get(locale),
                                        Input::new(&self.cron_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTimezone.get(locale),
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
                                    i18n::format_scheduled_cron_next_runs(
                                        &self.cron_preview.join("  ·  "),
                                        locale,
                                    ),
                                ))
                            })
                            .child(labeled_field(
                                DataMsg::ScheduledLabelReadonlySqlRequired.get(locale),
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
                                i18n::format_scheduled_tasks_heading(self.tasks.len(), locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if self.tasks.is_empty() {
                                data_empty_block(
                                    IconName::Clock,
                                    DataMsg::ScheduledEmptyTitle.get(locale),
                                    DataMsg::ScheduledEmptySubtitle.get(locale),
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
                                                                    DataMsg::StatusEnabled
                                                                        .get(locale),
                                                                    tokens.success,
                                                                    &tokens,
                                                                )
                                                            } else {
                                                                neutral_pill(
                                                                    DataMsg::StatusDisabled
                                                                        .get(locale),
                                                                    &tokens,
                                                                )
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
                                                                locale,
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
                                                            .label(
                                                                DataMsg::ScheduledBtnRunNow
                                                                    .get(locale),
                                                            )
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
                                                            .label(DataMsg::BtnEdit.get(locale))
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
                                                                    menu.min_w(px(204.0))
                                                                        .item(
                                                                            PopupMenuItem::new(
                                                                                if enabled {
                                                                                    DataMsg::ScheduledMenuDisableTask
                                                                                        .get(locale)
                                                                                } else {
                                                                                    DataMsg::ScheduledMenuEnableTask
                                                                                        .get(locale)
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
                                                                                DataMsg::ScheduledMenuDeleteTask
                                                                                    .get(locale),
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
                                    i18n::format_scheduled_artifacts_heading(
                                        self.runs.len(),
                                        locale,
                                    ),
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
                                                    locale,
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
                                                            .label(
                                                                DataMsg::ScheduledBtnOpenFile
                                                                    .get(locale),
                                                            )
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
                                                            .label(
                                                                DataMsg::ScheduledBtnDownloadSave
                                                                    .get(locale),
                                                            )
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
                                                                                    let loc = this
                                                                                        .app_state
                                                                                        .read(cx)
                                                                                        .locale();
                                                                                    match res {
                                                                                        Ok(p) => {
                                                                                            let ps = p.display().to_string();
                                                                                            let msg = i18n::format_downloaded_to_path(&ps, loc);
                                                                                            this.status_msg = Some((true, msg.clone()));
                                                                                            this.app_state.update(cx, |s, cx| {
                                                                                                s.remember_export_dir(&p, cx);
                                                                                                s.push_notification(
                                                                                                    zql_ui_shell::NotificationKind::Success,
                                                                                                    DataMsg::ScheduledDownloadNotifTitle.get(loc),
                                                                                                    msg,
                                                                                                    Some(ps),
                                                                                                    cx,
                                                                                                );
                                                                                            });
                                                                                        }
                                                                                        Err(e) => {
                                                                                            this.status_msg = Some((
                                                                                                false,
                                                                                                i18n::format_save_failed(
                                                                                                    &e.to_string(),
                                                                                                    loc,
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
                                                        .tooltip(
                                                            DataMsg::ScheduledTooltipCopyArtifactPath
                                                                .get(locale),
                                                        )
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
    _subscriptions: Vec<Subscription>,
}

impl DataTransferPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (active, locale) = {
            let st = app_state.read(cx);
            (st.active_connection_id, st.locale())
        };
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.src_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderLeaveBlankDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.src_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::TransferTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_schema.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderLeaveBlankDefaultSchema.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.dst_table.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::TransferTablePlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let mut view = Self {
            services,
            app_state,
            source_conn_id: active,
            target_conn_id: active,
            use_sql_source: false,
            src_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderLeaveBlankDefaultSchema.get(locale))
            }),
            src_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::TransferTablePlaceholder.get(locale))
            }),
            src_sql: cx.new(|cx| {
                zql_ui_shell::configure_sql_editor(EditorState::new(window, cx), None)
                    .line_number(true)
                    .default_value("SELECT * FROM orders")
            }),
            dst_schema: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::PlaceholderLeaveBlankDefaultSchema.get(locale))
            }),
            dst_table: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::TransferTablePlaceholder.get(locale))
            }),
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
            _subscriptions: vec![app_state_sub, lang_sub],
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
        let locale = self.app_state.read(cx).locale();
        let (Some(src), Some(dst)) = (self.source_conn_id, self.target_conn_id) else {
            return Err(DataMsg::ErrSelectSourceAndTargetConn.get(locale).into());
        };
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let dst_table = self.dst_table.read(cx).value().trim().to_string();
        if dst_table.is_empty() {
            return Err(DataMsg::ErrTransferTargetTableEmpty.get(locale).into());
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
        let (src_profile, dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (
                st.connection_by_id(req.source_connection_id).cloned(),
                st.connection_by_id(req.target_connection_id).cloned(),
                st.locale(),
            )
        };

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
                DataMsg::TransferProdPrepareReadAction.get(locale),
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
                i18n::format_transfer_prod_prepare_write_action(&dst_table, locale),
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
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(prep) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: i18n::format_transfer_prepared_status(
                                        prep.execution.id,
                                        prep.rows_staged,
                                        loc,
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
        let (dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (st.connection_by_id(dst_conn_id).cloned(), st.locale())
        };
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
                i18n::format_transfer_exec_prod_action(exec_id, locale),
                Some(i18n::format_transfer_exec_prod_detail(
                    &prep.execution.file_name,
                    locale,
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
                let loc = this.app_state.read(cx).locale();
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
                                    text: i18n::format_transfer_two_stage_done(
                                        rec.id,
                                        &rec.status,
                                        rec.statement_done,
                                        loc,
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
        let (src_profile, dst_profile, locale) = {
            let st = self.app_state.read(cx);
            (
                st.connection_by_id(req.source_connection_id).cloned(),
                st.connection_by_id(req.target_connection_id).cloned(),
                st.locale(),
            )
        };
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
                DataMsg::TransferProdDirectReadAction.get(locale),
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
                i18n::format_transfer_prod_direct_write_action(&dst_table, locale),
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
        let (tokens, locale, connections, active_transfer) = {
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
            (st.tokens(), st.locale(), st.connections.clone(), active_op)
        };
        let entity = cx.entity().clone();
        let src_picker = conn_select_control(
            "dt-src-conn",
            self.source_conn_id,
            &connections,
            locale,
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
            locale,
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
                DataMsg::TransferLabelCustomSqlRequired.get(locale),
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
                    DataMsg::LabelSourceSchemaOptional.get(locale),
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
                                .tooltip(DataMsg::TransferTooltipPickSourceSchema.get(locale))
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu =
                                        menu.min_w(px(204.0)).max_h(px(260.0)).scrollable(true);
                                    if src_schemas_menu.is_empty() {
                                        menu = menu.item(
                                            PopupMenuItem::new(
                                                DataMsg::TransferNoSchemasAvailable.get(locale),
                                            )
                                            .disabled(true),
                                        );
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
                    DataMsg::LabelSourceTableRequired.get(locale),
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
                                .label(DataMsg::TransferBtnPickTable.get(locale))
                                .dropdown_caret(true)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu =
                                        menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                    if src_tables_menu.is_empty() {
                                        menu = menu.item(
                                            PopupMenuItem::new(
                                                DataMsg::TransferNoTablesAvailable.get(locale),
                                            )
                                            .disabled(true),
                                        );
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
                DataMsg::LabelTargetSchemaOptional.get(locale),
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
                            .tooltip(DataMsg::TransferTooltipPickTargetSchema.get(locale))
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(204.0)).max_h(px(260.0)).scrollable(true);
                                if dst_schemas_menu.is_empty() {
                                    menu = menu.item(
                                        PopupMenuItem::new(
                                            DataMsg::TransferNoSchemasAvailable.get(locale),
                                        )
                                        .disabled(true),
                                    );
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
                DataMsg::LabelTargetTableRequired.get(locale),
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
                            .label(DataMsg::TransferBtnPickTable.get(locale))
                            .dropdown_caret(true)
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(220.0)).max_h(px(300.0)).scrollable(true);
                                if dst_tables_menu.is_empty() {
                                    menu = menu.item(
                                        PopupMenuItem::new(
                                            DataMsg::TransferNoTablesAvailable.get(locale),
                                        )
                                        .disabled(true),
                                    );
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
                                            .child(DataMsg::TransferToolbarHint.get(locale)),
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
                                                    .label(DataMsg::TransferBtnDirect.get(locale))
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
                                                        DataMsg::TransferBtnRegenerateScript
                                                            .get(locale)
                                                    } else {
                                                        DataMsg::TransferBtnPrepareStage1
                                                            .get(locale)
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
                                    .child(labeled_field(
                                        DataMsg::LabelSourceConnRequired.get(locale),
                                        src_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::LabelTargetConnRequired.get(locale),
                                        dst_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        DataMsg::TransferLabelSourceMode.get(locale),
                                        segmented_trough(&tokens)
                                            .w_full()
                                            .child(
                                                segmented_text_item(
                                                    "dt-mode-tbl",
                                                    DataMsg::TransferModeTable.get(locale),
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
                                                    DataMsg::TransferModeCustomSql.get(locale),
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
                                        DataMsg::TransferLabelConflictMode.get(locale),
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
                                                    i18n::format_transfer_task_pill(
                                                        prep.execution.id,
                                                        locale,
                                                    ),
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
                                                        .child(
                                                            i18n::format_transfer_stage1_ready_title(
                                                                prep.rows_staged,
                                                                &format_byte_size(
                                                                    prep.file_size.max(0) as u64,
                                                                ),
                                                                prep.elapsed_ms,
                                                                locale,
                                                            ),
                                                        ),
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
                                                        .label(
                                                            DataMsg::TransferBtnCopyScriptPath
                                                                .get(locale),
                                                        )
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
                                                            DataMsg::TransferBtnExecuted
                                                                .get(locale)
                                                        } else {
                                                            DataMsg::TransferBtnExecuteStage2
                                                                .get(locale)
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
                                        .child(i18n::format_transfer_script_file_line(
                                            &prep.file_path,
                                            locale,
                                        )),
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
                                                .child(
                                                    DataMsg::TransferColumnMappingLabel.get(locale),
                                                ),
                                        )
                                        .children(
                                            prep.matched_columns
                                                .iter()
                                                .take(14)
                                                .map(|c| soft_pill(c.clone(), tokens.success, &tokens)),
                                        )
                                        .when(extra_matched > 0, |d2| {
                                            d2.child(neutral_pill(
                                                i18n::format_transfer_more_matched_cols(
                                                    extra_matched,
                                                    locale,
                                                ),
                                                &tokens,
                                            ))
                                        })
                                        .children(prep.skipped_source_columns.iter().take(8).map(
                                            |c| {
                                                soft_pill(
                                                    i18n::format_transfer_skipped_col_pill(
                                                        c, locale,
                                                    ),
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
                            i18n::format_transfer_bg_finished(
                                rec.id,
                                &rec.status,
                                rec.statement_done,
                                &rec.file_name,
                                rec.message.as_deref(),
                                locale,
                            ),
                            &tokens,
                        ))
                    })
                    .when_some(active_transfer, |d, op| {
                        let pct = op.progress_pct.unwrap_or(15) as f32;
                        let pct_lbl = op
                            .progress_pct
                            .map(|p| format!("{p}%"))
                            .unwrap_or_else(|| {
                                DataMsg::TransferProgressRunning.get(locale).to_string()
                            });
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
                                                .label(DataMsg::TransferBtnCancel.get(locale))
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
                            i18n::format_transfer_completed(
                                r.rows_transferred,
                                r.elapsed_ms,
                                &r.matched_columns,
                                &r.skipped_source_columns,
                                locale,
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
    schemas_loading: bool,
    last_search_connection_id: Option<i64>,
    last_search_schema: Option<String>,
    keyword_input: Entity<InputState>,
    max_tables_input: Entity<InputState>,
    max_rows_input: Entity<InputState>,
    time_budget_input: Entity<InputState>,
    cancel_token: Option<CancellationToken>,
    response: Option<DataSearchResponse>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

fn parse_optional_positive_usize(
    raw: &str,
    label: &str,
    locale: Locale,
) -> Result<Option<usize>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<usize>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| i18n::format_positive_int_required(label, locale))
}

fn parse_optional_positive_u64(
    raw: &str,
    label: &str,
    locale: Locale,
) -> Result<Option<u64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return Ok(None);
    }
    trimmed
        .parse::<u64>()
        .map(|v| (v > 0).then_some(v))
        .map_err(|_| i18n::format_positive_int_required(label, locale))
}

impl DataSearchPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pending_target = app_state.update(cx, |s, _| s.pending_data_search_target.take());
        let (initial_cid, initial_schema, locale) = {
            let s = app_state.read(cx);
            let loc = s.locale();
            if let Some((cid, sc)) = pending_target {
                (Some(cid), sc.filter(|v| !v.trim().is_empty()), loc)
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
                (cid, sc, loc)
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
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.keyword_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::SearchKeywordPlaceholder.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.max_tables_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderUnlimited.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.max_rows_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderUnlimited.get(loc),
                            window,
                            cx,
                        );
                    });
                    this.time_budget_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DataMsg::PlaceholderUnlimited.get(loc),
                            window,
                            cx,
                        );
                    });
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
            schemas_loading: false,
            last_search_connection_id: initial_cid,
            last_search_schema: None,
            keyword_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(DataMsg::SearchKeywordPlaceholder.get(locale))
            }),
            max_tables_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            max_rows_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            time_budget_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder(DataMsg::PlaceholderUnlimited.get(locale))
            }),
            cancel_token: None,
            response: None,
            busy: false,
            error: None,
            _subscriptions: vec![app_state_sub, lang_sub],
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
            self.load_schemas(cid, window, cx);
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
            update_weak(&weak, cx, |this, _, cx| {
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
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn stop_search(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = &self.cancel_token {
            token.cancel();
            let locale = self.app_state.read(cx).locale();
            self.app_state.update(cx, |s, cx| {
                s.set_status(
                    WorkspaceStatus {
                        kind: StatusKind::Info,
                        text: DataMsg::SearchStoppingStatus.get(locale).into(),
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
        let locale = self.app_state.read(cx).locale();
        let Some(cid) = self.selected_connection_id else {
            self.error = Some(DataMsg::ErrSearchSelectConn.get(locale).into());
            cx.notify();
            return;
        };
        let keyword = self.keyword_input.read(cx).value().trim().to_string();
        if keyword.is_empty() {
            self.error = Some(DataMsg::ErrSearchKeywordEmpty.get(locale).into());
            cx.notify();
            return;
        }
        let max_tables = match parse_optional_positive_usize(
            &self.max_tables_input.read(cx).value(),
            DataMsg::SearchLabelMaxTables.get(locale),
            locale,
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
            DataMsg::SearchLabelMaxRows.get(locale),
            locale,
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
            DataMsg::SearchLabelTimeBudget.get(locale),
            locale,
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
                i18n::format_search_prod_action(&keyword, locale),
                Some(DataMsg::SearchProdDetail.get(locale).to_string()),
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
                let loc = this.app_state.read(cx).locale();
                match res {
                    Ok(resp) => {
                        this.app_state.update(cx, |s, cx| {
                            s.set_status(
                                WorkspaceStatus {
                                    kind: StatusKind::Info,
                                    text: i18n::format_search_done_status(
                                        resp.scanned_tables,
                                        resp.total_tables,
                                        resp.hits.len(),
                                        resp.elapsed_ms,
                                        loc,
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
        let (tokens, locale, connections) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale(), s.connections.clone())
        };
        let drill_cid = self
            .last_search_connection_id
            .or(self.selected_connection_id)
            .unwrap_or(0);
        let drill_schema = self.last_search_schema.clone();
        let summary_txt = match &self.response {
            Some(resp) => i18n::format_search_toolbar_summary(
                resp.scanned_tables,
                resp.total_tables,
                resp.hits.len(),
                resp.elapsed_ms,
                locale,
            ),
            None => DataMsg::SearchToolbarDefaultHint.get(locale).to_string(),
        };

        let conn_picker = conn_select_control(
            "ds-conn-pick",
            self.selected_connection_id,
            &connections,
            locale,
            &tokens,
            cx.entity(),
            |cid, this, window, cx| this.select_connection(cid, window, cx),
        );

        let schema_label = if self.schemas_loading {
            DataMsg::SearchLoadingSchemas.get(locale).to_string()
        } else {
            self.selected_schema.clone().unwrap_or_else(|| {
                DataMsg::SearchDefaultSchemaUnbounded
                    .get(locale)
                    .to_string()
            })
        };
        let schema_muted = self.selected_schema.is_none() || self.schemas_loading;
        let schemas = self.available_schemas.clone();
        let current_schema = self.selected_schema.clone();
        let entity = cx.entity();
        let schema_picker = Button::new("ds-schema-pick")
            .outline()
            .w_full()
            .dropdown_caret(true)
            .disabled(self.selected_connection_id.is_none() || self.schemas_loading)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(if schema_muted {
                        tokens.text_muted
                    } else {
                        tokens.text
                    }))
                    .child(schema_label),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                menu = menu.min_w(px(220.0)).max_h(px(320.0)).scrollable(true);
                let ent_default = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(DataMsg::SearchDefaultSchemaUnbounded.get(locale))
                        .checked(current_schema.is_none())
                        .on_click(move |_, _, cx| {
                            ent_default.update(cx, |this, cx| {
                                this.selected_schema = None;
                                cx.notify();
                            });
                        }),
                );
                if !schemas.is_empty() {
                    menu = menu.separator();
                    for sc in &schemas {
                        let sc_val = sc.clone();
                        let checked = current_schema
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(&sc_val));
                        let ent = entity.clone();
                        menu = menu.item(
                            PopupMenuItem::new(sc_val.clone())
                                .checked(checked)
                                .on_click(move |_, _, cx| {
                                    ent.update(cx, |this, cx| {
                                        this.selected_schema = Some(sc_val.clone());
                                        cx.notify();
                                    });
                                }),
                        );
                    }
                }
                menu
            })
            .into_any_element();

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
                                                        .label(DataMsg::SearchBtnStop.get(locale))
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
                                                    .label(DataMsg::SearchBtnStart.get(locale))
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
                                        DataMsg::SearchLabelConnectionRequired.get(locale),
                                        conn_picker,
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelScopeSchemaOptional.get(locale),
                                        schema_picker,
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row().child(labeled_field(
                                    DataMsg::SearchLabelKeywordRequired.get(locale),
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
                                        DataMsg::SearchLabelMaxTables.get(locale),
                                        Input::new(&self.max_tables_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelMaxRows.get(locale),
                                        Input::new(&self.max_rows_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        DataMsg::SearchLabelTimeBudget.get(locale),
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
                                    resp.stop_reason.clone().unwrap_or_else(|| {
                                        DataMsg::SearchIncompleteDefaultNotice
                                            .get(locale)
                                            .into()
                                    }),
                                ))
                            })
                            .child(group_header(
                                i18n::format_search_results_heading(resp.hits.len(), locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(if resp.hits.is_empty() {
                                data_empty_block(
                                    IconName::Search,
                                    DataMsg::SearchNoHitsTitle.get(locale),
                                    i18n::format_search_no_hits_subtitle(
                                        resp.scanned_tables,
                                        resp.total_tables,
                                        resp.elapsed_ms,
                                        locale,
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
                                        let tbl_name_for_title = hit.table_name.clone();
                                        let drill_schema_row = drill_schema.clone();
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
                                                                i18n::format_search_hit_rows_pill(
                                                                    hit.sample_rows.len(),
                                                                    locale,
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
                                                                    .child(
                                                                        DataMsg::SearchMatchedColumnsLabel
                                                                            .get(locale),
                                                                    ),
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
                                                    .label(DataMsg::SearchBtnDrillDown.get(locale))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let loc = this.app_state.read(cx).locale();
                                                        send_sql_to_workbench(
                                                            &this.app_state,
                                                            drill_cid,
                                                            drill_schema_row.clone(),
                                                            i18n::format_search_drill_tab_title(
                                                                &tbl_name_for_title,
                                                                loc,
                                                            ),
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
                            DataMsg::SearchEmptyTitle.get(locale),
                            DataMsg::SearchEmptySubtitle.get(locale),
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
