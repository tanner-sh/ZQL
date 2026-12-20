use crate::runtime::{
    delete_user_group, get_connection_access_policy, list_all_access_tokens,
    list_connection_access_grants, reset_local_user_password, run_on_tokio,
    update_user_role_and_enabled, update_weak,
};
use chrono::{Duration, NaiveDate, Utc};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, Styled as _, Subscription,
    Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputState},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use zql_core::{AuditLogEntry, ConnectionPermission};
use zql_ops::AppServices;
use zql_store::{
    AppAccessTokenRecord, AppUserGroupRecord, AppUserRecord, AuditChainStatus,
    AuditChainVerification, AuditLogQuery, AuditWebhookService,
    ConnectionAccessGrantRecord, ConnectionAccessPolicyRecord,
};
use zql_ui_shell::{
    AppState, FONT_LG, FONT_MD, FONT_SM, FONT_XS, MODAL_FORM_WIDTH, PanelEmpty, ThemeTokens,
    pill_badge, shortcuts::CloseModal,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

pub const ALL_USER_ROLES: &[&str] = &["VIEWER", "OPERATOR", "ADMIN"];

pub const ALL_CONNECTION_PERMISSIONS: &[(ConnectionPermission, &str)] = &[
    (ConnectionPermission::ViewMetadata, "查看元数据"),
    (ConnectionPermission::Query, "只读查询"),
    (ConnectionPermission::DataWrite, "数据写入"),
    (ConnectionPermission::Ddl, "结构变更 DDL"),
    (ConnectionPermission::Export, "数据导出"),
    (ConnectionPermission::BackupRestore, "备份恢复"),
    (ConnectionPermission::ConnectionAdmin, "连接管理"),
];

/// Permission preset templates matching `ORIGINAL_SPEC.md` §2.6.
pub fn permission_template_grants(template: &str) -> Vec<ConnectionPermission> {
    match template {
        "readonly" => vec![
            ConnectionPermission::ViewMetadata,
            ConnectionPermission::Query,
        ],
        "dev" => vec![
            ConnectionPermission::ViewMetadata,
            ConnectionPermission::Query,
            ConnectionPermission::DataWrite,
            ConnectionPermission::Export,
        ],
        "full" => ALL_CONNECTION_PERMISSIONS.iter().map(|(p, _)| *p).collect(),
        _ => Vec::new(),
    }
}

fn parse_date_to_ms(date_str: &str, end_of_day: bool) -> Option<i64> {
    let trimmed = date_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    let d = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").ok()?;
    let dt = if end_of_day {
        d.and_hms_opt(23, 59, 59)?
    } else {
        d.and_hms_opt(0, 0, 0)?
    };
    Some(dt.and_utc().timestamp_millis())
}

// ---------------------------------------------------------------------------
// 1. Audit Log & SHA-256 Hash Chain Panel (`ManagementSection::Audit`)
// ---------------------------------------------------------------------------

pub struct AuditLogPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    actor_input: Entity<InputState>,
    action_input: Entity<InputState>,
    conn_id_input: Entity<InputState>,
    keyword_input: Entity<InputState>,
    from_date_input: Entity<InputState>,
    to_date_input: Entity<InputState>,

    // Webhook config & ping
    webhook_url_input: Entity<InputState>,
    webhook_secret_input: Entity<InputState>,

    entries: Vec<AuditLogEntry>,
    selected_entry: Option<AuditLogEntry>,
    verification: Option<AuditChainVerification>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl AuditLogPanelView {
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
            actor_input: cx.new(|cx| InputState::new(window, cx).placeholder("操作人 actor")),
            action_input: cx.new(|cx| InputState::new(window, cx).placeholder("动作码 action")),
            conn_id_input: cx.new(|cx| InputState::new(window, cx).placeholder("连接 ID")),
            keyword_input: cx.new(|cx| InputState::new(window, cx).placeholder("关键字检索...")),
            from_date_input: cx.new(|cx| InputState::new(window, cx).placeholder("开始 YYYY-MM-DD")),
            to_date_input: cx.new(|cx| InputState::new(window, cx).placeholder("结束 YYYY-MM-DD")),
            webhook_url_input: cx.new(|cx| InputState::new(window, cx).placeholder("告警 Webhook URL（可选）")),
            webhook_secret_input: cx.new(|cx| InputState::new(window, cx).placeholder("HMAC Secret（可选）").masked(true)),
            entries: Vec::new(),
            selected_entry: None,
            verification: None,
            busy: false,
            status_msg: None,
            _app_state_sub,
        };
        view.query(cx);
        view
    }

    fn build_query(&self, cx: &Context<Self>, limit: Option<usize>) -> AuditLogQuery {
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        AuditLogQuery {
            actor: opt(&self.actor_input),
            action: opt(&self.action_input),
            connection_id: self
                .conn_id_input
                .read(cx)
                .value()
                .trim()
                .parse::<i64>()
                .ok(),
            keyword: opt(&self.keyword_input),
            from_ms: parse_date_to_ms(&self.from_date_input.read(cx).value(), false),
            to_ms: parse_date_to_ms(&self.to_date_input.read(cx).value(), true),
            limit,
            offset: Some(0),
        }
    }

    pub fn query(&mut self, cx: &mut Context<Self>) {
        let q = self.build_query(cx, Some(200));
        match self.services.store.query_audit_logs(&q) {
            Ok(list) => self.entries = list,
            Err(e) => self.status_msg = Some((false, e.message)),
        }
        cx.notify();
    }

    fn verify_chain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move { services.store.verify_audit_chain() }).await;
            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(v) => {
                        let ok = v.status == AuditChainStatus::Valid;
                        this.status_msg = Some((ok, v.message.clone()));
                        this.verification = Some(v);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn test_webhook_ping(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.webhook_url_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.status_msg = Some((false, "请先填写告警 Webhook URL。".into()));
            cx.notify();
            return;
        }
        let secret = {
            let s = self.webhook_secret_input.read(cx).value().trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let payload = serde_json::json!({
                    "event": "WEBHOOK_TEST_PING",
                    "actor": "desktop",
                    "target": "audit:webhook",
                    "detail": "ZQL audit webhook ping",
                    "timestamp": Utc::now().to_rfc3339(),
                });
                let body = serde_json::to_vec(&payload)
                    .map_err(|e| format!("序列化测试负载失败：{e}"))?;
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(std::time::Duration::from_secs(8))
                    .build()
                    .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
                let mut req = client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "ZQL-AuditWebhook/1.0");
                if let Some(ref sec) = secret {
                    let sig = AuditWebhookService::sign_payload(sec, &body);
                    req = req.header("X-ZQL-Signature", &sig).header("X-MyDataDev-Signature-256", sig);
                }
                let resp = req
                    .body(body)
                    .send()
                    .await
                    .map_err(|e| format!("Webhook POST 请求失败：{}",e.without_url()))?;
                let status = resp.status();
                if status.is_success() {
                    Ok(format!("Webhook 测试 Ping 成功（HTTP {}）", status.as_u16()))
                } else {
                    Err(format!("Webhook 返回非成功状态码（HTTP {}）", status.as_u16()))
                }
            })
            .await;

            update_weak(&weak, cx, |this, _, cx| {
                this.busy = false;
                match res {
                    Ok(msg) => this.status_msg = Some((true, msg)),
                    Err(err) => this.status_msg = Some((false, err)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.build_query(cx, Some(10_000));
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move {
                let csv_text = services.store.export_audit_logs_csv(&q)?;
                let dir = std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join("Downloads"))
                    .unwrap_or_else(|_| std::env::temp_dir());
                let _ = tokio::fs::create_dir_all(&dir).await;
                let path = dir.join("zql-audit-log.csv");
                tokio::fs::write(&path, csv_text.as_bytes())
                    .await
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                Ok::<_, zql_core::ZqlError>(path)
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                match res {
                    Ok(p) => {
                        this.status_msg = Some((
                            true,
                            format!("已导出审计 CSV（单次上限 10,000 行）→ {}", p.display()),
                        ));
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AuditLogPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        div()
            .id("audit-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    // Filter bar
                    .child(
                        div()
                            .p(px(10.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().w(px(110.0)).child(Input::new(&self.actor_input).xsmall()))
                                    .child(div().w(px(140.0)).child(Input::new(&self.action_input).xsmall()))
                                    .child(div().w(px(80.0)).child(Input::new(&self.conn_id_input).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.keyword_input).xsmall()))
                                    .child(div().w(px(120.0)).child(Input::new(&self.from_date_input).xsmall()))
                                    .child(div().w(px(120.0)).child(Input::new(&self.to_date_input).xsmall())),
                            )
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
                                            .child(
                                                Button::new("audit-search")
                                                    .primary()
                                                    .xsmall()
                                                    .icon(IconName::Search)
                                                    .label("查询审计日志")
                                                    .on_click(cx.listener(|this, _, _, cx| this.query(cx))),
                                            )
                                            .child(
                                                Button::new("audit-verify-chain")
                                                    .secondary()
                                                    .xsmall()
                                                    .icon(IconName::CircleCheck)
                                                    .label("SHA-256 哈希链校验")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.verify_chain(window, cx);
                                                    })),
                                            )
                                            .child(
                                                Button::new("audit-export-csv")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Download)
                                                    .label("导出 CSV（上限 10,000 行）")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.export_csv(window, cx);
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(div().w(px(190.0)).child(Input::new(&self.webhook_url_input).xsmall()))
                                            .child(div().w(px(110.0)).child(Input::new(&self.webhook_secret_input).xsmall()))
                                            .child(
                                                Button::new("audit-webhook-ping")
                                                    .ghost()
                                                    .xsmall()
                                                    .label("测试 Webhook")
                                                    .loading(self.busy)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.test_webhook_ping(window, cx);
                                                    })),
                                            ),
                                    ),
                            ),
                    )
                    // Chain verification badge
                    .when_some(self.verification.clone(), |d, v| {
                        let (label, color) = match v.status {
                            AuditChainStatus::Valid => ("VALID（防篡改链完整）", tokens.success),
                            AuditChainStatus::Partial => ("PARTIAL（包含未入链历史记录）", tokens.warning),
                            AuditChainStatus::Invalid => ("INVALID（检测到篡改或断链）", tokens.danger),
                        };
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color_alpha(color, 0.12))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(color, 0.40))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(pill_badge(label, color, tokens.surface))
                                        .child(
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "已校验 {} 条 · 未入链 {} 条 · firstInvalidId={}",
                                                    v.checked_count,
                                                    v.unchained_count,
                                                    v.first_invalid_id
                                                        .map(|i| i.to_string())
                                                        .unwrap_or_else(|| "无".into())
                                                )),
                                        ),
                                ),
                        )
                    })
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    // Selected detail card
                    .when_some(self.selected_entry.clone(), |d, sel| {
                        d.child(
                            div()
                                .p(px(10.0))
                                .rounded(ThemeTokens::radius_md())
                                .bg(ThemeTokens::color(tokens.primary_soft))
                                .border_1()
                                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.35))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .text_color(ThemeTokens::color(tokens.text))
                                        .child(format!(
                                            "审计详情 #{} · {} · 操作人 {} · {}",
                                            sel.id, sel.action, sel.actor, sel.created_at
                                        )),
                                )
                                .child(
                                    div()
                                        .text_size(px(FONT_XS))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(format!(
                                            "目标: {} · 详情: {} · eventHash: {}",
                                            sel.target.as_deref().unwrap_or("-"),
                                            sel.detail.as_deref().unwrap_or("-"),
                                            sel.event_hash.as_deref().unwrap_or("-")
                                        )),
                                ),
                        )
                    })
                    // Audit list
                    .children(self.entries.iter().map(|e| {
                        let e_sel = e.clone();
                        div()
                            .id(("audit-row", e.id as usize))
                            .p(px(8.0))
                            .rounded(ThemeTokens::radius_sm())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .cursor_pointer()
                            .hover(|s| s.bg(ThemeTokens::color(tokens.surface_hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.selected_entry = Some(e_sel.clone());
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .flex_1()
                                    .child(pill_badge(e.action.clone(), tokens.primary, tokens.primary_soft))
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(e.actor.clone()),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "{} {}",
                                                e.target.as_deref().unwrap_or(""),
                                                e.detail.as_deref().unwrap_or("")
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_XS))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(e.created_at.clone()),
                            )
                    })),
            )
    }
}

