use crate::runtime::{
    delete_user_group, get_connection_access_policy, list_all_access_tokens,
    list_connection_access_grants, reset_local_user_password, run_on_tokio,
    update_user_role_and_enabled, update_weak,
};
use crate::style::{
    action_bar, callout_box, centered_content, control_well_bg, field_label, flat_row, form_cell,
    form_row, form_section, group_header, labeled_field, list_row, mono_code_pill, neutral_pill,
    panel_toolbar, section_card, settings_card, soft_pill, subtle_card,
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
    },
    div, px,
};
use std::collections::HashSet;
use std::sync::Arc;
use zql_core::{AuditLogEntry, ConnectionPermission, Environment};
use zql_ops::AppServices;
use zql_store::{
    AppAccessTokenRecord, AppUserGroupRecord, AppUserRecord, AuditChainStatus,
    AuditChainVerification, AuditLogQuery, AuditWebhookService, ConnectionAccessGrantRecord,
    ConnectionAccessPolicyRecord,
};
use zql_ui_shell::{
    AppState, FONT_LG, FONT_MD, FONT_MONO, FONT_SM, ICON_LG, ICON_MD, ICON_SM, MODAL_FORM_WIDTH,
    OVERLAY_WORKSPACE_PRIORITY, ROW_LIST_TWO_LINE, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, animate_modal_card, connection_avatar,
    connection_env_badge, inline_feedback_banner, readonly_badge, segmented_text_item,
    segmented_trough, shortcuts::CloseModal, window_overlay,
};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditActionRiskTier {
    GuardBlocked,
    DdlOrDestructive,
    DmlMutation,
    SecurityBaseline,
    ReadOnlyOrMeta,
}

/// 5-tier audit action risk classifier (specifically isolating `ExecutionGuard` blocks & denials).
pub fn classify_audit_action_risk(action: &str) -> AuditActionRiskTier {
    let up = action.trim().to_ascii_uppercase();
    if up.contains("GUARD")
        || up.contains("BLOCK")
        || up.contains("INTERCEPT")
        || up.contains("UNSCOPED")
        || up.contains("READONLY")
        || up.contains("DENIED")
        || up.contains("REJECT")
        || up.contains("FAIL")
        || up.contains("UNAUTHORIZED")
        || up.contains("INVALID")
    {
        AuditActionRiskTier::GuardBlocked
    } else if up.contains("DROP")
        || up.contains("TRUNCATE")
        || up.contains("ALTER")
        || up.contains("DDL")
        || up.contains("RESTORE")
        || up.contains("MIGRAT")
        || up.contains("REVOKE")
        || up.contains("KILL")
        || up.contains("DELETE_CONN")
        || up.contains("CONNECTION_DELETE")
    {
        AuditActionRiskTier::DdlOrDestructive
    } else if up.contains("UPDATE")
        || up.contains("INSERT")
        || up.contains("DELETE")
        || up.contains("WRITE")
        || up.contains("IMPORT")
        || up.contains("TRANSFER")
        || up.contains("PROD")
    {
        AuditActionRiskTier::DmlMutation
    } else if up.contains("VERIFY")
        || up.contains("BACKUP")
        || up.contains("SNAPSHOT")
        || up.contains("CREATE")
        || up.contains("GRANT")
    {
        AuditActionRiskTier::SecurityBaseline
    } else {
        AuditActionRiskTier::ReadOnlyOrMeta
    }
}

fn audit_action_style(action: &str, tokens: &ThemeTokens) -> (u32, bool) {
    match classify_audit_action_risk(action) {
        AuditActionRiskTier::GuardBlocked => (tokens.danger, true),
        AuditActionRiskTier::DdlOrDestructive => (tokens.object_trigger, false),
        AuditActionRiskTier::DmlMutation => (tokens.warning, false),
        AuditActionRiskTier::SecurityBaseline => (tokens.success, false),
        AuditActionRiskTier::ReadOnlyOrMeta => (tokens.env_test, false),
    }
}

fn audit_channel_badge(entry: &AuditLogEntry, tokens: &ThemeTokens) -> gpui_kit::Div {
    let actor_low = entry.actor.to_ascii_lowercase();
    let ua_low = entry
        .user_agent
        .as_deref()
        .unwrap_or("")
        .to_ascii_lowercase();
    if actor_low.contains("mcp") || ua_low.contains("mcp") {
        soft_pill("MCP", tokens.object_routine, tokens)
    } else if actor_low.contains("cli") || actor_low.contains("pat") || ua_low.contains("zql-cli")
    {
        soft_pill("CLI / PAT", tokens.object_matview, tokens)
    } else {
        neutral_pill("DESKTOP", tokens)
    }
}

/// 4-tier RBAC role accent (`ADMIN` crimson / `OPERATOR` cobalt / `ANALYST` teal / `VIEWER` indigo-violet).
pub fn user_role_accent(role: &str, tokens: &ThemeTokens) -> u32 {
    match role.trim().to_ascii_uppercase().as_str() {
        "ADMIN" => tokens.danger,
        "OPERATOR" => tokens.primary,
        "ANALYST" => tokens.object_matview,
        _ => tokens.readonly_accent,
    }
}

fn permission_risk_accent(perm: ConnectionPermission, tokens: &ThemeTokens) -> u32 {
    match perm {
        ConnectionPermission::ViewMetadata | ConnectionPermission::Query => tokens.success,
        ConnectionPermission::DataWrite | ConnectionPermission::Export => tokens.warning,
        ConnectionPermission::Ddl
        | ConnectionPermission::BackupRestore
        | ConnectionPermission::ConnectionAdmin => tokens.danger,
    }
}

/// Evaluate PAT (`zql_pat_*`) lifecycle status `(label, optional_accent, is_inactive)`.
pub fn pat_lifecycle_spec(
    revoked_at: Option<&str>,
    expires_at: Option<&str>,
    now: DateTime<Utc>,
    tokens: &ThemeTokens,
) -> (&'static str, Option<u32>, bool) {
    if revoked_at.is_some_and(|s| !s.trim().is_empty()) {
        return ("已吊销", Some(tokens.danger), true);
    }
    if let Some(exp_str) = expires_at.filter(|s| !s.trim().is_empty())
        && let Ok(exp_dt) = DateTime::parse_from_rfc3339(exp_str)
    {
        let exp_utc = exp_dt.with_timezone(&Utc);
        if exp_utc <= now {
            return ("已过期", Some(tokens.danger), true);
        }
        if exp_utc <= now + Duration::days(7) {
            return ("7天内到期", Some(tokens.warning), false);
        }
        return ("有效", Some(tokens.success), false);
    }
    ("长期有效", None, false)
}

