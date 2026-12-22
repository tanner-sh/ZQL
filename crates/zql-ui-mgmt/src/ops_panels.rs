use crate::runtime::{
    ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak,
};
use crate::style::{
    MGMT_CONTENT_MAX_W, callout_row, centered_content, control_well_bg, flat_row, form_cell,
    form_row, form_section, full_width_content, group_header, inline_field, mono_code_pill,
    neutral_pill, panel_toolbar, section_card, segmented_meter, settings_card, soft_pill,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::blocking_chain::{
    BlockingNode, is_long_running, order_sessions, session_duration_label,
};
use zql_engine::{CapabilityReport, ConnectionPoolOverview, SessionOverview};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, ConfirmationPrompt, ErrorBanner, FONT_MD, FONT_SM, PanelEmpty, PanelLoading,
    SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, active_mono_font,
    db_type_badge, inline_feedback_banner,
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
        SessionStateTone::Active => soft_pill(raw.to_string(), tokens.success, tokens),
        SessionStateTone::IdleInTx => soft_pill(raw.to_string(), tokens.warning, tokens),
        SessionStateTone::Blocked => soft_pill(raw.to_string(), tokens.danger, tokens),
        SessionStateTone::Idle => neutral_pill(raw.to_string(), tokens),
    }
}
use std::sync::Arc;

// ---------------------------------------------------------------------------
// 1. Sessions & Blocking Chain Panel (`ManagementSection::Sessions`)
// ---------------------------------------------------------------------------

pub struct SessionsPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    overview: Option<SessionOverview>,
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
                    Ok(ov) => this.overview = Some(ov),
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
                            .child(soft_pill(
                                format!("SID {}", node.session_id),
                                if is_root { tokens.danger } else { tokens.warning },
                                tokens,
                            ))
                            .when(is_root, |d| {
                                d.child(soft_pill(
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
                .child(soft_pill(
                    format!("活动会话 {}", ov.page.sessions.len()),
                    tokens.primary,
                    &tokens,
                ))
                .child(neutral_pill(
                    format!("阻塞根 {}", ov.blocking.trees.len()),
                    &tokens,
                ))
                .when(ov.blocking.blocked_sessions > 0, |d| {
                    d.child(soft_pill(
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
                let ordered = order_sessions(&ov.page.sessions);
                let can_kill = ov.page.can_kill;
                let blocking = ov.blocking.clone();
                let blocking_msg = ov.page.blocking_message.clone();

                div()
                    .id("sess-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        full_width_content()
                            // Deadlock cycle alert
                            .when(!blocking.cycle_session_ids.is_empty(), |d| {
                                d.child(callout_row(
                                    IconName::TriangleAlert,
                                    tokens.danger,
                                    format!(
                                        "检测到相互等待死锁环（涉及会话：{}）",
                                        blocking.cycle_session_ids.join(", ")
                                    ),
                                ))
                            })
                            // Blocking chain section
                            .child(
                                section_card(&tokens)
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
                                    .children(
                                        blocking
                                            .trees
                                            .iter()
                                            .map(|n| Self::render_blocking_node(n, 0, &tokens)),
                                    ),
                            )
                            // Active sessions table
                            .child(
                                section_card(&tokens)
                                    .child(group_header(
                                        format!("活动会话列表 ({})", ordered.len()),
                                        None,
                                        None,
                                        &tokens,
                                    ))
                                    .children(ordered.into_iter().enumerate().map(|(i, s)| {
                                        let sid = s.session_id.clone().unwrap_or_default();
                                        let sid_kill = sid.clone();
                                        let long_run = is_long_running(&s);
                                        let dur = session_duration_label(&s);
                                        flat_row(&tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
                                                            .child(soft_pill(
                                                                format!("#{sid}"),
                                                                tokens.primary,
                                                                &tokens,
                                                            ))
                                                            .when(long_run, |d| {
                                                                d.child(soft_pill(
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
                                                            .child(mono_code_pill(dur, &tokens)),
                                                    )
                                                    .when_some(s.sql.clone(), |d, sql| {
                                                        d.child(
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
                                                                .child(sql),
                                                        )
                                                    }),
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
                                    })),
                            ),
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
                    soft_pill(format!("{label} · 支持"), tokens.success, &tokens)
                } else {
                    neutral_pill(format!("{label} · 不支持"), &tokens)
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
                                                "List" => neutral_pill("列表", &tokens),
                                                "Detail" => neutral_pill("详情", &tokens),
                                                "Source" => neutral_pill("源码", &tokens),
                                                "Create" => {
                                                    soft_pill("新建", tokens.primary, &tokens)
                                                }
                                                "Alter" | "Replace" => {
                                                    soft_pill("修改", tokens.primary, &tokens)
                                                }
                                                "Invoke" | "Execute" => {
                                                    soft_pill("调用", tokens.primary, &tokens)
                                                }
                                                "Drop" => soft_pill("删除", tokens.danger, &tokens),
                                                other => neutral_pill(other.to_string(), &tokens),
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

// ---------------------------------------------------------------------------
// 3. Connection Pool Overview & Settings (`ManagementSection::Pool`)
// ---------------------------------------------------------------------------

pub struct PoolPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    overview: Option<ConnectionPoolOverview>,
    max_pool_input: Entity<InputState>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl PoolPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_max = services
            .store
            .get_remote_pool_settings()
            .map(|s| s.maximum_pool_size)
            .unwrap_or(10);
        let max_pool_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("最大连接数 (1-50)")
                .default_value(initial_max.to_string())
        });
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            overview: None,
            max_pool_input,
            busy: false,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(window, cx);
        view
    }

    pub fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let ov = run_on_tokio(async move { services.engine.pool_overview().await }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.overview = Some(ov);
                cx.notify();
            });
        })
        .detach();
    }

    fn evict_pool(&mut self, conn_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.engine.close_pool(conn_id, "desktop").await })
                    .await;
            update_weak(&weak, cx, |this, window, cx| {
                match res {
                    Ok(_) => this.status_msg = Some((true, format!("已关闭连接 #{conn_id} 的连接池"))),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload(window, cx);
            });
        })
        .detach();
    }

    fn save_pool_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = match self.max_pool_input.read(cx).value().trim().parse::<i32>() {
            Ok(v) if (1..=50).contains(&v) => v,
            _ => {
                self.status_msg = Some((false, "全局最大连接数需在 1 ~ 50 之间。".into()));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                services.engine.update_pool_settings(val, "desktop").await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.busy = false;
                match res {
                    Ok(_) => this.status_msg = Some((true, format!("已更新全局最大连接池大小为 {val}"))),
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                this.reload(window, cx);
            });
        })
        .detach();
    }
}