// ---------------------------------------------------------------------------
// 2. User Management Panel (`ManagementSection::Users`)
// ---------------------------------------------------------------------------

pub struct UserManagementPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    users: Vec<AppUserRecord>,
    username_input: Entity<InputState>,
    display_name_input: Entity<InputState>,
    password_input: Entity<InputState>,
    new_role: String, // ADMIN | OPERATOR | VIEWER
    reset_pass_input: Entity<InputState>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl UserManagementPanelView {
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
            users: Vec::new(),
            username_input: cx.new(|cx| InputState::new(window, cx).placeholder("用户名")),
            display_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("显示名称")),
            password_input: cx.new(|cx| InputState::new(window, cx).placeholder("初始密码（>=8位）").masked(true)),
            new_role: "OPERATOR".into(),
            reset_pass_input: cx.new(|cx| InputState::new(window, cx).placeholder("重置密码输入（>=8位）").masked(true)),
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.users = self.services.store.list_users().unwrap_or_default();
        cx.notify();
    }

    fn create_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let u = self.username_input.read(cx).value().trim().to_string();
        let d = self.display_name_input.read(cx).value().trim().to_string();
        let p = self.password_input.read(cx).value().to_string();
        let disp = if d.is_empty() { u.clone() } else { d };
        match self
            .services
            .store
            .create_local_user(&u, &disp, &p, &self.new_role)
        {
            Ok(rec) => {
                self.status_msg = Some((true, format!("已创建本地用户「{}」({})", rec.username, rec.role)));
                self.username_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.display_name_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.password_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.reload(cx);
            }
            Err(e) => {
                self.status_msg = Some((false, e.message));
                cx.notify();
            }
        }
    }
}

