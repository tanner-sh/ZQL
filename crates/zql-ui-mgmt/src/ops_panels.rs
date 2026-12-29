use crate::i18n::ops::{
    OpsMsg, format_active_sessions_header, format_active_sessions_pill,
    format_blocked_sessions_pill, format_blocking_chain_header, format_blocking_downstream,
    format_blocking_node_meta, format_blocking_roots_pill, format_capability_pill,
    format_deadlock_cycle_alert, format_kill_session_action, format_kill_session_desc,
    format_kill_session_title, format_programmable_matrix_header, format_session_killed,
};
use crate::runtime::{
    ensure_production_confirmation, request_confirmation, run_on_tokio_result, update_weak,
};
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
        switch::Switch,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;
use zql_core::blocking_chain::{
    BlockingNode, is_long_running, order_sessions, session_duration_label_for,
};
use zql_core::i18n::Locale;
use zql_core::{DatabaseSession, ManagementSection};
use zql_engine::{CapabilityReport, SessionOverview};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DocumentTabId, ErrorBanner, FONT_MD, FONT_SM, MGMT_CONTENT_MAX_W,
    PanelEmpty, PanelLoading, ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens, WorkspaceToolKind, active_mono_font, callout_row, centered_content,
    control_well_bg, db_type_badge_for, flat_row, form_cell, form_row, group_header,
    inline_feedback_banner, mono_code_badge, neutral_badge, panel_toolbar, section_card,
    section_group, settings_card, tinted_badge,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionStateTone {
    Active,
    IdleInTx,
    Blocked,
    Idle,
}

fn classify_session_state(state: Option<&str>) -> (&str, SessionStateTone) {
    let raw = state
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("-");
    let up = raw.to_ascii_uppercase();
    let tone = if up.contains("IDLE IN TRANSACTION") || up.contains("ABORT") {
        SessionStateTone::IdleInTx
    } else if up.contains("BLOCK")
        || up.contains("WAIT")
        || up.contains("LOCK")
        || up.contains("KILLED")
    {
        SessionStateTone::Blocked
    } else if up.contains("ACTIVE")
        || up.contains("RUN")
        || up.contains("EXEC")
        || up.contains("QUERY")
    {
        SessionStateTone::Active
    } else {
        SessionStateTone::Idle
    };
    (raw, tone)
}

fn session_state_badge(state: Option<&str>, tokens: &ThemeTokens) -> gpui_kit::Div {
    let (raw, tone) = classify_session_state(state);
    match tone {
        SessionStateTone::Active => tinted_badge(raw.to_string(), tokens.success, tokens),
        SessionStateTone::IdleInTx => tinted_badge(raw.to_string(), tokens.warning, tokens),
        SessionStateTone::Blocked => tinted_badge(raw.to_string(), tokens.danger, tokens),
        SessionStateTone::Idle => neutral_badge(raw.to_string(), tokens),
    }
}

/// 按「只看执行中」过滤会话列表：开启时隐藏空闲 (`Idle`) 会话，保留执行中、阻塞与未提交事务会话。
pub(crate) fn filter_sessions(
    sessions: &[DatabaseSession],
    active_only: bool,
) -> Vec<DatabaseSession> {
    if !active_only {
        return sessions.to_vec();
    }
    sessions
        .iter()
        .filter(|s| classify_session_state(s.state.as_deref()).1 != SessionStateTone::Idle)
        .cloned()
        .collect()
}

const SESSIONS_AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(5);

/// 仅当工作区当前停留在「会话与诊断 -> 活动会话」可见视图时才允许自动刷新轮询，
/// 防止切换至 SQL 或 ServerInfo 标签后仍在后台持续查库。
pub(crate) fn is_sessions_panel_visible(state: &AppState) -> bool {
    state.active_tab_id == Some(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics))
        && state.active_tool_section(WorkspaceToolKind::Diagnostics) == ManagementSection::Sessions
}

// ---------------------------------------------------------------------------
// 1. Sessions & Blocking Chain Panel (`ManagementSection::Sessions`)
// ---------------------------------------------------------------------------

