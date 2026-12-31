use crate::connections_panel::summarize_connection_endpoint;
use crate::i18n::ops::{
    OpsMsg, format_pool_dock_waiting, format_pool_evict_action, format_pool_evict_desc,
    format_pool_evict_title, format_pool_evicted_ok, format_pool_last_used_label,
    format_pool_list_header, format_pool_max_size_option, format_pool_minutes_ago,
    format_pool_reaped_summary, format_pool_row_metrics, format_pool_seconds_ago,
    format_pool_size_updated, format_pool_waiting_count,
};
use crate::i18n::settings::SettingsMsg;
use crate::runtime::{
    ensure_production_confirmation, request_confirmation, run_on_tokio, run_on_tokio_result,
    update_weak,
};
use chrono::{DateTime, Local, Utc};
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        switch::Switch,
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use zql_core::i18n::Locale;
use zql_core::{Environment, ManagementSection};
use zql_engine::{ConnectionPoolOverview, ConnectionPoolStats};
use zql_ops::AppServices;
use zql_ui_shell::{
    AppState, ConfirmationPrompt, DockBadgeTone, DocumentTabId, DropdownOption, DropdownSelect,
    ErrorBanner, FONT_MD, FONT_SM, FONT_XL, HeaderDockAction, HeaderDockMenuItem, HeaderDockState,
    MGMT_CONTENT_MAX_W, PanelEmpty, PanelLoading, SPACE_LG, SPACE_MD, SPACE_SM,
    SPACE_XS, ThemeTokens, WIDE_DOCK_BREAKPOINT, WorkbenchEvent, WorkspaceToolKind,
    active_mono_font, centered_content, connection_avatar, connection_env_badge, db_type_badge_for,
    flat_row, form_cell, form_row, hairline_h_subtle, inline_feedback_banner, inline_spinner,
    neutral_badge, panel_toolbar, readonly_badge_for, section_group, segmented_meter,
    settings_card, stale_content_overlay, tinted_badge, zql_icon_button,
};

const POOL_AUTO_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const POOL_SIZE_PRESETS: &[usize] = &[5, 10, 20, 50, 100];

/// Filter mode for the per-connection pool list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum PoolFilter {
    #[default]
    All,
    ActiveOnly,
}

impl PoolFilter {
    fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::All => OpsMsg::PoolFilterAll.get(locale),
            Self::ActiveOnly => OpsMsg::PoolFilterActiveOnly.get(locale),
        }
    }
}

/// Real-time health classification derived strictly from `ConnectionPoolStats`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PoolHealth {
    Waiting,
    Full,
    Active,
    Idle,
    Standby,
}

pub(crate) fn classify_pool_health(pool: &ConnectionPoolStats) -> PoolHealth {
    if pool.waiting > 0 {
        PoolHealth::Waiting
    } else if pool.max_pool_size > 0 && pool.active >= pool.max_pool_size {
        PoolHealth::Full
    } else if pool.active > 0 {
        PoolHealth::Active
    } else if pool.idle > 0 {
        PoolHealth::Idle
    } else {
        PoolHealth::Standby
    }
}

fn pool_health_badge(health: PoolHealth, locale: Locale, tokens: &ThemeTokens) -> gpui_kit::Div {
    match health {
        PoolHealth::Waiting => {
            tinted_badge(OpsMsg::PoolHealthWaiting.get(locale), tokens.danger, tokens)
        }
        PoolHealth::Full => {
            tinted_badge(OpsMsg::PoolHealthFull.get(locale), tokens.warning, tokens)
        }
        PoolHealth::Active => {
            tinted_badge(OpsMsg::PoolHealthActive.get(locale), tokens.success, tokens)
        }
        PoolHealth::Idle => {
            tinted_badge(OpsMsg::PoolHealthIdle.get(locale), tokens.primary, tokens)
        }
        PoolHealth::Standby => neutral_badge(OpsMsg::PoolHealthStandby.get(locale), tokens),
    }
}

/// Aggregated live counters computed directly from `ConnectionPoolOverview`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PoolSummaryTotals {
    pub active_pools: usize,
    pub max_pools: usize,
    pub maximum_pool_size: usize,
    pub total_active: usize,
    pub total_idle: usize,
    pub total_connections: usize,
    pub total_waiting: usize,
    pub total_capacity: usize,
}

pub(crate) fn summarize_pool_overview(overview: &ConnectionPoolOverview) -> PoolSummaryTotals {
    let mut totals = PoolSummaryTotals {
        active_pools: overview.active_pools,
        max_pools: overview.max_pools,
        maximum_pool_size: overview.maximum_pool_size,
        ..Default::default()
    };
    for pool in &overview.pools {
        totals.total_active += pool.active;
        totals.total_idle += pool.idle;
        totals.total_connections += pool.total;
        totals.total_waiting += pool.waiting;
        totals.total_capacity += pool.max_pool_size;
    }
    totals
}