impl Render for UserManagementPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        div()
            .id("users-scroll")
            .size_full()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .p(px(12.0))
                            .rounded(ThemeTokens::radius_md())
                            .bg(ThemeTokens::color(tokens.surface_subtle))
                            .border_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().w(px(140.0)).child(Input::new(&self.username_input).xsmall()))
                                    .child(div().w(px(140.0)).child(Input::new(&self.display_name_input).xsmall()))
                                    .child(div().flex_1().child(Input::new(&self.password_input).xsmall()))
                                    .children(ALL_USER_ROLES.iter().copied().enumerate().map(|(i, r)| {
                                        let active = self.new_role == r;
                                        Button::new(("usr-role", i))
                                            .xsmall()
                                            .label(r)
                                            .when(active, |b| b.secondary())
                                            .when(!active, |b| b.ghost())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.new_role = r.into();
                                                cx.notify();
                                            }))
                                    }))
                                    .child(
                                        Button::new("usr-create")
                                            .primary()
                                            .xsmall()
                                            .icon(IconName::Plus)
                                            .label("新建用户")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_user(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_XS))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child("重置密码缓冲区："),
                                    )
                                    .child(div().w(px(220.0)).child(Input::new(&self.reset_pass_input).xsmall())),
                            ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        let c = if ok { tokens.success } else { tokens.danger };
                        d.child(
                            div()
                                .p(px(8.0))
                                .rounded(ThemeTokens::radius_sm())
                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(c))
                                .child(msg),
                        )
                    })
                    .child(if self.users.is_empty() {
                        PanelEmpty::render(IconName::Settings, "暂无系统用户记录（Desktop 模式默认免登录）", None, &tokens)
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .children(self.users.iter().map(|u| {
                                let uid = u.id;
                                let enabled = u.enabled;
                                let role = u.role.clone();
                                let role_en = role.clone();
                                let is_local = u.provider == "LOCAL";
                                let role_color = match u.role.as_str() {
                                    "ADMIN" => tokens.danger,
                                    "OPERATOR" => tokens.primary,
                                    _ => tokens.text_secondary,
                                };
                                div()
                                    .p(px(10.0))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(ThemeTokens::color(tokens.surface_subtle))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(pill_badge(u.provider.clone(), tokens.text_secondary, tokens.surface))
                                            .child(pill_badge(
                                                u.role.clone(),
                                                role_color,
                                                tokens.surface,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!("{} ({})", u.display_name, u.username)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(4.0))
                                            .children(ALL_USER_ROLES.iter().copied().map(|target_role| {
                                                let is_cur = role == target_role;
                                                Button::new(gpui_kit::SharedString::from(format!(
                                                    "usr-role-{uid}-{target_role}"
                                                )))
                                                .xsmall()
                                                .label(target_role)
                                                .when(is_cur, |b| b.secondary())
                                                .when(!is_cur, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !is_cur {
                                                        let _ = update_user_role_and_enabled(
                                                            &this.services.store,
                                                            uid,
                                                            target_role,
                                                            enabled,
                                                        );
                                                        this.reload(cx);
                                                    }
                                                }))
                                            }))
                                            .child(
                                                Button::new(("usr-toggle-en", uid as usize))
                                                    .xsmall()
                                                    .label(if enabled { "禁用" } else { "启用" })
                                                    .when(enabled, |b| b.warning())
                                                    .when(!enabled, |b| b.secondary())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = update_user_role_and_enabled(
                                                            &this.services.store, uid, &role_en, !enabled,
                                                        );
                                                        this.reload(cx);
                                                    })),
                                            )
                                            .when(is_local, |d| {
                                                d.child(
                                                    Button::new(("usr-reset-pw", uid as usize))
                                                        .secondary()
                                                        .xsmall()
                                                        .icon(IconName::Key)
                                                        .label("重置密码")
                                                        .on_click(cx.listener(move |this, _, window, cx| {
                                                            let np = this.reset_pass_input.read(cx).value().to_string();
                                                            match reset_local_user_password(&this.services.store, uid, &np) {
                                                                Ok(_) => {
                                                                    this.status_msg = Some((true, format!("已重置用户 #{uid} 密码")));
                                                                    this.reset_pass_input.update(cx, |i, cx| i.set_value("", window, cx));
                                                                }
                                                                Err(e) => this.status_msg = Some((false, e.message)),
                                                            }
                                                            cx.notify();
                                                        })),
                                                )
                                            }),
                                    )
                            }))
                            .into_any_element()
                    }),
            )
    }
}