pub struct SessionsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    last_connection_id: Option<i64>,
    overview: Option<SessionOverview>,
    ordered_sessions: Vec<DatabaseSession>,
    visible_sessions: Vec<DatabaseSession>,
    active_only: bool,
    auto_refresh: bool,
    auto_refresh_gen: u64,
    reload_gen: u64,
    sessions_scroll_handle: UniformListScrollHandle,
    loading: bool,
    error: Option<String>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl SessionsPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_conn_id = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe_in(&app_state, window, |this, state, window, cx| {
            let cid = state.read(cx).active_connection_id;
            if cid != this.last_connection_id {
                this.last_connection_id = cid;
                this.reload(window, cx);
            } else {
                cx.notify();
            }
        });
        let mut view = Self {
            services,
            app_state,
            last_connection_id: initial_conn_id,
            overview: None,
            ordered_sessions: Vec::new(),
            visible_sessions: Vec::new(),
            active_only: false,
            auto_refresh: false,
            auto_refresh_gen: 0,
            reload_gen: 0,
            sessions_scroll_handle: UniformListScrollHandle::new(),
            loading: false,
            error: None,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(window, cx);
        view
    }

    fn rebuild_visible_sessions(&mut self) {
        self.visible_sessions = filter_sessions(&self.ordered_sessions, self.active_only);
    }

    fn set_active_only(&mut self, active_only: bool, cx: &mut Context<Self>) {
        if self.active_only != active_only {
            self.active_only = active_only;
            self.rebuild_visible_sessions();
            cx.notify();
        }
    }

    fn set_auto_refresh(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.auto_refresh == enabled {
            return;
        }
        self.auto_refresh = enabled;
        self.auto_refresh_gen = self.auto_refresh_gen.wrapping_add(1);
        let refresh_gen = self.auto_refresh_gen;
        cx.notify();

        if !enabled {
            return;
        }
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(SESSIONS_AUTO_REFRESH_INTERVAL)
                    .await;
                let mut keep_going = false;
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.auto_refresh && this.auto_refresh_gen == refresh_gen {
                        keep_going = true;
                        let visible = is_sessions_panel_visible(this.app_state.read(cx));
                        if !this.loading && visible {
                            this.reload(window, cx);
                        }
                    }
                });
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_gen = self.reload_gen.wrapping_add(1);
        let reload_rev = self.reload_gen;
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.overview = None;
            self.ordered_sessions.clear();
            self.visible_sessions.clear();
            self.loading = false;
            cx.notify();
            return;
        };
        self.loading = true;
        self.error = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio_result(async move {
                services.engine.sessions.inspect_sessions(conn_id).await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_gen != reload_rev {
                    return;
                }
                this.loading = false;
                match res {
                    Ok(ov) => {
                        this.ordered_sessions = order_sessions(&ov.page.sessions);
                        this.rebuild_visible_sessions();
                        this.overview = Some(ov);
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn kill_session(&mut self, session_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let (conn_id, profile, locale) = {
            let st = self.app_state.read(cx);
            let Some(cid) = st.active_connection_id else {
                return;
            };
            (cid, st.connection_by_id(cid).cloned(), st.locale())
        };
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state.clone(),
                ConfirmationPrompt::DangerAction {
                    title: format_kill_session_title(&session_id, locale),
                    description: format_kill_session_desc(&session_id, locale),
                    confirm_text: session_id.clone(),
                },
                cx,
            )
            .await;
            if confirmed.is_none() {
                return;
            }
            let prod_confirm = match ensure_production_confirmation(
                app_state,
                profile,
                format_kill_session_action(&session_id, locale),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };

            let sid_exec = session_id.clone();
            let res = run_on_tokio_result(async move {
                services
                    .engine
                    .sessions
                    .kill_session(conn_id, &sid_exec, prod_confirm.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => {
                    let cur_locale = this.app_state.read(cx).locale();
                    this.status_msg = Some((true, format_session_killed(&session_id, cur_locale)));
                    this.reload(window, cx);
                }
                Err(err) => {
                    this.status_msg = Some((false, err.message));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_blocking_node(
        node: &BlockingNode,
        depth: usize,
        locale: Locale,
        tokens: &ThemeTokens,
    ) -> AnyElement {
        let indent = (depth as f32) * 18.0;
        let is_root = depth == 0;
        let user_txt = node
            .session
            .as_ref()
            .and_then(|s| s.user.clone())
            .unwrap_or_else(|| "-".into());
        let sql_txt = node
            .blocked_sql
            .clone()
            .or_else(|| node.session.as_ref().and_then(|s| s.sql.clone()))
            .unwrap_or_default();

        let children: Vec<AnyElement> = node
            .children
            .iter()
            .map(|c| Self::render_blocking_node(c, depth + 1, locale, tokens))
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(SPACE_XS))
            .child(
                div()
                    .pl(px(indent + SPACE_MD))
                    .pr(px(SPACE_MD))
                    .py(px(SPACE_MD))
                    .rounded(ThemeTokens::radius_md())
                    .bg(if is_root {
                        ThemeTokens::color_alpha(tokens.danger, 0.08)
                    } else {
                        control_well_bg(tokens)
                    })
                    .border_l_2()
                    .border_b_1()
                    .border_color(ThemeTokens::color_alpha(
                        if is_root {
                            tokens.danger
                        } else {
                            tokens.warning
                        },
                        0.36,
                    ))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(SPACE_MD))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .child(tinted_badge(
                                format!("SID {}", node.session_id),
                                if is_root {
                                    tokens.danger
                                } else {
                                    tokens.warning
                                },
                                tokens,
                            ))
                            .when(is_root, |d| {
                                d.child(tinted_badge(
                                    format_blocking_downstream(node.blocked_count, locale),
                                    tokens.danger,
                                    tokens,
                                ))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format_blocking_node_meta(
                                        &user_txt,
                                        node.wait_seconds.unwrap_or(0),
                                        node.wait_object.as_deref().unwrap_or("-"),
                                        locale,
                                    )),
                            )
                            .when(!sql_txt.is_empty(), |d| {
                                d.child(
                                    div()
                                        .min_w_0()
                                        .flex_1()
                                        .overflow_hidden()
                                        .truncate()
                                        .font_family(active_mono_font())
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.code_keyword))
                                        .child(sql_txt),
                                )
                            }),
                    ),
            )
            .children(children)
            .into_any_element()
    }
}

impl Render for SessionsPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let toolbar_left = if let Some(ref ov) = self.overview
            && ov.page.supported
        {
            div()
                .flex()
                .items_center()
                .gap(px(SPACE_SM))
                .min_w_0()
                .overflow_hidden()
                .child(tinted_badge(
                    format_active_sessions_pill(ov.page.sessions.len(), locale),
                    tokens.primary,
                    &tokens,
                ))
                .child(neutral_badge(
                    format_blocking_roots_pill(ov.blocking.trees.len(), locale),
                    &tokens,
                ))
                .when(ov.blocking.blocked_sessions > 0, |d| {
                    d.child(tinted_badge(
                        format_blocked_sessions_pill(ov.blocking.blocked_sessions, locale),
                        tokens.danger,
                        &tokens,
                    ))
                })
                .into_any_element()
        } else {
            div()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_muted))
                .child(OpsMsg::SessionsToolbarHint.get(locale))
                .into_any_element()
        };

        let toolbar = panel_toolbar()
            .pb(px(SPACE_SM))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(toolbar_left)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .flex_shrink_0()
                    .child(
                        Switch::new("sess-active-only")
                            .checked(self.active_only)
                            .label(OpsMsg::SessionsActiveOnlyToggle.get(locale))
                            .on_change(cx.listener(|this, checked: &bool, _, cx| {
                                this.set_active_only(*checked, cx);
                            })),
                    )
                    .child(
                        Switch::new("sess-auto-refresh")
                            .checked(self.auto_refresh)
                            .label(OpsMsg::SessionsAutoRefreshToggle.get(locale))
                            .on_change(cx.listener(|this, checked: &bool, window, cx| {
                                this.set_auto_refresh(*checked, window, cx);
                            })),
                    )
                    .child(
                        Button::new("sess-refresh")
                            .secondary()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label(OpsMsg::SessionsRefreshBtn.get(locale))
                            .loading(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    ),
            );

        let body = if self.loading {
            PanelLoading::render(OpsMsg::SessionsLoading.get(locale), &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            ErrorBanner::render_for(
                "sess-retry",
                err.clone(),
                Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                locale,
                &tokens,
            )
            .into_any_element()
        } else if let Some(ref ov) = self.overview {
            if !ov.page.supported {
                PanelEmpty::render(
                    IconName::Server,
                    ov.page
                        .message
                        .clone()
                        .unwrap_or_else(|| OpsMsg::SessionsUnsupported.get(locale).into()),
                    None,
                    &tokens,
                )
                .into_any_element()
            } else {
                let session_count = self.visible_sessions.len();
                let total_sessions = self.ordered_sessions.len();
                let can_kill = ov.page.can_kill;
                let blocking = ov.blocking.clone();
                let blocking_msg = ov.page.blocking_message.clone();

                let sessions_body: AnyElement = if session_count == 0 {
                    let empty_msg = if self.active_only && total_sessions > 0 {
                        OpsMsg::SessionsFilteredEmpty.get(locale)
                    } else {
                        OpsMsg::SessionsEmpty.get(locale)
                    };
                    div()
                        .py(px(SPACE_LG))
                        .child(PanelEmpty::render(
                            IconName::Server,
                            empty_msg,
                            None,
                            &tokens,
                        ))
                        .into_any_element()
                } else {
                    let list = uniform_list(
                        "sessions-virtual-list",
                        session_count,
                        cx.processor(move |this, visible_range: Range<usize>, _window, cx| {
                            let (tokens, locale) = {
                                let st = this.app_state.read(cx);
                                (st.tokens(), st.locale())
                            };
                            let mut rows = Vec::with_capacity(visible_range.len());
                            for i in visible_range {
                                let Some(s) = this.visible_sessions.get(i) else {
                                    continue;
                                };
                                let sid = s.session_id.clone().unwrap_or_default();
                                let sid_kill = sid.clone();
                                let long_run = is_long_running(s);
                                let dur = session_duration_label_for(s, locale);
                                let sql_line = s.sql.clone().unwrap_or_else(|| "—".to_string());
                                rows.push(
                                    flat_row(&tokens)
                                        .h(px(ROW_LIST_TWO_LINE + SPACE_SM))
                                        .py(px(SPACE_XS))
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
                                                        .overflow_hidden()
                                                        .child(tinted_badge(
                                                            format!("#{sid}"),
                                                            tokens.primary,
                                                            &tokens,
                                                        ))
                                                        .when(long_run, |d| {
                                                            d.child(tinted_badge(
                                                                OpsMsg::SessionsLongRunning
                                                                    .get(locale),
                                                                tokens.warning,
                                                                &tokens,
                                                            ))
                                                        })
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .truncate()
                                                                .text_size(px(FONT_MD))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(format!(
                                                                    "{}@{}",
                                                                    s.user
                                                                        .as_deref()
                                                                        .unwrap_or("-"),
                                                                    s.host
                                                                        .as_deref()
                                                                        .unwrap_or("-"),
                                                                )),
                                                        )
                                                        .child(session_state_badge(
                                                            s.state.as_deref(),
                                                            &tokens,
                                                        ))
                                                        .child(mono_code_badge(dur, &tokens)),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .truncate()
                                                        .font_family(active_mono_font())
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            if long_run {
                                                                tokens.warning
                                                            } else {
                                                                tokens.text_secondary
                                                            },
                                                        ))
                                                        .child(sql_line),
                                                ),
                                        )
                                        .when(can_kill && !sid.is_empty(), |d| {
                                            d.child(
                                                Button::new(("sess-kill", i))
                                                    .danger()
                                                    .small()
                                                    .label(OpsMsg::SessionsKillBtn.get(locale))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.kill_session(
                                                                sid_kill.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        })
                                        .into_any_element(),
                                );
                            }
                            rows
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.sessions_scroll_handle);

                    div()
                        .id("sess-virtual-wrap")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(list)
                        .vertical_scrollbar(&self.sessions_scroll_handle)
                        .into_any_element()
                };

                div()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(SPACE_LG))
                    // Deadlock cycle alert
                    .when(!blocking.cycle_session_ids.is_empty(), |d| {
                        d.child(div().flex_shrink_0().child(callout_row(
                            IconName::TriangleAlert,
                            tokens.danger,
                            format_deadlock_cycle_alert(
                                &blocking.cycle_session_ids.join(", "),
                                locale,
                            ),
                        )))
                    })
                    // Blocking chain section (bounded height so virtualized active sessions always fill the rest)
                    .child(
                        section_card(&tokens)
                            .flex_shrink_0()
                            .child(group_header(
                                format_blocking_chain_header(
                                    blocking.trees.len(),
                                    blocking.blocked_sessions,
                                    locale,
                                ),
                                None,
                                None,
                                &tokens,
                            ))
                            .when_some(blocking_msg, |d, m| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.warning))
                                        .child(m),
                                )
                            })
                            .when(blocking.trees.is_empty(), |d| {
                                d.child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(OpsMsg::SessionsNoBlockingChains.get(locale)),
                                )
                            })
                            .when(!blocking.trees.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("sess-blocking-scroll")
                                        .max_h(px(180.0))
                                        .overflow_y_scrollbar()
                                        .child(div().flex().flex_col().gap(px(SPACE_XS)).children(
                                            blocking.trees.iter().map(|n| {
                                                Self::render_blocking_node(n, 0, locale, &tokens)
                                            }),
                                        )),
                                )
                            }),
                    )
                    // Virtualized active sessions table
                    .child(
                        section_card(&tokens)
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(group_header(
                                format_active_sessions_header(session_count, locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(sessions_body),
                    )
                    .into_any_element()
            }
        } else {
            PanelEmpty::render(
                IconName::Server,
                OpsMsg::SessionsSelectConnEmpty.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(toolbar)
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(inline_feedback_banner(ok, msg, &tokens))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }
}

// ---------------------------------------------------------------------------
// 2. Database Server Info & Capability Matrix (`ManagementSection::ServerInfo`)
// ---------------------------------------------------------------------------

pub struct ServerInfoPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    last_connection_id: Option<i64>,
    reload_gen: u64,
    report: Option<CapabilityReport>,
    loading: bool,
    error: Option<String>,
    _app_state_sub: Subscription,
}

