use crate::i18n::governance::{
    GovernanceMsg, format_access_mode_badge, format_access_template_applied,
    format_access_toolbar_summary, format_audit_csv_exported, format_audit_entry_meta,
    format_audit_jump_invalid, format_audit_record_count, format_audit_target,
    format_audit_verify_summary, format_group_member_header, format_group_section_title,
    format_pat_issued_list_title, format_pat_scope_selected_count, format_user_created,
    format_user_list_title, format_user_password_reset, format_user_role_menu_label,
    format_user_total_count, format_webhook_client_init_failed, format_webhook_ping_non_success,
    format_webhook_ping_ok, format_webhook_post_failed, format_webhook_serialize_failed,
};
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
        ActiveTheme as _, Disableable as _, Icon, IconName as ComponentIconName, Side, Sizable as _,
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
use zql_core::i18n::{Locale, current_locale};
use zql_core::{
    AuditLogEntry, ConnectionPermission, ConnectionProfile, Environment, audit_action_meta_for,
};
use zql_ops::AppServices;
use zql_store::{
    AppAccessTokenRecord, AppUserGroupRecord, AppUserRecord, AuditChainStatus,
    AuditChainVerification, AuditLogQuery, AuditWebhookService, ConnectionAccessGrantRecord,
    ConnectionAccessPolicyRecord,
};
use zql_ui_shell::{
    AppState, FONT_LG, FONT_MD, FONT_MONO, FONT_SM, ICON_LG, ICON_MD, ICON_SM, MODAL_FORM_WIDTH,
    OVERLAY_WORKSPACE_PRIORITY, ROW_LIST_TWO_LINE, SPACE_2XL, SPACE_2XS, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens, WorkbenchEvent, animate_modal_card,
    connection_avatar, connection_env_badge, connection_menu_item_for, inline_feedback_banner,
    readonly_badge_for, segmented_text_item, segmented_trough, shortcuts::CloseModal,
    window_overlay,
};

pub const ALL_USER_ROLES: &[&str] = &["VIEWER", "OPERATOR", "ADMIN"];

pub const ALL_CONNECTION_PERMISSIONS: &[(ConnectionPermission, &str)] = &[
    (
        ConnectionPermission::ViewMetadata,
        GovernanceMsg::PermViewMetadata.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::Query,
        GovernanceMsg::PermQuery.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::DataWrite,
        GovernanceMsg::PermDataWrite.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::Ddl,
        GovernanceMsg::PermDdl.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::Export,
        GovernanceMsg::PermExport.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::BackupRestore,
        GovernanceMsg::PermBackupRestore.get(Locale::ZhCn),
    ),
    (
        ConnectionPermission::ConnectionAdmin,
        GovernanceMsg::PermConnectionAdmin.get(Locale::ZhCn),
    ),
];

/// Localized label for a granular [`ConnectionPermission`] in `locale`.
pub const fn connection_permission_label(
    perm: ConnectionPermission,
    locale: Locale,
) -> &'static str {
    match perm {
        ConnectionPermission::ViewMetadata => GovernanceMsg::PermViewMetadata.get(locale),
        ConnectionPermission::Query => GovernanceMsg::PermQuery.get(locale),
        ConnectionPermission::DataWrite => GovernanceMsg::PermDataWrite.get(locale),
        ConnectionPermission::Ddl => GovernanceMsg::PermDdl.get(locale),
        ConnectionPermission::Export => GovernanceMsg::PermExport.get(locale),
        ConnectionPermission::BackupRestore => GovernanceMsg::PermBackupRestore.get(locale),
        ConnectionPermission::ConnectionAdmin => GovernanceMsg::PermConnectionAdmin.get(locale),
    }
}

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
    pat_lifecycle_spec_for(revoked_at, expires_at, now, tokens, current_locale())
}