// ---------------------------------------------------------------------------
// 3. Access Management Panel (`ManagementSection::Access`) + `AccessTokenModal`
// ---------------------------------------------------------------------------

/// Personal Access Token (`zql_pat_*`) modal for CLI/CI access.
pub struct AccessTokenModal {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    users: Vec<AppUserRecord>,
    selected_user_id: Option<i64>,
    tokens_list: Vec<AppAccessTokenRecord>,
    token_name_input: Entity<InputState>,
    expiry_days_input: Entity<InputState>,
    scope_selected: bool,
    scoped_conn_ids: HashSet<i64>,
    revealed_token: Option<String>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl AccessTokenModal {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            services,
            app_state,
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            users: Vec::new(),
            selected_user_id: None,
            tokens_list: Vec::new(),
            token_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("令牌名称，例如 ci-deploy")),
            expiry_days_input: cx.new(|cx| InputState::new(window, cx).placeholder("有效天数（留空永不过期）").default_value("90")),
            scope_selected: false,
            scoped_conn_ids: HashSet::new(),
            revealed_token: None,
            status_msg: None,
            _app_state_sub,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.revealed_token = None;
        self.status_msg = None;
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.users = self.services.store.list_users().unwrap_or_default();
        if self.selected_user_id.is_none() {
            self.selected_user_id = self.users.first().map(|u| u.id);
        }
        self.tokens_list = list_all_access_tokens(&self.services.store).unwrap_or_default();
        cx.notify();
    }

    fn create_pat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(uid) = self.selected_user_id else {
            self.status_msg = Some((false, "请先在「用户管理」中创建至少一个用户。".into()));
            cx.notify();
            return;
        };
        let name = self.token_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.status_msg = Some((false, "令牌名称不能为空。".into()));
            cx.notify();
            return;
        }
        let expires_at = self
            .expiry_days_input
            .read(cx)
            .value()
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|d| *d > 0)
            .map(|d| (Utc::now() + Duration::days(d)).to_rfc3339());
        let scope = if self.scope_selected { "SELECTED" } else { "ALL" };
        let ids: Vec<i64> = self.scoped_conn_ids.iter().copied().collect();

        match self.services.store.create_access_token(
            uid,
            &name,
            scope,
            &ids,
            expires_at.as_deref(),
        ) {
            Ok(created) => {
                self.revealed_token = Some(created.plaintext);
                self.token_name_input.update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg = Some((true, "已生成个人访问令牌 (zql_pat_*)，请立即复制保存！".into()));
                self.reload(cx);
            }
            Err(e) => {
                self.status_msg = Some((false, e.message));
                cx.notify();
            }
        }
    }
}

