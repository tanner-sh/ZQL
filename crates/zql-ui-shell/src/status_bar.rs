use crate::{
    header::{BackgroundTaskTarget, background_task_target},
    i18n::{
        ShellMsg, StatusBarMsg,
        shell::format_shortcut_tooltip,
        status_bar::{
            format_active_tx_badge, format_auth_user_tooltip, format_bell_tooltip,
            format_cursor_position, format_notif_error_badge, format_notif_tab_label,
            format_status_schema_tooltip, format_update_available_tooltip,
        },
    },
    layout::progress_bar,
    overlays::{clamp_modal_width, guard_overlay_backdrop},
    primitives::{
        OVERLAY_ROOT_PRIORITY, PanelEmpty, SegmentedControl, SegmentedOption, SegmentedTone,
        animate_popover_card, inline_spinner, is_staging_tags, readonly_short_badge, staging_badge,
        status_beacon, status_dot, tinted_badge, window_overlay, zql_icon_button,
    },
    state::{
        ActiveOperations, ActiveTxStatus, AppState, AppUpdateState, DocumentTabId,
        EditorCursorModel, NotificationKind, NotificationTab, SettingsSection, WorkbenchEvent,
    },
    theme::{
        BADGE_HEIGHT, CONTROL_SM, FONT_MD, FONT_SM, FONT_XS, ICON_SM, ICON_XS, SHELL_INSET,
        SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS, STATUS_BAR_HEIGHT, ThemeMode,
        ThemeTokens, active_mono_font,
    },
};
use gpui_kit::{
    ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::rc::Rc;
use zql_core::i18n::Locale;
use zql_core::{AuthMode, Environment, ManagementSection, StatusKind, WorkspaceStatus};

#[derive(Clone, Debug, PartialEq, Eq)]
struct StatusBarWatchFingerprint {
    theme_mode: ThemeMode,
    locale: Locale,
    exec_conn_id: Option<i64>,
    connections_revision: u64,
    active_tab_id: Option<DocumentTabId>,
    active_schema: Option<String>,
    status: WorkspaceStatus,
    active_operations: ActiveOperations,
    error_count: usize,
    unread_notifications: usize,
    bg_tasks_open: bool,
    active_tx_badge: Option<ActiveTxStatus>,
    has_trailing_status: bool,
    custom_shortcuts_revision: u64,
    update_badge: Option<(String, bool)>,
    auth_mode: AuthMode,
    auth_needs_login: bool,
    auth_user: Option<String>,
    auth_role: Option<String>,
}

impl StatusBarWatchFingerprint {
    fn from_state(state: &AppState) -> Self {
        let connection = state.execution_connection();
        let active_schema = match state.active_tab().filter(|t| t.id.is_connection_scoped()) {
            Some(tab) => tab
                .execution_schema
                .clone()
                .or_else(|| connection.and_then(|c| c.default_schema.clone())),
            None => state.explorer_schema.clone(),
        };
        Self {
            theme_mode: state.theme_mode,
            locale: state.locale(),
            exec_conn_id: connection.map(|c| c.id),
            connections_revision: state.connections_revision,
            active_tab_id: state.active_tab_id.clone(),
            active_schema,
            status: state.status.clone(),
            active_operations: state.active_operations.clone(),
            error_count: state.error_logs.len(),
            unread_notifications: state.unread_notifications,
            bg_tasks_open: state.bg_tasks_open,
            active_tx_badge: state.active_tx_badge.clone(),
            has_trailing_status: state.trailing_status.is_some(),
            custom_shortcuts_revision: state.custom_shortcuts_revision,
            update_badge: match &state.app_update {
                AppUpdateState::Available(r) => Some((r.tag_name.clone(), false)),
                AppUpdateState::ReadyToInstall { release, .. } => {
                    Some((release.tag_name.clone(), true))
                }
                _ => None,
            },
            auth_mode: state.auth_state.auth_mode,
            auth_needs_login: state.auth_state.needs_login,
            auth_user: state.auth_state.whoami.as_ref().and_then(|w| {
                w.display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or_else(|| w.username.as_deref().map(str::trim).filter(|s| !s.is_empty()))
                    .map(ToOwned::to_owned)
            }),
            auth_role: state
                .auth_state
                .whoami
                .as_ref()
                .and_then(|w| w.role.clone()),
        }
    }
}

/// Winc transparent bottom status bar (`STATUS_BAR_HEIGHT`, sits directly on `app_bg`, no top border):
/// - Left: 5-tier zero-collision `PROD`/`STAGING`/`TEST`/`DEV` + `RO` anchor pills, cursor position,
///   dialect brand dot + label, active transaction pill, and semantic execution status (`CircleCheck` green on Success)
/// - Right: active background task pill, read-only `Schema` indicator, Notifications (tasks/errors/MCP),
///   Object Search (`⌘P`), Command Window, Settings & Theme
pub struct WorkspaceStatusBarView {
    app_state: Entity<AppState>,
    cursor_model: Entity<EditorCursorModel>,
    last_watch: Option<StatusBarWatchFingerprint>,
    _subscriptions: Vec<Subscription>,
}

impl WorkspaceStatusBarView {
    pub fn new(app_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let cursor_model = app_state.update(cx, |s, cx| s.ensure_editor_cursor_entity(cx));
        let initial_watch = StatusBarWatchFingerprint::from_state(app_state.read(cx));
        let obs = cx.observe(&app_state, |this, state, cx| {
            let next = StatusBarWatchFingerprint::from_state(state.read(cx));
            if this.last_watch.as_ref() != Some(&next) {
                this.last_watch = Some(next);
                cx.notify();
            }
        });
        let cursor_obs = cx.observe(&cursor_model, |_, _, cx| cx.notify());
        Self {
            app_state,
            cursor_model,
            last_watch: Some(initial_watch),
            _subscriptions: vec![obs, cursor_obs],
        }
    }
}

fn task_kind_accent(kind: &str, locale: Locale, tokens: &ThemeTokens) -> (u32, &'static str) {
    match kind.to_ascii_uppercase().as_str() {
        "BACKUP" => (tokens.success, StatusBarMsg::TaskBackup.get(locale)),
        "RESTORE" => (tokens.warning, StatusBarMsg::TaskRestore.get(locale)),
        "MIGRATION" => (tokens.warning, StatusBarMsg::TaskMigration.get(locale)),
        "DATA_TRANSFER" => (tokens.primary, StatusBarMsg::TaskTransfer.get(locale)),
        "SCHEDULED_QUERY" => (tokens.env_test, StatusBarMsg::TaskExport.get(locale)),
        "DRIVER_INSTALL" => (tokens.object_routine, StatusBarMsg::TaskDriver.get(locale)),
        "SQL_FILE" => (tokens.primary, StatusBarMsg::TaskScript.get(locale)),
        "COMMAND_WINDOW" => (
            tokens.object_sequence,
            StatusBarMsg::TaskCommandWindow.get(locale),
        ),
        _ => (tokens.primary, StatusBarMsg::TaskGeneric.get(locale)),
    }
}

impl Render for WorkspaceStatusBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (
            tokens,
            locale,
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
            settings_sc,
            update_badge,
            auth_capsule,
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
            let auth_capsule = if state.auth_state.auth_mode != AuthMode::Disabled
                && !state.auth_state.needs_login
            {
                let who = state.auth_state.whoami.as_ref();
                let name = who
                    .and_then(|w| {
                        w.display_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                w.username
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                            })
                    })
                    .unwrap_or("user")
                    .to_string();
                let role = who.and_then(|w| w.role.clone());
                Some((name, role))
            } else {
                None
            };
            (
                state.tokens(),
                state.locale(),
                connection.cloned(),
                state.status.clone(),
                is_sql_tab,
                active_schema,
                state.active_operations.clone(),
                state.error_logs.len(),
                state.unread_notifications,
                state.bg_tasks_open,
                self.cursor_model.read(cx).0.clone(),
                state.active_tx_badge.clone().filter(|tx| {
                    matches!(state.active_tab_id, Some(DocumentTabId::Sql(_)))
                        && connection.is_some_and(|c| c.id == tx.connection_id)
                }),
                state.theme_mode.is_dark(),
                state.trailing_status.is_some(),
                state.effective_shortcut_display("view.settings"),
                match &state.app_update {
                    AppUpdateState::Available(r) => Some((r.tag_name.clone(), false)),
                    AppUpdateState::ReadyToInstall { release, .. } => {
                        Some((release.tag_name.clone(), true))
                    }
                    _ => None,
                },
                auth_capsule,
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
                        .tooltip(move |window, cx| {
                            Tooltip::new(StatusBarMsg::EnvProdTooltip.get(locale)).build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }))
                        .child(div().size(px(5.0)).rounded(px(99.0)).bg(fg).flex_shrink_0())
                        .child("PROD"),
                );
            } else if is_staging {
                left = left.child(
                    staging_badge(&tokens)
                        .id("status-env-staging")
                        .cursor_pointer()
                        .tooltip(move |window, cx| {
                            Tooltip::new(StatusBarMsg::EnvStagingTooltip.get(locale))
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
                        .tooltip(move |window, cx| {
                            Tooltip::new(StatusBarMsg::EnvTestTooltip.get(locale)).build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |s, cx| {
                                s.open_management(ManagementSection::Connections, cx);
                            });
                        }))
                        .child("TEST"),
                );
            } else {
                let dev_hover = ThemeTokens::color_alpha(
                    tokens.text_secondary,
                    if tokens.mode.is_dark() { 0.14 } else { 0.10 },
                );
                left = left.child(
                    div()
                        .id("status-env-dev")
                        .h(px(BADGE_HEIGHT))
                        .px(px(SPACE_XS + 1.0))
                        .rounded(ThemeTokens::radius_sm())
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .hover(move |s| s.bg(dev_hover))
                        .tooltip(move |window, cx| {
                            Tooltip::new(StatusBarMsg::EnvDevTooltip.get(locale)).build(window, cx)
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
            let pos_text =
                format_cursor_position(cursor.line, cursor.column, cursor.selected_chars, locale);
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
                            .child(conn.db_type.label_for(locale)),
                    ),
            );
        }

        // Passive transaction indicator: commit / rollback live only in the SQL workspace banner.
        if let Some(tx) = active_tx {
            let tx_label =
                format_active_tx_badge(tx.statement_count, tx.schema_name.as_deref(), locale);
            left = left.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .flex_shrink_0()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.warning))
                    .child(Icon::new(IconName::Lock).size(px(ICON_XS)).flex_shrink_0())
                    .child(tx_label),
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
                msg_row =
                    msg_row.child(div().flex_shrink_0().child(inline_spinner(tokens.primary)));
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
                        .font_family(active_mono_font())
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

        if let Some((update_tag, ready_to_install)) = update_badge {
            let accent = if ready_to_install {
                tokens.success
            } else {
                tokens.primary
            };
            let (fg, bg, border) = tokens.badge_tint(accent);
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            let tip = format_update_available_tooltip(&update_tag, ready_to_install, locale);
            right = right.child(
                div()
                    .id("status-update-available-pill")
                    .h(px(CONTROL_SM))
                    .px(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_sm())
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state.update(cx, |s, cx| {
                            s.open_settings(Some(SettingsSection::About), cx);
                        });
                    }))
                    .child(
                        Icon::new(IconName::Download)
                            .size(px(ICON_XS))
                            .flex_shrink_0()
                            .text_color(fg),
                    )
                    .child(
                        div()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(update_tag),
                    ),
            );
        }

        if let Some(first_task) = active_ops.tasks.first() {
            let pct_label = first_task
                .progress_pct
                .map(|p| format!("{p}%"))
                .unwrap_or_else(|| StatusBarMsg::TaskRunning.get(locale).to_string());
            let (task_accent, _) = task_kind_accent(&first_task.kind, locale, &tokens);
            let (fg, bg, border) = tokens.badge_tint(task_accent);
            let hover_bg = ThemeTokens::color(tokens.surface_hover);
            right = right.child(
                div()
                    .id("status-bg-task-pill")
                    .h(px(CONTROL_SM))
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
                            if s.bg_tasks_open && s.notification_tab == NotificationTab::Tasks {
                                s.bg_tasks_open = false;
                                cx.emit(WorkbenchEvent::RestoreFocus);
                                cx.notify();
                            } else {
                                s.open_notification_center(NotificationTab::Tasks, cx);
                            }
                        });
                    }))
                    .child(div().flex_shrink_0().child(inline_spinner(task_accent)))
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
                            .font_family(active_mono_font())
                            .text_size(px(FONT_SM))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(pct_label),
                    ),
            );
        }

        if let Some(schema) = active_schema {
            let schema_tip = format_status_schema_tooltip(&schema, is_sql_tab, locale);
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
                        Icon::new(IconName::Database)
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
        let bell_tip = format_bell_tooltip(error_count, unread_count, locale);
        let bell_btn = div()
            .relative()
            .size(px(CONTROL_SM))
            .flex_shrink_0()
            .child(
                zql_icon_button("status-notifications", IconName::Bell)
                    .tooltip(bell_tip)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app_state
                            .update(cx, |s, cx| s.toggle_notification_center(cx));
                    })),
            )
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

        let theme_btn = zql_icon_button(
            "status-theme-toggle",
            if is_dark {
                IconName::Sun
            } else {
                IconName::Moon
            },
        )
        .tooltip(if is_dark {
            StatusBarMsg::SwitchToLightTheme.get(locale)
        } else {
            StatusBarMsg::SwitchToDarkTheme.get(locale)
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.app_state.update(cx, |s, cx| s.toggle_theme(cx));
        }));

        let settings_tip =
            format_shortcut_tooltip(ShellMsg::SettingsTitle.get(locale), &settings_sc);
        let settings_btn = zql_icon_button("status-settings", IconName::Settings)
            .tooltip(settings_tip)
            .on_click(cx.listener(|this, _, _, cx| {
                this.app_state.update(cx, |s, cx| s.open_settings(None, cx));
            }));

        right = right.child(bell_btn).child(theme_btn).child(settings_btn);

        if let Some((user_label, role)) = auth_capsule {
            let is_admin = role
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("ADMIN"));
            let user_tip = format_auth_user_tooltip(&user_label, role.as_deref(), locale);
            let logout_tip = StatusBarMsg::LogoutTooltip.get(locale);
            right = right
                .child(
                    div()
                        .id("status-auth-user")
                        .h(px(CONTROL_SM))
                        .px(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_sm())
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .tooltip(move |window, cx| Tooltip::new(user_tip.clone()).build(window, cx))
                        .child(
                            Icon::new(IconName::User)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(if is_admin {
                                    tokens.primary
                                } else {
                                    tokens.text_secondary
                                })),
                        )
                        .child(div().max_w(px(120.0)).truncate().child(user_label))
                        .children(is_admin.then(|| {
                            tinted_badge(
                                StatusBarMsg::AuthRoleAdmin.get(locale),
                                tokens.primary,
                                &tokens,
                            )
                        })),
                )
                .child(
                    zql_icon_button("status-auth-logout", IconName::LogOut)
                        .tooltip(logout_tip)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.app_state.update(cx, |_, cx| {
                                cx.emit(WorkbenchEvent::RequestLogout);
                            });
                        })),
                );
        }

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
        let (
            open,
            tokens,
            locale,
            active_tab,
            tasks,
            notifications,
            error_logs,
            trailing,
            can_reveal_in_os,
            platform_for_notif,
        ) = {
            let state = self.app_state.read(cx);
            (
                state.bg_tasks_open,
                state.tokens(),
                state.locale(),
                state.notification_tab,
                state.active_operations.tasks.clone(),
                state.notifications.clone(),
                state.error_logs.clone(),
                state.trailing_status.clone(),
                state.capabilities().reveal_in_os,
                state.platform().clone(),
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

        let st_tab_all = self.app_state.clone();
        let st_tab_tasks = self.app_state.clone();
        let st_tab_errors = self.app_state.clone();
        let st_tab_system = self.app_state.clone();
        let tab_bar = div()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .flex_shrink_0()
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(
                SegmentedControl::new("notif-tabs")
                    .md()
                    .full_width()
                    .item(
                        SegmentedOption::new(
                            "notif-tab-all",
                            StatusBarMsg::NotifTabAll.get(locale),
                        )
                        .selected(active_tab == NotificationTab::All)
                        .on_select(move |_, cx| {
                            st_tab_all.update(cx, |s, cx| {
                                s.set_notification_tab(NotificationTab::All, cx);
                            });
                        }),
                    )
                    .item(
                        SegmentedOption::new(
                            "notif-tab-tasks",
                            format_notif_tab_label(
                                StatusBarMsg::NotifTabTasks.get(locale),
                                task_count,
                            ),
                        )
                        .selected(active_tab == NotificationTab::Tasks)
                        .on_select(move |_, cx| {
                            st_tab_tasks.update(cx, |s, cx| {
                                s.set_notification_tab(NotificationTab::Tasks, cx);
                            });
                        }),
                    )
                    .item(
                        SegmentedOption::new(
                            "notif-tab-errors",
                            format_notif_tab_label(
                                StatusBarMsg::NotifTabErrors.get(locale),
                                error_count,
                            ),
                        )
                        .selected(active_tab == NotificationTab::Errors)
                        .tone(if error_count > 0 {
                            SegmentedTone::Danger
                        } else {
                            SegmentedTone::Normal
                        })
                        .on_select(move |_, cx| {
                            st_tab_errors.update(cx, |s, cx| {
                                s.set_notification_tab(NotificationTab::Errors, cx);
                            });
                        }),
                    )
                    .item(
                        SegmentedOption::new(
                            "notif-tab-system",
                            format_notif_tab_label(
                                StatusBarMsg::NotifTabSystem.get(locale),
                                system_count,
                            ),
                        )
                        .selected(active_tab == NotificationTab::System)
                        .on_select(move |_, cx| {
                            st_tab_system.update(cx, |s, cx| {
                                s.set_notification_tab(NotificationTab::System, cx);
                            });
                        }),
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
                    let pct_opt = pct.map(|p| (p as f32).clamp(0.0, 100.0));
                    let pct_str = pct
                        .map(|p| format!("{p}%"))
                        .unwrap_or_else(|| StatusBarMsg::TaskInProgress.get(locale).to_string());
                    let tid_cancel = t.task_id.clone();
                    let tid_open = t.task_id.clone();
                    let kind_open = t.kind.clone();
                    let conn_name_open = t.connection_name.clone();
                    let (task_accent, kind_label) = task_kind_accent(&t.kind, locale, tokens);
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
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(bar_hex))
                                        .child(pct_str),
                                ),
                        )
                        .child(progress_bar(
                            SharedString::from(format!("bg-task-progress-{ix}")),
                            pct_opt,
                            bar_hex,
                            4.0,
                        ));

                    let mut actions = div()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .flex_shrink_0();
                    actions = actions.child(
                        Button::new(SharedString::from(format!("bg-task-open-{ix}")))
                            .ghost()
                            .small()
                            .label(StatusBarMsg::NotifTaskDetails.get(locale))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = background_task_target(&kind_open, &tid_open);
                                let conn_hint = conn_name_open.clone();
                                let kind_str = kind_open.clone();
                                this.app_state.update(cx, |s, cx| {
                                    s.bg_tasks_open = false;
                                    match target {
                                        BackgroundTaskTarget::Management(section) => {
                                            s.open_management(section, cx);
                                        }
                                        BackgroundTaskTarget::SqlFileDrawer { task_id } => {
                                            if let Some(tab_id) = resolve_background_task_tab(
                                                s,
                                                &BackgroundTaskTarget::SqlFileDrawer {
                                                    task_id: task_id.clone(),
                                                },
                                                conn_hint.as_deref(),
                                            ) && s.active_tab_id.as_ref() != Some(&tab_id)
                                            {
                                                s.activate_tab(&tab_id, cx);
                                            }
                                            cx.emit(WorkbenchEvent::ExecuteCommand(
                                                "sql.files".into(),
                                            ));
                                            cx.emit(WorkbenchEvent::FocusBackgroundTask {
                                                task_id,
                                                kind: kind_str,
                                            });
                                            cx.notify();
                                        }
                                        BackgroundTaskTarget::CommandWindow { task_id } => {
                                            if let Some(tab_id) = resolve_background_task_tab(
                                                s,
                                                &BackgroundTaskTarget::CommandWindow {
                                                    task_id: task_id.clone(),
                                                },
                                                conn_hint.as_deref(),
                                            ) {
                                                s.activate_tab(&tab_id, cx);
                                            } else {
                                                cx.emit(WorkbenchEvent::ExecuteCommand(
                                                    "sql.new_cmd_window".into(),
                                                ));
                                            }
                                            cx.emit(WorkbenchEvent::FocusBackgroundTask {
                                                task_id,
                                                kind: kind_str,
                                            });
                                            cx.notify();
                                        }
                                    }
                                });
                            })),
                    );
                    if t.cancellable {
                        actions = actions.child(
                            Button::new(SharedString::from(format!("bg-task-cancel-{ix}")))
                                .danger()
                                .small()
                                .icon(IconName::Square)
                                .label(StatusBarMsg::NotifTaskCancel.get(locale))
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
                                        .font_family(active_mono_font())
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
                            let platform_for_reveal = platform_for_notif.clone();
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_XS))
                                    .pt(px(SPACE_2XS))
                                    .when(can_reveal_in_os, |row| {
                                        let reveal_p = reveal_path.clone();
                                        let platform = platform_for_reveal.clone();
                                        row.child(
                                            Button::new(("notif-reveal-path", ix))
                                                .ghost()
                                                .small()
                                                .icon(IconName::FolderOpen)
                                                .label(StatusBarMsg::NotifRevealDir.get(locale))
                                                .on_click(move |_, _, _| {
                                                    platform.reveal_path(&reveal_p);
                                                }),
                                        )
                                    })
                                    .child(
                                        Button::new(("notif-copy-path", ix))
                                            .ghost()
                                            .small()
                                            .icon(IconName::Copy)
                                            .label(StatusBarMsg::NotifCopyPath.get(locale))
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
                        zql_icon_button(("notif-copy-item", ix), IconName::Copy)
                            .tooltip(StatusBarMsg::NotifCopyItemTooltip.get(locale))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_payload.clone(),
                                ));
                            }),
                    ),
                )
        };

        let body =
            match active_tab {
                NotificationTab::Tasks => {
                    if tasks.is_empty() {
                        PanelEmpty::render(
                            IconName::CircleCheck,
                            StatusBarMsg::NotifNoTasks.get(locale),
                            None,
                            &tokens,
                        )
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
                        PanelEmpty::render(
                            IconName::CircleCheck,
                            StatusBarMsg::NotifNoErrors.get(locale),
                            None,
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        let total = err_items.len();
                        div()
                            .id("notif-errors-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .child(div().flex().flex_col().children(
                                err_items.into_iter().enumerate().map(|(ix, e)| {
                                    render_notif_row(ix, e, ix + 1 == total, &tokens)
                                }),
                            ))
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
                            StatusBarMsg::NotifNoSystemTitle.get(locale),
                            Some(StatusBarMsg::NotifNoSystemSubtitle.get(locale).into()),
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
                            .child(div().flex().flex_col().children(
                                sys_items.into_iter().enumerate().map(|(ix, e)| {
                                    render_notif_row(ix, e, ix + 1 == total, &tokens)
                                }),
                            ))
                            .into_any_element()
                    }
                }
                NotificationTab::All => {
                    if tasks.is_empty() && notifications.is_empty() {
                        PanelEmpty::render(
                            IconName::CircleCheck,
                            StatusBarMsg::NotifAllEmptyTitle.get(locale),
                            Some(StatusBarMsg::NotifAllEmptySubtitle.get(locale).into()),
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
                                                .border_color(ThemeTokens::color(
                                                    tokens.border_subtle,
                                                ))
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
                                .font_family(active_mono_font())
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
                            zql_icon_button("bg-popover-copy-mcp", IconName::Copy)
                                .tooltip(StatusBarMsg::NotifCopyMcpUrlTooltip.get(locale))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        url_copy.clone(),
                                    ));
                                }),
                        ),
                )
        });

        let has_clearable = match active_tab {
            NotificationTab::Errors => error_count > 0,
            NotificationTab::System => system_count > 0,
            NotificationTab::All | NotificationTab::Tasks => !notifications.is_empty(),
        };

        let view_weak = cx.entity().downgrade();
        let on_close = Rc::new(move |_window: &mut Window, cx: &mut gpui_kit::App| {
            let _ = view_weak.update(cx, |this, cx| this.close(cx));
        });

        let vp_w: f32 = window.viewport_size().width.into();
        let popover_w = clamp_modal_width(452.0, vp_w);

        let backdrop = guard_overlay_backdrop(
            div()
                .id("bg-tasks-popover-backdrop")
                .absolute()
                .inset_0()
                .child(animate_popover_card(
                    "bg-tasks-popover-anim",
                    div()
                        .id("bg-tasks-popover-card")
                        .absolute()
                        .right(px(SPACE_LG))
                        .bottom(px(STATUS_BAR_HEIGHT + SPACE_MD))
                        .w(px(popover_w))
                        .min_w_0()
                        .max_w_full()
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
                        .on_click(|_, _, cx| cx.stop_propagation())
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
                                                .child(StatusBarMsg::NotifTitle.get(locale)),
                                        )
                                        .when(error_count > 0, |d| {
                                            d.child(tinted_badge(
                                                format_notif_error_badge(error_count, locale),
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
                                                zql_icon_button(
                                                    "notif-copy-all-errors",
                                                    IconName::Copy,
                                                )
                                                .tooltip(
                                                    StatusBarMsg::NotifCopyAllErrorsTooltip
                                                        .get(locale),
                                                )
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
                                            zql_icon_button("notif-clear-all", IconName::Trash)
                                                .tooltip(
                                                    StatusBarMsg::NotifClearListTooltip.get(locale),
                                                )
                                                .disabled(!has_clearable)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.app_state.update(cx, |s, cx| {
                                                        s.clear_notifications(active_tab, cx);
                                                    });
                                                })),
                                        )
                                        .child(
                                            zql_icon_button(
                                                "bg-tasks-close",
                                                ComponentIconName::Close,
                                            )
                                            .tooltip(StatusBarMsg::NotifCloseTooltip.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                        ),
                                ),
                        )
                        .child(tab_bar)
                        .child(body)
                        .children(mcp_footer),
                )),
            "bg-tasks-popover-dismiss-guard",
            true,
            Some(on_close),
            None,
            window,
            cx,
        );

        window_overlay(window, OVERLAY_ROOT_PRIORITY, backdrop).into_any_element()
    }
}

