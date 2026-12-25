use crate::runtime::{
    ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak,
};
use gpui_kit::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::ops::Range;
use std::sync::Arc;
use zql_core::DatabaseSession;
use zql_core::blocking_chain::{
    BlockingNode, is_long_running, order_sessions, session_duration_label,
};
use zql_engine::{CapabilityReport, SessionOverview};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ErrorBanner, FONT_MD, FONT_SM, MGMT_CONTENT_MAX_W, PanelEmpty,
    PanelLoading, ROW_LIST_TWO_LINE, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XS,
    ThemeTokens, active_mono_font, callout_row, centered_content, control_well_bg, db_type_badge,
    flat_row, form_cell, form_row, form_section, group_header, inline_feedback_banner,
    mono_code_badge, neutral_badge, panel_toolbar, section_card, tinted_badge,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionStateTone {
    Active,
    IdleInTx,
    Blocked,
    Idle,
}

fn classify_session_state(state: Option<&str>) -> (&str, SessionStateTone) {
    let raw = state.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("-");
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

// ---------------------------------------------------------------------------
// 1. Sessions & Blocking Chain Panel (`ManagementSection::Sessions`)
// ---------------------------------------------------------------------------

pub struct SessionsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    overview: Option<SessionOverview>,
    ordered_sessions: Vec<DatabaseSession>,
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
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            overview: None,
            ordered_sessions: Vec::new(),
            sessions_scroll_handle: UniformListScrollHandle::new(),
            loading: false,
            error: None,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.overview = None;
            self.ordered_sessions.clear();
            cx.notify();
            return;
        };
        self.loading = true;
        self.error = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services.engine.sessions.inspect_sessions(conn_id).await
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                this.loading = false;
                match res {
                    Ok(ov) => {
                        this.ordered_sessions = order_sessions(&ov.page.sessions);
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
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            return;
        };
        let profile = self.app_state.read(cx).connection_by_id(conn_id).cloned();
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let confirmed = request_confirmation(
                app_state.clone(),
                ConfirmationPrompt::DangerAction {
                    title: format!("终止数据库会话 #{session_id}"),
                    description: format!("确认强制终止会话 {session_id}？未提交事务将被回滚。"),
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
                format!("终止会话 #{session_id}"),
                None,
                cx,
            )
            .await
            {
                Ok(c) => c,
                Err(_) => return,
            };

            let sid_exec = session_id.clone();
            let res = run_on_tokio(async move {
                services
                    .engine
                    .sessions
                    .kill_session(conn_id, &sid_exec, prod_confirm.as_deref(), "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| match res {
                Ok(_) => {
                    this.status_msg = Some((true, format!("已终止会话 {session_id}")));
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

    fn render_blocking_node(node: &BlockingNode, depth: usize, tokens: &ThemeTokens) -> AnyElement {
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
            .map(|c| Self::render_blocking_node(c, depth + 1, tokens))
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
                                if is_root { tokens.danger } else { tokens.warning },
                                tokens,
                            ))
                            .when(is_root, |d| {
                                d.child(tinted_badge(
                                    format!("阻塞下游 {} 个会话", node.blocked_count),
                                    tokens.danger,
                                    tokens,
                                ))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!(
                                        "用户: {user_txt} · 等待: {}s · 对象: {}",
                                        node.wait_seconds.unwrap_or(0),
                                        node.wait_object.as_deref().unwrap_or("-")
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
        let tokens = self.app_state.read(cx).tokens();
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
                    format!("活动会话 {}", ov.page.sessions.len()),
                    tokens.primary,
                    &tokens,
                ))
                .child(neutral_badge(
                    format!("阻塞根 {}", ov.blocking.trees.len()),
                    &tokens,
                ))
                .when(ov.blocking.blocked_sessions > 0, |d| {
                    d.child(tinted_badge(
                        format!("被阻塞 {}", ov.blocking.blocked_sessions),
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
                .child("按当前连接实时采集活动会话、长耗时语句与锁等待拓扑")
                .into_any_element()
        };

        let toolbar = panel_toolbar()
            .pb(px(SPACE_SM))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .child(toolbar_left)
            .child(
                Button::new("sess-refresh")
                    .secondary()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label("刷新会话")
                    .loading(self.loading)
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
            );

        let body = if self.loading {
            PanelLoading::render("正在采集活动会话与锁等待图...", &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            ErrorBanner::render(
                "sess-retry",
                err.clone(),
                Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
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
                        .unwrap_or_else(|| "当前方言不支持会话监控".into()),
                    None,
                    &tokens,
                )
                .into_any_element()
            } else {
                let session_count = self.ordered_sessions.len();
                let can_kill = ov.page.can_kill;
                let blocking = ov.blocking.clone();
                let blocking_msg = ov.page.blocking_message.clone();

                let sessions_body: AnyElement = if session_count == 0 {
                    div()
                        .py(px(SPACE_LG))
                        .child(PanelEmpty::render(
                            IconName::Server,
                            "当前无活动会话",
                            None,
                            &tokens,
                        ))
                        .into_any_element()
                } else {
                    let list = uniform_list(
                        "sessions-virtual-list",
                        session_count,
                        cx.processor(move |this, visible_range: Range<usize>, _window, cx| {
                            let tokens = this.app_state.read(cx).tokens();
                            let mut rows = Vec::with_capacity(visible_range.len());
                            for i in visible_range {
                                let Some(s) = this.ordered_sessions.get(i) else {
                                    continue;
                                };
                                let sid = s.session_id.clone().unwrap_or_default();
                                let sid_kill = sid.clone();
                                let long_run = is_long_running(s);
                                let dur = session_duration_label(s);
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
                                                                "长耗时",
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
                                                    .label("终止会话")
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
                            format!(
                                "检测到相互等待死锁环（涉及会话：{}）",
                                blocking.cycle_session_ids.join(", ")
                            ),
                        )))
                    })
                    // Blocking chain section (bounded height so virtualized active sessions always fill the rest)
                    .child(
                        section_card(&tokens)
                            .flex_shrink_0()
                            .child(group_header(
                                format!(
                                    "锁阻塞链（根节点 {} · 被阻塞会话 {}）",
                                    blocking.trees.len(),
                                    blocking.blocked_sessions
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
                                        .child("当前未检测到锁阻塞链。"),
                                )
                            })
                            .when(!blocking.trees.is_empty(), |d| {
                                d.child(
                                    div()
                                        .id("sess-blocking-scroll")
                                        .max_h(px(180.0))
                                        .overflow_y_scrollbar()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_XS))
                                                .children(blocking.trees.iter().map(|n| {
                                                    Self::render_blocking_node(n, 0, &tokens)
                                                })),
                                        ),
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
                                format!("活动会话列表 ({session_count})"),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(sessions_body),
                    )
                    .into_any_element()
            }
        } else {
            PanelEmpty::render(IconName::Server, "请选择连接查看会话", None, &tokens)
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
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            report: None,
            loading: false,
            error: None,
            _app_state_sub,
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn_id) = self.app_state.read(cx).active_connection_id else {
            self.report = None;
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
                run_on_tokio(async move { services.engine.capability_report(conn_id).await }).await;
            update_weak(&weak, cx, |this, _, cx| {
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
        let tokens = self.app_state.read(cx).tokens();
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
                            .child("实时探测当前活动连接的实例版本、驱动运行时与方言能力矩阵"),
                    )
                    .child(
                        Button::new("si-refresh")
                            .secondary()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label("刷新")
                            .loading(self.loading)
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    ),
            );

        let body = if self.loading {
            PanelLoading::render("正在探测服务器版本与能力矩阵...", &tokens).into_any_element()
        } else if let Some(ref err) = self.error {
            ErrorBanner::render(
                "si-retry",
                err.clone(),
                Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                &tokens,
            )
            .into_any_element()
        } else if let Some(ref rep) = self.report {
            let si = rep.server_info.as_ref();
            let caps = &rep.capabilities;
            let bool_pill = |label: &'static str, ok: bool| {
                if ok {
                    tinted_badge(format!("{label} · 支持"), tokens.success, &tokens)
                } else {
                    neutral_badge(format!("{label} · 不支持"), &tokens)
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
                        .child(
                            form_section("实例与驱动概览", None, &tokens)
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
                                                        .child("数据库方言"),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(SPACE_SM))
                                                        .min_w_0()
                                                        .child(db_type_badge(rep.db_type, &tokens))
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
                                                                .child(rep.db_type.label()),
                                                        ),
                                                ),
                                        )
                                        .child(kv_cell(
                                            "产品名称",
                                            si.map(|s| s.product_name.clone())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "-".into()),
                                        )),
                                )
                                .child(
                                    form_row()
                                        .child(kv_cell(
                                            "服务器版本",
                                            si.map(|s| s.product_version.clone())
                                                .filter(|s| !s.is_empty())
                                                .unwrap_or_else(|| "-".into()),
                                        ))
                                        .child(kv_cell(
                                            "驱动运行时",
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
                                                .child("核心工作区能力"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(px(SPACE_SM))
                                                .child(bool_pill("表数据浏览", caps.table_browse))
                                                .child(bool_pill("行内数据编辑", caps.table_edit))
                                                .child(bool_pill("可视化表设计", caps.table_design))
                                                .child(bool_pill("EXPLAIN 执行计划", caps.explain)),
                                        ),
                                ),
                        )
                        .child(
                            form_section(
                                format!("可编程对象能力矩阵 ({})", caps.schema_objects.len()),
                                None,
                                &tokens,
                            )
                            .child(if caps.schema_objects.is_empty() {
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("当前数据库方言未声明可编程对象能力。")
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
                                                "List" => neutral_badge("列表", &tokens),
                                                "Detail" => neutral_badge("详情", &tokens),
                                                "Source" => neutral_badge("源码", &tokens),
                                                "Create" => {
                                                    tinted_badge("新建", tokens.primary, &tokens)
                                                }
                                                "Alter" | "Replace" => {
                                                    tinted_badge("修改", tokens.primary, &tokens)
                                                }
                                                "Invoke" | "Execute" => {
                                                    tinted_badge("调用", tokens.primary, &tokens)
                                                }
                                                "Drop" => {
                                                    tinted_badge("删除", tokens.danger, &tokens)
                                                }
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
                                                            .child(so.kind.label()),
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
                        ),
                )
                .into_any_element()
        } else {
            PanelEmpty::render(IconName::Info, "请选择连接查看服务器信息", None, &tokens)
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
}