impl Render for AccessTokenModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            window.focus(&self.focus_handle, cx);
        }
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let revealed = self.revealed_token.clone();

        div()
            .id("pat-modal-backdrop")
            .absolute()
            .inset_0()
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CloseModal, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .bg(ThemeTokens::color_alpha(0x000000, 0.45))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                div()
                    .id("pat-modal-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .max_h(px(620.0))
                    .rounded(ThemeTokens::radius_lg())
                    .bg(ThemeTokens::color(tokens.surface_raised))
                    .border_1()
                    .border_color(ThemeTokens::color(tokens.border))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .px(px(16.0))
                            .py(px(12.0))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        Icon::new(IconName::Key)
                                            .size(px(16.0))
                                            .text_color(ThemeTokens::color(tokens.primary)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_LG))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("个人访问令牌 (PAT · zql_pat_*)"),
                                    ),
                            )
                            .child(
                                Button::new("pat-close-x")
                                    .ghost()
                                    .xsmall()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    .child(
                        div()
                            .id("pat-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(16.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .child(
                                        div().flex().items_center().gap(px(4.0)).flex_wrap().child(
                                            div()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.text_secondary))
                                                .child("归属用户："),
                                        )
                                        .children(self.users.iter().map(|u| {
                                            let uid = u.id;
                                            let active = self.selected_user_id == Some(uid);
                                            Button::new(("pat-usr", uid as usize))
                                                .xsmall()
                                                .label(u.username.clone())
                                                .when(active, |b| b.secondary())
                                                .when(!active, |b| b.ghost())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_user_id = Some(uid);
                                                    cx.notify();
                                                }))
                                        })),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(div().flex_1().child(Input::new(&self.token_name_input).xsmall()))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_XS))
                                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                                            .child("有效天数"),
                                                    )
                                                    .child(div().w(px(76.0)).child(Input::new(&self.expiry_days_input).xsmall())),
                                            )
                                            .child(
                                                Button::new("pat-scope-toggle")
                                                    .xsmall()
                                                    .label(if self.scope_selected { "指定连接" } else { "全部连接" })
                                                    .when(self.scope_selected, |b| b.secondary())
                                                    .when(!self.scope_selected, |b| b.ghost())
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.scope_selected = !this.scope_selected;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("pat-create-btn")
                                                    .primary()
                                                    .xsmall()
                                                    .icon(IconName::Plus)
                                                    .label("签发 PAT")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.create_pat(window, cx);
                                                    })),
                                            ),
                                    )
                                    .when(self.scope_selected, |d| {
                                        d.child(div().flex().flex_wrap().gap(px(4.0)).children(
                                            connections.into_iter().map(|c| {
                                                let cid = c.id;
                                                let sel = self.scoped_conn_ids.contains(&cid);
                                                Button::new(("pat-conn", cid as usize))
                                                    .xsmall()
                                                    .label(c.name)
                                                    .when(sel, |b| b.secondary())
                                                    .when(!sel, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if !this.scoped_conn_ids.remove(&cid) {
                                                            this.scoped_conn_ids.insert(cid);
                                                        }
                                                        cx.notify();
                                                    }))
                                            }),
                                        ))
                                    })
                                    .when_some(revealed, |d, plain| {
                                        let copy = plain.clone();
                                        d.child(
                                            div()
                                                .p(px(10.0))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(ThemeTokens::color_alpha(tokens.warning, 0.14))
                                                .border_1()
                                                .border_color(ThemeTokens::color(tokens.warning))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .truncate()
                                                        .child(plain),
                                                )
                                                .child(
                                                    Button::new("pat-copy")
                                                        .secondary()
                                                        .xsmall()
                                                        .icon(IconName::Copy)
                                                        .label("复制")
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                                copy.clone(),
                                                            ));
                                                        }),
                                                ),
                                        )
                                    })
                                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                        let c = if ok { tokens.success } else { tokens.danger };
                                        d.child(
                                            div()
                                                .p(px(6.0))
                                                .rounded(ThemeTokens::radius_sm())
                                                .bg(ThemeTokens::color_alpha(c, 0.12))
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(c))
                                                .child(msg),
                                        )
                                    })
                                    .children(self.tokens_list.iter().enumerate().map(|(i, t)| {
                                        let tid = t.id.clone();
                                        let revoked = t.revoked_at.is_some();
                                        div()
                                            .p(px(8.0))
                                            .rounded(ThemeTokens::radius_sm())
                                            .bg(ThemeTokens::color(tokens.surface_subtle))
                                            .border_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(tokens.text))
                                                            .child(t.name.clone()),
                                                    )
                                                    .child(pill_badge(t.connection_scope.clone(), tokens.primary, tokens.primary_soft))
                                                    .when(revoked, |d| {
                                                        d.child(pill_badge("已吊销", tokens.danger, tokens.surface))
                                                    }),
                                            )
                                            .child(
                                                Button::new(("pat-rev", i))
                                                    .danger()
                                                    .xsmall()
                                                    .label("吊销")
                                                    .disabled(revoked)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = this.services.store.revoke_access_token(&tid);
                                                        this.reload(cx);
                                                    })),
                                            )
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