/// Evaluate PAT (`zql_pat_*`) lifecycle status `(label, optional_accent, is_inactive)` in `locale`.
pub fn pat_lifecycle_spec_for(
    revoked_at: Option<&str>,
    expires_at: Option<&str>,
    now: DateTime<Utc>,
    tokens: &ThemeTokens,
    locale: Locale,
) -> (&'static str, Option<u32>, bool) {
    if revoked_at.is_some_and(|s| !s.trim().is_empty()) {
        return (
            GovernanceMsg::PatStatusRevoked.get(locale),
            Some(tokens.danger),
            true,
        );
    }
    if let Some(exp_str) = expires_at.filter(|s| !s.trim().is_empty())
        && let Ok(exp_dt) = DateTime::parse_from_rfc3339(exp_str)
    {
        let exp_utc = exp_dt.with_timezone(&Utc);
        if exp_utc <= now {
            return (
                GovernanceMsg::PatStatusExpired.get(locale),
                Some(tokens.danger),
                true,
            );
        }
        if exp_utc <= now + Duration::days(7) {
            return (
                GovernanceMsg::PatStatusExpiringSoon.get(locale),
                Some(tokens.warning),
                false,
            );
        }
        return (
            GovernanceMsg::PatStatusValid.get(locale),
            Some(tokens.success),
            false,
        );
    }
    (GovernanceMsg::PatStatusNeverExpires.get(locale), None, false)
}

fn execution_guard_summary_bar(
    conn_guard: &ConnectionProfile,
    access_mode: &str,
    locale: Locale,
    tokens: &ThemeTokens,
) -> gpui_kit::Div {
    div()
        .px(px(SPACE_MD))
        .py(px(SPACE_SM))
        .rounded(ThemeTokens::radius_md())
        .bg(control_well_bg(tokens))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border))
        .flex()
        .items_center()
        .gap(px(SPACE_SM))
        .flex_wrap()
        .child(
            div()
                .text_size(px(FONT_SM))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(GovernanceMsg::AccessGuardLabel.get(locale)),
        )
        .child(if conn_guard.readonly {
            readonly_badge_for(locale, tokens)
        } else {
            soft_pill(
                GovernanceMsg::AccessWritableConnBadge.get(locale),
                tokens.success,
                tokens,
            )
        })
        .child(if conn_guard.environment == Environment::Prod {
            soft_pill(
                GovernanceMsg::AccessProdConfirmEnforcedBadge.get(locale),
                tokens.danger,
                tokens,
            )
        } else {
            neutral_pill(GovernanceMsg::AccessNonProdBadge.get(locale), tokens)
        })
        .child(soft_pill(
            GovernanceMsg::AccessUnscopedWriteEnforcedBadge.get(locale),
            tokens.warning,
            tokens,
        ))
        .child(soft_pill(
            format_access_mode_badge(access_mode, locale),
            if access_mode == "RESTRICTED" {
                tokens.danger
            } else {
                tokens.primary
            },
            tokens,
        ))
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
    _lang_sub: Subscription,
}