impl ServerInfoPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_conn_id = app_state.read(cx).active_connection_id;
        let _app_state_sub = cx.observe_in(&app_state, window, |this, state, window, cx| {
            let cid = state.read(cx).active_connection_id;
            if cid != this.last_connection_id {
                this.last_connection_id = cid;
                this.reload(window, cx);
            } else {
                cx.notify();
            }
        });
        let mut view = Self {
            services,
            app_state,
            last_connection_id: initial_conn_id,
            reload_gen: 0,
            report: None,
            loading: false,
            error: None,
            _app_state_sub,
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_gen = self.reload_gen.wrapping_add(1);
        let reload_rev = self.reload_gen;
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.report = None;
            self.loading = false;
            cx.notify();
            return;
        };
        self.loading = true;
        self.error = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio_result(
                    async move { services.engine.capability_report(conn_id).await },
                )
                .await;
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_gen != reload_rev {
                    return;
                }
                this.loading = false;
                match res {
                    Ok(rep) => this.report = Some(rep),
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ServerInfoPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
        let toolbar = div()
            .w_full()
            .max_w(px(MGMT_CONTENT_MAX_W))
            .mx_auto()
            .flex_shrink_0()
            .child(
                panel_toolbar()
                    .pb(px(SPACE_SM))
                    .border_b_1()
                    .border_color(ThemeTokens::color(tokens.border_subtle))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(OpsMsg::ServerInfoToolbarHint.get(locale)),
                    )
                    .child(
                        Button::new("si-refresh")
                            .secondary()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label(OpsMsg::ServerInfoRefreshBtn.get(locale))
                            .loading(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    ),
            );

        let body = if self.loading {
            PanelLoading::render(OpsMsg::ServerInfoLoading.get(locale), &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            ErrorBanner::render_for(
                "si-retry",
                err.clone(),
                Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                locale,
                &tokens,
            )
            .into_any_element()
        } else if let Some(ref rep) = self.report {
            let si = rep.server_info.as_ref();
            let caps = &rep.capabilities;
            let bool_pill = |label: &'static str, ok: bool| {
                let text = format_capability_pill(label, ok, locale);
                if ok {
                    tinted_badge(text, tokens.success, &tokens)
                } else {
                    neutral_badge(text, &tokens)
                }
            };
            let kv_cell = |label: &'static str, value: String| {
                form_cell()
                    .child(
                        div()
                            .text_size(px(FONT_SM))
                            .text_color(ThemeTokens::color(tokens.text_muted))
                            .child(label),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .truncate()
                            .text_size(px(FONT_MD))
                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                            .text_color(ThemeTokens::color(tokens.text))
                            .child(value),
                    )
            };

            div()
                .id("si-scroll")
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    centered_content()
                        .child(section_group(
                            OpsMsg::ServerInfoOverviewTitle.get(locale),
                            None,
                            None,
                            settings_card(&tokens)
                                .child(
                                    form_row()
                                        .child(
                                            form_cell()
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_muted,
                                                        ))
                                                        .child(
                                                            OpsMsg::ServerInfoDialectLabel
                                                                .get(locale),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .min_w_0()
                                                        .child(db_type_badge_for(
                                                            rep.db_type,
                                                            locale,
                                                            &tokens,
                                                        ))
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .overflow_hidden()
                                                                .truncate()
                                                                .text_size(px(FONT_MD))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::MEDIUM,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text,
                                                                ))
                                                                .child(
                                                                    rep.db_type.label_for(locale),
                                                                ),
                                                        ),
                                                ),
                                        )
                                        .child(kv_cell(
                                            OpsMsg::ServerInfoProductName.get(locale),
                                            si.map(|s| s.product_name.clone())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "-".into()),
                                        )),
                                )
                                .child(
                                    form_row()
                                        .child(kv_cell(
                                            OpsMsg::ServerInfoVersion.get(locale),
                                            si.map(|s| s.product_version.clone())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "-".into()),
                                        ))
                                        .child(kv_cell(
                                            OpsMsg::ServerInfoDriverRuntime.get(locale),
                                            si.map(|s| s.driver_name.clone())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "-".into()),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text_muted))
                                                .child(OpsMsg::ServerInfoCoreCaps.get(locale)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(SPACE_SM))
                                                .child(bool_pill(
                                                    OpsMsg::ServerInfoCapBrowse.get(locale),
                                                    caps.table_browse,
                                                ))
                                                .child(bool_pill(
                                                    OpsMsg::ServerInfoCapEdit.get(locale),
                                                    caps.table_edit,
                                                ))
                                                .child(bool_pill(
                                                    OpsMsg::ServerInfoCapDesign.get(locale),
                                                    caps.table_design,
                                                ))
                                                .child(bool_pill(
                                                    OpsMsg::ServerInfoCapExplain.get(locale),
                                                    caps.explain,
                                                )),
                                        ),
                                ),
                            &tokens,
                        ))
                        .child(section_group(
                            format_programmable_matrix_header(caps.schema_objects.len(), locale),
                            None,
                            None,
                            settings_card(&tokens).child(if caps.schema_objects.is_empty() {
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(OpsMsg::ServerInfoNoProgrammable.get(locale))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .children(caps.schema_objects.iter().map(|so| {
                                        let obj_accent = tokens.object_accent(Some(so.kind));
                                        let op_pills = so.operations.iter().map(|o| {
                                            let raw = format!("{o:?}");
                                            match raw.as_str() {
                                                "List" => neutral_badge(
                                                    OpsMsg::OpList.get(locale),
                                                    &tokens,
                                                ),
                                                "Detail" => neutral_badge(
                                                    OpsMsg::OpDetail.get(locale),
                                                    &tokens,
                                                ),
                                                "Source" => neutral_badge(
                                                    OpsMsg::OpSource.get(locale),
                                                    &tokens,
                                                ),
                                                "Create" => tinted_badge(
                                                    OpsMsg::OpCreate.get(locale),
                                                    tokens.primary,
                                                    &tokens,
                                                ),
                                                "Alter" | "Replace" => tinted_badge(
                                                    OpsMsg::OpAlter.get(locale),
                                                    tokens.primary,
                                                    &tokens,
                                                ),
                                                "Invoke" | "Execute" => tinted_badge(
                                                    OpsMsg::OpInvoke.get(locale),
                                                    tokens.primary,
                                                    &tokens,
                                                ),
                                                "Drop" => tinted_badge(
                                                    OpsMsg::OpDrop.get(locale),
                                                    tokens.danger,
                                                    &tokens,
                                                ),
                                                other => neutral_badge(other.to_string(), &tokens),
                                            }
                                        });
                                        flat_row(&tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(
                                                        div()
                                                            .size(px(7.0))
                                                            .rounded(px(99.0))
                                                            .bg(ThemeTokens::color(obj_accent))
                                                            .flex_shrink_0(),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .child(so.kind.label_for(locale)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .children(op_pills),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                            &tokens,
                        )),
                )
                .into_any_element()
        } else {
            PanelEmpty::render(
                IconName::Info,
                OpsMsg::ServerInfoSelectConnEmpty.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        };

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_LG))
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_session_states_into_semantic_tones() {
        assert_eq!(
            classify_session_state(Some("active")),
            ("active", SessionStateTone::Active)
        );
        assert_eq!(
            classify_session_state(Some("idle in transaction")),
            ("idle in transaction", SessionStateTone::IdleInTx)
        );
        assert_eq!(
            classify_session_state(Some("LockWait / Blocked")),
            ("LockWait / Blocked", SessionStateTone::Blocked)
        );
        assert_eq!(
            classify_session_state(Some("Sleep")),
            ("Sleep", SessionStateTone::Idle)
        );
        assert_eq!(classify_session_state(None), ("-", SessionStateTone::Idle));
    }

    #[test]
    fn active_only_filter_hides_idle_and_retains_running_blocked_and_idle_in_tx() {
        let mk = |id: &str, state: Option<&str>| DatabaseSession {
            session_id: Some(id.into()),
            user: Some("alice".into()),
            host: Some("127.0.0.1".into()),
            database: Some("app".into()),
            command: None,
            state: state.map(Into::into),
            duration_seconds: Some(2),
            sql: Some("SELECT 1".into()),
        };
        let all = vec![
            mk("1", Some("active")),
            mk("2", Some("Sleep")),
            mk("3", Some("idle in transaction")),
            mk("4", Some("LockWait / Blocked")),
            mk("5", None),
        ];
        assert_eq!(filter_sessions(&all, false).len(), 5);
        let filtered = filter_sessions(&all, true);
        let ids: Vec<_> = filtered
            .iter()
            .filter_map(|s| s.session_id.as_deref())
            .collect();
        assert_eq!(ids, vec!["1", "3", "4"]);
    }

    #[test]
    fn sessions_auto_refresh_polls_only_when_diagnostics_sessions_tab_is_visible() {
        let mut state = AppState::new(None);
        assert!(!is_sessions_panel_visible(&state));

        state.active_tab_id = Some(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics));
        state
            .tool_sections
            .insert(WorkspaceToolKind::Diagnostics, ManagementSection::Sessions);
        assert!(is_sessions_panel_visible(&state));

        // Switching sub-section to ServerInfo pauses background polling.
        state.tool_sections.insert(
            WorkspaceToolKind::Diagnostics,
            ManagementSection::ServerInfo,
        );
        assert!(!is_sessions_panel_visible(&state));

        // Switching away to another tab pauses background polling.
        state
            .tool_sections
            .insert(WorkspaceToolKind::Diagnostics, ManagementSection::Sessions);
        state.active_tab_id = Some(DocumentTabId::Tool(WorkspaceToolKind::Backups));
        assert!(!is_sessions_panel_visible(&state));
    }
}