/// Filter pool entries: `ActiveOnly` keeps pools with in-flight borrowers or queued waiters.
pub(crate) fn filter_pool_stats(
    pools: &[ConnectionPoolStats],
    filter: PoolFilter,
) -> Vec<ConnectionPoolStats> {
    match filter {
        PoolFilter::All => pools.to_vec(),
        PoolFilter::ActiveOnly => pools
            .iter()
            .filter(|p| p.active > 0 || p.waiting > 0)
            .cloned()
            .collect(),
    }
}

/// Preset options for the global single-pool limit dropdown (preserving any custom persisted size).
pub(crate) fn pool_size_options(current: usize) -> Vec<usize> {
    let clamped = current.clamp(1, 100);
    let mut options: Vec<usize> = POOL_SIZE_PRESETS.to_vec();
    if !options.contains(&clamped) {
        options.push(clamped);
        options.sort_unstable();
    }
    options
}

/// Format an RFC3339 `last_used_at` timestamp into a concise relative or local time label.
pub(crate) fn format_pool_last_used(
    rfc3339: &str,
    now: DateTime<Utc>,
    locale: Locale,
) -> String {
    let trimmed = rfc3339.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) else {
        return trimmed.to_string();
    };
    let parsed_utc = parsed.with_timezone(&Utc);
    let delta_secs = now.signed_duration_since(parsed_utc).num_seconds();
    if delta_secs < 0 {
        return OpsMsg::PoolLastUsedJustNow.get(locale).to_string();
    }
    if delta_secs < 5 {
        return OpsMsg::PoolLastUsedJustNow.get(locale).to_string();
    }
    if delta_secs < 60 {
        return format_pool_seconds_ago(delta_secs, locale);
    }
    if delta_secs < 3600 {
        return format_pool_minutes_ago(delta_secs / 60, locale);
    }
    let local_dt = parsed_utc.with_timezone(&Local);
    let local_now = now.with_timezone(&Local);
    if local_dt.date_naive() == local_now.date_naive() {
        local_dt.format("%H:%M:%S").to_string()
    } else {
        local_dt.format("%m-%d %H:%M").to_string()
    }
}

/// Returns `true` only when `Diagnostics -> Pool` is the currently visible workspace panel.
pub(crate) fn is_pool_panel_visible(state: &AppState) -> bool {
    state.active_tab_id == Some(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics))
        && state.active_tool_section(WorkspaceToolKind::Diagnostics) == ManagementSection::Pool
}

// ---------------------------------------------------------------------------
// Connection Pool Monitor Panel (`ManagementSection::Pool`)
// ---------------------------------------------------------------------------

pub struct PoolOverviewPanelView {
    services: Arc<AppServices>,
    app_state: Entity<AppState>,
    overview: Option<ConnectionPoolOverview>,
    filter: PoolFilter,
    auto_refresh: bool,
    auto_refresh_gen: u64,
    reload_gen: u64,
    loading: bool,
    reaping: bool,
    updating_settings: bool,
    closing_conn_id: Option<i64>,
    error: Option<String>,
    status_msg: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}