pub struct AccessManagementPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    groups: Vec<AppUserGroupRecord>,
    users: Vec<AppUserRecord>,
    group_name_input: Entity<InputState>,
    group_desc_input: Entity<InputState>,
    selected_conn_id: Option<i64>,
    selected_grantee_is_group: bool,
    selected_grantee_id: Option<i64>,
    policy: Option<ConnectionAccessPolicyRecord>,
    grants: Vec<ConnectionAccessGrantRecord>,
    pat_modal: Entity<AccessTokenModal>,
    status_msg: Option<(bool, String)>,
    _app_state_sub: Subscription,
}

impl AccessManagementPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let active_cid = app_state.read(cx).active_connection_id;
        let pat_modal = cx.new(|cx| AccessTokenModal::new(services.clone(), app_state.clone(), window, cx));
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            groups: Vec::new(),
            users: Vec::new(),
            group_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("新用户组名称")),
            group_desc_input: cx.new(|cx| InputState::new(window, cx).placeholder("描述（可选）")),
            selected_conn_id: active_cid,
            selected_grantee_is_group: false,
            selected_grantee_id: None,
            policy: None,
            grants: Vec::new(),
            pat_modal,
            status_msg: None,
            _app_state_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.users = self.services.store.list_users().unwrap_or_default();
        self.groups = self.services.store.list_user_groups().unwrap_or_default();
        if self.selected_conn_id.is_none() {
            self.selected_conn_id = self
                .app_state
                .read(cx)
                .connections
                .first()
                .map(|c| c.id);
        }
        if self.selected_grantee_id.is_none() {
            self.selected_grantee_id = if self.selected_grantee_is_group {
                self.groups.first().map(|g| g.id)
            } else {
                self.users.first().map(|u| u.id)
            };
        }
        if let Some(cid) = self.selected_conn_id {
            self.policy = get_connection_access_policy(&self.services.store, cid)
                .ok()
                .flatten();
            self.grants =
                list_connection_access_grants(&self.services.store, cid).unwrap_or_default();
        }
        cx.notify();
    }

    fn apply_template(&mut self, tpl: &str, cx: &mut Context<Self>) {
        let (Some(cid), Some(gid)) = (self.selected_conn_id, self.selected_grantee_id) else {
            return;
        };
        let gtype = if self.selected_grantee_is_group { "GROUP" } else { "USER" };
        let wanted: HashSet<ConnectionPermission> =
            permission_template_grants(tpl).into_iter().collect();
        for &(perm, _) in ALL_CONNECTION_PERMISSIONS {
            if wanted.contains(&perm) {
                let _ = self
                    .services
                    .store
                    .grant_connection_permission(cid, gtype, gid, perm);
            } else {
                let _ = self
                    .services
                    .store
                    .revoke_connection_permission(cid, gtype, gid, perm);
            }
        }
        self.status_msg = Some((true, format!("已应用权限模板「{tpl}」")));
        self.reload(cx);
    }
}

