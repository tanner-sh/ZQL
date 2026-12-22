use crate::{
    header::management_section_for_task_kind,
    primitives::{
        PanelEmpty, icon_button, is_staging_tags, readonly_short_badge, segmented_text_item,
        segmented_trough, staging_badge, status_beacon, status_dot, tinted_badge,
    },
    shortcuts::CloseModal,
    state::{
        AppState, DocumentTabId, NotificationKind, NotificationTab, WorkbenchEvent,
    },
    theme::{
        BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_MD, ICON_SM, SHELL_INSET,
        SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, STATUS_BAR_HEIGHT, ThemeTokens,
    },
};
use gpui_kit::{
    ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::Path;
use zql_core::{Environment, ManagementSection, StatusKind};

/// Winc transparent bottom status bar (`STATUS_BAR_HEIGHT`, sits directly on `app_bg`, no top border):
/// - Left: 5-tier zero-collision `PROD`/`STAGING`/`TEST`/`DEV` + `RO` anchor pills, cursor position,
///   dialect brand dot + label, active transaction pill, and semantic execution status (`CircleCheck` green on Success)
/// - Right: active background task pill, read-only `Schema` indicator, Notifications (tasks/errors/MCP),
///   Object Search (`⌘P`), Command Window, Settings & Theme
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

fn task_kind_accent(kind: &str, tokens: &ThemeTokens) -> (u32, &'static str) {
    match kind.to_ascii_uppercase().as_str() {
        "BACKUP" => (tokens.success, "备份"),
        "RESTORE" => (tokens.warning, "恢复"),
        "MIGRATION" => (tokens.warning, "迁移"),
        "DATA_TRANSFER" => (tokens.primary, "传输"),
        "SCHEDULED_QUERY" => (tokens.env_test, "导出"),
        "DRIVER_INSTALL" => (tokens.object_routine, "驱动"),
        "SQL_FILE" => (tokens.primary, "脚本"),
        "COMMAND_WINDOW" => (tokens.object_sequence, "命令台"),
        _ => (tokens.primary, "任务"),
    }
}

impl Render for WorkspaceStatusBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            active_conn,
            status,
            is_sql_tab,
            active_schema,
            active_ops,
            error_count,
            unread_count,
            bg_open,
            editor_cursor,
            active_tx,
            is_dark,
            has_mcp_endpoint,
        ) = {
            let state = self.app_state.read(cx);
            let connection = state.execution_connection();
            let active_schema = match state.active_tab().filter(|t| t.id.is_connection_scoped()) {
                Some(tab) => tab
                    .execution_schema
                    .clone()
                    .or_else(|| connection.and_then(|c| c.default_schema.clone())),
                None => state.explorer_schema.clone(),
            };
            let is_sql_tab = matches!(state.active_tab_id, Some(DocumentTabId::Sql(_)));
            (
                state.tokens(),
                connection.cloned(),
                state.status.clone(),
                is_sql_tab,
                active_schema,
                state.active_operations.clone(),
                state.error_logs.len(),
                state.unread_notifications,
                state.bg_tasks_open,
                state.editor_cursor.clone(),
                state.active_tx_badge.clone().filter(|tx| {
                    matches!(state.active_tab_id, Some(DocumentTabId::Sql(_)))
                        && connection.is_some_and(|c| c.id == tx.connection_id)
                }),
                state.theme_mode.is_dark(),
                state.trailing_status.is_some(),
            )
        };

        let is_error = status.kind == StatusKind::Error;

        // Left: 5-tier safety anchors + live editor / execution status
        let mut left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .min_w_0()
            .flex_1()
            .overflow_hidden();

        if let Some(ref conn) = active_conn {
            let is_staging = conn.environment != Environment::Prod && is_staging_tags(&conn.tags);
            if conn.environment == Environment::Prod {
                let fg = ThemeTokens::color(tokens.danger_foreground());
                left = left.child(
                    div()
                        .id("status-env-prod")
                        .h(px(BADGE_HEIGHT))
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_sm())
                        .bg(ThemeTokens::color(tokens.danger_button_bg()))
                        .text_color(fg)
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .tooltip(|window, cx| {
                            Tooltip::new("当前为生产环境连接 — 点击管理连接").build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }))
                        .child(
                            div()
                                .size(px(5.0))
                                .rounded(px(99.0))
                                .bg(fg)
                                .flex_shrink_0(),
                        )
                        .child("PROD"),
                );
            } else if is_staging {
                left = left.child(
                    staging_badge(&tokens)
                        .id("status-env-staging")
                        .cursor_pointer()
                        .tooltip(|window, cx| {
                            Tooltip::new("预发布环境连接 (STAGING) — 点击管理连接")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        })),
                );
            } else if conn.environment == Environment::Test {
                let (fg, bg, border) = tokens.badge_tint(tokens.env_test);
                left = left.child(
                    div()
                        .id("status-env-test")
                        .h(px(BADGE_HEIGHT))
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_sm())
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .text_color(fg)
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .tooltip(|window, cx| {
                            Tooltip::new("测试环境连接 (TEST) — 点击管理连接").build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }))
                        .child("TEST"),
                );
            } else {
                left = left.child(
                    div()
                        .id("status-env-dev")
                        .h(px(BADGE_HEIGHT))
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_sm())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .tooltip(|window, cx| {
                            Tooltip::new("开发环境连接已就绪 (DEV) — 点击管理连接")
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }))
                        .child(status_dot(tokens.success))
                        .child("DEV"),
                );
            }

            if conn.readonly {
                left = left.child(readonly_short_badge(&tokens));
            }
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
            left = left.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(pos_text),
            );
        }

        if let Some(ref conn) = active_conn {
            let dialect_hex = tokens.dialect_accent(conn.db_type);
            left = left.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_shrink_0()
                    .child(status_dot(dialect_hex))
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text_secondary))
                            .child(conn.db_type.label()),
                    ),
            );
        }

        // Clickable amber manual transaction status pill (Commit / Rollback directly from status bar)
        if let Some(tx) = active_tx {
            let st_tx = self.app_state.clone();
            let tx_label = match tx.schema_name.as_deref() {
                Some(sc) => format!("事务中 · {} 条 ({sc})", tx.statement_count),
                None => format!("事务中 · {} 条", tx.statement_count),
            };
            let (tx_fg, tx_bg, tx_border) = tokens.badge_tint(tokens.warning);
            left = left.child(
                div()
                    .rounded(ThemeTokens::radius_sm())
                    .bg(tx_bg)
                    .border_1()
                    .border_color(tx_border)
                    .flex_shrink_0()
                    .child(
                        Button::new("status-active-tx-menu")
                            .ghost()
                            .small()
                            .h(px(CONTROL_SM - 2.0))
                            .icon(IconName::Lock)
                            .label(tx_label)
                            .text_color(tx_fg)
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu: PopupMenu, _, _| {
                                let s1 = st_tx.clone();
                                let s2 = st_tx.clone();
                                menu.min_w(px(176.0))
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

        // Concise execution / error status message
        if is_error || status.kind == StatusKind::Loading || !status.text.is_empty() {
            let status_color = match status.kind {
                StatusKind::Info => tokens.text_muted,
                StatusKind::Success => tokens.success,
                StatusKind::Loading => tokens.primary,
                StatusKind::Error => tokens.danger,
            };
            let mut msg_row = div()
                .id("status-bar-msg")
                .flex()
                .items_center()
                .gap(px(SPACE_XS))
                .min_w_0()
                .flex_1()
                .overflow_hidden();
            if is_error {
                msg_row = msg_row
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_notification_center(NotificationTab::Errors, cx);
                        });
                    }))
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(tokens.danger)),
                    );
            } else if status.kind == StatusKind::Loading {
                msg_row = msg_row.child(
                    Icon::new(ComponentIconName::LoaderCircle)
                        .size(px(ICON_SM))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.primary)),
                );
            } else if status.kind == StatusKind::Success {
                msg_row = msg_row.child(
                    Icon::new(IconName::CircleCheck)
                        .size(px(ICON_SM))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.success)),
                );
            }
            msg_row = msg_row.child(
                div()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(status_color))
                    .child(status.text),
            );
            if let Some(detail) = status.detail {
                msg_row = msg_row.child(
                    div()
                        .truncate()
                        .font_family("monospace")
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(detail),
                );
            }
            left = left.child(msg_row);
        }

        // Right: `Schema` + utility icons (Bell / Object Search / Terminal / Settings)
        let mut right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .flex_shrink_0();

        if let Some(first_task) = active_ops.tasks.first() {
            let pct_label = first_task
                .progress_pct
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| "运行中".to_string());
            let (task_accent, _) = task_kind_accent(&first_task.kind, &tokens);
            let (fg, bg, border) = tokens.badge_tint(task_accent);
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            right = right.child(
                div()
                    .id("status-bg-task-pill")
                    .h(px(CONTROL_SM - 2.0))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_sm())
                    .bg(if bg_open {
                        ThemeTokens::color(tokens.surface_active)
                    } else {
                        bg
                    })
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.bg_tasks_open = !s.bg_tasks_open;
                            cx.notify();
                        });
                    }))
                    .child(
                        Icon::new(ComponentIconName::LoaderCircle)
                            .size(px(ICON_SM))
                            .text_color(fg),
                    )
                    .child(
                        div()
                            .max_w(px(140.0))
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(first_task.title.clone()),
                    )
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(pct_label),
                    ),
            );
        }

        if let Some(schema) = active_schema {
            let schema_tip = if is_sql_tab {
                format!("当前执行 Schema：{schema}（可在 SQL 编辑器顶部面包屑中切换）")
            } else {
                format!("当前 Schema：{schema}")
            };
            right = right.child(
                div()
                    .id("status-schema-indicator")
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_SM))
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .tooltip(move |window, cx| Tooltip::new(schema_tip.clone()).build(window, cx))
                    .child(
                        Icon::new(IconName::GitBranch)
                            .size(px(ICON_SM))
                            .flex_shrink_0()
                            .text_color(ThemeTokens::color(tokens.primary)),
                    )
                    .child(div().max_w(px(140.0)).truncate().child(schema)),
            );
        }

        let has_notifications = error_count > 0 || !active_ops.is_empty() || unread_count > 0;
        let notify_dot_color = if error_count > 0 {
            Some(tokens.danger)
        } else if !active_ops.is_empty() || unread_count > 0 {
            Some(tokens.primary)
        } else if has_mcp_endpoint {
            Some(tokens.success)
        } else {
            None
        };
        let bell_btn = icon_button("status-notifications", IconName::Bell, &tokens)
            .relative()
            .tooltip(move |window, cx| {
                let tip = if error_count > 0 {
                    format!("通知中心（{error_count} 条错误）")
                } else if unread_count > 0 {
                    format!("通知中心（{unread_count} 条未读）")
                } else {
                    "通知中心（任务、错误与系统服务）".to_string()
                };
                Tooltip::new(tip).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state
                    .update(cx, |s, cx| s.toggle_notification_center(cx));
            }))
            .children(notify_dot_color.map(|dot_c| {
                let sz = if has_notifications { 6.0 } else { 5.0 };
                div()
                    .absolute()
                    .top(px(3.0))
                    .right(px(3.0))
                    .size(px(sz))
                    .rounded(px(99.0))
                    .bg(ThemeTokens::color(dot_c))
            }));

        let st_settings = self.app_state.clone();
        let settings_btn = Button::new("status-settings-menu")
            .ghost()
            .small()
            .compact()
            .h(px(CONTROL_SM))
            .w(px(CONTROL_SM))
            .tooltip("系统设置 (⌘,)")
            .child(
                Icon::new(IconName::Settings)
                    .size(px(ICON_MD))
                    .text_color(ThemeTokens::color(tokens.text_secondary)),
            )
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let s_theme = st_settings.clone();
                let s_settings = st_settings.clone();
                let s_pool = st_settings.clone();
                let s_mcp = st_settings.clone();
                let s_audit = st_settings.clone();
                let s_cmd = st_settings.clone();
                menu.min_w(px(208.0))
                    .item(
                        PopupMenuItem::new(if is_dark {
                            "切换为浅色主题"
                        } else {
                            "切换为深色主题"
                        })
                        .icon(if is_dark { IconName::Sun } else { IconName::Moon })
                        .on_click(move |_, _, cx| {
                            s_theme.update(cx, |s, cx| s.toggle_theme(cx));
                        }),
                    )
                    .separator()
                    .label("系统设置 (⌘,)")
                    .item(
                        PopupMenuItem::new("打开系统设置")
                            .icon(IconName::SlidersHorizontal)
                            .on_click(move |_, _, cx| {
                                s_settings.update(cx, |s, cx| {
                                    s.open_settings(None, cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("MCP Server")
                            .icon(IconName::ShieldCheck)
                            .on_click(move |_, _, cx| {
                                s_mcp.update(cx, |s, cx| {
                                    s.open_settings(Some(ManagementSection::Mcp), cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("连接池配置")
                            .icon(IconName::Server)
                            .on_click(move |_, _, cx| {
                                s_pool.update(cx, |s, cx| {
                                    s.open_settings(Some(ManagementSection::Pool), cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new("安全审计日志")
                            .icon(IconName::FileText)
                            .on_click(move |_, _, cx| {
                                s_audit.update(cx, |s, cx| {
                                    s.open_settings(Some(ManagementSection::Audit), cx);
                                });
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new("命令面板 (⌘K)")
                            .icon(IconName::Search)
                            .on_click(move |_, _, cx| {
                                s_cmd.update(cx, |s, cx| s.open_command_palette(cx));
                            }),
                    )
            });

        right = right.child(bell_btn).child(settings_btn);

        div()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .flex_shrink_0()
            .px(px(SHELL_INSET + SPACE_XS))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_MD))
            .child(left)
            .child(right)
    }
}

fn reveal_path_in_os(path: &Path) {
    let dir = if path.is_dir() {
        path
    } else {
        path.parent().unwrap_or(path)
    };
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer").arg(dir).spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

/// Floating Notification Center popover anchored above the bottom-right status bar:
/// unifies active background tasks, integrated Error Center, operation receipts (exports/DDL),
/// and the local MCP/CLI loopback service status.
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (open, tokens, active_tab, tasks, notifications, error_logs, trailing) = {
            let state = self.app_state.read(cx);
            (
                state.bg_tasks_open,
                state.tokens(),
                state.notification_tab,
                state.active_operations.tasks.clone(),
                state.notifications.clone(),
                state.error_logs.clone(),
                state.trailing_status.clone(),
            )
        };
        if !open {
            return div().into_any_element();
        }

        let viewport_h: f32 = window.viewport_size().height.into();
        let popover_max_h = (viewport_h - STATUS_BAR_HEIGHT - 64.0).clamp(280.0, 520.0);
        let task_count = tasks.len();
        let error_count = error_logs.len();
        let system_count = notifications
            .iter()
            .filter(|n| n.kind != NotificationKind::Error)
            .count();

        let copy_errors_text: String = error_logs
            .iter()
            .map(|e| {
                let code = e
                    .code
                    .as_deref()
                    .map(|c| format!("[{c}] "))
                    .unwrap_or_default();
                format!("{} [{}] {}{}", e.timestamp, e.source, code, e.message)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let tab_bar = div()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .flex_shrink_0()
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(
                segmented_trough(&tokens)
                    .w_full()
                    .child(
                        segmented_text_item(
                            "notif-tab-all",
                            "全部",
                            active_tab == NotificationTab::All,
                            false,
                            &tokens,
                        )
                        .flex_1()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| {
                                    s.set_notification_tab(NotificationTab::All, cx);
                                });
                            }),
                        ),
                    )
                    .child(
                        segmented_text_item(
                            "notif-tab-tasks",
                            if task_count > 0 {
                                format!("任务 ({task_count})")
                            } else {
                                "任务".to_string()
                            },
                            active_tab == NotificationTab::Tasks,
                            false,
                            &tokens,
                        )
                        .flex_1()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| {
                                    s.set_notification_tab(NotificationTab::Tasks, cx);
                                });
                            }),
                        ),
                    )
                    .child(
                        segmented_text_item(
                            "notif-tab-errors",
                            if error_count > 0 {
                                format!("错误 ({error_count})")
                            } else {
                                "错误".to_string()
                            },
                            active_tab == NotificationTab::Errors,
                            error_count > 0,
                            &tokens,
                        )
                        .flex_1()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| {
                                    s.set_notification_tab(NotificationTab::Errors, cx);
                                });
                            }),
                        ),
                    )
                    .child(
                        segmented_text_item(
                            "notif-tab-system",
                            if system_count > 0 {
                                format!("系统 ({system_count})")
                            } else {
                                "系统".to_string()
                            },
                            active_tab == NotificationTab::System,
                            false,
                            &tokens,
                        )
                        .flex_1()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.app_state.update(cx, |s, cx| {
                                    s.set_notification_tab(NotificationTab::System, cx);
                                });
                            }),
                        ),
                    ),
            );

        let render_task_cards = |items: &[crate::state::BackgroundTaskSummary],
                                 tokens: &ThemeTokens,
                                 cx: &mut Context<Self>| {
            items
                .iter()
                .enumerate()
                .map(|(ix, t)| {
                    let pct = t.progress_pct;
                    let pct_f = pct.map(|p| (p as f32).clamp(0.0, 100.0)).unwrap_or(20.0);
                    let pct_str = pct
                        .map(|p| format!("{p}%"))
                        .unwrap_or_else(|| "进行中".to_string());
                    let tid_cancel = t.task_id.clone();
                    let section = management_section_for_task_kind(&t.kind);
                    let (task_accent, kind_label) = task_kind_accent(&t.kind, tokens);
                    let bar_hex = if pct == Some(100) {
                        tokens.success
                    } else {
                        task_accent
                    };
                    let mut card = div()
                        .p(px(SPACE_MD + 2.0))
                        .rounded(ThemeTokens::radius_md())
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .flex_1()
                                        .child(tinted_badge(kind_label, task_accent, tokens))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .truncate()
                                                .child(t.title.clone()),
                                        )
                                        .children(t.connection_name.clone().map(|cn| {
                                            div()
                                                .h(px(BADGE_HEIGHT))
                                                .px(px(SPACE_SM))
                                                .rounded(ThemeTokens::radius_xs())
                                                .bg(ThemeTokens::color(tokens.surface_inset))
                                                .flex()
                                                .items_center()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(
                                                    tokens.text_secondary,
                                                ))
                                                .child(cn)
                                        })),
                                )
                                .child(
                                    div()
                                        .font_family("monospace")
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(bar_hex))
                                        .child(pct_str),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(gpui_kit::relative(pct_f / 100.0))
                                        .bg(ThemeTokens::color(bar_hex)),
                                ),
                        );

                    let mut actions = div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .flex_shrink_0();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("bg-task-open-{ix}")))
                            .ghost()
                            .small()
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
                                .small()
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
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(t.status_text.clone()),
                            )
                            .child(actions),
                    );
                    card
                })
                .collect::<Vec<_>>()
        };

        let render_notif_row = |ix: usize,
                                entry: &crate::state::NotificationEntry,
                                is_last: bool,
                                tokens: &ThemeTokens| {
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            let (icon_name, accent_hex) = match entry.kind {
                NotificationKind::Error => (IconName::CircleAlert, tokens.danger),
                NotificationKind::Warning => (IconName::TriangleAlert, tokens.warning),
                NotificationKind::Success => (IconName::CircleCheck, tokens.success),
                NotificationKind::Info => (IconName::Info, tokens.primary),
            };
            let code_prefix = entry
                .code
                .as_deref()
                .map(|c| format!("[{c}] "))
                .unwrap_or_default();
            let copy_payload = format!(
                "{} [{}] {}{}",
                entry.timestamp, entry.source, code_prefix, entry.message
            );
            let path_for_copy = entry.action_path.clone();
            let path_for_reveal = entry.action_path.clone();

            div()
                .px(px(SPACE_LG))
                .py(px(SPACE_MD))
                .when(!is_last, |d| {
                    d.border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                })
                .hover(move |s| s.bg(hover_bg))
                .flex()
                .items_start()
                .gap(px(SPACE_MD))
                .child(
                    div().pt(px(SPACE_2XS)).flex_shrink_0().child(
                        Icon::new(icon_name)
                            .size(px(ICON_SM))
                            .text_color(ThemeTokens::color(accent_hex)),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .gap(px(SPACE_XS))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .min_w_0()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(entry.source.clone()),
                                )
                                .children(
                                    entry
                                        .code
                                        .clone()
                                        .map(|code| tinted_badge(code, accent_hex, tokens)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family("monospace")
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(entry.timestamp.clone()),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(entry.message.clone()),
                        )
                        .when_some(path_for_reveal, |d, reveal_path| {
                            let copy_p = path_for_copy.unwrap_or_else(|| reveal_path.clone());
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .pt(px(SPACE_2XS))
                                    .child(
                                        Button::new(("notif-reveal-path", ix))
                                            .ghost()
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .label("打开所在目录")
                                            .on_click(move |_, _, _| {
                                                reveal_path_in_os(Path::new(&reveal_path));
                                            }),
                                    )
                                    .child(
                                        Button::new(("notif-copy-path", ix))
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label("复制路径")
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copy_p.clone(),
                                                ));
                                            }),
                                    ),
                            )
                        }),
                )
                .child(
                    div().flex_shrink_0().child(
                        Button::new(("notif-copy-item", ix))
                            .ghost()
                            .small()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("复制内容")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_payload.clone(),
                                ));
                            }),
                    ),
                )
        };

        let body = match active_tab {
            NotificationTab::Tasks => {
                if tasks.is_empty() {
                    PanelEmpty::render(IconName::CircleCheck, "当前无运行中的后台任务", None, &tokens)
                        .into_any_element()
                } else {
                    let cards = render_task_cards(&tasks, &tokens, cx);
                    div()
                        .id("notif-tasks-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_MD))
                                .p(px(SPACE_LG))
                                .children(cards),
                        )
                        .into_any_element()
                }
            }
            NotificationTab::Errors => {
                let err_items: Vec<_> = notifications
                    .iter()
                    .filter(|n| n.kind == NotificationKind::Error)
                    .collect();
                if err_items.is_empty() {
                    PanelEmpty::render(IconName::CircleCheck, "暂无错误记录", None, &tokens)
                        .into_any_element()
                } else {
                    let total = err_items.len();
                    div()
                        .id("notif-errors-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div().flex().flex_col().children(
                                err_items
                                    .into_iter()
                                    .enumerate()
                                    .map(|(ix, e)| render_notif_row(ix, e, ix + 1 == total, &tokens)),
                            ),
                        )
                        .into_any_element()
                }
            }
            NotificationTab::System => {
                let sys_items: Vec<_> = notifications
                    .iter()
                    .filter(|n| n.kind != NotificationKind::Error)
                    .collect();
                if sys_items.is_empty() {
                    PanelEmpty::render(
                        IconName::Bell,
                        "暂无操作回执与系统消息",
                        Some("导出完成、提交结果与服务通知将汇总于此".into()),
                        &tokens,
                    )
                    .into_any_element()
                } else {
                    let total = sys_items.len();
                    div()
                        .id("notif-system-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div().flex().flex_col().children(
                                sys_items
                                    .into_iter()
                                    .enumerate()
                                    .map(|(ix, e)| render_notif_row(ix, e, ix + 1 == total, &tokens)),
                            ),
                        )
                        .into_any_element()
                }
            }
            NotificationTab::All => {
                if tasks.is_empty() && notifications.is_empty() {
                    PanelEmpty::render(
                        IconName::CircleCheck,
                        "暂无新通知",
                        Some("后台任务进度、错误日志与导出回执均会在此集中展示".into()),
                        &tokens,
                    )
                    .into_any_element()
                } else {
                    let cards = render_task_cards(&tasks, &tokens, cx);
                    let total = notifications.len();
                    div()
                        .id("notif-all-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .when(!cards.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_SM))
                                            .p(px(SPACE_LG))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .children(cards),
                                    )
                                })
                                .children(notifications.iter().enumerate().map(|(ix, e)| {
                                    render_notif_row(ix, e, ix + 1 == total, &tokens)
                                })),
                        )
                        .into_any_element()
                }
            }
        };

        let mcp_footer = trailing.map(|t| {
            let url = t.trim_start_matches("MCP/CLI: ").to_string();
            let url_copy = url.clone();
            div()
                .w_full()
                .px(px(SPACE_LG))
                .py(px(SPACE_MD))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_t_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_SM))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .min_w_0()
                        .child(status_beacon(tokens.success, 10.0, &tokens))
                        .child(
                            div()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                .flex_shrink_0()
                                .child("MCP/CLI"),
                        )
                        .child(
                            div()
                                .truncate()
                                .px(px(SPACE_SM))
                                .py(px(1.0))
                                .rounded(ThemeTokens::radius_xs())
                                .bg(ThemeTokens::color(tokens.surface_inset))
                                .font_family("monospace")
                                .text_size(px(FONT_XS))
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(url),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2XS))
                        .flex_shrink_0()
                        .child(
                            Button::new("bg-popover-copy-mcp")
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip("复制服务地址")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        url_copy.clone(),
                                    ));
                                }),
                        )
                        .child(
                            Button::new("bg-popover-open-mcp")
                                .ghost()
                                .small()
                                .label("设置")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |s, cx| {
                                        s.bg_tasks_open = false;
                                        s.open_settings(Some(ManagementSection::Mcp), cx);
                                    });
                                })),
                        ),
                )
        });

        let has_clearable = match active_tab {
            NotificationTab::Errors => error_count > 0,
            NotificationTab::System => system_count > 0,
            NotificationTab::All | NotificationTab::Tasks => !notifications.is_empty(),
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
                    .right(px(SPACE_LG))
                    .bottom(px(STATUS_BAR_HEIGHT + SPACE_MD))
                    .w(px(452.0))
                    .max_h(px(popover_max_h))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow(tokens.popover_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .h(px(38.0))
                            .flex_shrink_0()
                            .px(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        Icon::new(IconName::Bell)
                                            .size(px(ICON_SM))
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("通知中心"),
                                    )
                                    .when(error_count > 0, |d| {
                                        d.child(tinted_badge(
                                            format!("{error_count} 错误"),
                                            tokens.danger,
                                            &tokens,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_2XS))
                                    .when(error_count > 0, |d| {
                                        d.child(
                                            Button::new("notif-copy-all-errors")
                                                .ghost()
                                                .small()
                                                .compact()
                                                .icon(IconName::Copy)
                                                .tooltip("复制全部错误")
                                                .on_click(move |_, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            copy_errors_text.clone(),
                                                        ),
                                                    );
                                                }),
                                        )
                                    })
                                    .child(
                                        Button::new("notif-clear-all")
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(IconName::Trash)
                                            .tooltip("清空当前列表")
                                            .disabled(!has_clearable)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.app_state.update(cx, |s, cx| {
                                                    s.clear_notifications(active_tab, cx);
                                                });
                                            })),
                                    )
                                    .child(
                                        Button::new("bg-tasks-close")
                                            .ghost()
                                            .small()
                                            .compact()
                                            .icon(ComponentIconName::Close)
                                            .tooltip("关闭")
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    ),
                            ),
                    )
                    .child(tab_bar)
                    .child(body)
                    .children(mcp_footer),
            )
            .into_any_element()
    }
}