fn gov_empty_block(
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
    webhook_open: bool,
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
            actor_input: cx.new(|cx| InputState::new(window, cx).placeholder("操作人")),
            action_input: cx.new(|cx| InputState::new(window, cx).placeholder("动作码")),
            conn_id_input: cx.new(|cx| InputState::new(window, cx).placeholder("连接 ID")),
            keyword_input: cx.new(|cx| InputState::new(window, cx).placeholder("关键字检索...")),
            from_date_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("起始 YYYY-MM-DD")),
            to_date_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("截止 YYYY-MM-DD")),
            webhook_open: false,
            webhook_url_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://hooks.example.com/zql-audit")
            }),
            webhook_secret_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("HMAC 签名密钥（可选）")
                    .masked(true)
            }),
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
                    req = req.header("X-ZQL-Signature", sig);
                }
                let resp = req
                    .body(body)
                    .send()
                    .await
                    .map_err(|e| format!("Webhook POST 请求失败：{}", e.without_url()))?;
                let status = resp.status();
                if status.is_success() {
                    Ok(format!("Webhook 测试 Ping 成功（HTTP {}）", status.as_u16()))
                } else {
                    Err(format!(
                        "Webhook 返回非成功状态码（HTTP {}）",
                        status.as_u16()
                    ))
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
        let default_dir = self.app_state.read(cx).default_export_dir();
        let rx = cx.prompt_for_new_path(&default_dir, Some("zql-audit-log.csv"));
        let q = self.build_query(cx, Some(10_000));
        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let res = run_on_tokio(async move {
                let csv_text = services.store.export_audit_logs_csv(&q)?;
                if let Some(parent) = path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
                tokio::fs::write(&path, csv_text.as_bytes())
                    .await
                    .map_err(|e| zql_core::ZqlError::internal(e.to_string()))?;
                Ok::<_, zql_core::ZqlError>(path)
            })
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                match res {
                    Ok(p) => {
                        let path_str = p.display().to_string();
                        let msg = format!("已导出审计 CSV（单次上限 10,000 行）→ {path_str}");
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.remember_export_dir(&p, cx);
                            s.push_notification(
                                zql_ui_shell::NotificationKind::Success,
                                "导出审计日志",
                                msg,
                                Some(path_str),
                                cx,
                            );
                        });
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
        let mono_font = cx.theme().mono_font_family.clone();
        let selected_id = self.selected_entry.as_ref().map(|e| e.id);
        let entry_count = self.entries.len();

        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            // Grouped sub-category card: SHA-256 hash chain verification, filter controls & webhook test
            .child(
                settings_card(&tokens)
                    .py(px(SPACE_MD))
                    .gap(px(SPACE_MD))
                    .flex_shrink_0()
                    .child(
                        panel_toolbar()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .min_w_0()
                                    .flex_wrap()
                                    .child(neutral_pill(format!("共 {entry_count} 条记录"), &tokens))
                                    .child(
                                        Button::new("audit-verify-chain")
                                            .outline()
                                            .small()
                                            .icon(IconName::CircleCheck)
                                            .label("SHA-256 哈希链校验")
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.verify_chain(window, cx);
                                            })),
                                    )
                                    .when(self.verification.is_none(), |d| {
                                        d.child(neutral_pill(
                                            "11 字段 SHA-256 链式防篡改保护中",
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
                                    .child(
                                        Button::new("audit-webhook-toggle")
                                            .small()
                                            .when(self.webhook_open, |b| b.secondary())
                                            .when(!self.webhook_open, |b| b.ghost())
                                            .label("告警 Webhook 测试")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.webhook_open = !this.webhook_open;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-export-csv")
                                            .outline()
                                            .small()
                                            .icon(IconName::Download)
                                            .label("导出 CSV")
                                            .tooltip("按当前筛选条件导出 CSV（单次上限 10,000 行）")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.export_csv(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-search")
                                            .primary()
                                            .small()
                                            .icon(IconName::Search)
                                            .label("查询日志")
                                            .on_click(cx.listener(|this, _, _, cx| this.query(cx))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .pt(px(SPACE_SM))
                            .border_t_1()
                            .border_color(ThemeTokens::color(tokens.border))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .child(Input::new(&self.keyword_input).small().cleanable(true)),
                            )
                            .child(
                                div()
                                    .w(px(108.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.actor_input).small().cleanable(true)),
                            )
                            .child(
                                div()
                                    .w(px(124.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.action_input).small().cleanable(true)),
                            )
                            .child(
                                div()
                                    .w(px(84.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.conn_id_input).small().cleanable(true)),
                            )
                            .child(
                                div()
                                    .w(px(152.0))
                                    .flex_shrink_0()
                                    .child(
                                        Input::new(&self.from_date_input).small().cleanable(true),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(152.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.to_date_input).small().cleanable(true)),
                            ),
                    )
                    .when(self.webhook_open, |d| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex_shrink_0()
                                .pt(px(SPACE_MD))
                                .border_t_1()
                                .border_color(ThemeTokens::color(tokens.border))
                                .flex()
                                .items_end()
                                .gap(px(SPACE_MD))
                                .child(labeled_field(
                                    "告警 Webhook URL",
                                    Input::new(&self.webhook_url_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(div().w(px(220.0)).flex_shrink_0().child(labeled_field(
                                    "HMAC Secret（可选）",
                                    Input::new(&self.webhook_secret_input).into_any_element(),
                                    None,
                                    &tokens,
                                )))
                                .child(
                                    Button::new("audit-webhook-ping")
                                        .secondary()
                                        .label("发送测试 Ping")
                                        .loading(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.test_webhook_ping(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .when_some(self.verification.clone(), |d, v| {
                let (label, color, is_invalid) = match v.status {
                    AuditChainStatus::Valid => (
                        "VERIFIED · SHA-256 防篡改链完整",
                        tokens.success,
                        false,
                    ),
                    AuditChainStatus::Partial => (
                        "PARTIAL · 含未入链历史记录",
                        tokens.warning,
                        false,
                    ),
                    AuditChainStatus::Invalid => (
                        "TAMPER ALERT · 检测到篡改或断链",
                        tokens.danger,
                        true,
                    ),
                };
                let head_short = v
                    .anchor_hash
                    .as_deref()
                    .map(|h| format!("Head:{}", &h[..h.len().min(14)]))
                    .unwrap_or_else(|| "Head:空链".into());
                let first_bad = v.first_invalid_id;
                let mut box_el = callout_box(color);
                if is_invalid {
                    box_el = box_el
                        .border_l_2()
                        .border_color(ThemeTokens::color(tokens.danger));
                }
                d.child(
                    div().flex_shrink_0().child(
                        box_el.child(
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
                                        .flex_wrap()
                                        .child(
                                            Icon::new(if is_invalid {
                                                IconName::TriangleAlert
                                            } else {
                                                IconName::CircleCheck
                                            })
                                            .size(px(ICON_SM))
                                            .text_color(ThemeTokens::color(color)),
                                        )
                                        .child(soft_pill(label, color, &tokens))
                                        .child(mono_code_pill(head_short, &tokens))
                                        .child(
                                            div()
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "已验 {} 条 · 未入链 {} 条 · {}",
                                                    v.checked_count, v.unchained_count, v.message
                                                )),
                                        ),
                                )
                                .when_some(first_bad, |d2, bad_id| {
                                    d2.child(
                                        Button::new("audit-jump-invalid")
                                            .danger()
                                            .small()
                                            .label(format!("定位异常 #{bad_id}"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(found) = this
                                                    .entries
                                                    .iter()
                                                    .find(|e| e.id == bad_id)
                                                    .cloned()
                                                {
                                                    this.selected_entry = Some(found);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                }),
                        ),
                    ),
                )
            })
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(div().flex_shrink_0().child(inline_feedback_banner(ok, msg, &tokens)))
            })
            // Selected entry detail card (11-field SHA-256 chain detail + prev_hash -> event_hash)
            .when_some(self.selected_entry.clone(), |d, sel| {
                let prev_full = sel
                    .prev_hash
                    .clone()
                    .unwrap_or_else(|| "GENESIS (0x00…00)".into());
                let hash_full = sel.event_hash.clone().unwrap_or_else(|| "未入链".into());
                let hash_copy = hash_full.clone();
                let (sel_color, _) = audit_action_style(&sel.action, &tokens);
                let chan_pill = audit_channel_badge(&sel, &tokens);
                d.child(
                    div().flex_shrink_0().child(
                        subtle_card(&tokens)
                            .p(px(SPACE_LG))
                            .gap(px(SPACE_SM))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .overflow_hidden()
                                            .child(mono_code_pill(format!("#{}", sel.id), &tokens))
                                            .child(soft_pill(
                                                sel.action.clone(),
                                                sel_color,
                                                &tokens,
                                            ))
                                            .child(chan_pill)
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!(
                                                        "{} · {}",
                                                        sel.actor, sel.created_at
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .flex_shrink_0()
                                            .when(sel.event_hash.is_some(), |d2| {
                                                d2.child(
                                                    Button::new("audit-copy-hash")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::Copy)
                                                        .label("复制哈希")
                                                        .on_click(move |_, _, cx| {
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(
                                                                    hash_copy.clone(),
                                                                ),
                                                            );
                                                        }),
                                                )
                                            })
                                            .child(
                                                Button::new("audit-close-sel")
                                                    .ghost()
                                                    .small()
                                                    .label("收起")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.selected_entry = None;
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!(
                                        "目标：{} · 连接 ID：{} · 来源地址：{} · RequestID：{} · 详情：{}",
                                        sel.target.as_deref().unwrap_or("-"),
                                        sel.connection_id
                                            .map(|c| c.to_string())
                                            .unwrap_or_else(|| "-".into()),
                                        sel.remote_address.as_deref().unwrap_or("in-process"),
                                        sel.request_id.as_deref().unwrap_or("-"),
                                        sel.detail.as_deref().unwrap_or("-")
                                    )),
                            )
                            .child(
                                div()
                                    .px(px(SPACE_MD))
                                    .py(px(SPACE_XS))
                                    .rounded(ThemeTokens::radius_sm())
                                    .bg(control_well_bg(&tokens))
                                    .border_1()
                                    .border_color(ThemeTokens::color(tokens.border))
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .flex_shrink_0()
                                            .child("prevHash"),
                                    )
                                    .child(mono_code_pill(
                                        prev_full[..prev_full.len().min(20)].to_string(),
                                        &tokens,
                                    ))
                                    .child(
                                        Icon::new(IconName::ArrowRight)
                                            .size(px(ICON_SM))
                                            .flex_shrink_0()
                                            .text_color(ThemeTokens::color(tokens.success)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_muted))
                                            .flex_shrink_0()
                                            .child("eventHash"),
                                    )
                                    .child(mono_code_pill(hash_full, &tokens)),
                            ),
                    ),
                )
            })
            // Scrollable Audit Log List (or centered empty state)
            .child(
                div()
                    .id("audit-scroll")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(if self.entries.is_empty() {
                        gov_empty_block(
                            IconName::FileText,
                            "暂无匹配的审计日志记录",
                            "所有数据库连接管理、SQL 执行、备份恢复与 MCP 调用均会自动写入防篡改哈希链",
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        div()
                            .pb(px(SPACE_2XL))
                            .child(
                                section_card(&tokens)
                                    .gap(px(0.0))
                                    .children(self.entries.iter().map(|e| {
                                let e_sel = e.clone();
                                let is_selected = selected_id == Some(e.id);
                                let (action_color, is_guard_blocked) =
                                    audit_action_style(&e.action, &tokens);
                                let chan_badge = audit_channel_badge(e, &tokens);
                                let mono1 = mono_font.clone();
                                let hash_pill = match e.event_hash.as_deref() {
                                    Some(h) if !h.is_empty() => {
                                        mono_code_pill(format!("⛓ #{}", &h[..h.len().min(10)]), &tokens)
                                    }
                                    _ => soft_pill("未入链", tokens.warning, &tokens),
                                };
                                let target_txt = e.target.as_deref().unwrap_or("-");
                                let detail_txt = e.detail.as_deref().unwrap_or("无附加详情");

                                list_row(("audit-row", e.id as usize), is_selected, &tokens)
                                    .relative()
                                    .min_h(px(ROW_LIST_TWO_LINE))
                                    .when(is_guard_blocked && !is_selected, |r| {
                                        r.bg(ThemeTokens::color_alpha(tokens.danger, 0.05))
                                    })
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.selected_entry = Some(e_sel.clone());
                                            cx.notify();
                                        }),
                                    )
                                    .when(is_guard_blocked, |r| {
                                        r.child(
                                            div()
                                                .absolute()
                                                .left(px(1.5))
                                                .top(px(6.0))
                                                .bottom(px(6.0))
                                                .w(px(2.5))
                                                .rounded(px(2.0))
                                                .bg(ThemeTokens::color(tokens.danger)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(SPACE_XS))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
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
                                                            .child(
                                                                div()
                                                                    .font_family(mono1)
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_muted,
                                                                    ))
                                                                    .flex_shrink_0()
                                                                    .child(format!("#{}", e.id)),
                                                            )
                                                            .child(soft_pill(
                                                                e.action.clone(),
                                                                action_color,
                                                                &tokens,
                                                            ))
                                                            .child(chan_badge)
                                                            .child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .text_size(px(FONT_MD))
                                                                    .font_weight(
                                                                        gpui_kit::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text,
                                                                    ))
                                                                    .child(e.actor.clone()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .flex_1()
                                                                    .truncate()
                                                                    .text_size(px(FONT_SM))
                                                                    .text_color(ThemeTokens::color(
                                                                        tokens.text_secondary,
                                                                    ))
                                                                    .child(format!(
                                                                        "目标：{target_txt}"
                                                                    )),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_muted,
                                                            ))
                                                            .child(e.created_at.clone()),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(SPACE_MD))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .truncate()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                if is_guard_blocked {
                                                                    tokens.danger
                                                                } else {
                                                                    tokens.text_secondary
                                                                },
                                                            ))
                                                            .child(detail_txt.to_string()),
                                                    )
                                                    .child(hash_pill),
                                            ),
                                    )
                            })),
                            )
                            .into_any_element()
                    }),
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
            username_input: cx.new(|cx| InputState::new(window, cx).placeholder("登录用户名")),
            display_name_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("显示名称（可选）")),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("初始密码（至少 8 位）")
                    .masked(true)
            }),
            new_role: "OPERATOR".into(),
            reset_pass_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("输入新密码（至少 8 位）后点击用户行「重置密码」")
                    .masked(true)
            }),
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
                self.status_msg = Some((
                    true,
                    format!("已创建本地用户「{}」({})", rec.username, rec.role),
                ));
                self.username_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.display_name_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.password_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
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
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                centered_content()
                    .child(
                        panel_toolbar()
                            .pb(px(SPACE_MD))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                    .child(format!("共 {} 位本地或 SSO 用户", self.users.len())),
                            )
                            .child(
                                Button::new("usr-create")
                                    .primary()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("新建本地用户")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_user(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        form_section("新建用户配置", None, &tokens)
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "用户名 *",
                                        Input::new(&self.username_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "显示名称",
                                        Input::new(&self.display_name_input).into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            )
                            .child(
                                form_row()
                                    .child(labeled_field(
                                        "初始密码 *",
                                        Input::new(&self.password_input).into_any_element(),
                                        None,
                                        &tokens,
                                    ))
                                    .child(labeled_field(
                                        "系统角色",
                                        segmented_trough(&tokens)
                                            .w_full()
                                            .children(
                                                ALL_USER_ROLES.iter().copied().enumerate().map(
                                                    |(i, r)| {
                                                        let active = self.new_role == r;
                                                        segmented_text_item(
                                                            ("usr-role", i),
                                                            r,
                                                            active,
                                                            r == "ADMIN",
                                                            &tokens,
                                                        )
                                                        .flex_1()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.new_role = r.into();
                                                                cx.notify();
                                                            },
                                                        ))
                                                    },
                                                ),
                                            )
                                            .into_any_element(),
                                        None,
                                        &tokens,
                                    )),
                            ),
                    )
                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                        d.child(inline_feedback_banner(ok, msg, &tokens))
                    })
                    .child(if self.users.is_empty() {
                        gov_empty_block(
                            IconName::Settings,
                            "暂无系统用户记录",
                            "桌面单机模式默认免登录运行；创建用户后可用于多角色访问控制与 PAT 签发",
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        section_card(&tokens)
                            .child(group_header(
                                format!("用户列表 ({})", self.users.len()),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(labeled_field(
                                "密码重置输入区（填写后点击对应本地用户的「重置密码」）",
                                Input::new(&self.reset_pass_input).into_any_element(),
                                None,
                                &tokens,
                            ))
                            .children(self.users.iter().map(|u| {
                                let uid = u.id;
                                let enabled = u.enabled;
                                let role = u.role.clone();
                                let role_en = role.clone();
                                let is_local = u.provider == "LOCAL";
                                let role_color = user_role_accent(&u.role, &tokens);
                                let ent_role = cx.entity().clone();
                                let cur_role_menu = role.clone();
                                list_row(("usr-row", uid as usize), false, &tokens)
                                    .when(!enabled, |r| r.opacity(0.62))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_SM))
                                            .min_w_0()
                                            .flex_1()
                                            .child(neutral_pill(u.provider.clone(), &tokens))
                                            .child(soft_pill(u.role.clone(), role_color, &tokens))
                                            .when(!enabled, |d| {
                                                d.child(neutral_pill("已禁用", &tokens))
                                            })
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(format!(
                                                        "{} ({})",
                                                        u.display_name, u.username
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
                                                Button::new(("usr-role-menu", uid as usize))
                                                    .outline()
                                                    .small()
                                                    .label(format!("角色: {role}"))
                                                    .dropdown_caret(true)
                                                    .dropdown_menu(
                                                        move |mut menu: PopupMenu, _, _| {
                                                            for &target_role in ALL_USER_ROLES {
                                                                let is_cur =
                                                                    cur_role_menu == target_role;
                                                                let ent = ent_role.clone();
                                                                menu = menu.item(
                                                                    PopupMenuItem::new(target_role)
                                                                        .checked(is_cur)
                                                                        .on_click(
                                                                            move |_, _, cx| {
                                                                                if !is_cur {
                                                                                    ent.update(
                                                                                        cx,
                                                                                        |this, cx| {
                                                                                            let _ = update_user_role_and_enabled(
                                                                                                &this.services.store,
                                                                                                uid,
                                                                                                target_role,
                                                                                                enabled,
                                                                                            );
                                                                                            this.reload(cx);
                                                                                        },
                                                                                    );
                                                                                }
                                                                            },
                                                                        ),
                                                                );
                                                            }
                                                            menu
                                                        },
                                                    ),
                                            )
                                            .child(
                                                Button::new(("usr-toggle-en", uid as usize))
                                                    .ghost()
                                                    .small()
                                                    .label(if enabled { "禁用" } else { "启用" })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = update_user_role_and_enabled(
                                                            &this.services.store,
                                                            uid,
                                                            &role_en,
                                                            !enabled,
                                                        );
                                                        this.reload(cx);
                                                    })),
                                            )
                                            .when(is_local, |d| {
                                                d.child(
                                                    Button::new(("usr-reset-pw", uid as usize))
                                                        .secondary()
                                                        .small()
                                                        .icon(IconName::Key)
                                                        .label("重置密码")
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                let np = this
                                                                    .reset_pass_input
                                                                    .read(cx)
                                                                    .value()
                                                                    .to_string();
                                                                match reset_local_user_password(
                                                                    &this.services.store,
                                                                    uid,
                                                                    &np,
                                                                ) {
                                                                    Ok(_) => {
                                                                        this.status_msg = Some((
                                                                            true,
                                                                            format!(
                                                                                "已重置用户 #{uid} 密码"
                                                                            ),
                                                                        ));
                                                                        this.reset_pass_input
                                                                            .update(
                                                                                cx,
                                                                                |i, cx| {
                                                                                    i.set_value(
                                                                                        "", window,
                                                                                        cx,
                                                                                    )
                                                                                },
                                                                            );
                                                                    }
                                                                    Err(e) => {
                                                                        this.status_msg = Some((
                                                                            false, e.message,
                                                                        ))
                                                                    }
                                                                }
                                                                cx.notify();
                                                            },
                                                        )),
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
            token_name_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("例如 ci-deploy")),
            expiry_days_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("留空永不过期")
                    .default_value("90")
            }),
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
                self.token_name_input
                    .update(cx, |i, cx| i.set_value("", window, cx));
                self.status_msg =
                    Some((true, "已生成个人访问令牌 (zql_pat_*)，请立即复制保存！".into()));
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
        let mono_font = cx.theme().mono_font_family.clone();
        let revealed = self.revealed_token.clone();
        let selected_user_name = self
            .selected_user_id
            .and_then(|uid| self.users.iter().find(|u| u.id == uid))
            .map(|u| format!("{} ({})", u.display_name, u.username))
            .unwrap_or_else(|| "请选择归属用户".to_string());
        let users_menu = self.users.clone();
        let sel_uid = self.selected_user_id;
        let entity = cx.entity().clone();

        let backdrop = div()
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
            .bg(tokens.overlay_scrim())
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
            .child(animate_modal_card(
                "pat-modal-anim",
                div()
                    .id("pat-modal-card")
                    .w(px(MODAL_FORM_WIDTH))
                    .max_h(px(640.0))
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
                    // Modal header
                    .child(
                        div()
                            .px(px(SPACE_XL))
                            .py(px(SPACE_LG))
                            .border_b_1()
                            .border_color(ThemeTokens::color(tokens.border_subtle))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        Icon::new(IconName::Key)
                                            .size(px(ICON_MD))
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
                                    .small()
                                    .icon(ComponentIconName::Close)
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                            ),
                    )
                    // Scrollable modal body (two-column CONTROL_MD grid)
                    .child(
                        div()
                            .id("pat-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(SPACE_XL))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_LG))
                                    .child(
                                        form_row()
                                            .child(labeled_field(
                                                "归属用户 *",
                                                Button::new("pat-user-select")
                                                    .outline()
                                                    .w_full()
                                                    .dropdown_caret(true)
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .text_color(ThemeTokens::color(
                                                                if sel_uid.is_some() {
                                                                    tokens.text
                                                                } else {
                                                                    tokens.text_muted
                                                                },
                                                            ))
                                                            .child(selected_user_name),
                                                    )
                                                    .dropdown_menu(
                                                        move |mut menu: PopupMenu, _, _| {
                                                            menu = menu
                                                                .min_w(px(220.0))
                                                                .max_h(px(260.0))
                                                                .scrollable(true);
                                                            if users_menu.is_empty() {
                                                                menu = menu.item(
                                                                    PopupMenuItem::new("暂无用户")
                                                                        .disabled(true),
                                                                );
                                                            } else {
                                                                for u in &users_menu {
                                                                    let uid = u.id;
                                                                    let ent = entity.clone();
                                                                    menu = menu.item(
                                                                        PopupMenuItem::new(
                                                                            format!(
                                                                                "{} ({})",
                                                                                u.display_name,
                                                                                u.username
                                                                            ),
                                                                        )
                                                                        .checked(
                                                                            sel_uid == Some(uid),
                                                                        )
                                                                        .on_click(
                                                                            move |_, _, cx| {
                                                                                ent.update(
                                                                                    cx,
                                                                                    |this, cx| {
                                                                                        this.selected_user_id =
                                                                                            Some(uid);
                                                                                        cx.notify();
                                                                                    },
                                                                                );
                                                                            },
                                                                        ),
                                                                    );
                                                                }
                                                            }
                                                            menu
                                                        },
                                                    )
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            ))
                                            .child(labeled_field(
                                                "令牌名称 *",
                                                Input::new(&self.token_name_input)
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            )),
                                    )
                                    .child(
                                        form_row()
                                            .child(labeled_field(
                                                "有效天数（留空永不过期）",
                                                Input::new(&self.expiry_days_input)
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            ))
                                            .child(labeled_field(
                                                "连接访问范围",
                                                segmented_trough(&tokens)
                                                    .w_full()
                                                    .child(
                                                        segmented_text_item(
                                                            "pat-scope-all",
                                                            "全部连接",
                                                            !self.scope_selected,
                                                            false,
                                                            &tokens,
                                                        )
                                                        .flex_1()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.scope_selected = false;
                                                            cx.notify();
                                                        })),
                                                    )
                                                    .child(
                                                        segmented_text_item(
                                                            "pat-scope-sel",
                                                            "指定连接",
                                                            self.scope_selected,
                                                            false,
                                                            &tokens,
                                                        )
                                                        .flex_1()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.scope_selected = true;
                                                            cx.notify();
                                                        })),
                                                    )
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            )),
                                    )
                                    .when(self.scope_selected, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_XS))
                                                .child(field_label("勾选允许该 PAT 访问的连接", &tokens))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .gap(px(SPACE_MD))
                                                        .children(connections.into_iter().map(
                                                            |c| {
                                                                let cid = c.id;
                                                                let sel = self
                                                                    .scoped_conn_ids
                                                                    .contains(&cid);
                                                                Checkbox::new((
                                                                    "pat-conn",
                                                                    cid as usize,
                                                                ))
                                                                .checked(sel)
                                                                .label(c.name)
                                                                .on_click(cx.listener(
                                                                    move |this, checked: &bool, _, cx| {
                                                                        if *checked {
                                                                            this.scoped_conn_ids
                                                                                .insert(cid);
                                                                        } else {
                                                                            this.scoped_conn_ids
                                                                                .remove(&cid);
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                            },
                                                        )),
                                                ),
                                        )
                                    })
                                    .when_some(revealed, |d, plain| {
                                        let copy = plain.clone();
                                        let mono = mono_font.clone();
                                        d.child(
                                            callout_box(tokens.warning).child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(SPACE_MD))
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .font_family(mono)
                                                            .text_size(px(FONT_MONO))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .truncate()
                                                            .child(plain),
                                                    )
                                                    .child(
                                                        Button::new("pat-copy")
                                                            .secondary()
                                                            .small()
                                                            .icon(IconName::Copy)
                                                            .label("复制")
                                                            .on_click(move |_, _, cx| {
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        copy.clone(),
                                                                    ),
                                                                );
                                                            }),
                                                    ),
                                            ),
                                        )
                                    })
                                    .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                        d.child(inline_feedback_banner(ok, msg, &tokens))
                                    })
                                    .child(
                                        section_card(&tokens)
                                            .child(group_header(
                                                format!("已签发令牌 ({})", self.tokens_list.len()),
                                                None,
                                                None,
                                                &tokens,
                                            ))
                                            .children({
                                                let now_utc = Utc::now();
                                                self.tokens_list
                                                    .iter()
                                                    .enumerate()
                                                    .map(|(i, t)| {
                                                        let tid = t.id.clone();
                                                        let short_prefix = format!(
                                                            "zql_pat_{}…",
                                                            &t.id[..t.id.len().min(8)]
                                                        );
                                                        let (life_lbl, life_hex, inactive) =
                                                            pat_lifecycle_spec(
                                                                t.revoked_at.as_deref(),
                                                                t.expires_at.as_deref(),
                                                                now_utc,
                                                                &tokens,
                                                            );
                                                        let (scope_lbl, scope_hex) =
                                                            if t.connection_scope == "ALL" {
                                                                (
                                                                    "全部连接".to_string(),
                                                                    tokens.warning,
                                                                )
                                                            } else {
                                                                (
                                                                    format!(
                                                                        "指定 {} 连接",
                                                                        t.connection_ids.len()
                                                                    ),
                                                                    tokens.primary,
                                                                )
                                                            };
                                                        let revoked = t.revoked_at.is_some();
                                                        flat_row(&tokens)
                                                            .when(inactive, |r| r.opacity(0.62))
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(SPACE_SM))
                                                                    .min_w_0()
                                                                    .flex_1()
                                                                    .flex_wrap()
                                                                    .child(
                                                                        div()
                                                                            .truncate()
                                                                            .text_size(px(FONT_MD))
                                                                            .font_weight(
                                                                                gpui_kit::FontWeight::MEDIUM,
                                                                            )
                                                                            .text_color(
                                                                                ThemeTokens::color(
                                                                                    tokens.text,
                                                                                ),
                                                                            )
                                                                            .child(t.name.clone()),
                                                                    )
                                                                    .child(mono_code_pill(
                                                                        short_prefix,
                                                                        &tokens,
                                                                    ))
                                                                    .child(soft_pill(
                                                                        scope_lbl,
                                                                        scope_hex,
                                                                        &tokens,
                                                                    ))
                                                                    .child(match life_hex {
                                                                        Some(c) => soft_pill(
                                                                            life_lbl, c, &tokens,
                                                                        ),
                                                                        None => neutral_pill(
                                                                            life_lbl, &tokens,
                                                                        ),
                                                                    }),
                                                            )
                                                            .child(
                                                                Button::new(("pat-rev", i))
                                                                    .ghost()
                                                                    .small()
                                                                    .label("吊销")
                                                                    .disabled(revoked)
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            let _ = this
                                                                                .services
                                                                                .store
                                                                                .revoke_access_token(
                                                                                    &tid,
                                                                                );
                                                                            this.reload(cx);
                                                                        },
                                                                    )),
                                                            )
                                                    })
                                                    .collect::<Vec<_>>()
                                            }),
                                    ),
                            ),
                    )
                    // Sticky modal action_bar footer
                    .child(
                        action_bar(&tokens)
                            .bg(ThemeTokens::color(tokens.surface_raised))
                            .child(
                                div()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child("PAT 仅用于 CLI/CI 数据访问，禁止调用管理员接口"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .child(
                                        Button::new("pat-cancel-btn")
                                            .ghost()
                                            .label("关闭")
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    )
                                    .child(
                                        Button::new("pat-create-btn")
                                            .primary()
                                            .icon(IconName::Plus)
                                            .label("签发 PAT")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_pat(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            ));

        window_overlay(window, OVERLAY_WORKSPACE_PRIORITY, backdrop).into_any_element()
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
        let pat_modal =
            cx.new(|cx| AccessTokenModal::new(services.clone(), app_state.clone(), window, cx));
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let mut view = Self {
            services,
            app_state,
            groups: Vec::new(),
            users: Vec::new(),
            group_name_input: cx.new(|cx| InputState::new(window, cx).placeholder("例如 dba-team")),
            group_desc_input: cx.new(|cx| InputState::new(window, cx).placeholder("职责描述（可选）")),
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
        let gtype = if self.selected_grantee_is_group {
            "GROUP"
        } else {
            "USER"
        };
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
        let gtype = if self.selected_grantee_is_group {
            "GROUP"
        } else {
            "USER"
        };
        let selected_conn = self
            .selected_conn_id
            .and_then(|cid| connections.iter().find(|c| c.id == cid));
        let conn_trigger = div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(connection_avatar(
                selected_conn.map(|c| c.db_type),
                selected_conn.map(|c| c.environment),
                18.0,
                &tokens,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_MD))
                    .text_color(ThemeTokens::color(if selected_conn.is_some() {
                        tokens.text
                    } else {
                        tokens.text_muted
                    }))
                    .child(
                        selected_conn
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| "请选择连接".to_string()),
                    ),
            )
            .when_some(selected_conn, |d, c| {
                d.child(connection_env_badge(c.environment, &c.tags, &tokens))
                    .when(c.readonly, |d2| d2.child(readonly_badge(&tokens)))
            });
        let conns_menu = connections.clone();
        let sel_cid = self.selected_conn_id;
        let ent_conn = cx.entity().clone();

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("access-scroll")
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        centered_content()
                            .child(
                                panel_toolbar()
                                    .pb(px(SPACE_MD))
                                    .border_b_1()
                                    .border_color(ThemeTokens::color(tokens.border_subtle))
                                    .child(
                                        div()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text_secondary))
                                            .child(format!(
                                                "{} 个用户组 · 按连接配置 7 项细粒度权限矩阵",
                                                self.groups.len()
                                            )),
                                    )
                                    .child(
                                        Button::new("acc-open-pat")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Key)
                                            .label("管理个人访问令牌 (PAT)")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pat_modal.update(cx, |m, cx| m.open(cx));
                                            })),
                                    ),
                            )
                            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                                d.child(inline_feedback_banner(ok, msg, &tokens))
                            })
                            // User groups CRUD (hairline rows, no nested bordered cards)
                            .child(
                                form_section(
                                    format!("用户组管理 ({})", self.groups.len()),
                                    None,
                                    &tokens,
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .flex()
                                        .items_end()
                                        .gap(px(SPACE_MD))
                                        .child(labeled_field(
                                            "用户组名称 *",
                                            Input::new(&self.group_name_input).into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                        .child(labeled_field(
                                            "描述（可选）",
                                            Input::new(&self.group_desc_input).into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                        .child(
                                            Button::new("grp-create")
                                                .primary()
                                                .icon(IconName::Plus)
                                                .label("新建用户组")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    let n = this
                                                        .group_name_input
                                                        .read(cx)
                                                        .value()
                                                        .trim()
                                                        .to_string();
                                                    let d = this
                                                        .group_desc_input
                                                        .read(cx)
                                                        .value()
                                                        .trim()
                                                        .to_string();
                                                    match this.services.store.create_user_group(
                                                        &n,
                                                        if d.is_empty() {
                                                            None
                                                        } else {
                                                            Some(&d)
                                                        },
                                                    ) {
                                                        Ok(_) => {
                                                            this.group_name_input.update(
                                                                cx,
                                                                |i, cx| {
                                                                    i.set_value("", window, cx)
                                                                },
                                                            );
                                                            this.group_desc_input.update(
                                                                cx,
                                                                |i, cx| {
                                                                    i.set_value("", window, cx)
                                                                },
                                                            );
                                                            this.reload(cx);
                                                        }
                                                        Err(e) => {
                                                            this.status_msg =
                                                                Some((false, e.message));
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
                                    list_row(("grp-row", gid as usize), false, &tokens)
                                        .child(
                                            div()
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap(px(SPACE_XS))
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_MD))
                                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                        .text_color(ThemeTokens::color(tokens.text))
                                                        .child(format!(
                                                            "{} ({} 成员)",
                                                            g.name,
                                                            g.member_user_ids.len()
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_wrap()
                                                        .gap(px(SPACE_XS))
                                                        .children(self.users.iter().map(|u| {
                                                            let uid = u.id;
                                                            let is_mem = members.contains(&uid);
                                                            Button::new(SharedString::from(
                                                                format!("grp-{gid}-u-{uid}"),
                                                            ))
                                                            .small()
                                                            .label(u.username.clone())
                                                            .when(is_mem, |b| b.secondary())
                                                            .when(!is_mem, |b| b.ghost())
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if is_mem {
                                                                        let _ = this
                                                                            .services
                                                                            .store
                                                                            .remove_user_from_group(
                                                                                gid, uid,
                                                                            );
                                                                    } else {
                                                                        let _ = this
                                                                            .services
                                                                            .store
                                                                            .add_user_to_group(
                                                                                gid, uid,
                                                                            );
                                                                    }
                                                                    this.reload(cx);
                                                                },
                                                            ))
                                                        })),
                                                ),
                                        )
                                        .child(
                                            Button::new(("grp-del", gid as usize))
                                                .ghost()
                                                .small()
                                                .icon(IconName::Trash)
                                                .label("移除")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let _ = delete_user_group(
                                                        &this.services.store,
                                                        gid,
                                                    );
                                                    this.reload(cx);
                                                })),
                                        )
                                })),
                            )
                            // Per-connection access policy & 7-permission grant matrix
                            .child(
                                form_section("连接级访问策略与权限矩阵", None, &tokens)
                                    .child(
                                        form_row()
                                            .child(labeled_field(
                                                "目标数据库连接",
                                                Button::new("acc-conn-select")
                                                    .outline()
                                                    .w_full()
                                                    .dropdown_caret(true)
                                                    .child(conn_trigger)
                                                    .dropdown_menu(
                                                        move |mut menu: PopupMenu, _, _| {
                                                            menu = menu
                                                                .min_w(px(260.0))
                                                                .max_h(px(300.0))
                                                                .scrollable(true);
                                                            for c in &conns_menu {
                                                                let cid = c.id;
                                                                let env_tag = match c.environment {
                                                                    Environment::Prod => " [PROD]",
                                                                    Environment::Test => " [TEST]",
                                                                    Environment::Dev => "",
                                                                };
                                                                let ent = ent_conn.clone();
                                                                menu = menu.item(
                                                                    PopupMenuItem::new(format!(
                                                                        "{} · {}{}",
                                                                        c.name,
                                                                        c.db_type.label(),
                                                                        env_tag
                                                                    ))
                                                                    .checked(sel_cid == Some(cid))
                                                                    .on_click(move |_, _, cx| {
                                                                        ent.update(
                                                                            cx,
                                                                            |this, cx| {
                                                                                this.selected_conn_id =
                                                                                    Some(cid);
                                                                                this.reload(cx);
                                                                            },
                                                                        );
                                                                    }),
                                                                );
                                                            }
                                                            menu
                                                        },
                                                    )
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            ))
                                            .when_some(selected_conn, |d, conn_guard| {
                                        d.child(
                                            div()
                                                .px(px(SPACE_MD))
                                                .py(px(SPACE_SM))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(control_well_bg(&tokens))
                                                .border_1()
                                                .border_color(ThemeTokens::color(tokens.border))
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .flex_wrap()
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child("ExecutionGuard 生效门禁："),
                                                )
                                                .child(if conn_guard.readonly {
                                                    readonly_badge(&tokens)
                                                } else {
                                                    soft_pill("可写连接", tokens.success, &tokens)
                                                })
                                                .child(if conn_guard.environment
                                                    == Environment::Prod
                                                {
                                                    soft_pill(
                                                        "PROD 精确连接名确认：强制",
                                                        tokens.danger,
                                                        &tokens,
                                                    )
                                                } else {
                                                    neutral_pill("非生产环境", &tokens)
                                                })
                                                .child(soft_pill(
                                                    "无 WHERE 变更拦截：强制",
                                                    tokens.warning,
                                                    &tokens,
                                                ))
                                                .child(soft_pill(
                                                    format!("访问模式：{access_mode}"),
                                                    if access_mode == "RESTRICTED" {
                                                        tokens.danger
                                                    } else {
                                                        tokens.primary
                                                    },
                                                    &tokens,
                                                )),
                                        )
                                    })
                                    .when_some(self.selected_conn_id, |d, cid| {
                                                d.child(labeled_field(
                                                    "连接访问模式",
                                                    segmented_trough(&tokens)
                                                        .w_full()
                                                        .child(
                                                            segmented_text_item(
                                                                "acc-mode-open",
                                                                "OPEN（开放）",
                                                                access_mode == "OPEN",
                                                                false,
                                                                &tokens,
                                                            )
                                                            .flex_1()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .set_connection_access_policy(
                                                                            cid, "OPEN", None,
                                                                        );
                                                                    this.reload(cx);
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            segmented_text_item(
                                                                "acc-mode-rest",
                                                                "RESTRICTED（受控授权）",
                                                                access_mode == "RESTRICTED",
                                                                true,
                                                                &tokens,
                                                            )
                                                            .flex_1()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    let _ = this
                                                                        .services
                                                                        .store
                                                                        .set_connection_access_policy(
                                                                            cid,
                                                                            "RESTRICTED",
                                                                            None,
                                                                        );
                                                                    this.reload(cx);
                                                                },
                                                            )),
                                                        )
                                                        .into_any_element(),
                                                    None,
                                                    &tokens,
                                                ))
                                            })
                                            .when(self.selected_conn_id.is_none(), |d| {
                                                d.child(form_cell())
                                            }),
                                    )
                                    .when_some(selected_conn, |d, conn_guard| {
                                        d.child(
                                            div()
                                                .px(px(SPACE_MD))
                                                .py(px(SPACE_SM))
                                                .rounded(ThemeTokens::radius_md())
                                                .bg(control_well_bg(&tokens))
                                                .border_1()
                                                .border_color(ThemeTokens::color(tokens.border))
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .flex_wrap()
                                                .child(
                                                    div()
                                                        .text_size(px(FONT_SM))
                                                        .font_weight(
                                                            gpui_kit::FontWeight::SEMIBOLD,
                                                        )
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child("ExecutionGuard 生效门禁："),
                                                )
                                                .child(if conn_guard.readonly {
                                                    readonly_badge(&tokens)
                                                } else {
                                                    soft_pill("可写连接", tokens.success, &tokens)
                                                })
                                                .child(if conn_guard.environment
                                                    == Environment::Prod
                                                {
                                                    soft_pill(
                                                        "PROD 精确连接名确认：强制",
                                                        tokens.danger,
                                                        &tokens,
                                                    )
                                                } else {
                                                    neutral_pill("非生产环境", &tokens)
                                                })
                                                .child(soft_pill(
                                                    "无 WHERE 变更拦截：强制",
                                                    tokens.warning,
                                                    &tokens,
                                                ))
                                                .child(soft_pill(
                                                    format!("访问模式：{access_mode}"),
                                                    if access_mode == "RESTRICTED" {
                                                        tokens.danger
                                                    } else {
                                                        tokens.primary
                                                    },
                                                    &tokens,
                                                )),
                                        )
                                    })
                                    .when_some(self.selected_conn_id, |d, cid| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_MD))
                                                .flex_wrap()
                                                .child(
                                                    segmented_trough(&tokens)
                                                        .child(
                                                            segmented_text_item(
                                                                "acc-gt-user",
                                                                "按用户授权",
                                                                !self.selected_grantee_is_group,
                                                                false,
                                                                &tokens,
                                                            )
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.selected_grantee_is_group =
                                                                        false;
                                                                    this.selected_grantee_id = this
                                                                        .users
                                                                        .first()
                                                                        .map(|u| u.id);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        )
                                                        .child(
                                                            segmented_text_item(
                                                                "acc-gt-grp",
                                                                "按用户组授权",
                                                                self.selected_grantee_is_group,
                                                                false,
                                                                &tokens,
                                                            )
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.selected_grantee_is_group =
                                                                        true;
                                                                    this.selected_grantee_id = this
                                                                        .groups
                                                                        .first()
                                                                        .map(|g| g.id);
                                                                    cx.notify();
                                                                },
                                                            )),
                                                        ),
                                                )
                                                .children(
                                                    if self.selected_grantee_is_group {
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
                                                        let active =
                                                            self.selected_grantee_id == Some(gid);
                                                        Button::new(("acc-gid", gid as usize))
                                                            .small()
                                                            .label(name)
                                                            .when(active, |b| b.secondary())
                                                            .when(!active, |b| b.ghost())
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.selected_grantee_id =
                                                                        Some(gid);
                                                                    cx.notify();
                                                                },
                                                            ))
                                                    }),
                                                ),
                                        )
                                        .when_some(self.selected_grantee_id, |d2, gid| {
                                            d2.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_XS))
                                                    .child(field_label("快速应用权限模板：", &tokens))
                                                    .child(
                                                        Button::new("acc-tpl-ro")
                                                            .outline()
                                                            .small()
                                                            .label("只读查询")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.apply_template(
                                                                        "readonly", cx,
                                                                    );
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("acc-tpl-dev")
                                                            .outline()
                                                            .small()
                                                            .label("开发读写")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.apply_template("dev", cx);
                                                                },
                                                            )),
                                                    )
                                                    .child(
                                                        Button::new("acc-tpl-full")
                                                            .outline()
                                                            .small()
                                                            .label("完整管理")
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.apply_template("full", cx);
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .gap(px(SPACE_LG))
                                                    .children(
                                                        ALL_CONNECTION_PERMISSIONS
                                                            .iter()
                                                            .enumerate()
                                                            .map(|(i, &(perm, lbl))| {
                                                                let granted =
                                                                    self.grants.iter().any(|g| {
                                                                        g.grantee_type == gtype
                                                                            && g.grantee_id == gid
                                                                            && g.permission == perm
                                                                    });
                                                                let risk_hex =
                                                                    permission_risk_accent(
                                                                        perm, &tokens,
                                                                    );
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(SPACE_2XS))
                                                                    .child(
                                                                        div()
                                                                            .size(px(6.0))
                                                                            .rounded(px(99.0))
                                                                            .bg(ThemeTokens::color(
                                                                                risk_hex,
                                                                            ))
                                                                            .flex_shrink_0(),
                                                                    )
                                                                    .child(
                                                                        Checkbox::new((
                                                                            "acc-perm", i,
                                                                        ))
                                                                        .checked(granted)
                                                                        .label(lbl)
                                                                        .on_click(cx.listener(
                                                                            move |this,
                                                                                  checked: &bool,
                                                                                  _,
                                                                                  cx| {
                                                                                if *checked {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .grant_connection_permission(
                                                                                            cid,
                                                                                            gtype,
                                                                                            gid,
                                                                                            perm,
                                                                                        );
                                                                                } else {
                                                                                    let _ = this
                                                                                        .services
                                                                                        .store
                                                                                        .revoke_connection_permission(
                                                                                            cid,
                                                                                            gtype,
                                                                                            gid,
                                                                                            perm,
                                                                                        );
                                                                                }
                                                                                this.reload(cx);
                                                                            },
                                                                        )),
                                                                    )
                                                            }),
                                                    ),
                                            )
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
impl GovWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}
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

    #[test]
    fn five_tier_audit_action_risk_isolates_execution_guard_blocks() {
        assert_eq!(
            classify_audit_action_risk("SQL_GUARD_BLOCKED_NO_WHERE"),
            AuditActionRiskTier::GuardBlocked
        );
        assert_eq!(
            classify_audit_action_risk("READONLY_CONNECTION_REJECT"),
            AuditActionRiskTier::GuardBlocked
        );
        assert_eq!(
            classify_audit_action_risk("SCHEMA_DDL_DROP_TABLE"),
            AuditActionRiskTier::DdlOrDestructive
        );
        assert_eq!(
            classify_audit_action_risk("TABLE_DATA_UPDATE"),
            AuditActionRiskTier::DmlMutation
        );
        assert_eq!(
            classify_audit_action_risk("BACKUP_RUN_CREATE"),
            AuditActionRiskTier::SecurityBaseline
        );
        assert_eq!(
            classify_audit_action_risk("SQL_QUERY_SELECT"),
            AuditActionRiskTier::ReadOnlyOrMeta
        );
    }
}
