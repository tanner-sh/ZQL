use crate::{
    header::management_section_for_task_kind,
    primitives::{PanelEmpty, hairline_v, status_dot},
    shortcuts::CloseModal,
    state::{AppState, DocumentTabId, WorkbenchEvent},
    theme::{FONT_SM, FONT_XS, STATUS_BAR_HEIGHT, ThemeTokens},
};
use gpui_kit::{
    ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, SharedString, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{Environment, ManagementSection, StatusKind};

/// Full-width `24px` precision bottom status bar (Zed × Winc style):
/// - Far-left high-contrast environment anchor (`PROD` solid danger block, `TEST` amber, `DEV` neutral) + `RO`
/// - Live execution status (clickable to open Error Center on errors)
/// - Right-aligned monospace metrics: live background task progress (clickable popover), Schema, open tabs, MCP/CLI loopback port
pub struct WorkspaceStatusBarView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceStatusBarView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscriptions: vec![obs],
        }
    }
}

impl Render for WorkspaceStatusBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            active_conn,
            status,
            trailing,
            tab_count,
            active_tab_id,
            active_schema,
            schemas,
            active_ops,
            bg_open,
            editor_cursor,
            active_tx,
        ) = {
            let state = self.app_state.read(cx);
            let active_schema = state
                .active_tab()
                .and_then(|t| t.execution_schema.clone())
                .or_else(|| state.explorer_schema.clone());
            let schemas = state
                .active_catalog()
                .map(|c| c.schemas.clone())
                .unwrap_or_default();
            (
                state.tokens(),
                state.active_connection().cloned(),
                state.status.clone(),
                state.trailing_status.clone(),
                state.tabs.len(),
                state.active_tab_id.clone(),
                active_schema,
                schemas,
                state.active_operations.clone(),
                state.bg_tasks_open,
                state.editor_cursor.clone(),
                state.active_tx_badge.clone(),
            )
        };

        let is_error = status.kind == StatusKind::Error;
        let (status_color, status_icon): (u32, Icon) = match status.kind {
            StatusKind::Info => (tokens.text_secondary, Icon::new(IconName::Info)),
            StatusKind::Success => (tokens.success, Icon::new(IconName::CircleCheck)),
            StatusKind::Loading => (tokens.primary, Icon::new(ComponentIconName::LoaderCircle)),
            StatusKind::Error => (tokens.danger, Icon::new(IconName::CircleAlert)),
        };

        // Far-left environment anchor block (high-contrast solid danger red for PROD)
        let env_block = match active_conn {
            Some(ref conn) => {
                let (block_bg, block_fg, env_tag) = match conn.environment {
                    Environment::Prod => (
                        ThemeTokens::color(tokens.danger_button_bg()),
                        ThemeTokens::color(tokens.danger_foreground()),
                        "PROD",
                    ),
                    Environment::Test => (
                        ThemeTokens::color_alpha(tokens.warning, 0.22),
                        ThemeTokens::color(tokens.warning),
                        "TEST",
                    ),
                    Environment::Dev => (
                        ThemeTokens::color(tokens.surface_active),
                        ThemeTokens::color(tokens.text_secondary),
                        "DEV",
                    ),
                };
                let mut block = div()
                    .id("status-env-anchor")
                    .h_full()
                    .px(px(8.0))
                    .bg(block_bg)
                    .text_color(block_fg)
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }),
                    )
                    .child(env_tag)
                    .child(
                        div()
                            .max_w(px(140.0))
                            .truncate()
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .child(conn.name.clone()),
                    );
                if conn.readonly {
                    block = block.child(
                        div()
                            .px(px(3.5))
                            .rounded(ThemeTokens::radius_xs())
                            .bg(ThemeTokens::color_alpha(0x000000, 0.22))
                            .child("RO"),
                    );
                }
                block
            }
            None => div()
                .id("status-env-empty")
                .h_full()
                .px(px(8.0))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .text_size(px(FONT_XS))
                .flex()
                .items_center()
                .gap(px(5.0))
                .flex_shrink_0()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_management(ManagementSection::Connections, cx);
                        });
                    }),
                )
                .child("未连接"),
        };

        let mut left = div()
            .id("status-bar-msg")
            .flex()
            .items_center()
            .gap(px(6.0))
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .px(px(8.0))
            .child(
                status_icon
                    .size(px(11.5))
                    .flex_shrink_0()
                    .text_color(ThemeTokens::color(status_color)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(if is_error {
                        tokens.danger
                    } else {
                        tokens.text_secondary
                    }))
                    .child(status.text),
            );
        if is_error {
            left = left.cursor_pointer().on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.app_state.update(cx, |s, cx| {
                        s.error_center_open = true;
                        cx.notify();
                    });
                }),
            );
        }
        if let Some(detail) = status.detail {
            left = left.child(
                div()
                    .truncate()
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(detail),
            );
        }

        // Clickable amber manual transaction status pill (Commit / Rollback directly from status bar)
        if let Some(tx) = active_tx {
            let st_tx = self.app_state.clone();
            let tx_label = match tx.schema_name.as_deref() {
                Some(sc) => format!("事务中 · {} 条 ({sc})", tx.statement_count),
                None => format!("事务中 · {} 条", tx.statement_count),
            };
            left = left.child(
                div()
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.16))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.warning, 0.40))
                    .flex_shrink_0()
                    .child(
                        Button::new("status-active-tx-menu")
                            .ghost()
                            .xsmall()
                            .h(px(18.0))
                            .icon(IconName::Lock)
                            .label(tx_label)
                            .text_color(ThemeTokens::color(tokens.warning))
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                let s1 = st_tx.clone();
                                let s2 = st_tx.clone();
                                menu.min_w(px(170.0))
                                    .item(
                                        PopupMenuItem::new("提交事务 (COMMIT)")
                                            .icon(IconName::Save)
                                            .on_click(move |_, _, cx| {
                                                s1.update(cx, |_, cx| {
                                                    cx.emit(
                                                        WorkbenchEvent::HeaderDockActionClicked(
                                                            "sql.tx.commit".into(),
                                                        ),
                                                    );
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new("回滚事务 (ROLLBACK)")
                                            .icon(IconName::Undo2)
                                            .on_click(move |_, _, cx| {
                                                s2.update(cx, |_, cx| {
                                                    cx.emit(
                                                        WorkbenchEvent::HeaderDockActionClicked(
                                                            "sql.tx.rollback".into(),
                                                        ),
                                                    );
                                                });
                                            }),
                                    )
                            }),
                    ),
            );
        }

        let mut right = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .pr(px(10.0))
            .flex_shrink_0()
            .text_size(px(FONT_XS))
            .text_color(ThemeTokens::color(tokens.text_secondary));

        if let Some(first_task) = active_ops.tasks.first() {
            let total_ops = active_ops.count();
            let pct = first_task.progress_pct;
            let bar_fill_w = pct.map(|p| (p as f32 / 100.0) * 52.0).unwrap_or(18.0);
            let pct_label = pct
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "运行中".to_string());
            let hover_bg = ThemeTokens::color(tokens.surface_hover);

            let mut task_chip = div()
                .id("status-bg-tasks-trigger")
                .h(px(18.0))
                .px(px(6.0))
                .rounded(ThemeTokens::radius_xs())
                .bg(if bg_open {
                    ThemeTokens::color(tokens.surface_active)
                } else {
                    ThemeTokens::color(tokens.primary_soft)
                })
                .border_1()
                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.35))
                .flex()
                .items_center()
                .gap(px(5.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.app_state.update(cx, |s, cx| {
                            s.bg_tasks_open = !s.bg_tasks_open;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    Icon::new(ComponentIconName::LoaderCircle)
                        .size(px(11.0))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.primary)),
                )
                .child(
                    div()
                        .max_w(px(130.0))
                        .truncate()
                        .text_color(ThemeTokens::color(tokens.text))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child(first_task.title.clone()),
                )
                .child(
                    div()
                        .w(px(52.0))
                        .h(px(5.0))
                        .rounded(px(3.0))
                        .bg(ThemeTokens::color(tokens.border))
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(px(bar_fill_w.clamp(3.0, 52.0)))
                                .bg(ThemeTokens::color(tokens.primary)),
                        ),
                )
                .child(
                    div()
                        .text_color(ThemeTokens::color(tokens.primary))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child(pct_label),
                );
            if total_ops > 1 {
                task_chip = task_chip.child(
                    div()
                        .px(px(3.5))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(format!("+{}", total_ops - 1)),
                );
            }
            right = right.child(task_chip).child(hairline_v(11.0, &tokens));
        }
        if let Some(cursor) = editor_cursor {
            let pos_text = if cursor.selected_chars > 0 {
                format!(
                    "行 {}, 列 {} (已选 {})",
                    cursor.line, cursor.column, cursor.selected_chars
                )
            } else {
                format!("行 {}, 列 {}", cursor.line, cursor.column)
            };
            right = right
                .child(
                    div()
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(pos_text),
                )
                .child(hairline_v(11.0, &tokens));
        }

        if let Some(ref conn) = active_conn {
            right = right
                .child(
                    div()
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(conn.db_type.label()),
                )
                .child(hairline_v(11.0, &tokens));
        }

        if let Some(schema) = active_schema {
            if !schemas.is_empty() {
                let st_sc = self.app_state.clone();
                let tid_opt = active_tab_id.clone();
                let schemas_list = schemas.clone();
                let cur_sc = schema.clone();
                right = right
                    .child(
                        Button::new("status-schema-switcher")
                            .ghost()
                            .xsmall()
                            .h(px(18.0))
                            .label(format!("Schema: {schema}"))
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .dropdown_caret(true)
                            .tooltip("点击切换当前 Schema")
                            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                menu = menu.min_w(px(180.0)).max_h(px(280.0)).scrollable(true);
                                for sc in &schemas_list {
                                    let sc_val = sc.clone();
                                    let st = st_sc.clone();
                                    let tid = tid_opt.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(sc.clone())
                                            .checked(sc == &cur_sc)
                                            .on_click(move |_, _, cx| {
                                                st.update(cx, |s, cx| {
                                                    if let Some(ref id) = tid
                                                        && matches!(id, DocumentTabId::Sql(_))
                                                    {
                                                        s.set_tab_execution_schema(
                                                            id,
                                                            Some(sc_val.clone()),
                                                            cx,
                                                        );
                                                    } else {
                                                        s.set_explorer_schema(
                                                            Some(sc_val.clone()),
                                                            cx,
                                                        );
                                                    }
                                                });
                                            }),
                                    );
                                }
                                menu
                            }),
                    )
                    .child(hairline_v(11.0, &tokens));
            } else {
                right = right
                    .child(
                        div()
                            .max_w(px(160.0))
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .child(format!("Schema: {schema}")),
                    )
                    .child(hairline_v(11.0, &tokens));
            }
        }
        if tab_count > 0 {
            right = right.child(
                div()
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(format!("{tab_count} 标签")),
            );
        }
        if let Some(t) = trailing {
            let url_copy = t.trim_start_matches("MCP/CLI: ").to_string();
            let short_label = url_copy
                .rsplit_once(':')
                .map(|(_, port)| format!("MCP :{port}"))
                .unwrap_or_else(|| t.clone());
            let st_mcp = self.app_state.clone();
            right = right.child(hairline_v(11.0, &tokens)).child(
                Button::new("status-mcp-endpoint")
                    .ghost()
                    .xsmall()
                    .h(px(18.0))
                    .tooltip(format!("本地 MCP / CLI 服务：{url_copy}"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(status_dot(tokens.success))
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(short_label),
                            ),
                    )
                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                        let u = url_copy.clone();
                        let s = st_mcp.clone();
                        menu.min_w(px(220.0))
                            .item(
                                PopupMenuItem::new(format!("复制服务地址 ({u})"))
                                    .icon(IconName::Copy)
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(u.clone()));
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("打开 MCP Server 管理")
                                    .icon(IconName::ShieldCheck)
                                    .on_click(move |_, _, cx| {
                                        s.update(cx, |state, cx| {
                                            state.open_management(ManagementSection::Mcp, cx);
                                        });
                                    }),
                            )
                    }),
            );
        }

        let bar_bg = if is_error {
            ThemeTokens::color_alpha(tokens.danger, 0.08)
        } else {
            ThemeTokens::color(tokens.app_bg)
        };

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .bg(bar_bg)
            .border_t_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .items_center()
            .justify_between()
            .child(env_block)
            .child(left)
            .child(right)
    }
}