impl Render for PoolPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        let (active_pools, max_pools, entries) = self
            .overview
            .as_ref()
            .map(|o| (o.active_pools, o.max_pools, o.pools.clone()))
            .unwrap_or((0, 50, Vec::new()));

        let toolbar = div()
            .w_full()
            .max_w(px(MGMT_CONTENT_MAX_W))
            .mx_auto()
            .flex_shrink_0()
            .child(
                settings_card(&tokens).py(px(SPACE_MD)).child(
                    panel_toolbar()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .min_w_0()
                                .flex_1()
                                .overflow_hidden()
                                .child(soft_pill(
                                    format!("活跃连接池 {active_pools} / {max_pools}"),
                                    tokens.primary,
                                    &tokens,
                                ))
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child("新上限对后续新建或重建的连接池生效"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .flex_shrink_0()
                                .child(inline_field(
                                    "全局单池上限",
                                    div()
                                        .w(px(72.0))
                                        .child(Input::new(&self.max_pool_input).small())
                                        .into_any_element(),
                                    &tokens,
                                ))
                                .child(
                                    Button::new("pool-save-max")
                                        .primary()
                                        .small()
                                        .label("保存")
                                        .loading(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.save_pool_settings(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("pool-refresh")
                                        .ghost()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .label("刷新")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reload(window, cx);
                                        })),
                                ),
                        ),
                ),
            );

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
                    .id("pool-list-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        centered_content()
                            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                d.child(inline_feedback_banner(ok, msg, &tokens))
                            })
                            .child(if entries.is_empty() {
                                div()
                                    .py(px(SPACE_XL))
                                    .child(PanelEmpty::render(
                                        IconName::Database,
                                        "当前没有已建立的活跃连接池",
                                        Some("本地 SQLite 连接按需即时打开，远程连接在首次查询后自动建池。".into()),
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                section_card(&tokens)
                                    .child(group_header(
                                        format!("已建立连接池 ({})", entries.len()),
                                        None,
                                        None,
                                        &tokens,
                                    ))
                                    .children(entries.into_iter().map(|p| {
                                        let cid = p.connection_id;
                                        let cap = (p.max_pool_size as f32).max(1.0);
                                        let act_frac = ((p.active as f32).max(0.0) / cap).clamp(0.0, 1.0);
                                        let idle_frac = ((p.idle as f32).max(0.0) / cap).clamp(0.0, 1.0);
                                        let active_hex =
                                            if p.waiting > 0 || p.active >= p.max_pool_size {
                                                tokens.danger
                                            } else if act_frac >= 0.75 {
                                                tokens.warning
                                            } else {
                                                tokens.primary
                                            };
                                        flat_row(&tokens)
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(SPACE_2XS))
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(SPACE_SM))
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
                                                                    .child(p.connection_name),
                                                            )
                                                            .when(p.ssh_active, |d| {
                                                                d.child(soft_pill(
                                                                    "SSH 隧道活跃",
                                                                    tokens.primary,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .when(p.waiting > 0, |d| {
                                                                d.child(soft_pill(
                                                                    format!("等待 {}", p.waiting),
                                                                    tokens.danger,
                                                                    &tokens,
                                                                ))
                                                            })
                                                            .child(
                                                                div()
                                                                    .w(px(128.0))
                                                                    .flex_shrink_0()
                                                                    .child(segmented_meter(
                                                                        &[
                                                                            (act_frac, active_hex),
                                                                            (
                                                                                idle_frac,
                                                                                tokens.env_test,
                                                                            ),
                                                                        ],
                                                                        6.0,
                                                                        &tokens,
                                                                    )),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .truncate()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .child(format!(
                                                                "活跃 {} · 空闲 {} · 等待 {} · 容量 {}/{} · 最近使用 {}",
                                                                p.active,
                                                                p.idle,
                                                                p.waiting,
                                                                p.total,
                                                                p.max_pool_size,
                                                                p.last_used_at
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                Button::new(("pool-evict", cid as usize))
                                                    .outline()
                                                    .small()
                                                    .label("关闭连接池")
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.evict_pool(cid, window, cx);
                                                        },
                                                    )),
                                            )
                                    }))
                                    .into_any_element()
                            }),
                    ),
            )
    }
}

trait OpsWhenExt: Sized {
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

impl OpsWhenExt for gpui_kit::Div {}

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