impl PoolOverviewPanelView {
    pub fn new(
        services: Arc<AppServices>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        let sub = cx.subscribe_in(
            &app_state,
            window,
            |this, state, ev: &WorkbenchEvent, window, cx| match ev {
                WorkbenchEvent::ActivateTab(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics))
                    if is_pool_panel_visible(state.read(cx)) =>
                {
                    this.sync_header_dock(cx);
                    this.reload(window, cx);
                }
                WorkbenchEvent::OpenManagement(ManagementSection::Pool)
                    if is_pool_panel_visible(state.read(cx)) =>
                {
                    this.sync_header_dock(cx);
                    this.reload(window, cx);
                }
                WorkbenchEvent::LanguageChanged(_) => {
                    this.sync_header_dock(cx);
                    cx.notify();
                }
                WorkbenchEvent::ConnectionsChanged => {
                    if is_pool_panel_visible(state.read(cx)) {
                        this.reload(window, cx);
                    } else {
                        cx.notify();
                    }
                }
                WorkbenchEvent::HeaderDockActionClicked(action_id)
                    if is_pool_panel_visible(state.read(cx)) =>
                {
                    match action_id.as_str() {
                        "pool.refresh" => this.reload(window, cx),
                        "pool.filter.all" => this.set_filter(PoolFilter::All, cx),
                        "pool.filter.active" => this.set_filter(PoolFilter::ActiveOnly, cx),
                        _ => {}
                    }
                }
                _ => {}
            },
        );
        let mut view = Self {
            services,
            app_state,
            overview: None,
            filter: PoolFilter::All,
            auto_refresh: false,
            auto_refresh_gen: 0,
            reload_gen: 0,
            loading: false,
            reaping: false,
            updating_settings: false,
            closing_conn_id: None,
            error: None,
            status_msg: None,
            _subscriptions: vec![obs, sub],
        };
        view.sync_header_dock(cx);
        view.reload(window, cx);
        view
    }

    fn sync_header_dock(&self, cx: &mut Context<Self>) {
        let (visible, locale) = {
            let st = self.app_state.read(cx);
            (is_pool_panel_visible(st), st.locale())
        };
        if !visible {
            return;
        }
        let actions = vec![
            HeaderDockAction {
                id: "pool.filter".into(),
                label: self.filter.label(locale).into(),
                shortcut: None,
                primary: false,
                danger: false,
                disabled: false,
            },
            HeaderDockAction {
                id: "pool.refresh".into(),
                label: OpsMsg::PoolRefreshBtn.get(locale).into(),
                shortcut: None,
                primary: true,
                danger: false,
                disabled: self.loading,
            },
        ];
        let mut menus = HashMap::new();
        menus.insert(
            "pool.filter".to_string(),
            vec![
                HeaderDockMenuItem::new("pool.filter.all", OpsMsg::PoolFilterAll.get(locale))
                    .checked(self.filter == PoolFilter::All),
                HeaderDockMenuItem::new(
                    "pool.filter.active",
                    OpsMsg::PoolFilterActiveOnly.get(locale),
                )
                .checked(self.filter == PoolFilter::ActiveOnly),
            ],
        );
        let total_waiting = self
            .overview
            .as_ref()
            .map(|ov| summarize_pool_overview(ov).total_waiting)
            .unwrap_or(0);
        let (badge_text, badge_tone) = if total_waiting > 0 {
            (
                Some(format_pool_dock_waiting(total_waiting, locale)),
                DockBadgeTone::Warning,
            )
        } else {
            (None, DockBadgeTone::Default)
        };
        self.app_state.update(cx, |s, cx| {
            s.set_header_dock_with_menus(
                HeaderDockState {
                    actions,
                    badge_text,
                },
                badge_tone,
                menus,
                cx,
            );
        });
    }

    fn set_filter(&mut self, filter: PoolFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.sync_header_dock(cx);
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
                    .timer(POOL_AUTO_REFRESH_INTERVAL)
                    .await;
                let mut keep_going = false;
                let _ = weak.update_in(cx, |this, window, cx| {
                    if this.auto_refresh && this.auto_refresh_gen == refresh_gen {
                        keep_going = true;
                        let visible = is_pool_panel_visible(this.app_state.read(cx));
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
        self.loading = true;
        self.error = None;
        self.sync_header_dock(cx);
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio(async move { services.engine.pool_overview().await }).await;
            update_weak(&weak, cx, |this, _, cx| {
                if this.reload_gen != reload_rev {
                    return;
                }
                this.loading = false;
                match res {
                    Ok(ov) => {
                        this.overview = Some(ov);
                        this.error = None;
                    }
                    Err(err) => {
                        this.error = Some(err.message);
                    }
                }
                this.sync_header_dock(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn update_max_pool_size(&mut self, size: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.updating_settings {
            return;
        }
        let clamped = size.clamp(1, 100);
        if self
            .overview
            .as_ref()
            .is_some_and(|ov| ov.maximum_pool_size == clamped)
        {
            return;
        }
        self.updating_settings = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res = run_on_tokio_result(async move {
                services
                    .engine
                    .update_pool_settings(clamped as i32, "desktop")
                    .await
            })
            .await;
            update_weak(&weak, cx, |this, window, cx| {
                this.updating_settings = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok(updated) => {
                        this.status_msg = Some((
                            true,
                            format_pool_size_updated(updated.maximum_pool_size as usize, locale),
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn reap_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reaping {
            return;
        }
        self.reaping = true;
        self.status_msg = None;
        cx.notify();

        let services = self.services.clone();
        let weak = cx.entity().downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let res =
                run_on_tokio(async move { services.engine.reap_idle_resources().await }).await;
            update_weak(&weak, cx, |this, window, cx| {
                this.reaping = false;
                let locale = this.app_state.read(cx).locale();
                match res {
                    Ok((sessions, pools, agents)) => {
                        this.status_msg = Some((
                            true,
                            format_pool_reaped_summary(sessions, pools, agents, locale),
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn evict_pool(
        &mut self,
        connection_id: i64,
        connection_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing_conn_id.is_some() {
            return;
        }
        let (profile, locale) = {
            let st = self.app_state.read(cx);
            (st.connection_by_id(connection_id).cloned(), st.locale())
        };
        let services = self.services.clone();
        let app_state = self.app_state.clone();
        let weak = cx.entity().downgrade();

        cx.spawn_in(window, async move |_, cx| {
            let is_prod = profile
                .as_ref()
                .is_some_and(|p| p.environment == Environment::Prod);
            if is_prod {
                let prod_ok = ensure_production_confirmation(
                    app_state,
                    profile,
                    format_pool_evict_action(&connection_name, locale),
                    Some(format_pool_evict_desc(&connection_name, locale)),
                    cx,
                )
                .await;
                if prod_ok.is_err() {
                    return;
                }
            } else {
                let confirmed = request_confirmation(
                    app_state,
                    ConfirmationPrompt::NoticeConfirm {
                        title: format_pool_evict_title(&connection_name, locale),
                        description: format_pool_evict_desc(&connection_name, locale),
                        confirm_label: OpsMsg::PoolEvictConfirmBtn.get(locale).into(),
                        danger: true,
                    },
                    cx,
                )
                .await;
                if confirmed.is_none() {
                    return;
                }
            }

            let mut started = false;
            let _ = weak.update_in(cx, |this, _, cx| {
                if this.closing_conn_id.is_none() {
                    this.closing_conn_id = Some(connection_id);
                    this.status_msg = None;
                    started = true;
                    cx.notify();
                }
            });
            if !started {
                return;
            }

            let res = run_on_tokio_result(async move {
                services
                    .engine
                    .close_pool_checked(connection_id, "desktop")
                    .await
            })
            .await;

            update_weak(&weak, cx, |this, window, cx| {
                this.closing_conn_id = None;
                let cur_locale = this.app_state.read(cx).locale();
                match res {
                    Ok(evicted) => {
                        this.status_msg = Some((
                            true,
                            format_pool_evicted_ok(&connection_name, evicted, cur_locale),
                        ));
                        this.reload(window, cx);
                    }
                    Err(err) => {
                        this.status_msg = Some((false, err.message));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn render_metric_cell(
        label: &'static str,
        value: String,
        value_color: u32,
        suffix: Option<String>,
        tokens: &ThemeTokens,
    ) -> gpui_kit::Div {
        form_cell()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(label),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_XS))
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(active_mono_font())
                            .text_size(px(FONT_XL))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(ThemeTokens::color(value_color))
                            .child(value),
                    )
                    .when_some(suffix, |d, suf| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(FONT_SM))
                                .text_color(ThemeTokens::color(tokens.text_muted))
                                .child(suf),
                        )
                    }),
            )
    }

    fn render_filter_dropdown(
        &self,
        id: &'static str,
        locale: Locale,
        cx: &Context<Self>,
    ) -> DropdownSelect {
        let entity = cx.entity().clone();
        let e_all = entity.clone();
        let e_active = entity;
        DropdownSelect::new(id)
            .sm()
            .locale(locale)
            .tooltip(OpsMsg::PoolFilterTooltip.get(locale))
            .item(
                DropdownOption::new("pool-filter-all", OpsMsg::PoolFilterAll.get(locale))
                    .icon(IconName::ListFilter)
                    .selected(self.filter == PoolFilter::All)
                    .on_select(move |_, cx| {
                        e_all.update(cx, |this, cx| this.set_filter(PoolFilter::All, cx));
                    }),
            )
            .item(
                DropdownOption::new(
                    "pool-filter-active",
                    OpsMsg::PoolFilterActiveOnly.get(locale),
                )
                .icon(IconName::Activity)
                .selected(self.filter == PoolFilter::ActiveOnly)
                .on_select(move |_, cx| {
                    e_active.update(cx, |this, cx| this.set_filter(PoolFilter::ActiveOnly, cx));
                }),
            )
    }

    fn render_max_size_dropdown(
        &self,
        current_max: usize,
        locale: Locale,
        cx: &Context<Self>,
    ) -> DropdownSelect {
        let entity = cx.entity().clone();
        let options = pool_size_options(current_max);
        DropdownSelect::new("pool-max-size-dropdown")
            .sm()
            .locale(locale)
            .disabled(self.updating_settings)
            .tooltip(OpsMsg::PoolGlobalMaxSizeTooltip.get(locale))
            .items(options.into_iter().map(|sz| {
                let ent = entity.clone();
                DropdownOption::new(
                    format!("pool-max-{sz}"),
                    format_pool_max_size_option(sz, locale),
                )
                .selected(sz == current_max)
                .on_select(move |window, cx| {
                    ent.update(cx, |this, cx| this.update_max_pool_size(sz, window, cx));
                })
            }))
    }
}

impl Render for PoolOverviewPanelView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_docked = window.viewport_size().width >= px(WIDE_DOCK_BREAKPOINT);
        let (tokens, locale, has_any_connections) = {
            let st = self.app_state.read(cx);
            (st.tokens(), st.locale(), !st.connections.is_empty())
        };

        let inline_toolbar = (!is_docked).then(|| {
            div()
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
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .min_w_0()
                                .child(self.render_filter_dropdown(
                                    "pool-filter-inline",
                                    locale,
                                    cx,
                                )),
                        )
                        .child(
                            Button::new("pool-refresh-inline")
                                .primary()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label(OpsMsg::PoolRefreshBtn.get(locale))
                                .loading(self.loading)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.reload(window, cx)),
                                ),
                        ),
                )
        });

        let body = if self.loading && self.overview.is_none() {
            PanelLoading::render(OpsMsg::PoolLoading.get(locale), &tokens).into_any_element()
        } else if let Some(ref err) = self.error
            && self.overview.is_none()
        {
            ErrorBanner::render_for(
                "pool-retry",
                err.clone(),
                Some(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                locale,
                &tokens,
            )
            .into_any_element()
        } else if let Some(ref overview) = self.overview {
            let totals = summarize_pool_overview(overview);
            let visible_pools = filter_pool_stats(&overview.pools, self.filter);
            let visible_count = visible_pools.len();
            let now = Utc::now();

            let pool_slots_denom = totals.max_pools.max(1) as f32;
            let conn_cap_denom = totals.total_capacity.max(1) as f32;
            let meter_segments = if totals.total_capacity > 0 {
                vec![
                    (totals.total_active as f32 / conn_cap_denom, tokens.success),
                    (totals.total_idle as f32 / conn_cap_denom, tokens.primary),
                ]
            } else {
                vec![(
                    totals.active_pools as f32 / pool_slots_denom,
                    tokens.primary,
                )]
            };

            let total_waiting_el = if totals.total_waiting > 0 {
                tinted_badge(
                    format_pool_waiting_count(totals.total_waiting, locale),
                    tokens.danger,
                    &tokens,
                )
                .into_any_element()
            } else {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_muted))
                    .child(OpsMsg::PoolMetricWaitingNone.get(locale))
                    .into_any_element()
            };

            let overview_card = settings_card(&tokens)
                .child(
                    form_row()
                        .child(Self::render_metric_cell(
                            OpsMsg::PoolMetricActivePools.get(locale),
                            totals.active_pools.to_string(),
                            if totals.active_pools > 0 {
                                tokens.primary
                            } else {
                                tokens.text
                            },
                            Some(format!("/ {}", totals.max_pools)),
                            &tokens,
                        ))
                        .child(Self::render_metric_cell(
                            OpsMsg::PoolMetricCheckedOut.get(locale),
                            totals.total_active.to_string(),
                            if totals.total_active > 0 {
                                tokens.success
                            } else {
                                tokens.text
                            },
                            None,
                            &tokens,
                        ))
                        .child(Self::render_metric_cell(
                            OpsMsg::PoolMetricIdle.get(locale),
                            totals.total_idle.to_string(),
                            if totals.total_idle > 0 {
                                tokens.primary
                            } else {
                                tokens.text
                            },
                            None,
                            &tokens,
                        ))
                        .child(
                            form_cell()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_muted))
                                        .child(OpsMsg::PoolMetricTotal.get(locale)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .font_family(active_mono_font())
                                                .text_size(px(FONT_XL))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(totals.total_connections.to_string()),
                                        )
                                        .child(total_waiting_el),
                                ),
                        ),
                )
                .child(segmented_meter(&meter_segments, 4.0, &tokens))
                .child(hairline_h_subtle(&tokens))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_SM))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(OpsMsg::PoolGlobalMaxSizeLabel.get(locale)),
                                )
                                .child(self.render_max_size_dropdown(
                                    totals.maximum_pool_size,
                                    locale,
                                    cx,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(SPACE_MD))
                                .flex_shrink_0()
                                .child(
                                    Switch::new("pool-auto-refresh")
                                        .checked(self.auto_refresh)
                                        .label(OpsMsg::PoolAutoRefreshToggle.get(locale))
                                        .on_change(cx.listener(
                                            |this, checked: &bool, window, cx| {
                                                this.set_auto_refresh(*checked, window, cx);
                                            },
                                        )),
                                )
                                .child(
                                    Button::new("pool-reap-idle")
                                        .secondary()
                                        .small()
                                        .label(OpsMsg::PoolReapIdleBtn.get(locale))
                                        .tooltip(OpsMsg::PoolReapIdleTooltip.get(locale))
                                        .loading(self.reaping)
                                        .disabled(self.reaping || totals.active_pools == 0)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reap_idle(window, cx);
                                        })),
                                ),
                        ),
                );

            let list_content = if overview.pools.is_empty() {
                div()
                    .w_full()
                    .py(px(SPACE_LG))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .child(PanelEmpty::render(
                        IconName::Activity,
                        OpsMsg::PoolEmptyTitle.get(locale),
                        Some(OpsMsg::PoolEmptySubtitle.get(locale).into()),
                        &tokens,
                    ))
                    .when(!has_any_connections, |d| {
                        d.child(
                            Button::new("pool-empty-open-conns")
                                .secondary()
                                .small()
                                .icon(IconName::Plug)
                                .label(SettingsMsg::DrawerOpenConnections.get(locale))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app_state.update(cx, |s, cx| {
                                        s.open_tool(WorkspaceToolKind::Connections, None, cx);
                                    });
                                })),
                        )
                    })
                    .into_any_element()
            } else if visible_pools.is_empty() {
                div()
                    .w_full()
                    .py(px(SPACE_LG))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(SPACE_MD))
                    .child(PanelEmpty::render(
                        IconName::ListFilter,
                        OpsMsg::PoolFilteredEmptyTitle.get(locale),
                        Some(OpsMsg::PoolFilteredEmptySubtitle.get(locale).into()),
                        &tokens,
                    ))
                    .child(
                        Button::new("pool-clear-filter")
                            .secondary()
                            .small()
                            .label(OpsMsg::PoolShowAllBtn.get(locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_filter(PoolFilter::All, cx);
                            })),
                    )
                    .into_any_element()
            } else {
                let st_read = self.app_state.read(cx);
                let row_profiles: Vec<_> = visible_pools
                    .iter()
                    .map(|p| st_read.connection_by_id(p.connection_id).cloned())
                    .collect();
                let entity = cx.entity().clone();
                let app_state_nav = self.app_state.clone();
                let closing_id = self.closing_conn_id;
                let total_rows = visible_pools.len();

                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .children(visible_pools.into_iter().zip(row_profiles).enumerate().map(
                        |(idx, (pool, profile))| {
                            let health = classify_pool_health(&pool);
                            let denom = pool.max_pool_size.max(1) as f32;
                            let active_frac = (pool.active as f32 / denom).clamp(0.0, 1.0);
                            let idle_frac = (pool.idle as f32 / denom).clamp(0.0, 1.0);
                            let last_used_short =
                                format_pool_last_used(&pool.last_used_at, now, locale);
                            let last_used_label =
                                format_pool_last_used_label(&last_used_short, locale);
                            let last_used_raw = pool.last_used_at.clone();
                            let endpoint_hint = profile
                                .as_ref()
                                .map(|c| summarize_connection_endpoint(c.db_type, &c.jdbc_url));
                            let name_tip = match &endpoint_hint {
                                Some(ep) if !ep.is_empty() && ep != "-" => {
                                    format!("{} · {ep}", pool.connection_name)
                                }
                                _ => pool.connection_name.clone(),
                            };
                            let env = profile.as_ref().map(|c| c.environment);
                            let is_closing = closing_id == Some(pool.connection_id);
                            let is_last = idx + 1 == total_rows;

                            let conn_id = pool.connection_id;
                            let conn_name_evict = pool.connection_name.clone();
                            let ent_evict = entity.clone();
                            let st_conns = app_state_nav.clone();

                            let right_action = if is_closing {
                                div()
                                    .size(px(24.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(inline_spinner(tokens.primary))
                                    .into_any_element()
                            } else {
                                zql_icon_button(("pool-row-menu", idx), IconName::Ellipsis)
                                    .tooltip(OpsMsg::PoolRowMenuTooltip.get(locale))
                                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                                        let st_open = st_conns.clone();
                                        let ent_close = ent_evict.clone();
                                        let cname = conn_name_evict.clone();
                                        menu.min_w(px(196.0))
                                            .item(
                                                PopupMenuItem::new(
                                                    OpsMsg::PoolMenuOpenConnections.get(locale),
                                                )
                                                .icon(IconName::Plug)
                                                .on_click(move |_, _, cx| {
                                                    st_open.update(cx, |s, cx| {
                                                        s.open_tool(
                                                            WorkspaceToolKind::Connections,
                                                            None,
                                                            cx,
                                                        );
                                                    });
                                                }),
                                            )
                                            .separator()
                                            .item(
                                                PopupMenuItem::new(
                                                    OpsMsg::PoolMenuEvictPool.get(locale),
                                                )
                                                .icon(IconName::CircleSlash)
                                                .danger()
                                                .disabled(closing_id.is_some())
                                                .on_click(move |_, window, cx| {
                                                    let name = cname.clone();
                                                    ent_close.update(cx, |this, cx| {
                                                        this.evict_pool(conn_id, name, window, cx);
                                                    });
                                                }),
                                            )
                                    })
                                    .into_any_element()
                            };

                            let mut row = flat_row(&tokens);
                            if is_last {
                                row = row.border_b_0();
                            }
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .gap(px(SPACE_MD))
                                    .child(connection_avatar(
                                        Some(pool.db_type),
                                        env,
                                        28.0,
                                        &tokens,
                                    ))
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
                                                    .w_full()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .child(
                                                        div()
                                                            .id(("pool-row-name", idx))
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(px(FONT_MD))
                                                            .font_weight(
                                                                gpui_kit::FontWeight::MEDIUM,
                                                            )
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text,
                                                            ))
                                                            .tooltip(move |window, cx| {
                                                                Tooltip::new(name_tip.clone())
                                                                    .build(window, cx)
                                                            })
                                                            .child(pool.connection_name),
                                                    )
                                                    .child(db_type_badge_for(
                                                        pool.db_type,
                                                        locale,
                                                        &tokens,
                                                    ))
                                                    .when_some(profile.as_ref(), |d, c| {
                                                        let mut d = d.child(connection_env_badge(
                                                            c.environment,
                                                            &c.tags,
                                                            &tokens,
                                                        ));
                                                        if c.readonly {
                                                            d = d.child(readonly_badge_for(
                                                                locale, &tokens,
                                                            ));
                                                        }
                                                        d
                                                    })
                                                    .child(pool_health_badge(
                                                        health, locale, &tokens,
                                                    ))
                                                    .when(pool.ssh_active, |d| {
                                                        d.child(tinted_badge(
                                                            OpsMsg::PoolSshActiveBadge.get(locale),
                                                            tokens.env_test,
                                                            &tokens,
                                                        ))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .w_full()
                                                    .min_w_0()
                                                    .overflow_hidden()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_MD))
                                                    .child(
                                                        div()
                                                            .w(px(76.0))
                                                            .flex_shrink_0()
                                                            .child(segmented_meter(
                                                                &[
                                                                    (active_frac, tokens.success),
                                                                    (idle_frac, tokens.primary),
                                                                ],
                                                                5.0,
                                                                &tokens,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex_1()
                                                            .overflow_hidden()
                                                            .truncate()
                                                            .font_family(active_mono_font())
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                if pool.waiting > 0 {
                                                                    tokens.danger
                                                                } else {
                                                                    tokens.text_secondary
                                                                },
                                                            ))
                                                            .child(format_pool_row_metrics(
                                                                pool.active,
                                                                pool.idle,
                                                                pool.total,
                                                                pool.max_pool_size,
                                                                pool.waiting,
                                                                locale,
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(("pool-row-used", idx))
                                                            .flex_shrink_0()
                                                            .text_size(px(FONT_SM))
                                                            .text_color(ThemeTokens::color(
                                                                tokens.text_muted,
                                                            ))
                                                            .when(
                                                                !last_used_raw.is_empty(),
                                                                |d| {
                                                                    d.tooltip(move |window, cx| {
                                                                        Tooltip::new(
                                                                            last_used_raw.clone(),
                                                                        )
                                                                        .build(window, cx)
                                                                    })
                                                                },
                                                            )
                                                            .child(last_used_label),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(div().flex_shrink_0().child(right_action))
                        },
                    ))
                    .into_any_element()
            };

            let list_trailing = (self.filter == PoolFilter::ActiveOnly).then(|| {
                tinted_badge(
                    OpsMsg::PoolFilterActiveOnly.get(locale),
                    tokens.primary,
                    &tokens,
                )
                .into_any_element()
            });

            div()
                .id("pool-scroll")
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    centered_content()
                        .child(section_group(
                            OpsMsg::PoolOverviewTitle.get(locale),
                            Some(OpsMsg::PoolOverviewFootnote.get(locale).into()),
                            None,
                            overview_card,
                            &tokens,
                        ))
                        .child(section_group(
                            format_pool_list_header(
                                visible_count,
                                overview.pools.len(),
                                self.filter == PoolFilter::ActiveOnly,
                                locale,
                            ),
                            None,
                            list_trailing,
                            settings_card(&tokens).child(list_content),
                            &tokens,
                        )),
                )
                .when(self.loading, |d| {
                    d.child(stale_content_overlay("pool-stale-overlay", &tokens))
                })
                .into_any_element()
        } else {
            PanelEmpty::render(
                IconName::Activity,
                OpsMsg::PoolEmptyTitle.get(locale),
                Some(OpsMsg::PoolEmptySubtitle.get(locale).into()),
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
            .when_some(inline_toolbar, |d, bar| d.child(bar))
            .when_some(self.status_msg.clone(), |d, (ok, msg)| {
                d.child(
                    div()
                        .w_full()
                        .max_w(px(MGMT_CONTENT_MAX_W))
                        .mx_auto()
                        .flex_shrink_0()
                        .child(inline_feedback_banner(ok, msg, &tokens)),
                )
            })
            .when_some(
                self.error
                    .clone()
                    .filter(|_| self.overview.is_some()),
                |d, err| {
                    d.child(
                        div()
                            .w_full()
                            .max_w(px(MGMT_CONTENT_MAX_W))
                            .mx_auto()
                            .flex_shrink_0()
                            .child(inline_feedback_banner(false, err, &tokens)),
                    )
                },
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use zql_core::DbType;

    fn sample_pool(
        id: i64,
        name: &str,
        active: usize,
        idle: usize,
        waiting: usize,
        max_pool_size: usize,
    ) -> ConnectionPoolStats {
        ConnectionPoolStats {
            connection_id: id,
            connection_name: name.into(),
            db_type: DbType::PostgreSql,
            active,
            idle,
            total: active + idle,
            waiting,
            max_pool_size,
            ssh_active: false,
            last_used_at: "2026-12-31T07:00:00Z".into(),
        }
    }

    #[test]
    fn classifies_pool_health_tiers_from_real_counters() {
        assert_eq!(
            classify_pool_health(&sample_pool(1, "wait", 10, 0, 2, 10)),
            PoolHealth::Waiting
        );
        assert_eq!(
            classify_pool_health(&sample_pool(2, "full", 10, 0, 0, 10)),
            PoolHealth::Full
        );
        assert_eq!(
            classify_pool_health(&sample_pool(3, "active", 3, 2, 0, 10)),
            PoolHealth::Active
        );
        assert_eq!(
            classify_pool_health(&sample_pool(4, "idle", 0, 4, 0, 10)),
            PoolHealth::Idle
        );
        assert_eq!(
            classify_pool_health(&sample_pool(5, "standby", 0, 0, 0, 10)),
            PoolHealth::Standby
        );
    }

    #[test]
    fn summarizes_and_filters_pool_overview_accurately() {
        let ov = ConnectionPoolOverview {
            max_pools: 50,
            active_pools: 3,
            maximum_pool_size: 10,
            pools: vec![
                sample_pool(1, "prod-pg", 2, 3, 0, 10),
                sample_pool(2, "dev-sqlite", 0, 1, 0, 10),
                sample_pool(3, "busy-mysql", 10, 0, 2, 10),
            ],
        };
        let totals = summarize_pool_overview(&ov);
        assert_eq!(totals.active_pools, 3);
        assert_eq!(totals.max_pools, 50);
        assert_eq!(totals.maximum_pool_size, 10);
        assert_eq!(totals.total_active, 12);
        assert_eq!(totals.total_idle, 4);
        assert_eq!(totals.total_connections, 16);
        assert_eq!(totals.total_waiting, 2);
        assert_eq!(totals.total_capacity, 30);

        assert_eq!(filter_pool_stats(&ov.pools, PoolFilter::All).len(), 3);
        let active = filter_pool_stats(&ov.pools, PoolFilter::ActiveOnly);
        let ids: Vec<i64> = active.iter().map(|p| p.connection_id).collect();
        assert_eq!(ids, vec![1, 3]);
    }

    #[test]
    fn pool_visibility_guard_matches_only_diagnostics_pool_subtab() {
        let mut state = AppState::new(None);
        assert!(!is_pool_panel_visible(&state));

        state.active_tab_id = Some(DocumentTabId::Tool(WorkspaceToolKind::Diagnostics));
        state
            .tool_sections
            .insert(WorkspaceToolKind::Diagnostics, ManagementSection::Pool);
        assert!(is_pool_panel_visible(&state));

        state
            .tool_sections
            .insert(WorkspaceToolKind::Diagnostics, ManagementSection::Sessions);
        assert!(!is_pool_panel_visible(&state));

        state
            .tool_sections
            .insert(WorkspaceToolKind::Diagnostics, ManagementSection::Pool);
        state.active_tab_id = Some(DocumentTabId::Tool(WorkspaceToolKind::Connections));
        assert!(!is_pool_panel_visible(&state));
    }

    #[test]
    fn pool_size_options_keep_presets_and_preserve_custom_values() {
        assert_eq!(pool_size_options(10), vec![5, 10, 20, 50, 100]);
        assert_eq!(pool_size_options(15), vec![5, 10, 15, 20, 50, 100]);
        assert_eq!(pool_size_options(0), vec![1, 5, 10, 20, 50, 100]);
    }

    #[test]
    fn formats_last_used_timestamps_cleanly_across_locales() {
        let now = Utc.with_ymd_and_hms(2026, 12, 31, 7, 10, 0).unwrap();
        assert_eq!(format_pool_last_used("", now, Locale::En), "—");
        assert_eq!(
            format_pool_last_used("2026-12-31T07:09:58Z", now, Locale::En),
            "Just now"
        );
        assert_eq!(
            format_pool_last_used("2026-12-31T07:09:58Z", now, Locale::ZhCn),
            "刚刚"
        );
        assert_eq!(
            format_pool_last_used("2026-12-31T07:09:30Z", now, Locale::En),
            "30s ago"
        );
        assert_eq!(
            format_pool_last_used("2026-12-31T07:05:00Z", now, Locale::ZhTw),
            "5 分鐘前"
        );
    }
}