/// Floating popover panel anchored above the bottom-right status bar displaying all active
/// background operations with live progress bars and one-click task cancellation.
pub struct BackgroundTasksPopoverView {
    app_state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl BackgroundTasksPopoverView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            app_state,
            _subscriptions: vec![obs],
        }
    }

    fn close(&self, cx: &mut Context<Self>) {
        self.app_state.update(cx, |s, cx| {
            s.bg_tasks_open = false;
            cx.emit(WorkbenchEvent::RestoreFocus);
            cx.notify();
        });
    }
}

impl Render for BackgroundTasksPopoverView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens, tasks) = {
            let state = self.app_state.read(cx);
            (
                state.bg_tasks_open,
                state.tokens(),
                state.active_operations.tasks.clone(),
            )
        };
        if !open {
            return div().into_any_element();
        }

        let body = if tasks.is_empty() {
            PanelEmpty::render(IconName::CircleCheck, "当前无运行中的后台任务", None, &tokens)
                .into_any_element()
        } else {
            div()
                .id("bg-tasks-popover-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(10.0))
                        .children(tasks.into_iter().enumerate().map(|(ix, t)| {
                            let pct = t.progress_pct;
                            let pct_f = pct.map(|p| (p as f32).clamp(0.0, 100.0)).unwrap_or(20.0);
                            let pct_str = pct
                                .map(|p| format!("{p}%"))
                                .unwrap_or_else(|| "进行中".to_string());
                            let tid_cancel = t.task_id.clone();
                            let section = management_section_for_task_kind(&t.kind);
                            let mut card = div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .min_w_0()
                                                .flex_1()
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .truncate()
                                                        .child(t.title),
                                                )
                                                .children(t.connection_name.map(|cn| {
                                                    div()
                                                        .px(px(4.5))
                                                        .py(px(1.0))
                                                        .rounded(ThemeTokens::radius_xs())
                                                        .bg(ThemeTokens::color(tokens.surface))
                                                        .border_1()
                                                        .border_color(ThemeTokens::color(
                                                            tokens.border_subtle,
                                                        ))
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(cn)
                                                })),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(FONT_XS))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.primary))
                                                .child(pct_str),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(6.0))
                                        .rounded(px(3.0))
                                        .bg(ThemeTokens::color(tokens.border))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui_kit::relative(pct_f / 100.0))
                                                .bg(ThemeTokens::color(tokens.primary)),
                                        ),
                                );

                            let mut foot = div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .truncate()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(t.status_text),
                                );

                            let mut actions = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
                            actions = actions.child(
                                Button::new(SharedString::from(format!("bg-task-open-{ix}")))
                                    .ghost()
                                    .xsmall()
                                    .label("详情")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.app_state.update(cx, |s, cx| {
                                            s.bg_tasks_open = false;
                                            s.open_management(section, cx);
                                        });
                                    })),
                            );
                            if t.cancellable {
                                actions = actions.child(
                                    Button::new(SharedString::from(format!("bg-task-cancel-{ix}")))
                                        .danger()
                                        .xsmall()
                                        .icon(IconName::Square)
                                        .label("取消")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.app_state.update(cx, |_, cx| {
                                                cx.emit(WorkbenchEvent::CancelBackgroundTask(
                                                    tid_cancel.clone(),
                                                ));
                                            });
                                        })),
                                );
                            }
                            foot = foot.child(actions);
                            card = card.child(foot);
                            card
                        })),
                )
                .into_any_element()
        };

        div()
            .id("bg-tasks-popover-backdrop")
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                div()
                    .id("bg-tasks-popover-card")
                    .absolute()
                    .right(px(12.0))
                    .bottom(px(STATUS_BAR_HEIGHT + 8.0))
                    .w(px(380.0))
                    .max_h(px(360.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(34.0))
                            .flex_shrink_0()
                            .px(px(12.0))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        Icon::new(IconName::Activity)
                                            .size(px(13.5))
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("活跃后台任务"),
                                    ),
                            )
                            .child(
                                Button::new("bg-tasks-close")
                                    .ghost()
                                    .xsmall()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}
