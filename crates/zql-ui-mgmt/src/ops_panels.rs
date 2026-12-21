use crate::runtime::{
    ensure_production_confirmation, request_confirmation, run_on_tokio, update_weak,
};
use crate::style::{
    callout_row, centered_content, flat_row, full_width_content, group_header, inline_field,
    neutral_pill, section_stack, soft_pill, subtle_card,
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
    SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    inline_feedback_banner,
};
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
                    .py(px(SPACE_SM))
                    .rounded(ThemeTokens::radius_md())
                    .bg(if is_root {
                        ThemeTokens::color_alpha(tokens.danger, 0.08)
                    } else {
                        ThemeTokens::color(tokens.surface_subtle)
                    })
                    .border_1()
                    .border_color(if is_root {
                        ThemeTokens::color_alpha(tokens.danger, 0.35)
                    } else {
                        ThemeTokens::color(tokens.border_subtle)
                    })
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
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text))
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
        let header = group_header(
            "活动会话与锁阻塞链分析",
            None,
            Some(
                Button::new("sess-refresh")
                    .ghost()
                    .xsmall()
                    .icon(IconName::RefreshCw)
                    .label("刷新会话")
                    .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
                    .into_any_element(),
            ),
            &tokens,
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
                                section_stack()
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
                                section_stack()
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
                                                                    .truncate()
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(tokens.text))
                                                                    .child(format!(
                                                                        "{}@{} · {} · {}",
                                                                        s.user.as_deref().unwrap_or("-"),
                                                                        s.host.as_deref().unwrap_or("-"),
                                                                        s.state.as_deref().unwrap_or("-"),
                                                                        dur
                                                                    )),
                                                            ),
                                                    )
                                                    .when_some(s.sql.clone(), |d, sql| {
                                                        d.child(
                                                            div()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text_secondary,
                                                                ))
                                                                .child(sql),
                                                        )
                                                    }),
                                            )
                                            .when(can_kill && !sid.is_empty(), |d| {
                                                d.child(
                                                    Button::new(("sess-kill", i))
                                                        .danger()
                                                        .xsmall()
                                                        .label("终止")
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
            .child(header)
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
                    soft_pill(format!("{label}: 支持"), tokens.success, &tokens)
                } else {
                    neutral_pill(format!("{label}: 不支持"), &tokens)
                }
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
                            subtle_card(&tokens)
                                .gap(px(SPACE_SM))
                                .child(
                                    div()
                                        .text_size(px(FONT_MD))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!("数据库方言：{}", rep.db_type.label())),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "产品名称：{} · 版本：{} · 驱动：{}",
                                            si.map(|s| s.product_name.as_str()).unwrap_or("-"),
                                            si.map(|s| s.product_version.as_str()).unwrap_or("-"),
                                            si.map(|s| s.driver_name.as_str()).unwrap_or("-"),
                                        )),
                                )
                                .child(
                                    div()
                                        .pt(px(SPACE_XS))
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(SPACE_SM))
                                        .child(bool_pill("表浏览", caps.table_browse))
                                        .child(bool_pill("行内编辑", caps.table_edit))
                                        .child(bool_pill("表设计器", caps.table_design))
                                        .child(bool_pill("EXPLAIN 计划", caps.explain)),
                                ),
                        )
                        .child(
                            section_stack()
                                .child(group_header(
                                    format!("可编程对象能力矩阵 ({})", caps.schema_objects.len()),
                                    None,
                                    None,
                                    &tokens,
                                ))
                                .children(caps.schema_objects.iter().map(|so| {
                                    let ops = so
                                        .operations
                                        .iter()
                                        .map(|o| format!("{o:?}"))
                                        .collect::<Vec<_>>()
                                        .join(", ");
                                    flat_row(&tokens)
                                        .child(soft_pill(so.kind.label(), tokens.primary, &tokens))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                                .child(ops),
                                        )
                                })),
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
            .child(
                div().w_full().max_w(px(880.0)).mx_auto().flex_shrink_0().child(
                    group_header(
                        "数据库服务器信息与能力报告",
                        None,
                        Some(
                            Button::new("si-refresh")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RefreshCw)
                                .label("刷新")
                                .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx)))
                                .into_any_element(),
                        ),
                        &tokens,
                    ),
                ),
            )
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

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("pool-list-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        centered_content()
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .pb(px(SPACE_MD))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child("远程连接池状态监控"),
                                            )
                                            .child(soft_pill(
                                                format!("活跃池 {active_pools} / {max_pools}"),
                                                tokens.primary,
                                                &tokens,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .child(inline_field(
                                                "单池上限：",
                                                div()
                                                    .w(px(72.0))
                                                    .child(Input::new(&self.max_pool_input).xsmall())
                                                    .into_any_element(),
                                                &tokens,
                                            ))
                                            .child(
                                                Button::new("pool-save-max")
                                                    .primary()
                                                    .xsmall()
                                                    .label("保存")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.save_pool_settings(window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("pool-refresh")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::RefreshCw)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.reload(window, cx);
                                                    })),
                                            ),
                                    ),
                            )
                            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                d.child(inline_feedback_banner(ok, msg, &tokens))
                            })
                            .child(if entries.is_empty() {
                                div()
                                    .py(px(SPACE_XL))
                                    .child(PanelEmpty::render(
                                        IconName::Database,
                                        "当前没有已建立的活跃连接池",
                                        None,
                                        &tokens,
                                    ))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_2XS))
                                    .children(entries.into_iter().map(|p| {
                                        let cid = p.connection_id;
                                        flat_row(&tokens)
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
                                                                    .min_w_0()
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
                                                                    tokens.success,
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
                                                            .child(format!(
                                                                "活跃 {} · 空闲 {} · 等待 {} · 总计 {}/{} · 最近使用 {}",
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
                                                    .danger()
                                                    .xsmall()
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