impl AuditLogPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let _lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.actor_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterActorPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.action_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterActionPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.conn_id_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterConnIdPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.keyword_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterKeywordPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.from_date_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterFromDatePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.to_date_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditFilterToDatePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.webhook_url_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditWebhookUrlPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.webhook_secret_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::AuditWebhookSecretPlaceholder.get(locale),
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
            actor_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterActorPlaceholder.get(locale))
            }),
            action_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterActionPlaceholder.get(locale))
            }),
            conn_id_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterConnIdPlaceholder.get(locale))
            }),
            keyword_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterKeywordPlaceholder.get(locale))
            }),
            from_date_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterFromDatePlaceholder.get(locale))
            }),
            to_date_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditFilterToDatePlaceholder.get(locale))
            }),
            webhook_open: false,
            webhook_url_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditWebhookUrlPlaceholder.get(locale))
            }),
            webhook_secret_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::AuditWebhookSecretPlaceholder.get(locale))
                    .masked(true)
            }),
            entries: Vec::new(),
            selected_entry: None,
            verification: None,
            busy: false,
            status_msg: None,
            _app_state_sub,
            _lang_sub,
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
        let locale = self.app_state.read(cx).locale();
        let url = self.webhook_url_input.read(cx).value().trim().to_string();
        if url.is_empty() {
            self.status_msg = Some((
                false,
                GovernanceMsg::AuditWebhookUrlRequired.get(locale).into(),
            ));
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
                    .map_err(|e| format_webhook_serialize_failed(&e.to_string(), locale))?;
                let client = reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(std::time::Duration::from_secs(8))
                    .build()
                    .map_err(|e| format_webhook_client_init_failed(&e.to_string(), locale))?;
                let mut req = client
                    .post(&url)
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "ZQL-AuditWebhook/1.0");
                if let Some(ref sec) = secret {
                    let sig = AuditWebhookService::sign_payload(sec, &body);
                    req = req.header("X-ZQL-Signature", sig);
                }
                let resp = req.body(body).send().await.map_err(|e| {
                    format_webhook_post_failed(&e.without_url().to_string(), locale)
                })?;
                let status = resp.status();
                if status.is_success() {
                    Ok(format_webhook_ping_ok(status.as_u16(), locale))
                } else {
                    Err(format_webhook_ping_non_success(status.as_u16(), locale))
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
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(p) => {
                        let path_str = p.display().to_string();
                        let msg = format_audit_csv_exported(&path_str, locale);
                        this.status_msg = Some((true, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.remember_export_dir(&p, cx);
                            s.push_notification(
                                zql_ui_shell::NotificationKind::Success,
                                GovernanceMsg::AuditExportNotifTitle.get(locale),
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
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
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
                                    .child(neutral_pill(
                                        format_audit_record_count(entry_count, locale),
                                        &tokens,
                                    ))
                                    .child(
                                        Button::new("audit-verify-chain")
                                            .outline()
                                            .small()
                                            .icon(IconName::CircleCheck)
                                            .label(GovernanceMsg::AuditVerifyChainButton.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.verify_chain(window, cx);
                                            })),
                                    )
                                    .when(self.verification.is_none(), |d| {
                                        d.child(neutral_pill(
                                            GovernanceMsg::AuditChainProtectedBadge.get(locale),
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
                                            .label(
                                                GovernanceMsg::AuditWebhookToggleButton.get(locale),
                                            )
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
                                            .label(GovernanceMsg::AuditExportCsvButton.get(locale))
                                            .tooltip(
                                                GovernanceMsg::AuditExportCsvTooltip.get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.export_csv(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-search")
                                            .primary()
                                            .small()
                                            .icon(IconName::Search)
                                            .label(GovernanceMsg::AuditSearchButton.get(locale))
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
                                    .w(px(96.0))
                                    .flex_shrink_0()
                                    .child(Input::new(&self.conn_id_input).small().cleanable(true)),
                            )
                            .child(
                                div()
                                    .w(px(160.0))
                                    .flex_shrink_0()
                                    .child(
                                        Input::new(&self.from_date_input).small().cleanable(true),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(160.0))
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
                                    GovernanceMsg::AuditWebhookUrlLabel.get(locale),
                                    Input::new(&self.webhook_url_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(div().w(px(236.0)).flex_shrink_0().child(labeled_field(
                                    GovernanceMsg::AuditWebhookSecretLabel.get(locale),
                                    Input::new(&self.webhook_secret_input).into_any_element(),
                                    None,
                                    &tokens,
                                )))
                                .child(
                                    Button::new("audit-webhook-ping")
                                        .secondary()
                                        .label(
                                            GovernanceMsg::AuditWebhookSendPingButton.get(locale),
                                        )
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
                        GovernanceMsg::AuditChainVerified.get(locale),
                        tokens.success,
                        false,
                    ),
                    AuditChainStatus::Partial => (
                        GovernanceMsg::AuditChainPartial.get(locale),
                        tokens.warning,
                        false,
                    ),
                    AuditChainStatus::Invalid => (
                        GovernanceMsg::AuditChainInvalid.get(locale),
                        tokens.danger,
                        true,
                    ),
                };
                let head_short = v
                    .anchor_hash
                    .as_deref()
                    .map(|h| format!("Head:{}", &h[..h.len().min(14)]))
                    .unwrap_or_else(|| GovernanceMsg::AuditChainHeadEmpty.get(locale).into());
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
                                                .child(format_audit_verify_summary(
                                                    v.checked_count,
                                                    v.unchained_count,
                                                    &v.message,
                                                    locale,
                                                )),
                                        ),
                                )
                                .when_some(first_bad, |d2, bad_id| {
                                    d2.child(
                                        Button::new("audit-jump-invalid")
                                            .danger()
                                            .small()
                                            .label(format_audit_jump_invalid(bad_id, locale))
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
                let hash_full = sel
                    .event_hash
                    .clone()
                    .unwrap_or_else(|| GovernanceMsg::AuditUnchained.get(locale).into());
                let hash_copy = hash_full.clone();
                let (sel_color, _) = audit_action_style(&sel.action, &tokens);
                let sel_action_label =
                    audit_action_meta_for(&sel.action, locale).map(|meta| meta.label);
                let chan_pill = audit_channel_badge(&sel, &tokens);
                let conn_id_txt = sel
                    .connection_id
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "-".into());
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
                                            .when_some(sel_action_label, |d2, lbl| {
                                                d2.child(neutral_pill(lbl, &tokens))
                                            })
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
                                                        .label(
                                                            GovernanceMsg::AuditCopyHashButton
                                                                .get(locale),
                                                        )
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
                                                    .label(
                                                        GovernanceMsg::AuditCollapseButton
                                                            .get(locale),
                                                    )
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
                                    .child(format_audit_entry_meta(
                                        sel.target.as_deref().unwrap_or("-"),
                                        &conn_id_txt,
                                        sel.remote_address.as_deref().unwrap_or("in-process"),
                                        sel.request_id.as_deref().unwrap_or("-"),
                                        sel.detail.as_deref().unwrap_or("-"),
                                        locale,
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
                            GovernanceMsg::AuditEmptyTitle.get(locale),
                            GovernanceMsg::AuditEmptySubtitle.get(locale),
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
                                let action_label =
                                    audit_action_meta_for(&e.action, locale).map(|meta| meta.label);
                                let chan_badge = audit_channel_badge(e, &tokens);
                                let mono1 = mono_font.clone();
                                let hash_pill = match e.event_hash.as_deref() {
                                    Some(h) if !h.is_empty() => {
                                        mono_code_pill(format!("⛓ #{}", &h[..h.len().min(10)]), &tokens)
                                    }
                                    _ => soft_pill(
                                        GovernanceMsg::AuditUnchained.get(locale),
                                        tokens.warning,
                                        &tokens,
                                    ),
                                };
                                let target_txt = e.target.as_deref().unwrap_or("-");
                                let detail_txt = e
                                    .detail
                                    .as_deref()
                                    .unwrap_or_else(|| GovernanceMsg::AuditNoExtraDetail.get(locale));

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
                                                            .when_some(action_label, |d2, lbl| {
                                                                d2.child(neutral_pill(lbl, &tokens))
                                                            })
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
                                                                    .child(format_audit_target(
                                                                        target_txt, locale,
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
    _lang_sub: Subscription,
}

impl UserManagementPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let _lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.username_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::UserUsernamePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.display_name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::UserDisplayNamePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.password_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::UserPasswordPlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.reset_pass_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::UserResetPasswordPlaceholder.get(locale),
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
            users: Vec::new(),
            username_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::UserUsernamePlaceholder.get(locale))
            }),
            display_name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::UserDisplayNamePlaceholder.get(locale))
            }),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::UserPasswordPlaceholder.get(locale))
                    .masked(true)
            }),
            new_role: "OPERATOR".into(),
            reset_pass_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::UserResetPasswordPlaceholder.get(locale))
                    .masked(true)
            }),
            status_msg: None,
            _app_state_sub,
            _lang_sub,
        };
        view.reload(cx);
        view
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.users = self.services.store.list_users().unwrap_or_default();
        cx.notify();
    }

    fn create_user(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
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
                self.status_msg = Some((true, format_user_created(&rec.username, &rec.role, locale)));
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
        let (tokens, locale) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale())
        };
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
                                    .child(format_user_total_count(self.users.len(), locale)),
                            )
                            .child(
                                Button::new("usr-create")
                                    .primary()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label(GovernanceMsg::UserCreateButton.get(locale))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.create_user(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        form_section(
                            GovernanceMsg::UserCreateSectionTitle.get(locale),
                            None,
                            &tokens,
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    GovernanceMsg::UserUsernameLabel.get(locale),
                                    Input::new(&self.username_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(labeled_field(
                                    GovernanceMsg::UserDisplayNameLabel.get(locale),
                                    Input::new(&self.display_name_input).into_any_element(),
                                    None,
                                    &tokens,
                                )),
                        )
                        .child(
                            form_row()
                                .child(labeled_field(
                                    GovernanceMsg::UserInitialPasswordLabel.get(locale),
                                    Input::new(&self.password_input).into_any_element(),
                                    None,
                                    &tokens,
                                ))
                                .child(labeled_field(
                                    GovernanceMsg::UserSystemRoleLabel.get(locale),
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
                            GovernanceMsg::UserEmptyTitle.get(locale),
                            GovernanceMsg::UserEmptySubtitle.get(locale),
                            &tokens,
                        )
                        .into_any_element()
                    } else {
                        section_card(&tokens)
                            .child(group_header(
                                format_user_list_title(self.users.len(), locale),
                                None,
                                None,
                                &tokens,
                            ))
                            .child(labeled_field(
                                GovernanceMsg::UserResetPasswordFieldLabel.get(locale),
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
                                                d.child(neutral_pill(
                                                    GovernanceMsg::UserDisabledBadge.get(locale),
                                                    &tokens,
                                                ))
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
                                                    .label(format_user_role_menu_label(
                                                        &role, locale,
                                                    ))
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
                                                    .label(if enabled {
                                                        GovernanceMsg::UserDisableButton.get(locale)
                                                    } else {
                                                        GovernanceMsg::UserEnableButton.get(locale)
                                                    })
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
                                                        .label(
                                                            GovernanceMsg::UserResetPasswordButton
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                let locale =
                                                                    this.app_state.read(cx).locale();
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
                                                                            format_user_password_reset(
                                                                                uid, locale,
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
    _lang_sub: Subscription,
}

impl AccessTokenModal {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let _lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.token_name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::PatNamePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.expiry_days_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::PatExpiryDaysPlaceholder.get(locale),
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
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            users: Vec::new(),
            selected_user_id: None,
            tokens_list: Vec::new(),
            token_name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::PatNamePlaceholder.get(locale))
            }),
            expiry_days_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::PatExpiryDaysPlaceholder.get(locale))
                    .default_value("90")
            }),
            scope_selected: false,
            scoped_conn_ids: HashSet::new(),
            revealed_token: None,
            status_msg: None,
            _app_state_sub,
            _lang_sub,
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
        let locale = self.app_state.read(cx).locale();
        let Some(uid) = self.selected_user_id else {
            self.status_msg = Some((
                false,
                GovernanceMsg::PatRequireUserFirst.get(locale).into(),
            ));
            cx.notify();
            return;
        };
        let name = self.token_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.status_msg = Some((false, GovernanceMsg::PatNameRequired.get(locale).into()));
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
                    Some((true, GovernanceMsg::PatCreatedNotice.get(locale).into()));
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
        let (tokens, locale, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.connections.clone())
        };
        let mono_font = cx.theme().mono_font_family.clone();
        let revealed = self.revealed_token.clone();
        let selected_user_name = self
            .selected_user_id
            .and_then(|uid| self.users.iter().find(|u| u.id == uid))
            .map(|u| format!("{} ({})", u.display_name, u.username))
            .unwrap_or_else(|| {
                GovernanceMsg::PatSelectOwnerPlaceholder
                    .get(locale)
                    .to_string()
            });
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
                                            .child(GovernanceMsg::PatModalTitle.get(locale)),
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
                                                GovernanceMsg::PatOwnerLabel.get(locale),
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
                                                                    PopupMenuItem::new(
                                                                        GovernanceMsg::PatNoUsersOption
                                                                            .get(locale),
                                                                    )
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
                                                GovernanceMsg::PatNameLabel.get(locale),
                                                Input::new(&self.token_name_input)
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            )),
                                    )
                                    .child(
                                        form_row()
                                            .child(labeled_field(
                                                GovernanceMsg::PatExpiryDaysLabel.get(locale),
                                                Input::new(&self.expiry_days_input)
                                                    .into_any_element(),
                                                None,
                                                &tokens,
                                            ))
                                            .child(labeled_field(
                                                GovernanceMsg::PatScopeLabel.get(locale),
                                                segmented_trough(&tokens)
                                                    .w_full()
                                                    .child(
                                                        segmented_text_item(
                                                            "pat-scope-all",
                                                            GovernanceMsg::PatScopeAllOption
                                                                .get(locale),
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
                                                            GovernanceMsg::PatScopeSelectedOption
                                                                .get(locale),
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
                                                .child(field_label(
                                                    GovernanceMsg::PatAllowedConnectionsLabel
                                                        .get(locale),
                                                    &tokens,
                                                ))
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
                                                            .label(
                                                                GovernanceMsg::PatCopyButton
                                                                    .get(locale),
                                                            )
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
                                                format_pat_issued_list_title(
                                                    self.tokens_list.len(),
                                                    locale,
                                                ),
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
                                                            pat_lifecycle_spec_for(
                                                                t.revoked_at.as_deref(),
                                                                t.expires_at.as_deref(),
                                                                now_utc,
                                                                &tokens,
                                                                locale,
                                                            );
                                                        let (scope_lbl, scope_hex) =
                                                            if t.connection_scope == "ALL" {
                                                                (
                                                                    GovernanceMsg::PatScopeAllBadge
                                                                        .get(locale)
                                                                        .to_string(),
                                                                    tokens.warning,
                                                                )
                                                            } else {
                                                                (
                                                                    format_pat_scope_selected_count(
                                                                        t.connection_ids.len(),
                                                                        locale,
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
                                                                    .label(
                                                                        GovernanceMsg::PatRevokeButton
                                                                            .get(locale),
                                                                    )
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
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.text_muted))
                                    .child(GovernanceMsg::PatFooterHint.get(locale)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_SM))
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("pat-cancel-btn")
                                            .ghost()
                                            .label(GovernanceMsg::PatCloseButton.get(locale))
                                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                                    )
                                    .child(
                                        Button::new("pat-create-btn")
                                            .primary()
                                            .icon(IconName::Plus)
                                            .label(GovernanceMsg::PatIssueButton.get(locale))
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
    _lang_sub: Subscription,
}

impl AccessManagementPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let active_cid = app_state.read(cx).active_connection_id;
        let pat_modal =
            cx.new(|cx| AccessTokenModal::new(services.clone(), app_state.clone(), window, cx));
        let _app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let _lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let locale = *locale;
                    this.group_name_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::GroupNamePlaceholder.get(locale),
                            window,
                            cx,
                        );
                    });
                    this.group_desc_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            GovernanceMsg::GroupDescPlaceholder.get(locale),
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
            groups: Vec::new(),
            users: Vec::new(),
            group_name_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::GroupNamePlaceholder.get(locale))
            }),
            group_desc_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(GovernanceMsg::GroupDescPlaceholder.get(locale))
            }),
            selected_conn_id: active_cid,
            selected_grantee_is_group: false,
            selected_grantee_id: None,
            policy: None,
            grants: Vec::new(),
            pat_modal,
            status_msg: None,
            _app_state_sub,
            _lang_sub,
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
        let locale = self.app_state.read(cx).locale();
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
        let tpl_label = match tpl {
            "readonly" => GovernanceMsg::AccessTemplateReadonly.get(locale),
            "dev" => GovernanceMsg::AccessTemplateDev.get(locale),
            "full" => GovernanceMsg::AccessTemplateFull.get(locale),
            other => other,
        };
        self.status_msg = Some((true, format_access_template_applied(tpl_label, locale)));
        self.reload(cx);
    }
}