/// Resolve the best existing workspace tab to activate when jumping to a `SQL_FILE` or
/// `COMMAND_WINDOW` background task from the Notification Center.
pub(crate) fn resolve_background_task_tab(
    state: &AppState,
    target: &BackgroundTaskTarget,
    connection_name: Option<&str>,
) -> Option<DocumentTabId> {
    let conn_id_hint = connection_name.and_then(|name| {
        state
            .connections
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.id)
    });
    match target {
        BackgroundTaskTarget::Management(_) => None,
        BackgroundTaskTarget::SqlFileDrawer { .. } => {
            if let Some(active) = state.active_tab()
                && matches!(active.id, DocumentTabId::Sql(_))
                && conn_id_hint.is_none_or(|cid| active.connection_id == cid)
            {
                return Some(active.id.clone());
            }
            state
                .tabs
                .iter()
                .find(|t| {
                    matches!(t.id, DocumentTabId::Sql(_))
                        && conn_id_hint.is_some_and(|cid| t.connection_id == cid)
                })
                .or_else(|| {
                    state
                        .tabs
                        .iter()
                        .find(|t| matches!(t.id, DocumentTabId::Sql(_)))
                })
                .map(|t| t.id.clone())
        }
        BackgroundTaskTarget::CommandWindow { task_id } => {
            let stripped = task_id
                .strip_prefix("cmd:")
                .or_else(|| task_id.strip_prefix("command_window:"))
                .unwrap_or(task_id.as_str());
            state
                .tabs
                .iter()
                .find(|t| match &t.id {
                    DocumentTabId::CommandWindow(cid_str) => {
                        cid_str == task_id || cid_str == stripped
                    }
                    _ => false,
                })
                .or_else(|| {
                    state.tabs.iter().find(|t| {
                        matches!(t.id, DocumentTabId::CommandWindow(_))
                            && conn_id_hint.is_some_and(|cid| t.connection_id == cid)
                    })
                })
                .or_else(|| {
                    state
                        .tabs
                        .iter()
                        .find(|t| matches!(t.id, DocumentTabId::CommandWindow(_)))
                })
                .map(|t| t.id.clone())
        }
    }
}