impl Render for AccessManagementPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.connections.clone())
        };
        let access_mode = self
            .policy
            .as_ref()
            .map(|p| p.access_mode.as_str())
            .unwrap_or("OPEN");
        let gtype = if self.selected_grantee_is_group { "GROUP" } else { "USER" };

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("access-scroll")
                    .size_full()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("用户组、连接访问策略与个人访问令牌 (PAT)"),
                                    )
                                    .child(
                                        Button::new("acc-open-pat")
                                            .secondary()
                                            .xsmall()
                                            .icon(IconName::Key)
                                            .label("管理个人访问令牌 (PAT)")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pat_modal.update(cx, |m, cx| m.open(cx));
                                            })),
                                    ),
                            )
                            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                let c = if ok { tokens.success } else { tokens.danger };
                                d.child(
                                    div()
                                        .p(px(8.0))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color_alpha(c, 0.12))
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(c))
                                        .child(msg),
                                )
                            })
                            // User groups CRUD
                            .child(
                                div()
                                    .p(px(12.0))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(ThemeTokens::color(tokens.surface_subtle))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(format!("用户组管理 ({})", self.groups.len())),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(div().w(px(180.0)).child(Input::new(&self.group_name_input).xsmall()))
                                            .child(div().flex_1().child(Input::new(&self.group_desc_input).xsmall()))
                                            .child(
                                                Button::new("grp-create")
                                                    .primary()
                                                    .xsmall()
                                                    .icon(IconName::Plus)
                                                    .label("新建用户组")
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        let n = this.group_name_input.read(cx).value().trim().to_string();
                                                        let d = this.group_desc_input.read(cx).value().trim().to_string();
                                                        match this.services.store.create_user_group(
                                                            &n,
                                                            if d.is_empty() { None } else { Some(&d) },
                                                        ) {
                                                            Ok(_) => {
                                                                this.group_name_input.update(cx, |i, cx| i.set_value("", window, cx));
                                                                this.group_desc_input.update(cx, |i, cx| i.set_value("", window, cx));
                                                                this.reload(cx);
                                                            }
                                                            Err(e) => {
                                                                this.status_msg = Some((false, e.message));
                                                                cx.notify();
                                                            }
                                                        }
                                                    })),
                                            ),
                                    )
                                    .children(self.groups.iter().map(|g| {
                                        let gid = g.id;
                                        let members: HashSet<i64> =
                                            g.member_user_ids.iter().copied().collect();
                                        div()
                                            .p(px(8.0))
                                            .rounded(ThemeTokens::radius_sm())
                                            .bg(ThemeTokens::color(tokens.surface))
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
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                            .text_color(ThemeTokens::color(tokens.text))
                                                            .child(format!(
                                                                "{} ({} 成员)",
                                                                g.name,
                                                                g.member_user_ids.len()
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new(("grp-del", gid as usize))
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Trash)
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                let _ = delete_user_group(&this.services.store, gid);
                                                                this.reload(cx);
                                                            })),
                                                    ),
                                            )
                                            .child(div().flex().flex_wrap().gap(px(4.0)).children(
                                                self.users.iter().map(|u| {
                                                    let uid = u.id;
                                                    let is_mem = members.contains(&uid);
                                                    Button::new(gpui_kit::SharedString::from(format!("grp-{gid}-u-{uid}")))
                                                        .xsmall()
                                                        .label(u.username.clone())
                                                        .when(is_mem, |b| b.secondary())
                                                        .when(!is_mem, |b| b.ghost())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            if is_mem {
                                                                let _ = this.services.store.remove_user_from_group(gid, uid);
                                                            } else {
                                                                let _ = this.services.store.add_user_to_group(gid, uid);
                                                            }
                                                            this.reload(cx);
                                                        }))
                                                }),
                                            ))
                                    })),
                            )
                            // Per-connection access policy & 7-permission grant matrix
                            .child(
                                div()
                                    .p(px(12.0))
                                    .rounded(ThemeTokens::radius_md())
                                    .bg(ThemeTokens::color(tokens.surface_subtle))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child("连接级访问策略与 7 项细粒度权限矩阵"),
                                    )
                                    .child(
                                        div().flex().items_center().gap(px(4.0)).flex_wrap().children(
                                            connections.into_iter().map(|c| {
                                                let cid = c.id;
                                                let active = self.selected_conn_id == Some(cid);
                                                Button::new(("acc-conn", cid as usize))
                                                    .xsmall()
                                                    .label(c.name)
                                                    .when(active, |b| b.secondary())
                                                    .when(!active, |b| b.ghost())
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.selected_conn_id = Some(cid);
                                                        this.reload(cx);
                                                    }))
                                            }),
                                        ),
                                    )
                                    .when_some(self.selected_conn_id, |d, cid| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_XS))
                                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                                        .child("访问模式："),
                                                )
                                                .child(
                                                    Button::new("acc-mode-open")
                                                        .xsmall()
                                                        .label("OPEN（开放）")
                                                        .when(access_mode == "OPEN", |b| b.secondary())
                                                        .when(access_mode != "OPEN", |b| b.ghost())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            let _ = this.services.store.set_connection_access_policy(cid, "OPEN", None);
                                                            this.reload(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("acc-mode-rest")
                                                        .xsmall()
                                                        .label("RESTRICTED（受控授权）")
                                                        .when(access_mode == "RESTRICTED", |b| b.warning())
                                                        .when(access_mode != "RESTRICTED", |b| b.ghost())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            let _ = this.services.store.set_connection_access_policy(cid, "RESTRICTED", None);
                                                            this.reload(cx);
                                                        })),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .flex_wrap()
                                                .child(
                                                    Button::new("acc-gt-user")
                                                        .xsmall()
                                                        .label("按用户授权")
                                                        .when(!self.selected_grantee_is_group, |b| b.secondary())
                                                        .when(self.selected_grantee_is_group, |b| b.ghost())
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected_grantee_is_group = false;
                                                            this.selected_grantee_id = this.users.first().map(|u| u.id);
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("acc-gt-grp")
                                                        .xsmall()
                                                        .label("按用户组授权")
                                                        .when(self.selected_grantee_is_group, |b| b.secondary())
                                                        .when(!self.selected_grantee_is_group, |b| b.ghost())
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected_grantee_is_group = true;
                                                            this.selected_grantee_id = this.groups.first().map(|g| g.id);
                                                            cx.notify();
                                                        })),
                                                )
                                                .children(if self.selected_grantee_is_group {
                                                    self.groups
                                                        .iter()
                                                        .map(|g| (g.id, g.name.clone()))
                                                        .collect::<Vec<_>>()
                                                } else {
                                                    self.users
                                                        .iter()
                                                        .map(|u| (u.id, u.username.clone()))
                                                        .collect::<Vec<_>>()
                                                }
                                                .into_iter()
                                                .map(|(gid, name)| {
                                                    let active = self.selected_grantee_id == Some(gid);
                                                    Button::new(("acc-gid", gid as usize))
                                                        .xsmall()
                                                        .label(name)
                                                        .when(active, |b| b.secondary())
                                                        .when(!active, |b| b.ghost())
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.selected_grantee_id = Some(gid);
                                                            cx.notify();
                                                        }))
                                                })),
                                        )
                                        .when_some(self.selected_grantee_id, |d2, gid| {
                                            d2.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_XS))
                                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                                            .child("权限模板预设："),
                                                    )
                                                    .child(
                                                        Button::new("acc-tpl-ro")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("只读查询")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.apply_template("readonly", cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("acc-tpl-dev")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("开发读写")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.apply_template("dev", cx);
                                                            })),
                                                    )
                                                    .child(
                                                        Button::new("acc-tpl-full")
                                                            .ghost()
                                                            .xsmall()
                                                            .label("完整管理")
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.apply_template("full", cx);
                                                            })),
                                                    ),
                                            )
                                            .child(div().flex().flex_wrap().gap(px(6.0)).children(
                                                ALL_CONNECTION_PERMISSIONS.iter().enumerate().map(
                                                    |(i, &(perm, lbl))| {
                                                        let granted = self.grants.iter().any(|g| {
                                                            g.grantee_type == gtype
                                                                && g.grantee_id == gid
                                                                && g.permission == perm
                                                        });
                                                        Button::new(("acc-perm", i))
                                                            .xsmall()
                                                            .label(lbl)
                                                            .when(granted, |b| b.secondary())
                                                            .when(!granted, |b| b.ghost())
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                if granted {
                                                                    let _ = this.services.store.revoke_connection_permission(cid, gtype, gid, perm);
                                                                } else {
                                                                    let _ = this.services.store.grant_connection_permission(cid, gtype, gid, perm);
                                                                }
                                                                this.reload(cx);
                                                            }))
                                                    },
                                                ),
                                            ))
                                        })
                                    }),
                            ),
                    ),
            )
            .child(self.pat_modal.clone())
    }
}

trait GovWhenExt: Sized {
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

impl GovWhenExt for gpui_kit::Div {}
impl GovWhenExt for Button {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_templates_cover_all_7_granular_permissions() {
        assert_eq!(ALL_CONNECTION_PERMISSIONS.len(), 7);
        assert_eq!(permission_template_grants("readonly").len(), 2);
        assert_eq!(permission_template_grants("dev").len(), 4);
        assert_eq!(permission_template_grants("full").len(), 7);
    }

    #[test]
    fn parses_date_filters_for_audit_queries() {
        let start = parse_date_to_ms("2026-01-15", false).unwrap();
        let end = parse_date_to_ms("2026-01-15", true).unwrap();
        assert!(end > start);
        assert_eq!(parse_date_to_ms("", false), None);
    }

    #[test]
    fn user_roles_include_viewer_operator_and_admin() {
        assert_eq!(ALL_USER_ROLES, &["VIEWER", "OPERATOR", "ADMIN"]);
    }
}
