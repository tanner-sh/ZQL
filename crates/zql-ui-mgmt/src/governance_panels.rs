use crate::i18n::governance::{
    GovernanceMsg, format_alert_status_detail, format_audit_csv_exported,
    format_audit_csv_exported_capped, format_audit_entry_meta, format_audit_invalid_entry_missing,
    format_audit_jump_invalid, format_audit_loaded_invalid_entry, format_audit_page_range,
    format_audit_record_count, format_audit_target, format_audit_verify_summary,
};
use crate::runtime::update_weak;
use chrono::NaiveDate;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollStrategy, StatefulInteractiveElement as _, Styled as _,
    Subscription, UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use std::ops::Range;
use std::sync::Arc;
use zql_client::{SaveOutcome, WorkbenchClient};
use zql_core::i18n::Locale;
use zql_core::{
    AlertStatus, AuditChainStatus, AuditChainVerification, AuditLogEntry, AuditLogQuery,
    audit_action_meta_for,
};
use zql_ui_shell::{
    AppState, FONT_MD, FONT_SM, ICON_SM, PanelEmpty, ROW_LIST_TWO_LINE, SPACE_LG, SPACE_MD,
    SPACE_SM, SPACE_XS, ThemeTokens, WorkbenchEvent, callout_box, callout_row, control_well_bg,
    inline_feedback_banner, list_row, mono_code_badge, neutral_badge, panel_toolbar, section_card,
    settings_card, subtle_card, tinted_badge,
};

const AUDIT_PAGE_SIZE: usize = 200;

fn parse_date_to_ms(date_str: &str, end_of_day: bool) -> Option<i64> {
    let trimmed = date_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    let d = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").ok()?;
    let dt = if end_of_day {
        d.and_hms_milli_opt(23, 59, 59, 999)?
    } else {
        d.and_hms_milli_opt(0, 0, 0, 0)?
    };
    Some(dt.and_utc().timestamp_millis())
}

/// Strictly parse an optional `YYYY-MM-DD` audit filter date; rejects malformed non-empty strings
/// instead of silently dropping the filter (`P2-16`).
pub(crate) fn parse_date_filter_strict(
    date_str: &str,
    end_of_day: bool,
    locale: Locale,
) -> Result<Option<i64>, String> {
    let trimmed = date_str.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    parse_date_to_ms(trimmed, end_of_day)
        .map(Some)
        .ok_or_else(|| {
            GovernanceMsg::AuditInvalidDateFilter
                .get(locale)
                .to_string()
        })
}

/// Strictly parse an optional integer connection ID filter (`P2-16`).
pub(crate) fn parse_conn_id_filter_strict(
    raw: &str,
    locale: Locale,
) -> Result<Option<i64>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse::<i64>()
        .map(Some)
        .map_err(|_| GovernanceMsg::AuditInvalidConnId.get(locale).to_string())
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
        tinted_badge("MCP", tokens.object_routine, tokens)
    } else if actor_low.contains("cli") || actor_low.contains("pat") || ua_low.contains("zql-cli") {
        tinted_badge("CLI / PAT", tokens.object_matview, tokens)
    } else {
        neutral_badge("DESKTOP", tokens)
    }
}

// ---------------------------------------------------------------------------
// 1. Audit Log & SHA-256 Hash Chain Panel (`ManagementSection::Audit`)
// ---------------------------------------------------------------------------

pub struct AuditLogPanelView {
    client: Arc<dyn WorkbenchClient>,
    app_state: Entity<AppState>,
    actor_input: Entity<InputState>,
    action_input: Entity<InputState>,
    conn_id_input: Entity<InputState>,
    keyword_input: Entity<InputState>,
    from_date_input: Entity<InputState>,
    to_date_input: Entity<InputState>,

    // Server-managed alert channel status & test trigger (SSRF-safe)
    alert_panel_open: bool,
    alert_status: Option<AlertStatus>,