impl Render for AccessManagementPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale, connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), st.connections.clone())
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
                    .child(selected_conn.map(|c| c.name.clone()).unwrap_or_else(|| {
                        GovernanceMsg::AccessSelectConnectionPlaceholder
                            .get(locale)
                            .to_string()
                    })),
            )
            .when_some(selected_conn, |d, c| {
                d.child(connection_env_badge(c.environment, &c.tags, &tokens))
                    .when(c.readonly, |d2| d2.child(readonly_badge_for(locale, &tokens)))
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
                                            .child(format_access_toolbar_summary(
                                                self.groups.len(),
                                                locale,
                                            )),
                                    )
                                    .child(
                                        Button::new("acc-open-pat")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Key)
                                            .label(
                                                GovernanceMsg::AccessManagePatButton.get(locale),
                                            )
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
                                    format_group_section_title(self.groups.len(), locale),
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
                                            GovernanceMsg::GroupNameLabel.get(locale),
                                            Input::new(&self.group_name_input).into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                        .child(labeled_field(
                                            GovernanceMsg::GroupDescLabel.get(locale),
                                            Input::new(&self.group_desc_input).into_any_element(),
                                            None,
                                            &tokens,
                                        ))
                                        .child(
                                            Button::new("grp-create")
                                                .primary()
                                                .icon(IconName::Plus)
                                                .label(GovernanceMsg::GroupCreateButton.get(locale))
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
                                                        .child(format_group_member_header(
                                                            &g.name,
                                                            g.member_user_ids.len(),
                                                            locale,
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
                                                .label(GovernanceMsg::GroupRemoveButton.get(locale))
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
                                form_section(
                                    GovernanceMsg::AccessPolicySectionTitle.get(locale),
                                    None,
                                    &tokens,
                                )
                                .child(
                                    form_row()
                                        .child(labeled_field(
                                            GovernanceMsg::AccessTargetConnLabel.get(locale),
                                            Button::new("acc-conn-select")
                                                .outline()
                                                .w_full()
                                                .dropdown_caret(true)
                                                .child(conn_trigger)
                                                .dropdown_menu(
                                                    move |mut menu: PopupMenu, _, _| {
                                                        menu = menu
                                                            .min_w(px(296.0))
                                                            .max_h(px(300.0))
                                                            .scrollable(true)
                                                            .check_side(Side::Right);
                                                        for c in &conns_menu {
                                                            let cid = c.id;
                                                            let ent = ent_conn.clone();
                                                            menu = menu.item(
                                                                connection_menu_item_for(
                                                                    c,
                                                                    false,
                                                                    sel_cid == Some(cid),
                                                                    locale,
                                                                )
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
                                            d.child(execution_guard_summary_bar(
                                                conn_guard,
                                                access_mode,
                                                locale,
                                                &tokens,
                                            ))
                                        })
                                        .when_some(self.selected_conn_id, |d, cid| {
                                            d.child(labeled_field(
                                                GovernanceMsg::AccessModeLabel.get(locale),
                                                segmented_trough(&tokens)
                                                    .w_full()
                                                    .child(
                                                        segmented_text_item(
                                                            "acc-mode-open",
                                                            GovernanceMsg::AccessModeOpen
                                                                .get(locale),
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
                                                            GovernanceMsg::AccessModeRestricted
                                                                .get(locale),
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
                                    d.child(execution_guard_summary_bar(
                                        conn_guard,
                                        access_mode,
                                        locale,
                                        &tokens,
                                    ))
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
                                                            GovernanceMsg::AccessGrantByUser
                                                                .get(locale),
                                                            !self.selected_grantee_is_group,
                                                            false,
                                                            &tokens,
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected_grantee_is_group = false;
                                                            this.selected_grantee_id =
                                                                this.users.first().map(|u| u.id);
                                                            cx.notify();
                                                        })),
                                                    )
                                                    .child(
                                                        segmented_text_item(
                                                            "acc-gt-grp",
                                                            GovernanceMsg::AccessGrantByGroup
                                                                .get(locale),
                                                            self.selected_grantee_is_group,
                                                            false,
                                                            &tokens,
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.selected_grantee_is_group = true;
                                                            this.selected_grantee_id =
                                                                this.groups.first().map(|g| g.id);
                                                            cx.notify();
                                                        })),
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
                                                .child(field_label(
                                                    GovernanceMsg::AccessQuickTemplateLabel
                                                        .get(locale),
                                                    &tokens,
                                                ))
                                                .child(
                                                    Button::new("acc-tpl-ro")
                                                        .outline()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::AccessTemplateReadonly
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.apply_template("readonly", cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("acc-tpl-dev")
                                                        .outline()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::AccessTemplateDev
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.apply_template("dev", cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("acc-tpl-full")
                                                        .outline()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::AccessTemplateFull
                                                                .get(locale),
                                                        )
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.apply_template("full", cx);
                                                        })),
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
                                                        .map(|(i, &(perm, _))| {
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
                                                            let perm_label =
                                                                connection_permission_label(
                                                                    perm, locale,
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
                                                                    Checkbox::new(("acc-perm", i))
                                                                        .checked(granted)
                                                                        .label(perm_label)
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

    #[test]
    fn connection_permission_labels_are_trilingual_and_clean() {
        use zql_core::i18n::contains_cjk;

        for &(perm, _) in ALL_CONNECTION_PERMISSIONS {
            for &loc in Locale::ALL {
                let lbl = connection_permission_label(perm, loc);
                assert!(!lbl.trim().is_empty(), "{perm:?} empty for {loc:?}");
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "{perm:?} en has CJK: {lbl:?}");
                }
            }
        }
        assert_eq!(
            connection_permission_label(ConnectionPermission::Query, Locale::ZhTw),
            "唯讀查詢"
        );
        assert_eq!(
            connection_permission_label(ConnectionPermission::BackupRestore, Locale::ZhTw),
            "備份還原"
        );
        assert_eq!(
            connection_permission_label(ConnectionPermission::ConnectionAdmin, Locale::En),
            "Connection Admin"
        );
    }

    #[test]
    fn pat_lifecycle_spec_supports_all_three_locales() {
        use zql_core::i18n::contains_cjk;

        let tokens = ThemeTokens::light();
        let now = DateTime::parse_from_rfc3339("2026-06-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let past = "2026-05-01T00:00:00Z";
        let soon = "2026-06-05T00:00:00Z";
        let far = "2026-09-01T00:00:00Z";

        for &loc in Locale::ALL {
            for (rev, exp, expected_inactive) in [
                (Some(past), None, true),
                (None, Some(past), true),
                (None, Some(soon), false),
                (None, Some(far), false),
                (None, None, false),
            ] {
                let (lbl, _, inactive) = pat_lifecycle_spec_for(rev, exp, now, &tokens, loc);
                assert_eq!(inactive, expected_inactive);
                assert!(!lbl.trim().is_empty());
                if loc == Locale::En {
                    assert!(!contains_cjk(lbl), "PAT en label has CJK: {lbl:?}");
                }
            }
        }
        assert_eq!(
            pat_lifecycle_spec_for(Some(past), None, now, &tokens, Locale::ZhCn).0,
            "已吊销"
        );
        assert_eq!(
            pat_lifecycle_spec_for(Some(past), None, now, &tokens, Locale::ZhTw).0,
            "已撤銷"
        );
        assert_eq!(
            pat_lifecycle_spec_for(Some(past), None, now, &tokens, Locale::En).0,
            "Revoked"
        );
    }

    #[test]
    fn audit_action_meta_for_resolves_trilingual_labels_without_altering_raw_code() {
        let raw_code = "SQL_EXECUTE";
        assert_eq!(
            audit_action_meta_for(raw_code, Locale::ZhCn).unwrap().label,
            "执行 SQL"
        );
        assert_eq!(
            audit_action_meta_for(raw_code, Locale::ZhTw).unwrap().label,
            "執行 SQL"
        );
        assert_eq!(
            audit_action_meta_for(raw_code, Locale::En).unwrap().label,
            "Execute SQL"
        );
    }
}