    entries: Vec<AuditLogEntry>,
    page_offset: usize,
    has_more: bool,
    query_gen: u64,
    audit_scroll_handle: UniformListScrollHandle,
    selected_entry: Option<AuditLogEntry>,
    verification: Option<AuditChainVerification>,
    busy: bool,
    status_msg: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl AuditLogPanelView {
    pub fn new(
        client: Arc<dyn WorkbenchClient>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let locale = app_state.read(cx).locale();
        let app_state_sub = cx.observe(&app_state, |_, _, cx| cx.notify());
        let lang_sub = cx.subscribe_in(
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
                    cx.notify();
                }
            },
        );
        let actor_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterActorPlaceholder.get(locale))
        });
        let action_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterActionPlaceholder.get(locale))
        });
        let conn_id_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterConnIdPlaceholder.get(locale))
        });
        let keyword_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterKeywordPlaceholder.get(locale))
        });
        let from_date_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterFromDatePlaceholder.get(locale))
        });
        let to_date_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(GovernanceMsg::AuditFilterToDatePlaceholder.get(locale))
        });

        let mut subs = vec![app_state_sub, lang_sub];
        for inp in [
            &actor_input,
            &action_input,
            &conn_id_input,
            &keyword_input,
            &from_date_input,
            &to_date_input,
        ] {
            subs.push(
                cx.subscribe_in(inp, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) && !this.busy {
                        this.page_offset = 0;
                        this.query(window, cx);
                    }
                }),
            );
        }

        let mut view = Self {
            client,
            app_state,
            actor_input,
            action_input,
            conn_id_input,
            keyword_input,
            from_date_input,
            to_date_input,
            alert_panel_open: false,
            alert_status: None,
            entries: Vec::new(),
            page_offset: 0,
            has_more: false,
            query_gen: 0,
            audit_scroll_handle: UniformListScrollHandle::new(),
            selected_entry: None,
            verification: None,
            busy: false,
            status_msg: None,
            _subs: subs,
        };
        view.query(window, cx);
        view.load_alert_status(window, cx);
        view
    }

    fn build_query(
        &self,
        cx: &Context<Self>,
        limit: Option<usize>,
        offset: Option<usize>,
    ) -> Result<AuditLogQuery, String> {
        let locale = self.app_state.read(cx).locale();
        let opt = |e: &Entity<InputState>| {
            let v = e.read(cx).value().trim().to_string();
            if v.is_empty() { None } else { Some(v) }
        };
        let connection_id =
            parse_conn_id_filter_strict(&self.conn_id_input.read(cx).value(), locale)?;
        let from_ms =
            parse_date_filter_strict(&self.from_date_input.read(cx).value(), false, locale)?;
        let to_ms = parse_date_filter_strict(&self.to_date_input.read(cx).value(), true, locale)?;
        if let (Some(f), Some(t)) = (from_ms, to_ms)
            && f > t
        {
            return Err(GovernanceMsg::AuditInvalidDateRange.get(locale).to_string());
        }
        Ok(AuditLogQuery {
            actor: opt(&self.actor_input),
            action: opt(&self.action_input),
            connection_id,
            keyword: opt(&self.keyword_input),
            from_ms,
            to_ms,
            limit,
            offset,
        })
    }

    pub fn query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = match self.build_query(cx, Some(AUDIT_PAGE_SIZE + 1), Some(self.page_offset)) {
            Ok(q) => q,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        self.query_gen = self.query_gen.wrapping_add(1);
        let query_gen = self.query_gen;
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().query_audit_logs(q).await;
            update_weak(&weak, cx, |this, _, cx| {
                if this.query_gen != query_gen {
                    return;
                }
                this.busy = false;
                match res {
                    Ok(mut list) => {
                        this.has_more = list.len() > AUDIT_PAGE_SIZE;
                        if this.has_more {
                            list.truncate(AUDIT_PAGE_SIZE);
                        }
                        this.entries = list;
                        this.audit_scroll_handle
                            .scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(e) => this.status_msg = Some((false, e.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_alert_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().audit_alert_status().await;
            update_weak(&weak, cx, |this, _, cx| {
                if let Ok(status) = res {
                    this.alert_status = Some(status);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn jump_to_audit_entry(&mut self, bad_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((idx, found)) = self
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.id == bad_id)
        {
            self.selected_entry = Some(found.clone());
            self.audit_scroll_handle
                .scroll_to_item(idx, ScrollStrategy::Center);
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().get_audit_entry(bad_id).await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(entry) => {
                        this.selected_entry = Some(entry);
                        this.status_msg =
                            Some((true, format_audit_loaded_invalid_entry(bad_id, locale)));
                    }
                    Err(e) if e.status == 404 => {
                        this.status_msg =
                            Some((false, format_audit_invalid_entry_missing(bad_id, locale)));
                    }
                    Err(e) => {
                        this.status_msg = Some((false, e.message));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn verify_chain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();
        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().verify_audit_chain(None).await;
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

    fn trigger_test_alert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = client.admin().test_audit_alert().await;
            update_weak(&weak, cx, |this, window, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok(()) => {
                        this.status_msg =
                            Some((true, GovernanceMsg::AuditAlertTestSent.get(locale).into()));
                        this.load_alert_status(window, cx);
                    }
                    Err(err) => this.status_msg = Some((false, err.message)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_csv(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let q = match self.build_query(cx, Some(10_000), Some(0)) {
            Ok(q) => q,
            Err(msg) => {
                self.status_msg = Some((false, msg));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.status_msg = None;
        cx.notify();

        let client = self.client.clone();
        let platform = self.app_state.read(cx).platform().clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = async move {
                let exported = client.admin().export_audit_csv(q).await?;
                let outcome = platform
                    .save_bytes(
                        "zql-audit-log.csv",
                        "text/csv;charset=utf-8",
                        exported.csv_bytes,
                    )
                    .await?;
                Ok::<_, zql_core::ZqlError>((outcome, exported.row_count, exported.capped))
            }
            .await;
            update_weak(&weak, cx, |this, _, cx| {
                let locale = this.app_state.read(cx).locale();
                this.busy = false;
                match res {
                    Ok((SaveOutcome::Cancelled, _, _)) => {}
                    Ok((SaveOutcome::SavedToPath(p), row_count, capped)) => {
                        let path_str = p.display().to_string();
                        let msg = if capped {
                            format_audit_csv_exported_capped(&path_str, row_count, locale)
                        } else {
                            format_audit_csv_exported(&path_str, locale)
                        };
                        this.status_msg = Some((!capped, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.remember_export_dir(&p, cx);
                            s.push_notification(
                                if capped {
                                    zql_ui_shell::NotificationKind::Warning
                                } else {
                                    zql_ui_shell::NotificationKind::Success
                                },
                                GovernanceMsg::AuditExportNotifTitle.get(locale),
                                msg,
                                Some(path_str),
                                cx,
                            );
                        });
                    }
                    Ok((SaveOutcome::TriggeredBrowserDownload { file_name }, row_count, capped)) => {
                        let msg = if capped {
                            format_audit_csv_exported_capped(&file_name, row_count, locale)
                        } else {
                            format_audit_csv_exported(&file_name, locale)
                        };
                        this.status_msg = Some((!capped, msg.clone()));
                        this.app_state.update(cx, |s, cx| {
                            s.push_notification(
                                if capped {
                                    zql_ui_shell::NotificationKind::Warning
                                } else {
                                    zql_ui_shell::NotificationKind::Success
                                },
                                GovernanceMsg::AuditExportNotifTitle.get(locale),
                                msg,
                                None,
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
                                    .child(neutral_badge(
                                        format_audit_record_count(entry_count, locale),
                                        &tokens,
                                    ))
                                    .child(neutral_badge(
                                        format_audit_page_range(
                                            self.page_offset,
                                            entry_count,
                                            locale,
                                        ),
                                        &tokens,
                                    ))
                                    .child(
                                        Button::new("audit-prev-page")
                                            .ghost()
                                            .small()
                                            .icon(IconName::ChevronLeft)
                                            .label(GovernanceMsg::AuditPrevPageButton.get(locale))
                                            .disabled(self.busy || self.page_offset == 0)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.page_offset =
                                                    this.page_offset.saturating_sub(AUDIT_PAGE_SIZE);
                                                this.query(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-next-page")
                                            .ghost()
                                            .small()
                                            .icon(IconName::ChevronRight)
                                            .label(GovernanceMsg::AuditNextPageButton.get(locale))
                                            .disabled(self.busy || !self.has_more)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.page_offset =
                                                    this.page_offset.saturating_add(AUDIT_PAGE_SIZE);
                                                this.query(window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-verify-chain")
                                            .secondary()
                                            .small()
                                            .icon(IconName::CircleCheck)
                                            .label(GovernanceMsg::AuditVerifyChainButton.get(locale))
                                            .loading(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.verify_chain(window, cx);
                                            })),
                                    )
                                    .when(self.verification.is_none(), |d| {
                                        d.child(neutral_badge(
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
                                            .when(self.alert_panel_open, |b| b.secondary())
                                            .when(!self.alert_panel_open, |b| b.ghost())
                                            .label(
                                                GovernanceMsg::AuditWebhookToggleButton.get(locale),
                                            )
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.alert_panel_open = !this.alert_panel_open;
                                                if this.alert_panel_open {
                                                    this.load_alert_status(window, cx);
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("audit-export-csv")
                                            .secondary()
                                            .small()
                                            .icon(IconName::Download)
                                            .label(GovernanceMsg::AuditExportCsvButton.get(locale))
                                            .tooltip(
                                                GovernanceMsg::AuditExportCsvTooltip.get(locale),
                                            )
                                            .disabled(self.busy)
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
                                            .disabled(self.busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.page_offset = 0;
                                                this.query(window, cx);
                                            })),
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
                    .when(self.alert_panel_open, |d| {
                        let st = self.alert_status.clone();
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .flex_shrink_0()
                                .pt(px(SPACE_MD))
                                .border_t_1()
                                .border_color(ThemeTokens::color(tokens.border))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_SM))
                                .child(callout_row(
                                    IconName::Info,
                                    tokens.primary,
                                    GovernanceMsg::AuditAlertServerManagedNotice.get(locale),
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .min_w_0()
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
                                                .min_w_0()
                                                .when_some(st, |row, info| {
                                                    row.child(if info.enabled {
                                                        tinted_badge(
                                                            GovernanceMsg::AuditAlertEnabledBadge
                                                                .get(locale),
                                                            tokens.success,
                                                            &tokens,
                                                        )
                                                    } else {
                                                        neutral_badge(
                                                            GovernanceMsg::AuditAlertDisabledBadge
                                                                .get(locale),
                                                            &tokens,
                                                        )
                                                    })
                                                    .child(if info.webhook_configured {
                                                        tinted_badge(
                                                            GovernanceMsg::AuditAlertWebhookConfigured
                                                                .get(locale),
                                                            tokens.primary,
                                                            &tokens,
                                                        )
                                                    } else {
                                                        neutral_badge(
                                                            GovernanceMsg::AuditAlertWebhookMissing
                                                                .get(locale),
                                                            &tokens,
                                                        )
                                                    })
                                                    .child(if info.signed {
                                                        tinted_badge(
                                                            GovernanceMsg::AuditAlertSignedBadge
                                                                .get(locale),
                                                            tokens.success,
                                                            &tokens,
                                                        )
                                                    } else {
                                                        neutral_badge(
                                                            GovernanceMsg::AuditAlertUnsignedBadge
                                                                .get(locale),
                                                            &tokens,
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_secondary,
                                                            ))
                                                            .child(format_alert_status_detail(
                                                                info.cooldown_seconds,
                                                                &info.actions,
                                                                locale,
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .flex_shrink_0()
                                                .child(
                                                    Button::new("audit-alert-refresh")
                                                        .ghost()
                                                        .small()
                                                        .icon(IconName::RefreshCw)
                                                        .label(
                                                            GovernanceMsg::AuditAlertRefreshButton
                                                                .get(locale),
                                                        )
                                                        .disabled(self.busy)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.load_alert_status(window, cx);
                                                            },
                                                        )),
                                                )
                                                .child(
                                                    Button::new("audit-alert-test")
                                                        .secondary()
                                                        .small()
                                                        .label(
                                                            GovernanceMsg::AuditAlertSendTestButton
                                                                .get(locale),
                                                        )
                                                        .loading(self.busy)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.trigger_test_alert(window, cx);
                                                            },
                                                        )),
                                                ),
                                        ),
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
                let mut box_el = callout_box(color).relative().overflow_hidden();
                if is_invalid {
                    box_el = box_el.child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(px(2.5))
                            .bg(ThemeTokens::color(tokens.danger)),
                    );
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
                                        .child(tinted_badge(label, color, &tokens))
                                        .child(mono_code_badge(head_short, &tokens))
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
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.jump_to_audit_entry(bad_id, window, cx);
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
                                            .child(mono_code_badge(format!("#{}", sel.id), &tokens))
                                            .child(tinted_badge(
                                                sel.action.clone(),
                                                sel_color,
                                                &tokens,
                                            ))
                                            .when_some(sel_action_label, |d2, lbl| {
                                                d2.child(neutral_badge(lbl, &tokens))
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
                                    .child(mono_code_badge(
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
                                    .child(mono_code_badge(hash_full, &tokens)),
                            ),
                    ),
                )
            })
            // Virtualized Audit Log List (or centered empty state)
            .child(if entry_count == 0 {
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(PanelEmpty::render(
                        IconName::FileText,
                        GovernanceMsg::AuditEmptyTitle.get(locale),
                        Some(GovernanceMsg::AuditEmptySubtitle.get(locale).into()),
                        &tokens,
                    ))
                    .into_any_element()
            } else {
                let list = uniform_list(
                    "audit-virtual-list",
                    entry_count,
                    cx.processor(move |this, visible_range: Range<usize>, _window, cx| {
                        let (tokens, locale) = {
                            let st = this.app_state.read(cx);
                            (st.tokens(), st.locale())
                        };
                        let mono_font = cx.theme().mono_font_family.clone();
                        let selected_id = this.selected_entry.as_ref().map(|e| e.id);
                        let mut rows = Vec::with_capacity(visible_range.len());
                        for idx in visible_range {
                            let Some(e) = this.entries.get(idx) else {
                                continue;
                            };
                            let e_sel = e.clone();
                            let is_selected = selected_id == Some(e.id);
                            let (action_color, is_guard_blocked) =
                                audit_action_style(&e.action, &tokens);
                            let action_label =
                                audit_action_meta_for(&e.action, locale).map(|meta| meta.label);
                            let chan_badge = audit_channel_badge(e, &tokens);
                            let mono1 = mono_font.clone();
                            let hash_pill = match e.event_hash.as_deref() {
                                Some(h) if !h.is_empty() => mono_code_badge(
                                    format!("⛓ #{}", &h[..h.len().min(10)]),
                                    &tokens,
                                ),
                                _ => tinted_badge(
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

                            rows.push(
                                list_row(("audit-row", e.id as usize), is_selected, &tokens)
                                    .relative()
                                    .h(px(ROW_LIST_TWO_LINE + SPACE_MD))
                                    .py(px(SPACE_XS))
                                    .overflow_hidden()
                                    .when(is_guard_blocked && !is_selected, |r| {
                                        r.bg(ThemeTokens::color_alpha(tokens.danger, 0.05))
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_entry = Some(e_sel.clone());
                                        cx.notify();
                                    }))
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
                                            .justify_center()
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
                                                            .child(tinted_badge(
                                                                e.action.clone(),
                                                                action_color,
                                                                &tokens,
                                                            ))
                                                            .when_some(action_label, |d2, lbl| {
                                                                d2.child(neutral_badge(lbl, &tokens))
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
                                    .into_any_element(),
                            );
                        }
                        rows
                    }),
                )
                .size_full()
                .track_scroll(&self.audit_scroll_handle);

                section_card(&tokens)
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .p(px(SPACE_SM))
                    .gap(px(0.0))
                    .child(
                        div()
                            .id("audit-virtual-wrap")
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(list)
                            .vertical_scrollbar(&self.audit_scroll_handle),
                    )
                    .into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_date_filters_for_audit_queries() {
        let start = parse_date_to_ms("2026-01-15", false).unwrap();
        let end = parse_date_to_ms("2026-01-15", true).unwrap();
        assert!(end > start);
        assert_eq!(parse_date_to_ms("", false), None);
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

    #[test]
    fn audit_date_and_conn_filters_include_end_of_day_999ms_and_reject_invalid() {
        let start = parse_date_filter_strict("2026-01-15", false, Locale::En)
            .unwrap()
            .unwrap();
        let end = parse_date_filter_strict("2026-01-15", true, Locale::En)
            .unwrap()
            .unwrap();
        assert_eq!(end - start, 86_399_999);
        assert_eq!(
            parse_date_filter_strict("", false, Locale::En).unwrap(),
            None
        );
        assert!(parse_date_filter_strict("2026-13-40", false, Locale::En).is_err());
        assert!(parse_date_filter_strict("yesterday", true, Locale::En).is_err());

        assert_eq!(parse_conn_id_filter_strict("", Locale::En).unwrap(), None);
        assert_eq!(
            parse_conn_id_filter_strict("42", Locale::En).unwrap(),
            Some(42)
        );
        assert!(parse_conn_id_filter_strict("abc", Locale::En).is_err());
    }
}
