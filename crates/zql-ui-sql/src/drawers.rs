use crate::i18n::{DrawerMsg, drawers as i18n_drawers};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _, Subscription,
    UniformListScrollHandle, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        searchable_list::SearchableVec,
        select::{SelectEvent, SelectState},
    },
    div, px, uniform_list,
};
use zql_core::i18n::{Locale, current_locale};
use zql_core::{
    DbType, ErrorCode, ExecutionGuard, ScriptEofAction, ScriptTransactionMode, StatementKind,
    ZqlResult,
};
use zql_dialects::{DetailedStatementKind, SqlClassifier, SqlParameters, SqlSplitter};
use zql_engine::{EngineHub, SqlExecuteRequest, SqlExecutionRegistry, SqlScriptRequest};
use zql_store::{
    SqlFileExecutionRecord, SqlHistoryQuery, SqlHistoryRecord, SqlHistoryStats, SqlSnippetRecord,
    SqlSnippetRequest, crypto::CryptoService,
};
use zql_ui_shell::{
    AppState, CONTROL_MD, ConfirmationPrompt, DRAWER_BROWSE_WIDTH, DrawerShell, DropdownOption,
    DropdownSelect, FONT_MD, FONT_SM, FONT_XL, FONT_XS, ICON_XS, OverlayCloseCallback, PanelEmpty,
    PanelLoading, PlainSelectItem, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS,
    SegmentedControl, SegmentedOption, ThemeTokens, WorkbenchEvent, active_mono_font,
    connection_avatar, connection_env_badge, db_type_badge_for, form_row, inline_feedback_banner,
    labeled_field, neutral_badge, progress_bar, readonly_badge_for, status_beacon, status_dot,
    styled_form_select, tinted_badge, zql_icon_button, zql_tool_button,
};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const DRAWER_SEARCH_DEBOUNCE_MS: u64 = 150;
const HISTORY_ROW_HEIGHT: f32 = 82.0;

pub type LoadSqlCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type InsertSqlCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Request payload passed to `SqlFileExecutionDrawer::on_submit_file` so `zql-app` can route
/// large SQL files directly to `OpsHub::sql_files` (streaming, no 500-statement cap).
#[derive(Clone, Debug)]
pub struct SqlFileSubmitRequest {
    pub connection_id: i64,
    pub schema_name: Option<String>,
    pub file_path: String,
    pub transaction_mode: ScriptTransactionMode,
    pub end_of_file_action: ScriptEofAction,
    pub production_confirmation: Option<String>,
    pub unscoped_mutation_confirmed: bool,
}

pub type SqlFileSubmitHook = Arc<
    dyn Fn(SqlFileSubmitRequest) -> Pin<Box<dyn Future<Output = ZqlResult<SqlFileExecutionRecord>> + Send>>
        + Send
        + Sync,
>;

/// Target descriptor passed to [`SqlFileCancelHook`] so `zql-app` can cancel the active
/// `OpsHub::sql_file` operation via `BackgroundTaskCoordinator` (`sqlfile:<job_id>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlFileCancelTarget {
    pub connection_id: i64,
    pub job_id: Option<i64>,
    pub operation_id: Option<String>,
    pub file_path: String,
}

pub type SqlFileCancelHook = Arc<
    dyn Fn(SqlFileCancelTarget) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync,
>;

const HISTORY_PAGE_SIZE: usize = 50;
const HISTORY_SEARCH_DEBOUNCE_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDrawerTab {
    Records,
    Stats,
}

fn classify_sql_verb_badge(sql: &str, tokens: &ThemeTokens) -> (&'static str, u32) {
    let first = sql
        .split_whitespace()
        .find(|tok| !tok.starts_with("--") && !tok.starts_with("/*"))
        .unwrap_or("")
        .trim_start_matches('(')
        .to_ascii_uppercase();
    match first.as_str() {
        "SELECT" | "WITH" | "SHOW" | "DESC" | "DESCRIBE" | "VALUES" => ("SELECT", tokens.object_table),
        "EXPLAIN" => ("EXPLAIN", tokens.code_type),
        "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" => ("DML", tokens.warning),
        "CREATE" | "ALTER" | "DROP" | "TRUNCATE" | "RENAME" | "COMMENT" => ("DDL", tokens.object_routine),
        "BEGIN" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" => ("TX", tokens.primary),
        _ => ("SQL", tokens.text_secondary),
    }
}

fn compact_timestamp(iso: &str) -> String {
    let s = iso.trim();
    if let Some((date_part, time_part)) = s.split_once('T') {
        let short_date = date_part.get(5..).unwrap_or(date_part);
        let short_time = time_part.get(..8).unwrap_or(time_part);
        format!("{short_date} {short_time}")
    } else {
        s.chars().take(16).collect()
    }
}

fn parse_db_type_code(raw: &str) -> Option<DbType> {
    DbType::ALL
        .iter()
        .copied()
        .find(|dt| dt.code().eq_ignore_ascii_case(raw.trim()))
}

/// 720px SQL History & Statistics Drawer.
pub struct SqlHistoryDrawer {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    overlay_key: String,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    tab: HistoryDrawerTab,
    search_input: Entity<InputState>,
    search_debounce_seq: u64,
    status_filter: Option<String>,
    connection_id: Option<i64>,
    records: Vec<SqlHistoryRecord>,
    has_more: bool,
    loading_records: bool,
    loading_more: bool,
    load_error: Option<String>,
    load_generation: u64,
    stats: Option<SqlHistoryStats>,
    records_scroll: UniformListScrollHandle,
    stats_dirty: bool,
    loading_stats: bool,
    stats_generation: u64,
    pub on_load_sql: Option<LoadSqlCallback>,
    _subscriptions: Vec<Subscription>,
}

impl SqlHistoryDrawer {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let overlay_key = format!("sql-history:{:?}", cx.entity_id());
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::HistorySearchPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let input_sub = cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.schedule_debounced_reload(cx);
            }
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.search_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DrawerMsg::HistorySearchPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            overlay_key,
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            tab: HistoryDrawerTab::Records,
            search_input,
            search_debounce_seq: 0,
            status_filter: None,
            connection_id: None,
            records: Vec::new(),
            has_more: false,
            loading_records: false,
            loading_more: false,
            load_error: None,
            load_generation: 0,
            stats: None,
            records_scroll: UniformListScrollHandle::new(),
            stats_dirty: true,
            loading_stats: false,
            stats_generation: 0,
            on_load_sql: None,
            _subscriptions: vec![input_sub, lang_sub, app_obs],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, connection_id: Option<i64>, cx: &mut Context<Self>) {
        if self.connection_id != connection_id {
            self.stats = None;
        }
        self.connection_id = connection_id;
        self.stats_dirty = true;
        self.open = true;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, true);
        });
        self.reload(cx);
        if self.tab == HistoryDrawerTab::Stats {
            self.load_stats_if_needed(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.search_debounce_seq = self.search_debounce_seq.wrapping_add(1);
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, false);
        });
        cx.notify();
    }

    fn schedule_debounced_reload(&mut self, cx: &mut Context<Self>) {
        self.search_debounce_seq = self.search_debounce_seq.wrapping_add(1);
        let seq = self.search_debounce_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(HISTORY_SEARCH_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.open && this.search_debounce_seq == seq {
                    this.reload(cx);
                }
            });
        })
        .detach();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.fetch_records_page(0, false, cx);
    }

    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_records || self.loading_more || !self.has_more {
            return;
        }
        let next_offset = self.records.len();
        self.fetch_records_page(next_offset, true, cx);
    }

    fn fetch_records_page(&mut self, offset: usize, append: bool, cx: &mut Context<Self>) {
        let kw = self.search_input.read(cx).value().trim().to_string();
        let query = SqlHistoryQuery {
            connection_id: self.connection_id,
            status: self.status_filter.clone(),
            actor: None,
            keyword: (!kw.is_empty()).then_some(kw),
            limit: Some(HISTORY_PAGE_SIZE + 1),
            offset: Some(offset),
        };
        self.load_generation = self.load_generation.wrapping_add(1);
        let generation = self.load_generation;
        self.load_error = None;
        if append {
            self.loading_more = true;
        } else {
            self.loading_records = true;
            self.loading_more = false;
            self.has_more = false;
        }
        cx.notify();

        let engine = self.engine.clone();
        let app_state = self.app_state.clone();
        let req_locale = app_state.read(cx).locale();
        if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            cx.spawn(async move |this, cx| {
                let outcome = rt_handle
                    .spawn_blocking(move || {
                        zql_core::i18n::with_locale(req_locale, || {
                            engine.store.list_sql_history(&query)
                        })
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.load_generation != generation {
                        return;
                    }
                    this.loading_records = false;
                    this.loading_more = false;
                    let locale = app_state.read(cx).locale();
                    match outcome {
                        Ok(Ok(mut rows)) => {
                            this.has_more = rows.len() > HISTORY_PAGE_SIZE;
                            if this.has_more {
                                rows.truncate(HISTORY_PAGE_SIZE);
                            }
                            if append {
                                this.records.extend(rows);
                            } else {
                                this.records = rows;
                            }
                            this.load_error = None;
                        }
                        Ok(Err(e)) => {
                            this.load_error =
                                Some(i18n_drawers::format_history_load_failed(&e.message, locale));
                        }
                        Err(e) => {
                            this.load_error = Some(i18n_drawers::format_history_load_failed(
                                &e.to_string(),
                                locale,
                            ));
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            // Synchronous fallback when running inside a minimal test harness without a Tokio runtime
            self.loading_records = false;
            self.loading_more = false;
            match self.engine.store.list_sql_history(&query) {
                Ok(mut rows) => {
                    self.has_more = rows.len() > HISTORY_PAGE_SIZE;
                    if self.has_more {
                        rows.truncate(HISTORY_PAGE_SIZE);
                    }
                    if append {
                        self.records.extend(rows);
                    } else {
                        self.records = rows;
                    }
                }
                Err(e) => {
                    let locale = self.app_state.read(cx).locale();
                    self.load_error =
                        Some(i18n_drawers::format_history_load_failed(&e.message, locale));
                }
            }
            cx.notify();
        }
    }

    fn load_stats_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.loading_stats || (!self.stats_dirty && self.stats.is_some()) {
            return;
        }
        self.stats_generation = self.stats_generation.wrapping_add(1);
        let generation = self.stats_generation;
        self.loading_stats = true;
        cx.notify();
        let engine = self.engine.clone();
        let conn_id = self.connection_id;
        let req_locale = self.app_state.read(cx).locale();
        if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            cx.spawn(async move |this, cx| {
                let outcome = rt_handle
                    .spawn_blocking(move || {
                        zql_core::i18n::with_locale(req_locale, || {
                            engine.store.sql_history_stats(conn_id, 10)
                        })
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.stats_generation != generation {
                        return;
                    }
                    this.loading_stats = false;
                    this.stats_dirty = false;
                    this.stats = outcome.ok().and_then(Result::ok);
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.loading_stats = false;
            self.stats_dirty = false;
            self.stats = self.engine.store.sql_history_stats(conn_id, 10).ok();
            cx.notify();
        }
    }
}

impl Render for SqlHistoryDrawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            window.focus(&self.focus_handle, cx);
        }
        let (tokens, locale) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale())
        };
        let mono_font = cx.theme().mono_font_family.clone();

        let body = match self.tab {
            HistoryDrawerTab::Records => {
                if self.loading_records && self.records.is_empty() {
                    PanelLoading::render(DrawerMsg::HistoryLoadingRecords.get(locale), &tokens)
                        .into_any_element()
                } else if let Some(ref err) = self.load_error
                    && self.records.is_empty()
                {
                    inline_feedback_banner(false, err.clone(), &tokens).into_any_element()
                } else if self.records.is_empty() {
                    PanelEmpty::render(
                        IconName::Clock,
                        DrawerMsg::HistoryEmpty.get(locale),
                        None,
                        &tokens,
                    )
                    .into_any_element()
                } else {
                    let count = self.records.len();
                    let list = uniform_list(
                        "sql-hist-list",
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                            let (tokens, locale) = {
                                let s = this.app_state.read(cx);
                                (s.tokens(), s.locale())
                            };
                            let mono_font = cx.theme().mono_font_family.clone();
                            let hover_bg = ThemeTokens::color(tokens.surface_hover);
                            range
                                .filter_map(|ix| this.records.get(ix).map(|rec| (ix, rec)))
                                .map(|(ix, rec)| {
                                    let ok = rec.status.eq_ignore_ascii_case("SUCCESS");
                                    let (verb_lbl, verb_accent) =
                                        classify_sql_verb_badge(&rec.sql_text, &tokens);
                                    let stamp = compact_timestamp(&rec.created_at);
                                    let preview =
                                        zql_ui_shell::format_grid_str_display(&rec.sql_text)
                                            .into_owned();
                                    let err_preview = rec.error_message.as_deref().map(|e| {
                                        zql_ui_shell::format_grid_str_display(e).into_owned()
                                    });
                                    div()
                                        .id(("hist-row", ix))
                                        .h(px(HISTORY_ROW_HEIGHT))
                                        .px(px(SPACE_MD))
                                        .py(px(SPACE_SM))
                                        .rounded(ThemeTokens::radius_md())
                                        .border_b_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .hover(move |s| s.bg(hover_bg))
                                        .overflow_hidden()
                                        .flex()
                                        .flex_col()
                                        .justify_center()
                                        .gap(px(SPACE_XS))
                                        .child(
                                            div()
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
                                                        .child(status_dot(if ok {
                                                            tokens.success
                                                        } else {
                                                            tokens.danger
                                                        }))
                                                        .children((!ok).then(|| {
                                                            tinted_badge(
                                                                rec.status.clone(),
                                                                tokens.danger,
                                                                &tokens,
                                                            )
                                                        }))
                                                        .child(
                                                            div()
                                                                .font_family(mono_font.clone())
                                                                .text_size(px(FONT_XS))
                                                                .font_weight(
                                                                    gpui_kit::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(ThemeTokens::color(
                                                                    verb_accent,
                                                                ))
                                                                .child(verb_lbl),
                                                        )
                                                        .child(if rec.elapsed_ms >= 1000 {
                                                            tinted_badge(
                                                                format!("{} ms", rec.elapsed_ms),
                                                                tokens.warning,
                                                                &tokens,
                                                            )
                                                            .into_any_element()
                                                        } else {
                                                            div()
                                                                .font_family(mono_font.clone())
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text_secondary,
                                                                ))
                                                                .child(format!(
                                                                    "{} ms",
                                                                    rec.elapsed_ms
                                                                ))
                                                                .into_any_element()
                                                        })
                                                        .child(
                                                            div()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(px(FONT_SM))
                                                                .text_color(ThemeTokens::color(
                                                                    tokens.text_muted,
                                                                ))
                                                                .child(if stamp.is_empty() {
                                                                    format!("· {}", rec.actor)
                                                                } else {
                                                                    format!(
                                                                        "· {stamp} · {}",
                                                                        rec.actor
                                                                    )
                                                                }),
                                                        ),
                                                )
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "hist-load-{ix}"
                                                    )))
                                                    .ghost()
                                                    .small()
                                                    .label(
                                                        DrawerMsg::HistoryLoadIntoEditor
                                                            .get(locale),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            if let Some(rec) = this.records.get(ix)
                                                                && let Some(ref cb) =
                                                                    this.on_load_sql
                                                            {
                                                                cb(rec.sql_text.clone(), window, cx);
                                                            }
                                                            this.close(cx);
                                                        },
                                                    )),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .w_full()
                                                .overflow_hidden()
                                                .px(px(SPACE_SM))
                                                .py(px(SPACE_XS))
                                                .rounded(ThemeTokens::radius_sm())
                                                .bg(ThemeTokens::color(tokens.surface_subtle))
                                                .font_family(mono_font.clone())
                                                .text_size(px(FONT_SM))
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .truncate()
                                                .child(preview),
                                        )
                                        .children(err_preview.map(|e| {
                                            div()
                                                .min_w_0()
                                                .w_full()
                                                .truncate()
                                                .text_size(px(FONT_XS))
                                                .text_color(ThemeTokens::color(tokens.danger))
                                                .child(e)
                                        }))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.records_scroll)
                    .size_full();
                    let load_error_banner = self
                        .load_error
                        .clone()
                        .map(|e| inline_feedback_banner(false, e, &tokens));
                    let load_more_bar = self.has_more.then(|| {
                        let loading_more = self.loading_more;
                        div()
                            .flex_shrink_0()
                            .py(px(SPACE_SM))
                            .flex()
                            .justify_center()
                            .child(
                                Button::new("sql-hist-load-more")
                                    .secondary()
                                    .small()
                                    .loading(loading_more)
                                    .disabled(loading_more)
                                    .label(if loading_more {
                                        DrawerMsg::HistoryLoadingMore.get(locale)
                                    } else {
                                        DrawerMsg::HistoryLoadMore.get(locale)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_more(cx);
                                    })),
                            )
                    });
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .children(load_error_banner)
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w_full()
                                .overflow_hidden()
                                .child(list),
                        )
                        .children(load_more_bar)
                        .into_any_element()
                }
            }
            HistoryDrawerTab::Stats => {
                if self.loading_stats && self.stats.is_none() {
                    PanelLoading::render(DrawerMsg::HistoryLoadingStats.get(locale), &tokens)
                        .into_any_element()
                } else if let Some(ref st) = self.stats {
                let max_slow_ms = st
                    .slowest
                    .iter()
                    .map(|r| r.elapsed_ms.max(1))
                    .max()
                    .unwrap_or(1) as f32;
                div()
                    .id("sql-hist-stats")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(SPACE_LG))
                            .p(px(SPACE_XS))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(SPACE_MD))
                                    .child(stat_card(
                                        DrawerMsg::HistoryStatTotal.get(locale),
                                        st.total_count,
                                        tokens.primary,
                                        &tokens,
                                    ))
                                    .child(stat_card(
                                        DrawerMsg::HistoryStatSuccess.get(locale),
                                        st.success_count,
                                        tokens.success,
                                        &tokens,
                                    ))
                                    .child(stat_card(
                                        DrawerMsg::HistoryStatFailed.get(locale),
                                        st.failed_count,
                                        tokens.danger,
                                        &tokens,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(DrawerMsg::HistorySlowestTop10.get(locale)),
                                    )
                                    .children(st.slowest.iter().enumerate().map(|(ix, r)| {
                                        let ratio = ((r.elapsed_ms as f32) / max_slow_ms).clamp(0.06, 1.0);
                                        let heat_hex = if ratio >= 0.75 {
                                            tokens.danger
                                        } else {
                                            tokens.warning
                                        };
                                        div()
                                            .px(px(SPACE_MD))
                                            .py(px(SPACE_SM))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .truncate()
                                                    .child(r.sql_text.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(SPACE_SM))
                                                    .flex_shrink_0()
                                                    .child(
                                                        div().w(px(64.0)).flex_shrink_0().child(
                                                            progress_bar(
                                                                SharedString::from(format!(
                                                                    "hist-slow-bar-{ix}"
                                                                )),
                                                                Some(ratio * 100.0),
                                                                heat_hex,
                                                                5.0,
                                                            ),
                                                        ),
                                                    )
                                                    .child(tinted_badge(
                                                        format!("{} ms", r.elapsed_ms),
                                                        heat_hex,
                                                        &tokens,
                                                    )),
                                            )
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(DrawerMsg::HistoryMostFailed.get(locale)),
                                    )
                                    .children(st.most_failed.iter().map(|f| {
                                        div()
                                            .px(px(SPACE_MD))
                                            .py(px(SPACE_SM))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(SPACE_MD))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .font_family(mono_font.clone())
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.danger))
                                                    .truncate()
                                                    .child(f.sql_text.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                    .child(i18n_drawers::format_count_times(
                                                        f.fail_count,
                                                        locale,
                                                    )),
                                            )
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(SPACE_XS))
                                    .child(
                                        div()
                                            .text_size(px(FONT_MD))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(DrawerMsg::HistoryTopActors.get(locale)),
                                    )
                                    .children(st.top_actors.iter().map(|a| {
                                        div()
                                            .px(px(SPACE_MD))
                                            .py(px(SPACE_SM))
                                            .border_b_1()
                                            .border_color(ThemeTokens::color(tokens.border_subtle))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(px(FONT_SM))
                                            .text_color(ThemeTokens::color(tokens.text))
                                            .child(a.actor.clone())
                                            .child(
                                                div()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(tokens.text_secondary))
                                                    .child(i18n_drawers::format_count_times(
                                                        a.count,
                                                        locale,
                                                    )),
                                            )
                                    })),
                            ),
                    )
                    .into_any_element()
                } else {
                    // P2-7: Never early-return from Render::render when stats == None;
                    // render an empty state inside DrawerShell so the drawer remains visible.
                    PanelEmpty::render(
                        IconName::Clock,
                        DrawerMsg::HistoryStatsUnavailable.get(locale),
                        None,
                        &tokens,
                    )
                    .into_any_element()
                }
            }
        };

        let close_weak = cx.weak_entity();
        let on_close: OverlayCloseCallback = Rc::new(move |_, cx| {
            let _ = close_weak.update(cx, |this, cx| this.close(cx));
        });
        let weak_tab_records = cx.weak_entity();
        let weak_tab_stats = cx.weak_entity();
        let tab_control = SegmentedControl::new("sql-hist-tabs")
            .sm()
            .item(
                SegmentedOption::new("hist-tab-records", DrawerMsg::HistoryTabRecords.get(locale))
                    .selected(self.tab == HistoryDrawerTab::Records)
                    .on_select(move |_, cx| {
                        let _ = weak_tab_records.update(cx, |this, cx| {
                            this.tab = HistoryDrawerTab::Records;
                            cx.notify();
                        });
                    }),
            )
            .item(
                SegmentedOption::new("hist-tab-stats", DrawerMsg::HistoryTabStats.get(locale))
                    .selected(self.tab == HistoryDrawerTab::Stats)
                    .on_select(move |_, cx| {
                        let _ = weak_tab_stats.update(cx, |this, cx| {
                            this.tab = HistoryDrawerTab::Stats;
                            this.load_stats_if_needed(cx);
                            cx.notify();
                        });
                    }),
            );

        let status_filter_opts = [
            (
                "hist-filter-all",
                DrawerMsg::HistoryFilterAll.get(locale),
                None,
            ),
            (
                "hist-filter-ok",
                DrawerMsg::HistoryFilterSuccess.get(locale),
                Some("SUCCESS"),
            ),
            (
                "hist-filter-err",
                DrawerMsg::HistoryFilterFailed.get(locale),
                Some("FAILED"),
            ),
        ]
        .into_iter()
        .map(|(id, lbl, val)| {
            let active = self.status_filter.as_deref() == val;
            let next_val = val.map(ToString::to_string);
            let weak_f = cx.weak_entity();
            DropdownOption::new(id, lbl)
                .selected(active)
                .on_select(move |_, cx| {
                    let next = next_val.clone();
                    let _ = weak_f.update(cx, |this, cx| {
                        this.status_filter = next;
                        this.reload(cx);
                    });
                })
        });

        DrawerShell::new(
            "sql-history-drawer",
            IconName::Clock,
            DrawerMsg::HistoryDrawerTitle.get(locale),
        )
        .locale(locale)
        .width(DRAWER_BROWSE_WIDTH)
        .focus_handle(self.focus_handle.clone())
        .on_close(on_close)
        .body(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .p(px(SPACE_XL))
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(SPACE_MD))
                        .flex_shrink_0()
                        .child(tab_control)
                        .children((self.tab == HistoryDrawerTab::Records).then(|| {
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .justify_end()
                                .gap(px(SPACE_MD))
                                .child(
                                    DropdownSelect::new("sql-hist-status-filter")
                                        .sm()
                                        .locale(locale)
                                        .items(status_filter_opts),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(160.0))
                                        .max_w(px(230.0))
                                        .child(
                                            Input::new(&self.search_input)
                                                .small()
                                                .cleanable(true),
                                        ),
                                )
                        })),
                )
                .child(body),
        )
        .render(window, &tokens)
        .into_any_element()
    }
}

/// 720px SQL Snippets & Templates Drawer (CRUD, tags, dbType, `:param` preview, `useCount`, insert).
pub struct SqlSnippetDrawer {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    overlay_key: String,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    connection_id: Option<i64>,
    search_input: Entity<InputState>,
    name_input: Entity<InputState>,
    tags_input: Entity<InputState>,
    sql_input: Entity<TextareaState>,
    snippets: Vec<SqlSnippetRecord>,
    reload_seq: u64,
    reload_task: Option<gpui_kit::Task<()>>,
    editing_id: Option<i64>,
    needs_clear_draft_inputs: bool,
    error_msg: Option<String>,
    pub on_insert_sql: Option<InsertSqlCallback>,
    _subscriptions: Vec<Subscription>,
}

impl SqlSnippetDrawer {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let overlay_key = format!("sql-snippets:{:?}", cx.entity_id());
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::SnippetSearchPlaceholder.get(initial_locale))
                .clean_on_escape()
        });
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::SnippetNamePlaceholder.get(initial_locale))
        });
        let tags_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::SnippetTagsPlaceholder.get(initial_locale))
        });
        let sql_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(DrawerMsg::SnippetSqlPlaceholder.get(initial_locale))
                .rows(4)
        });
        let input_sub = cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.schedule_reload(DRAWER_SEARCH_DEBOUNCE_MS, cx);
            }
        });
        let name_sub = cx.subscribe_in(&name_input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.save_snippet(window, cx);
            }
        });
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    let loc = *locale;
                    this.search_input.update(cx, |i, cx| {
                        i.set_placeholder(DrawerMsg::SnippetSearchPlaceholder.get(loc), window, cx);
                    });
                    this.name_input.update(cx, |i, cx| {
                        i.set_placeholder(DrawerMsg::SnippetNamePlaceholder.get(loc), window, cx);
                    });
                    this.tags_input.update(cx, |i, cx| {
                        i.set_placeholder(DrawerMsg::SnippetTagsPlaceholder.get(loc), window, cx);
                    });
                    this.sql_input.update(cx, |i, cx| {
                        i.set_placeholder(DrawerMsg::SnippetSqlPlaceholder.get(loc), window, cx);
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            overlay_key,
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            connection_id: None,
            search_input,
            name_input,
            tags_input,
            sql_input,
            snippets: Vec::new(),
            reload_seq: 0,
            reload_task: None,
            editing_id: None,
            needs_clear_draft_inputs: false,
            error_msg: None,
            on_insert_sql: None,
            _subscriptions: vec![input_sub, name_sub, lang_sub, app_obs],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_connection_id(&mut self, connection_id: Option<i64>) {
        self.connection_id = connection_id;
    }

    fn reset_draft_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing_id = None;
        self.error_msg = None;
        self.needs_clear_draft_inputs = false;
        self.name_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.sql_input.update(cx, |i, cx| i.set_value("", window, cx));
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.error_msg = None;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, true);
        });
        self.reload(cx);
    }

    pub fn open_for_connection(&mut self, connection_id: Option<i64>, cx: &mut Context<Self>) {
        self.connection_id = connection_id;
        self.open(cx);
    }

    /// Open the snippet drawer pre-populated with SQL selected from the editor,
    /// suggesting an editable name from the first SQL line and focusing the name field.
    pub fn open_with_sql(&mut self, sql: String, window: &mut Window, cx: &mut Context<Self>) {
        let locale = self.app_state.read(cx).locale();
        let suggested = suggest_snippet_name_for(&sql, locale);
        self.open = true;
        self.was_open = true;
        self.editing_id = None;
        self.needs_clear_draft_inputs = false;
        self.error_msg = None;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, true);
        });
        self.name_input.update(cx, |i, cx| {
            i.set_value(suggested, window, cx);
            i.focus(window, cx);
        });
        self.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.sql_input.update(cx, |i, cx| i.set_value(sql, window, cx));
        self.reload(cx);
    }

    pub fn open_with_sql_for_connection(
        &mut self,
        connection_id: Option<i64>,
        sql: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connection_id = connection_id;
        self.open_with_sql(sql, window, cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        // UI-10: Always clear editing_id and mark draft inputs for reset so reopening never overwrites an old snippet.
        self.open = false;
        self.reload_task = None;
        self.editing_id = None;
        self.error_msg = None;
        self.needs_clear_draft_inputs = true;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, false);
        });
        cx.notify();
    }

    pub fn close_with_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_draft_inputs(window, cx);
        self.open = false;
        self.reload_task = None;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, false);
        });
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.schedule_reload(0, cx);
    }

    fn schedule_reload(&mut self, debounce_ms: u64, cx: &mut Context<Self>) {
        self.reload_seq = self.reload_seq.wrapping_add(1);
        let seq = self.reload_seq;
        let kw = self.search_input.read(cx).value().trim().to_string();
        let store = self.engine.store.clone();
        let locale = self.app_state.read(cx).locale();
        self.reload_task = Some(cx.spawn(async move |this, cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(Duration::from_millis(debounce_ms))
                    .await;
            }
            let snippets = cx
                .background_executor()
                .spawn(async move {
                    zql_core::i18n::with_locale(locale, || {
                        store
                            .list_sql_snippets(None, (!kw.is_empty()).then_some(kw.as_str()))
                            .unwrap_or_default()
                    })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.reload_seq == seq {
                    this.snippets = snippets;
                    cx.notify();
                }
            });
        }));
    }

    fn save_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name_input.read(cx).value().trim().to_string();
        let tags = self.tags_input.read(cx).value().trim().to_string();
        let sql_text = self.sql_input.read(cx).value().to_string();
        // P2-16: Prefer the owning SQL tab's connection dialect over the sidebar's active_connection.
        let resolved_db_type = {
            let state = self.app_state.read(cx);
            self.connection_id
                .and_then(|cid| state.connection_by_id(cid))
                .or_else(|| state.active_connection())
                .map(|c| c.db_type)
        };
        let params = resolved_db_type
            .map(|dt| SqlParameters::parse_for_dialect(&sql_text, dt))
            .unwrap_or_else(|| SqlParameters::parse(&sql_text));
        let params_json = (!params.is_empty())
            .then(|| serde_json::to_string(&params).ok())
            .flatten();
        let db_type = resolved_db_type.map(|dt| dt.code().to_string());

        let req = SqlSnippetRequest {
            name,
            description: None,
            sql_text,
            db_type,
            tags: (!tags.is_empty()).then_some(tags),
            parameters_json: params_json,
            visibility: Some("SHARED".to_string()),
            owner_user_id: None,
            actor: Some("desktop".to_string()),
        };

        let res = match self.editing_id {
            Some(id) => self.engine.store.update_sql_snippet(id, &req),
            None => self.engine.store.create_sql_snippet(&req),
        };
        match res {
            Ok(_) => {
                self.reset_draft_inputs(window, cx);
                self.error_msg = None;
                self.reload(cx);
            }
            Err(e) => {
                self.error_msg = Some(format!("[{}] {}", e.code, e.message));
                cx.notify();
            }
        }
    }

    fn delete_snippet(&mut self, sid: i64, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.engine.store.delete_sql_snippet(sid);
        if self.editing_id == Some(sid) {
            self.reset_draft_inputs(window, cx);
        }
        self.reload(cx);
    }
}

impl Render for SqlSnippetDrawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_clear_draft_inputs {
            self.reset_draft_inputs(window, cx);
        }
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            window.focus(&self.focus_handle, cx);
        }
        let (tokens, locale) = {
            let s = self.app_state.read(cx);
            (s.tokens(), s.locale())
        };
        let mono_font = cx.theme().mono_font_family.clone();

        let form = div()
            .pb(px(SPACE_LG))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .flex_shrink_0()
            .child(
                form_row()
                    .child(labeled_field(
                        DrawerMsg::SnippetFieldName.get(locale),
                        Input::new(&self.name_input).into_any_element(),
                        None,
                        &tokens,
                    ))
                    .child(
                        div().w(px(210.0)).flex_shrink_0().child(labeled_field(
                            DrawerMsg::SnippetFieldTags.get(locale),
                            Input::new(&self.tags_input).into_any_element(),
                            None,
                            &tokens,
                        )),
                    ),
            )
            .child(labeled_field(
                DrawerMsg::SnippetFieldSql.get(locale),
                Textarea::new(&self.sql_input)
                    .h(px(CONTROL_MD * 3.0))
                    .into_any_element(),
                None,
                &tokens,
            ))
            .children(
                self.error_msg
                    .clone()
                    .map(|e| inline_feedback_banner(false, e, &tokens)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(SPACE_SM))
                    .children(self.editing_id.is_some().then(|| {
                        Button::new("snip-cancel-edit")
                            .ghost()
                            .label(DrawerMsg::SnippetCancelEdit.get(locale))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.editing_id = None;
                                this.error_msg = None;
                                this.name_input.update(cx, |i, cx| i.set_value("", window, cx));
                                this.tags_input.update(cx, |i, cx| i.set_value("", window, cx));
                                this.sql_input.update(cx, |i, cx| i.set_value("", window, cx));
                                cx.notify();
                            }))
                    }))
                    .child(
                        Button::new("snip-save")
                            .primary()
                            .icon(IconName::Save)
                            .label(if self.editing_id.is_some() {
                                DrawerMsg::SnippetUpdate.get(locale)
                            } else {
                                DrawerMsg::SnippetSaveNew.get(locale)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_snippet(window, cx);
                            })),
                    ),
            );

        let fallback_db_type = {
            let s = self.app_state.read(cx);
            self.connection_id
                .and_then(|cid| s.connection_by_id(cid))
                .or_else(|| s.active_connection())
                .map(|c| c.db_type)
        };
        let list = if self.snippets.is_empty() {
            PanelEmpty::render(
                IconName::BookOpen,
                DrawerMsg::SnippetEmpty.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        } else {
            div()
                .id("sql-snip-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.snippets.iter().map(|s| {
                            let sid = s.id;
                            let is_editing = self.editing_id == Some(sid);
                            let s_name = s.name.clone();
                            let s_tags = s.tags.clone().unwrap_or_default();
                            let s_sql = s.sql_text.clone();
                            let sql_for_ins = s.sql_text.clone();
                            let on_ins = self.on_insert_sql.clone();
                            let snippet_db_type = s
                                .db_type
                                .as_deref()
                                .and_then(parse_db_type_code)
                                .or(fallback_db_type);
                            let parsed_params = snippet_db_type
                                .map(|dt| SqlParameters::parse_for_dialect(&s.sql_text, dt))
                                .unwrap_or_else(|| SqlParameters::parse(&s.sql_text));
                            let tag_items: Vec<String> = s_tags
                                .split(',')
                                .map(str::trim)
                                .filter(|t| !t.is_empty())
                                .take(4)
                                .map(ToString::to_string)
                                .collect();
                            let dialect_badge = s.db_type.as_deref().and_then(|code| {
                                if let Some(dt) = parse_db_type_code(code) {
                                    Some(db_type_badge_for(dt, locale, &tokens))
                                } else if !code.trim().is_empty() {
                                    Some(tinted_badge(code.to_string(), tokens.code_type, &tokens))
                                } else {
                                    None
                                }
                            });

                            let active_bg = tokens.table_active_tint();
                            let hover_bg = if is_editing {
                                active_bg
                            } else {
                                ThemeTokens::color(tokens.surface_hover)
                            };
                            let mut row = div()
                                .id(("snip-row", sid as usize))
                                .relative()
                                .px(px(SPACE_MD))
                                .py(px(SPACE_MD))
                                .rounded(ThemeTokens::radius_md())
                                .bg(if is_editing {
                                    active_bg
                                } else {
                                    ThemeTokens::transparent()
                                })
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_XS));
                            if is_editing {
                                row = row.child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(6.0))
                                        .bottom(px(6.0))
                                        .w(px(2.5))
                                        .rounded(px(2.0))
                                        .bg(ThemeTokens::color(tokens.primary)),
                                );
                            }
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(SPACE_MD))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(SPACE_XS))
                                            .min_w_0()
                                            .flex_1()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(px(FONT_MD))
                                                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                    .text_color(ThemeTokens::color(tokens.text))
                                                    .child(s.name.clone()),
                                            )
                                            .children(dialect_badge)
                                            .children(is_editing.then(|| {
                                                tinted_badge(
                                                    DrawerMsg::SnippetEditingBadge.get(locale),
                                                    tokens.primary,
                                                    &tokens,
                                                )
                                            }))
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_size(px(FONT_SM))
                                                    .text_color(ThemeTokens::color(
                                                        tokens.text_muted,
                                                    ))
                                                    .child(i18n_drawers::format_snippet_used_count(
                                                        s.use_count,
                                                        locale,
                                                    )),
                                            ),
                                    )
                                        .child({
                                            let this_for_menu = cx.entity().clone();
                                            let s_name_m = s_name.clone();
                                            let s_tags_m = s_tags.clone();
                                            let s_sql_m = s_sql.clone();
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_shrink_0()
                                                .gap(px(SPACE_XS))
                                                .child(
                                                    Button::new(SharedString::from(format!(
                                                        "snip-ins-{sid}"
                                                    )))
                                                    .secondary()
                                                    .small()
                                                    .label(DrawerMsg::SnippetInsert.get(locale))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            let _ = this
                                                                .engine
                                                                .store
                                                                .mark_sql_snippet_used(sid);
                                                            if let Some(ref cb) = on_ins {
                                                                cb(sql_for_ins.clone(), window, cx);
                                                            }
                                                            this.close_with_window(window, cx);
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    zql_tool_button(
                                                        SharedString::from(format!(
                                                            "snip-edit-{sid}"
                                                        )),
                                                        IconName::Pencil,
                                                        Some(
                                                            DrawerMsg::SnippetEdit
                                                                .get(locale)
                                                                .into(),
                                                        ),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.editing_id = Some(sid);
                                                            this.error_msg = None;
                                                            this.name_input.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    s_name.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                            this.tags_input.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    s_tags.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                            this.sql_input.update(cx, |i, cx| {
                                                                i.set_value(
                                                                    s_sql.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            });
                                                            cx.notify();
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    zql_icon_button(
                                                        SharedString::from(format!(
                                                            "snip-more-{sid}"
                                                        )),
                                                        IconName::Ellipsis,
                                                    )
                                                    .tooltip(
                                                        DrawerMsg::SnippetMoreTooltip.get(locale),
                                                    )
                                                    .dropdown_menu(move |menu: PopupMenu, _, _| {
                                                        let ent_edit = this_for_menu.clone();
                                                        let ent_del = this_for_menu.clone();
                                                        let nm = s_name_m.clone();
                                                        let tg = s_tags_m.clone();
                                                        let sq = s_sql_m.clone();
                                                        menu.min_w(px(200.0))
                                                            .item(
                                                                PopupMenuItem::new(
                                                                    DrawerMsg::SnippetMenuLoadForm
                                                                        .get(locale),
                                                                )
                                                                    .icon(IconName::Pencil)
                                                                    .on_click(
                                                                        move |_, window, cx| {
                                                                            ent_edit.update(
                                                                                cx,
                                                                                |this, cx| {
                                                                                    this.editing_id =
                                                                                        Some(sid);
                                                                                    this.error_msg =
                                                                                        None;
                                                                                    this.name_input
                                                                                        .update(
                                                                                            cx,
                                                                                            |i, cx| {
                                                                                                i.set_value(
                                                                                                    nm.clone(),
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    this.tags_input
                                                                                        .update(
                                                                                            cx,
                                                                                            |i, cx| {
                                                                                                i.set_value(
                                                                                                    tg.clone(),
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    this.sql_input
                                                                                        .update(
                                                                                            cx,
                                                                                            |i, cx| {
                                                                                                i.set_value(
                                                                                                    sq.clone(),
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    cx.notify();
                                                                                },
                                                                            );
                                                                        },
                                                                    ),
                                                            )
                                                            .separator()
                                                            .item(
                                                                PopupMenuItem::new(
                                                                    DrawerMsg::SnippetMenuDelete
                                                                        .get(locale),
                                                                )
                                                                    .icon(IconName::Trash)
                                                                    .on_click(move |_, window, cx| {
                                                                        ent_del.update(
                                                                            cx,
                                                                            |this, cx| {
                                                                                this.delete_snippet(
                                                                                    sid,
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    }),
                                                            )
                                                    }),
                                                )
                                        }),
                                )
                                .children(
                                    (!tag_items.is_empty() || !parsed_params.is_empty()).then(
                                        || {
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .gap(px(SPACE_XS))
                                                .children(tag_items.into_iter().map(|tg| {
                                                    neutral_badge(format!("#{tg}"), &tokens)
                                                }))
                                                .children(parsed_params.into_iter().take(6).map(
                                                    |p| {
                                                        tinted_badge(
                                                            format!(":{p}"),
                                                            tokens.code_variable,
                                                            &tokens,
                                                        )
                                                    },
                                                ))
                                        },
                                    ),
                                )
                                .child(
                                    div()
                                        .px(px(SPACE_SM))
                                        .py(px(SPACE_XS))
                                        .rounded(ThemeTokens::radius_sm())
                                        .bg(ThemeTokens::color(tokens.surface_subtle))
                                        .font_family(mono_font.clone())
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .truncate()
                                        .child(
                                            zql_ui_shell::format_grid_str_display(&s.sql_text)
                                                .into_owned(),
                                        ),
                                )
                        })),
                )
                .into_any_element()
        };

        let close_weak = cx.weak_entity();
        let on_close: OverlayCloseCallback = Rc::new(move |window, cx| {
            let _ = close_weak.update(cx, |this, cx| this.close_with_window(window, cx));
        });
        DrawerShell::new(
            "sql-snippet-drawer",
            IconName::BookOpen,
            DrawerMsg::SnippetDrawerTitle.get(locale),
        )
        .locale(locale)
        .width(DRAWER_BROWSE_WIDTH)
        .focus_handle(self.focus_handle.clone())
        .on_close(on_close)
        .body(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .p(px(SPACE_XL))
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(div().flex_shrink_0().child(Input::new(&self.search_input).cleanable(true)))
                .child(form)
                .child(list),
        )
        .render(window, &tokens)
        .into_any_element()
    }
}

/// Structured status notice for [`SqlFileExecutionDrawer`] so error/running presentation never
/// relies on inspecting localized Chinese substrings.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStatusNotice {
    is_error: bool,
    text: String,
}

impl FileStatusNotice {
    fn ok(text: impl Into<String>) -> Self {
        Self {
            is_error: false,
            text: text.into(),
        }
    }

    fn err(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            text: text.into(),
        }
    }
}

#[derive(Clone, Debug)]
struct FrozenSqlFileRequest {
    connection_id: i64,
    schema_name: Option<String>,
    file_path: String,
    transaction_mode: ScriptTransactionMode,
    end_of_file_action: ScriptEofAction,
    resume_from_index: usize,
    completed_before_resume: i64,
}

/// 720px Large SQL File Execution Drawer (non-blocking file inspection & execution,
/// optional `on_submit_file` / `on_cancel_file` hooks for `OpsHub::sql_files` streaming without 500-stmt cap,
/// AUTOCOMMIT/SCRIPT tx mode + COMMIT/ROLLBACK EOF, prod/unscoped confirmation, cancel, history).
pub struct SqlFileExecutionDrawer {
    engine: Arc<EngineHub>,
    app_state: Entity<AppState>,
    overlay_key: String,
    focus_handle: FocusHandle,
    was_open: bool,
    open: bool,
    connection_id: i64,
    schema_name: Option<String>,
    file_path_input: Entity<InputState>,
    tx_mode_select: Entity<SelectState<SearchableVec<PlainSelectItem<ScriptTransactionMode>>>>,
    eof_action_select: Entity<SelectState<SearchableVec<PlainSelectItem<ScriptEofAction>>>>,
    tx_mode: ScriptTransactionMode,
    eof_action: ScriptEofAction,
    running: bool,
    cancelling: bool,
    awaiting_confirm: bool,
    run_generation: u64,
    cancel_flag: Arc<AtomicBool>,
    cancel_registry: Arc<SqlExecutionRegistry>,
    active_exec_id: Option<String>,
    active_stmt_exec_id: Arc<Mutex<Option<String>>>,
    active_submit_file_path: Option<String>,
    active_submit_conn_id: Option<i64>,
    baseline_max_job_id: i64,
    recent_jobs: Vec<SqlFileExecutionRecord>,
    status_notice: Option<FileStatusNotice>,
    /// Optional async hook provided by `zql-app` to delegate directly to `OpsHub::sql_files`
    /// (streaming large SQL files without the 500-statement interactive script cap).
    pub on_submit_file: Option<SqlFileSubmitHook>,
    /// Optional async hook provided by `zql-app` to cancel the active `OpsHub::sql_files` job
    /// via `BackgroundTaskCoordinator`.
    pub on_cancel_file: Option<SqlFileCancelHook>,
    _subscriptions: Vec<Subscription>,
}

fn tx_mode_select_items(locale: Locale) -> Vec<PlainSelectItem<ScriptTransactionMode>> {
    vec![
        PlainSelectItem::new(
            ScriptTransactionMode::Autocommit,
            DrawerMsg::FileTxAutocommit.get(locale),
        ),
        PlainSelectItem::new(
            ScriptTransactionMode::Script,
            DrawerMsg::FileTxSingleScript.get(locale),
        ),
    ]
}

fn tx_mode_select_index(mode: ScriptTransactionMode) -> IndexPath {
    match mode {
        ScriptTransactionMode::Autocommit => IndexPath::new(0),
        ScriptTransactionMode::Script => IndexPath::new(1),
    }
}

fn eof_action_select_items(locale: Locale) -> Vec<PlainSelectItem<ScriptEofAction>> {
    vec![
        PlainSelectItem::new(
            ScriptEofAction::Rollback,
            DrawerMsg::FileEofRollback.get(locale),
        ),
        PlainSelectItem::new(
            ScriptEofAction::Commit,
            DrawerMsg::FileEofCommit.get(locale),
        ),
    ]
}

fn eof_action_select_index(action: ScriptEofAction) -> IndexPath {
    match action {
        ScriptEofAction::Rollback => IndexPath::new(0),
        ScriptEofAction::Commit => IndexPath::new(1),
    }
}

impl SqlFileExecutionDrawer {
    pub fn new(
        engine: Arc<EngineHub>,
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_locale = app_state.read(cx).locale();
        let overlay_key = format!("sql-file:{:?}", cx.entity_id());
        let file_path_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(DrawerMsg::FilePathPlaceholder.get(initial_locale))
        });
        let tx_mode_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(tx_mode_select_items(initial_locale)),
                Some(tx_mode_select_index(ScriptTransactionMode::Autocommit)),
                window,
                cx,
            )
        });
        let eof_action_select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(eof_action_select_items(initial_locale)),
                Some(eof_action_select_index(ScriptEofAction::Rollback)),
                window,
                cx,
            )
        });
        let tx_sub = cx.subscribe_in(
            &tx_mode_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<ScriptTransactionMode>>>, window, cx| {
                if let SelectEvent::Confirm(Some(mode)) = ev {
                    if this.running || this.awaiting_confirm {
                        let locked = this.tx_mode;
                        this.tx_mode_select.update(cx, |st, cx| {
                            st.set_selected_index(Some(tx_mode_select_index(locked)), window, cx);
                        });
                    } else if this.tx_mode != *mode {
                        this.tx_mode = *mode;
                        cx.notify();
                    }
                }
            },
        );
        let eof_sub = cx.subscribe_in(
            &eof_action_select,
            window,
            |this, _, ev: &SelectEvent<SearchableVec<PlainSelectItem<ScriptEofAction>>>, window, cx| {
                if let SelectEvent::Confirm(Some(action)) = ev {
                    if this.running || this.awaiting_confirm {
                        let locked = this.eof_action;
                        this.eof_action_select.update(cx, |st, cx| {
                            st.set_selected_index(
                                Some(eof_action_select_index(locked)),
                                window,
                                cx,
                            );
                        });
                    } else if this.eof_action != *action {
                        this.eof_action = *action;
                        cx.notify();
                    }
                }
            },
        );
        let lang_sub = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.file_path_input.update(cx, |input, cx| {
                        input.set_placeholder(
                            DrawerMsg::FilePathPlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    let cur_tx = this.tx_mode;
                    this.tx_mode_select.update(cx, |st, cx| {
                        st.set_items(
                            SearchableVec::new(tx_mode_select_items(*locale)),
                            window,
                            cx,
                        );
                        st.set_selected_index(Some(tx_mode_select_index(cur_tx)), window, cx);
                    });
                    let cur_eof = this.eof_action;
                    this.eof_action_select.update(cx, |st, cx| {
                        st.set_items(
                            SearchableVec::new(eof_action_select_items(*locale)),
                            window,
                            cx,
                        );
                        st.set_selected_index(Some(eof_action_select_index(cur_eof)), window, cx);
                    });
                    cx.notify();
                }
            },
        );
        let app_obs = cx.observe(&app_state, |_, _, cx| cx.notify());
        Self {
            engine,
            app_state,
            overlay_key,
            focus_handle: cx.focus_handle(),
            was_open: false,
            open: false,
            connection_id: 0,
            schema_name: None,
            file_path_input,
            tx_mode_select,
            eof_action_select,
            tx_mode: ScriptTransactionMode::Autocommit,
            eof_action: ScriptEofAction::Rollback,
            running: false,
            cancelling: false,
            awaiting_confirm: false,
            run_generation: 0,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            cancel_registry: Arc::new(SqlExecutionRegistry::default()),
            active_exec_id: None,
            active_stmt_exec_id: Arc::new(Mutex::new(None)),
            active_submit_file_path: None,
            active_submit_conn_id: None,
            baseline_max_job_id: 0,
            recent_jobs: Vec::new(),
            status_notice: None,
            on_submit_file: None,
            on_cancel_file: None,
            _subscriptions: vec![tx_sub, eof_sub, lang_sub, app_obs],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn with_cancel_file(mut self, callback: SqlFileCancelHook) -> Self {
        self.on_cancel_file = Some(callback);
        self
    }

    pub fn set_cancel_file_callback(&mut self, callback: SqlFileCancelHook) {
        self.on_cancel_file = Some(callback);
    }

    pub fn open(&mut self, connection_id: i64, schema_name: Option<String>, cx: &mut Context<Self>) {
        if !self.running && !self.awaiting_confirm {
            self.connection_id = connection_id;
            self.schema_name = schema_name;
        }
        self.open = true;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, true);
        });
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        let overlay_key = self.overlay_key.clone();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(overlay_key, false);
        });
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.recent_jobs = self
            .engine
            .store
            .list_sql_file_executions(Some(self.connection_id), 20)
            .unwrap_or_default();
        cx.notify();
    }

    fn emit_metadata_invalidated(
        app_state: &Entity<AppState>,
        conn_id: i64,
        schema_name: Option<String>,
        cx: &mut gpui_kit::App,
    ) {
        app_state.update(cx, |s, cx| {
            s.apply_invalidate_schema_catalog(conn_id, schema_name.as_deref());
            cx.emit(WorkbenchEvent::MetadataInvalidated {
                connection_id: conn_id,
                schema: schema_name,
            });
        });
    }

    fn execute_file(&mut self, cx: &mut Context<Self>) {
        if self.running || self.awaiting_confirm {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        let path_str = self.file_path_input.read(cx).value().trim().to_string();
        if path_str.is_empty() {
            self.status_notice = Some(FileStatusNotice::err(DrawerMsg::FilePathRequired.get(locale)));
            cx.notify();
            return;
        }
        let frozen = FrozenSqlFileRequest {
            connection_id: self.connection_id,
            schema_name: self.schema_name.clone(),
            file_path: path_str,
            transaction_mode: self.tx_mode,
            end_of_file_action: self.eof_action,
            resume_from_index: 0,
            completed_before_resume: 0,
        };
        self.execute_file_snapshot(frozen, None, false, cx);
    }

    fn execute_file_snapshot(
        &mut self,
        frozen: FrozenSqlFileRequest,
        prod_confirm: Option<String>,
        unscoped_confirm: bool,
        cx: &mut Context<Self>,
    ) {
        let locale = self.app_state.read(cx).locale();
        let conn_id = frozen.connection_id;
        let schema_name = frozen.schema_name.clone();
        let tx_mode = frozen.transaction_mode;
        let eof_action = frozen.end_of_file_action;
        let path_str = frozen.file_path.clone();
        let conn_name = self
            .app_state
            .read(cx)
            .connection_by_id(conn_id)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| format!("conn#{conn_id}"));
        let app_state = self.app_state.clone();

        self.run_generation = self.run_generation.wrapping_add(1);
        let generation = self.run_generation;
        self.awaiting_confirm = false;
        self.cancelling = false;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = cancel_flag.clone();

        // Preferred path: delegate to OpsHub::sql_files via injected hook (fully streaming, no 500-stmt cap)
        if let Some(hook) = self.on_submit_file.clone() {
            self.running = true;
            self.active_exec_id = None;
            self.active_submit_file_path = Some(path_str.clone());
            self.active_submit_conn_id = Some(conn_id);
            self.baseline_max_job_id = self
                .engine
                .store
                .list_sql_file_executions(Some(conn_id), 20)
                .ok()
                .and_then(|jobs| jobs.iter().map(|j| j.id).max())
                .unwrap_or(0);
            self.status_notice = Some(FileStatusNotice::ok(DrawerMsg::FileSubmittingBg.get(locale)));
            cx.notify();

            let prod_for_req = prod_confirm.clone();
            let req = SqlFileSubmitRequest {
                connection_id: conn_id,
                schema_name: schema_name.clone(),
                file_path: path_str,
                transaction_mode: tx_mode,
                end_of_file_action: eof_action,
                production_confirmation: prod_for_req,
                unscoped_mutation_confirmed: unscoped_confirm,
            };

            cx.spawn(async move |this, cx| {
                let outcome = tokio::runtime::Handle::current()
                    .spawn(async move { hook(req).await })
                    .await;
                match outcome {
                    Ok(Ok(rec)) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            let cur_locale = app_state.read(cx).locale();
                            this.running = false;
                            this.cancelling = false;
                            this.awaiting_confirm = false;
                            this.active_submit_file_path = None;
                            this.active_submit_conn_id = None;
                            let status_up = rec.status.trim().to_ascii_uppercase();
                            let failed = matches!(status_up.as_str(), "FAILED" | "ERROR");
                            let text = rec.message.clone().unwrap_or_else(|| {
                                i18n_drawers::format_bg_job_submitted(
                                    rec.id,
                                    &rec.status,
                                    cur_locale,
                                )
                            });
                            this.status_notice = Some(if failed {
                                FileStatusNotice::err(text)
                            } else {
                                FileStatusNotice::ok(text)
                            });
                            let rolled_back = rec
                                .transaction_outcome
                                .as_deref()
                                .is_some_and(|o| o.eq_ignore_ascii_case("ROLLED_BACK"))
                                || (tx_mode == ScriptTransactionMode::Script
                                    && eof_action == ScriptEofAction::Rollback);
                            if !failed && status_up != "CANCELLED" && !rolled_back {
                                Self::emit_metadata_invalidated(
                                    &app_state,
                                    conn_id,
                                    schema_name.clone(),
                                    cx,
                                );
                            }
                            this.reload(cx);
                        });
                    }
                    Ok(Err(err))
                        if err.code == ErrorCode::ProductionConfirmationRequired
                            || err.code == ErrorCode::UnscopedMutationConfirmationRequired =>
                    {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        let still_current = this
                            .update(cx, |this, cx| {
                                if this.run_generation != generation {
                                    return false;
                                }
                                let cur_locale = app_state.read(cx).locale();
                                let prompt = if err.code == ErrorCode::ProductionConfirmationRequired {
                                    ConfirmationPrompt::Production {
                                        connection_name: err
                                            .confirmation_text
                                            .clone()
                                            .unwrap_or_else(|| conn_name.clone()),
                                        action_label: DrawerMsg::FileConfirmAction
                                            .get(cur_locale)
                                            .to_string(),
                                        detail: Some(err.message.clone()),
                                    }
                                } else {
                                    ConfirmationPrompt::UnscopedMutation {
                                        connection_name: conn_name.clone(),
                                        statements: err.statements.clone(),
                                    }
                                };
                                this.running = false;
                                this.cancelling = false;
                                this.awaiting_confirm = true;
                                this.active_submit_file_path = None;
                                this.active_submit_conn_id = None;
                                this.status_notice = Some(FileStatusNotice::ok(
                                    DrawerMsg::FileAwaitingConfirm.get(cur_locale),
                                ));
                                app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        if !still_current {
                            return;
                        }
                        if let Ok(Some(confirmed)) = rx.await {
                            let _ = this.update(cx, |this, cx| {
                                if this.run_generation != generation {
                                    return;
                                }
                                let (next_prod, next_unscoped) =
                                    if err.code == ErrorCode::ProductionConfirmationRequired {
                                        (Some(confirmed.typed_text), unscoped_confirm)
                                    } else {
                                        (prod_confirm, true)
                                    };
                                // Resume with the exact frozen snapshot (never re-reading mutated inputs).
                                this.execute_file_snapshot(frozen, next_prod, next_unscoped, cx);
                            });
                        } else {
                            let _ = this.update(cx, |this, cx| {
                                if this.run_generation != generation {
                                    return;
                                }
                                let cur_locale = app_state.read(cx).locale();
                                this.awaiting_confirm = false;
                                this.running = false;
                                this.cancelling = false;
                                this.status_notice = Some(FileStatusNotice::ok(
                                    DrawerMsg::FileConfirmCancelled.get(cur_locale),
                                ));
                                cx.notify();
                            });
                        }
                    }
                    Ok(Err(e)) if e.code == ErrorCode::SqlCancelled => {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            let cur_locale = app_state.read(cx).locale();
                            this.running = false;
                            this.cancelling = false;
                            this.awaiting_confirm = false;
                            this.active_submit_file_path = None;
                            this.active_submit_conn_id = None;
                            this.status_notice = Some(FileStatusNotice::ok(
                                DrawerMsg::FileCancelled.get(cur_locale),
                            ));
                            this.reload(cx);
                        });
                    }
                    Ok(Err(e)) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            this.running = false;
                            this.cancelling = false;
                            this.awaiting_confirm = false;
                            this.active_submit_file_path = None;
                            this.active_submit_conn_id = None;
                            this.status_notice =
                                Some(FileStatusNotice::err(format!("[{}] {}", e.code, e.message)));
                            this.reload(cx);
                        });
                    }
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            let cur_locale = app_state.read(cx).locale();
                            this.running = false;
                            this.cancelling = false;
                            this.awaiting_confirm = false;
                            this.active_submit_file_path = None;
                            this.active_submit_conn_id = None;
                            this.status_notice = Some(FileStatusNotice::err(
                                i18n_drawers::format_exec_exception(&e.to_string(), cur_locale),
                            ));
                            this.reload(cx);
                        });
                    }
                }
            })
            .detach();
            return;
        }

        // Standalone fallback: inspect & stream file off the GPUI UI thread via spawn_blocking
        let exec_id = format!("sqlfile-{}", uuid::Uuid::new_v4().simple());
        let cancel_guard = self.cancel_registry.register_guard(exec_id.clone());
        let cancel_token = cancel_guard.cancel_token();
        self.running = true;
        self.active_exec_id = Some(exec_id.clone());
        self.active_submit_file_path = None;
        self.active_submit_conn_id = None;
        let active_stmt_slot = Arc::new(Mutex::new(Some(exec_id.clone())));
        self.active_stmt_exec_id = active_stmt_slot.clone();
        self.status_notice = Some(FileStatusNotice::ok(
            DrawerMsg::FileReadingAndRunning.get(locale),
        ));
        cx.notify();

        let engine = self.engine.clone();
        let resume_from_index = frozen.resume_from_index;
        let completed_before_resume = frozen.completed_before_resume;

        cx.spawn(async move |this, cx| {
            enum FileOutcome {
                Done {
                    is_error: bool,
                    message: String,
                    ran_any: bool,
                },
                NeedsConfirm {
                    err: zql_core::ZqlError,
                    resume_index: usize,
                    done_count: i64,
                },
                ReadErr(String),
            }

            let prod_for_req = prod_confirm.clone();
            let active_stmt_for_task = active_stmt_slot.clone();
            let cancel_flag_task = cancel_flag.clone();
            let schema_for_task = schema_name.clone();
            let outcome = tokio::runtime::Handle::current()
                .spawn(async move {
                    let _cancel_guard = cancel_guard;
                    if cancel_flag_task.load(Ordering::SeqCst) || cancel_token.is_cancelled() {
                        return FileOutcome::Done {
                            is_error: false,
                            message: DrawerMsg::FileCancelled.get(locale).to_string(),
                            ran_any: false,
                        };
                    }
                    let path_for_read = path_str.clone();
                    let read_res = tokio::task::spawn_blocking(move || {
                        let bytes = std::fs::read(&path_for_read)?;
                        let checksum = CryptoService::sha256_hex(&bytes);
                        let script = String::from_utf8_lossy(&bytes).to_string();
                        Ok::<_, std::io::Error>((bytes.len() as i64, checksum, script))
                    })
                    .await;

                    let (file_size, checksum, script) = match read_res {
                        Ok(Ok(tuple)) => tuple,
                        Ok(Err(e)) => {
                            return FileOutcome::ReadErr(i18n_drawers::format_read_file_failed(
                                &e.to_string(),
                                locale,
                            ));
                        }
                        Err(e) => {
                            return FileOutcome::ReadErr(
                                i18n_drawers::format_read_task_exception(&e.to_string(), locale),
                            );
                        }
                    };

                    let file_name = std::path::Path::new(&path_str)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path_str.clone());
                    let conn_profile = engine.store.get_connection(conn_id).ok();
                    let db_type = conn_profile
                        .as_ref()
                        .map(|c| c.db_type)
                        .unwrap_or(zql_core::DbType::Sqlite);
                    let db_code = db_type.code().to_string();
                    let profile_name = conn_profile
                        .as_ref()
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| format!("conn#{conn_id}"));

                    let spans = SqlSplitter::split(&script, db_type, None);
                    let total_stmts = spans.len() as i64;

                    let mut record = engine
                        .store
                        .create_sql_file_execution(&SqlFileExecutionRecord {
                            id: 0,
                            connection_id: conn_id,
                            connection_name: profile_name,
                            target_db_type: db_code,
                            file_name,
                            file_path: path_str,
                            file_size,
                            checksum_sha256: checksum,
                            detected_charset: "UTF-8".to_string(),
                            statement_delimiter: None,
                            transaction_mode: format!("{tx_mode:?}").to_ascii_uppercase(),
                            end_of_file_action: format!("{eof_action:?}").to_ascii_uppercase(),
                            transaction_control_count: 0,
                            opaque_count: 0,
                            commit_count: 0,
                            rollback_count: 0,
                            last_commit_index: None,
                            transaction_outcome: None,
                            status: "RUNNING".to_string(),
                            phase: Some("EXECUTING".to_string()),
                            processed_bytes: 0,
                            statement_total: total_stmts,
                            statement_done: completed_before_resume,
                            failed_start_line: None,
                            failed_end_line: None,
                            failed_sql: None,
                            compilation_errors: None,
                            message: None,
                            cancel_requested: false,
                            actor: "desktop".to_string(),
                            owner_agent_id: None,
                            started_at: Some(chrono::Utc::now().to_rfc3339()),
                            finished_at: None,
                            created_at: String::new(),
                        })
                        .ok();

                    // Small scripts (<= 500 statements) can use execute_script directly (supporting SCRIPT tx mode);
                    // larger files stream statement-by-statement with full SCRIPT/ROLLBACK + cancel + resume support.
                    if spans.len() <= 500 && resume_from_index == 0 {
                        let req = SqlScriptRequest {
                            connection_id: conn_id,
                            schema_name: schema_for_task.clone(),
                            script,
                            delimiter: None,
                            execution_id: Some(exec_id.clone()),
                            max_rows: Some(100),
                            timeout_secs: Some(300),
                            transaction_mode: tx_mode,
                            end_of_file_action: eof_action,
                            production_confirmation: prod_for_req,
                            unscoped_mutation_confirmed: unscoped_confirm,
                            actor: Some("desktop-file".to_string()),
                        };
                        match engine.sql.execute_script(&req).await {
                            Ok(resp) => {
                                let (is_error, msg) = if let Some(failed) =
                                    resp.results.iter().find(|r| r.error.is_some())
                                {
                                    if let Some(ref mut rec) = record {
                                        rec.failed_start_line = Some(failed.start_line as i64);
                                        rec.failed_end_line = Some(failed.end_line as i64);
                                        rec.failed_sql = Some(failed.sql.clone());
                                    }
                                    (
                                        true,
                                        failed.error.clone().unwrap_or_else(|| {
                                            DrawerMsg::FileScriptFailed.get(locale).to_string()
                                        }),
                                    )
                                } else {
                                    (
                                        !resp.status.eq_ignore_ascii_case("SUCCESS"),
                                        i18n_drawers::format_script_exec_done(
                                            resp.executed_count,
                                            resp.elapsed_ms,
                                            locale,
                                        ),
                                    )
                                };
                                let ran_any = resp.executed_count > 0;
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.processed_bytes = rec.file_size;
                                    rec.status = resp.status;
                                    rec.statement_total = resp.results.len() as i64;
                                    rec.statement_done = resp.executed_count as i64;
                                    rec.transaction_outcome = resp.transaction_outcome;
                                    rec.message = Some(msg.clone());
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                FileOutcome::Done {
                                    is_error,
                                    message: msg,
                                    ran_any,
                                }
                            }
                            Err(e)
                                if e.code == ErrorCode::ProductionConfirmationRequired
                                    || e.code
                                        == ErrorCode::UnscopedMutationConfirmationRequired =>
                            {
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "CANCELLED".to_string();
                                    rec.message = Some(
                                        DrawerMsg::FileAwaitingConfirmShort
                                            .get(locale)
                                            .to_string(),
                                    );
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                FileOutcome::NeedsConfirm {
                                    err: e,
                                    resume_index: 0,
                                    done_count: 0,
                                }
                            }
                            Err(e) if e.code == ErrorCode::SqlCancelled => {
                                let msg = DrawerMsg::FileCancelled.get(locale).to_string();
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "CANCELLED".to_string();
                                    rec.cancel_requested = true;
                                    rec.message = Some(msg.clone());
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                FileOutcome::Done {
                                    is_error: false,
                                    message: msg,
                                    ran_any: false,
                                }
                            }
                            Err(e) => {
                                let msg = format!("[{}] {}", e.code, e.message);
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "FAILED".to_string();
                                    rec.message = Some(msg.clone());
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                FileOutcome::Done {
                                    is_error: true,
                                    message: msg,
                                    ran_any: false,
                                }
                            }
                        }
                    } else if tx_mode == ScriptTransactionMode::Script {
                        // Streaming >500 statements inside a single dedicated transaction respecting
                        // ExecutionGuard, cancel_flag/token, and ScriptEofAction (Commit vs Rollback).
                        let profile = match engine.store.get_connection(conn_id) {
                            Ok(p) => p,
                            Err(e) => {
                                let msg = format!("[{}] {}", e.code, e.message);
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "FAILED".to_string();
                                    rec.message = Some(msg.clone());
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                return FileOutcome::Done {
                                    is_error: true,
                                    message: msg,
                                    ran_any: false,
                                };
                            }
                        };
                        let mut strictest = StatementKind::Query;
                        let mut unscoped = Vec::new();
                        let mut saw_ddl = false;
                        for span in &spans {
                            let c = SqlClassifier::classify(&span.sql, profile.db_type);
                            if c.detailed_kind == DetailedStatementKind::Ddl {
                                saw_ddl = true;
                            }
                            if c.kind == StatementKind::Ddl
                                || (c.kind == StatementKind::Mutation
                                    && matches!(
                                        strictest,
                                        StatementKind::Query | StatementKind::Unknown
                                    ))
                                || (c.kind == StatementKind::Unknown
                                    && strictest == StatementKind::Query)
                            {
                                strictest = c.kind;
                            }
                            if c.is_unscoped_mutation {
                                unscoped.push(span.sql.clone());
                            }
                        }
                        if let Err(e) = ExecutionGuard::check_execution(
                            &profile,
                            strictest,
                            prod_for_req.as_deref(),
                            &unscoped,
                            unscoped_confirm,
                        ) {
                            if e.code == ErrorCode::ProductionConfirmationRequired
                                || e.code == ErrorCode::UnscopedMutationConfirmationRequired
                            {
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "CANCELLED".to_string();
                                    rec.message = Some(
                                        DrawerMsg::FileAwaitingConfirmShort
                                            .get(locale)
                                            .to_string(),
                                    );
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                return FileOutcome::NeedsConfirm {
                                    err: e,
                                    resume_index: 0,
                                    done_count: 0,
                                };
                            }
                            let msg = format!("[{}] {}", e.code, e.message);
                            if let Some(ref mut rec) = record {
                                rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                rec.status = "FAILED".to_string();
                                rec.message = Some(msg.clone());
                                let _ = engine.store.update_sql_file_execution(rec);
                            }
                            return FileOutcome::Done {
                                is_error: true,
                                message: msg,
                                ran_any: false,
                            };
                        }

                        let setup = async {
                            let (session, tunnel) = engine.pools.open_dedicated(conn_id).await?;
                            if let Some(ns) =
                                schema_for_task.as_deref().filter(|s| !s.trim().is_empty())
                            {
                                session.activate_namespace(ns).await?;
                            }
                            session.begin_transaction().await?;
                            Ok::<_, zql_core::ZqlError>((session, tunnel))
                        }
                        .await;
                        let (session, _tunnel) = match setup {
                            Ok(v) => v,
                            Err(e) => {
                                let msg = format!("[{}] {}", e.code, e.message);
                                if let Some(ref mut rec) = record {
                                    rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                    rec.status = "FAILED".to_string();
                                    rec.message = Some(msg.clone());
                                    let _ = engine.store.update_sql_file_execution(rec);
                                }
                                return FileOutcome::Done {
                                    is_error: true,
                                    message: msg,
                                    ran_any: false,
                                };
                            }
                        };

                        let mut done_count = 0i64;
                        let mut err_msg: Option<String> = None;
                        let mut was_cancelled = false;
                        for (idx, span) in spans.into_iter().enumerate() {
                            if cancel_flag_task.load(Ordering::SeqCst)
                                || cancel_token.is_cancelled()
                            {
                                was_cancelled = true;
                                break;
                            }
                            let stmt_id = format!("{exec_id}-{idx}");
                            if let Ok(mut g) = active_stmt_for_task.lock() {
                                *g = Some(stmt_id);
                            }
                            let c = SqlClassifier::classify(&span.sql, profile.db_type);
                            let res = if c.kind == StatementKind::Query {
                                session
                                    .execute_query(&span.sql, &[], 100, 300, cancel_token.clone())
                                    .await
                                    .map(|_| ())
                            } else {
                                session
                                    .execute_update(&span.sql, &[], 300, cancel_token.clone())
                                    .await
                                    .map(|_| ())
                            };
                            match res {
                                Ok(()) => {
                                    done_count += 1;
                                }
                                Err(e) if e.code == ErrorCode::SqlCancelled => {
                                    was_cancelled = true;
                                    break;
                                }
                                Err(e) => {
                                    let m = format!("[{}] {}", e.code, e.message);
                                    if let Some(ref mut rec) = record {
                                        rec.failed_start_line = Some(span.start_line as i64);
                                        rec.failed_end_line = Some(span.end_line as i64);
                                        rec.failed_sql = Some(span.sql);
                                    }
                                    err_msg = Some(m);
                                    break;
                                }
                            }
                        }

                        let (status_str, tx_outcome, is_error, msg) = if was_cancelled {
                            let _ = session.rollback_transaction().await;
                            (
                                "CANCELLED".to_string(),
                                Some("ROLLED_BACK".to_string()),
                                false,
                                i18n_drawers::format_stream_exec_cancelled(done_count, locale),
                            )
                        } else if let Some(m) = err_msg {
                            let _ = session.rollback_transaction().await;
                            ("FAILED".to_string(), Some("ROLLED_BACK".to_string()), true, m)
                        } else if eof_action == ScriptEofAction::Rollback {
                            if let Err(e) = session.rollback_transaction().await {
                                (
                                    "FAILED".to_string(),
                                    None,
                                    true,
                                    format!("[{}] {}", e.code, e.message),
                                )
                            } else {
                                (
                                    "SUCCESS".to_string(),
                                    Some("ROLLED_BACK".to_string()),
                                    false,
                                    i18n_drawers::format_stream_exec_rolled_back(
                                        done_count, locale,
                                    ),
                                )
                            }
                        } else if let Err(e) = session.commit_transaction().await {
                            let _ = session.rollback_transaction().await;
                            (
                                "FAILED".to_string(),
                                Some("ROLLED_BACK".to_string()),
                                true,
                                format!("[{}] {}", e.code, e.message),
                            )
                        } else {
                            if saw_ddl {
                                engine.metadata.invalidate_connection(conn_id).await;
                            }
                            (
                                "SUCCESS".to_string(),
                                Some("COMMITTED".to_string()),
                                false,
                                i18n_drawers::format_stream_exec_done(done_count, locale),
                            )
                        };

                        if let Some(ref mut rec) = record {
                            rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                            rec.processed_bytes = rec.file_size;
                            rec.statement_done = done_count;
                            rec.status = status_str;
                            rec.transaction_outcome = tx_outcome;
                            rec.cancel_requested = was_cancelled;
                            rec.message = Some(msg.clone());
                            let _ = engine.store.update_sql_file_execution(rec);
                        }
                        FileOutcome::Done {
                            is_error,
                            message: msg,
                            ran_any: eof_action == ScriptEofAction::Commit
                                && !was_cancelled
                                && !is_error
                                && done_count > 0,
                        }
                    } else {
                        // Streaming AUTOCOMMIT execution for > 500 statements with cancel & resume-at-breakpoint support
                        let mut done_count = completed_before_resume;
                        let mut err_msg: Option<String> = None;
                        let mut was_cancelled = false;
                        for (idx, span) in spans.into_iter().enumerate().skip(resume_from_index) {
                            if cancel_flag_task.load(Ordering::SeqCst)
                                || cancel_token.is_cancelled()
                            {
                                was_cancelled = true;
                                break;
                            }
                            let stmt_id = format!("{exec_id}-{idx}");
                            if let Ok(mut g) = active_stmt_for_task.lock() {
                                *g = Some(stmt_id.clone());
                            }
                            let req = SqlExecuteRequest {
                                connection_id: conn_id,
                                schema_name: schema_for_task.clone(),
                                sql: span.sql.clone(),
                                execution_id: Some(stmt_id),
                                max_rows: Some(100),
                                timeout_secs: Some(300),
                                params: None,
                                production_confirmation: prod_for_req.clone(),
                                unscoped_mutation_confirmed: unscoped_confirm,
                                actor: Some("desktop-file".to_string()),
                            };
                            match engine.sql.execute(&req, false).await {
                                Ok(_) => {
                                    done_count += 1;
                                }
                                Err(e) if e.code == ErrorCode::SqlCancelled => {
                                    was_cancelled = true;
                                    break;
                                }
                                Err(e)
                                    if e.code == ErrorCode::ProductionConfirmationRequired
                                        || e.code
                                            == ErrorCode::UnscopedMutationConfirmationRequired =>
                                {
                                    if let Some(ref mut rec) = record {
                                        rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                                        rec.status = "CANCELLED".to_string();
                                        rec.statement_done = done_count;
                                        rec.message = Some(
                                            DrawerMsg::FileAwaitingConfirmShort
                                                .get(locale)
                                                .to_string(),
                                        );
                                        let _ = engine.store.update_sql_file_execution(rec);
                                    }
                                    return FileOutcome::NeedsConfirm {
                                        err: e,
                                        resume_index: idx,
                                        done_count,
                                    };
                                }
                                Err(e) => {
                                    let m = format!("[{}] {}", e.code, e.message);
                                    if let Some(ref mut rec) = record {
                                        rec.failed_start_line = Some(span.start_line as i64);
                                        rec.failed_end_line = Some(span.end_line as i64);
                                        rec.failed_sql = Some(span.sql);
                                    }
                                    err_msg = Some(m);
                                    break;
                                }
                            }
                        }
                        let is_error = err_msg.is_some();
                        let msg = if was_cancelled {
                            i18n_drawers::format_stream_exec_cancelled(done_count, locale)
                        } else {
                            err_msg.clone().unwrap_or_else(|| {
                                i18n_drawers::format_stream_exec_done(done_count, locale)
                            })
                        };
                        if let Some(ref mut rec) = record {
                            rec.finished_at = Some(chrono::Utc::now().to_rfc3339());
                            rec.processed_bytes = rec.file_size;
                            rec.statement_done = done_count;
                            rec.cancel_requested = was_cancelled;
                            rec.status = if was_cancelled {
                                "CANCELLED".to_string()
                            } else if !is_error {
                                "SUCCESS".to_string()
                            } else {
                                "FAILED".to_string()
                            };
                            rec.message = Some(msg.clone());
                            let _ = engine.store.update_sql_file_execution(rec);
                        }
                        FileOutcome::Done {
                            is_error,
                            message: msg,
                            ran_any: done_count > 0,
                        }
                    }
                })
                .await;

            if let Ok(mut g) = active_stmt_slot.lock() {
                *g = None;
            }
            match outcome {
                Ok(FileOutcome::Done {
                    is_error,
                    message,
                    ran_any,
                }) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.run_generation != generation {
                            return;
                        }
                        this.running = false;
                        this.cancelling = false;
                        this.awaiting_confirm = false;
                        this.active_exec_id = None;
                        this.status_notice = Some(if is_error {
                            FileStatusNotice::err(message)
                        } else {
                            FileStatusNotice::ok(message)
                        });
                        if ran_any {
                            Self::emit_metadata_invalidated(
                                &app_state,
                                conn_id,
                                schema_name.clone(),
                                cx,
                            );
                        }
                        this.reload(cx);
                    });
                }
                Ok(FileOutcome::ReadErr(msg)) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.run_generation != generation {
                            return;
                        }
                        this.running = false;
                        this.cancelling = false;
                        this.awaiting_confirm = false;
                        this.active_exec_id = None;
                        this.status_notice = Some(FileStatusNotice::err(msg));
                        cx.notify();
                    });
                }
                Ok(FileOutcome::NeedsConfirm {
                    err,
                    resume_index,
                    done_count,
                }) => {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let still_current = this
                        .update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return false;
                            }
                            let cur_locale = app_state.read(cx).locale();
                            let prompt = if err.code == ErrorCode::ProductionConfirmationRequired {
                                ConfirmationPrompt::Production {
                                    connection_name: err
                                        .confirmation_text
                                        .clone()
                                        .unwrap_or_else(|| conn_name.clone()),
                                    action_label: DrawerMsg::FileConfirmAction
                                        .get(cur_locale)
                                        .to_string(),
                                    detail: Some(err.message.clone()),
                                }
                            } else {
                                ConfirmationPrompt::UnscopedMutation {
                                    connection_name: conn_name.clone(),
                                    statements: err.statements.clone(),
                                }
                            };
                            this.running = false;
                            this.cancelling = false;
                            this.awaiting_confirm = true;
                            this.active_exec_id = None;
                            this.status_notice = Some(FileStatusNotice::ok(
                                DrawerMsg::FileAwaitingConfirm.get(cur_locale),
                            ));
                            app_state.update(cx, |s, cx| s.open_confirmation(prompt, tx, cx));
                            this.reload(cx);
                            true
                        })
                        .unwrap_or(false);
                    if !still_current {
                        return;
                    }
                    if let Ok(Some(confirmed)) = rx.await {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            let (next_prod, next_unscoped) =
                                if err.code == ErrorCode::ProductionConfirmationRequired {
                                    (Some(confirmed.typed_text), unscoped_confirm)
                                } else {
                                    (prod_confirm, true)
                                };
                            let mut next_frozen = frozen;
                            next_frozen.resume_from_index = resume_index;
                            next_frozen.completed_before_resume = done_count;
                            this.execute_file_snapshot(
                                next_frozen,
                                next_prod,
                                next_unscoped,
                                cx,
                            );
                        });
                    } else {
                        let _ = this.update(cx, |this, cx| {
                            if this.run_generation != generation {
                                return;
                            }
                            let cur_locale = app_state.read(cx).locale();
                            this.awaiting_confirm = false;
                            this.running = false;
                            this.cancelling = false;
                            this.status_notice = Some(FileStatusNotice::ok(
                                DrawerMsg::FileConfirmCancelled.get(cur_locale),
                            ));
                            cx.notify();
                        });
                    }
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.run_generation != generation {
                            return;
                        }
                        let cur_locale = app_state.read(cx).locale();
                        this.running = false;
                        this.cancelling = false;
                        this.awaiting_confirm = false;
                        this.active_exec_id = None;
                        this.status_notice = Some(FileStatusNotice::err(
                            i18n_drawers::format_exec_exception(&e.to_string(), cur_locale),
                        ));
                        this.reload(cx);
                    });
                }
            }
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.running || self.cancelling {
            return;
        }
        let locale = self.app_state.read(cx).locale();
        // Keep `self.running = true` while cancelling so concurrent re-submission is blocked until
        // the backend/worker confirms termination (P1-1).
        self.cancelling = true;
        self.cancel_flag.store(true, Ordering::SeqCst);
        self.status_notice = Some(FileStatusNotice::ok(DrawerMsg::FileCancelling.get(locale)));
        let generation = self.run_generation;

        // 1. Cancel standalone execution tokens / active statements
        let standalone_exec_id = self.active_exec_id.clone();
        let stmt_id = self
            .active_stmt_exec_id
            .lock()
            .ok()
            .and_then(|g| g.clone());
        let cancel_registry = self.cancel_registry.clone();
        let engine = self.engine.clone();
        if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
            if let Some(eid) = standalone_exec_id.clone() {
                let reg = cancel_registry.clone();
                let eng = engine.clone();
                rt_handle.spawn(async move {
                    let _ = reg.cancel(&eid).await;
                    let _ = eng.sql.cancel(&eid).await;
                });
            }
            if let Some(sid) = stmt_id
                && standalone_exec_id.as_deref() != Some(sid.as_str())
            {
                let eng = engine.clone();
                rt_handle.spawn(async move {
                    let _ = eng.sql.cancel(&sid).await;
                });
            }
        }

        // 2. Production `on_submit_file` path: discover backend job record and invoke `on_cancel_file`
        if let (Some(cancel_hook), Some(submit_path), Some(submit_conn_id)) = (
            self.on_cancel_file.clone(),
            self.active_submit_file_path.clone(),
            self.active_submit_conn_id,
        ) {
            let baseline_id = self.baseline_max_job_id;
            let eng = self.engine.clone();
            cx.spawn(async move |this, cx| {
                for _ in 0..50 {
                    let still_cancelling = this
                        .update(cx, |this, _| {
                            this.run_generation == generation && this.running && this.cancelling
                        })
                        .unwrap_or(false);
                    if !still_cancelling {
                        break;
                    }
                    let matched_job_id = eng
                        .store
                        .list_sql_file_executions(Some(submit_conn_id), 20)
                        .ok()
                        .and_then(|jobs| {
                            jobs.into_iter()
                                .find(|j| {
                                    j.id > baseline_id
                                        && matches!(
                                            j.status.trim().to_ascii_uppercase().as_str(),
                                            "RUNNING" | "QUEUED" | "PENDING"
                                        )
                                        && j.file_path == submit_path
                                })
                                .map(|j| j.id)
                        });
                    let target = SqlFileCancelTarget {
                        connection_id: submit_conn_id,
                        job_id: matched_job_id,
                        operation_id: matched_job_id.map(|id| format!("sqlfile:{id}")),
                        file_path: submit_path.clone(),
                    };
                    let hook = cancel_hook.clone();
                    let cancelled = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
                        rt_handle
                            .spawn(async move { hook(target).await })
                            .await
                            .unwrap_or(false)
                    } else {
                        false
                    };
                    if cancelled {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(40))
                        .await;
                }
            })
            .detach();
        }
        cx.notify();
    }
}

impl Render for SqlFileExecutionDrawer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            self.was_open = false;
            return div().into_any_element();
        }
        if !self.was_open {
            self.was_open = true;
            window.focus(&self.focus_handle, cx);
        }
        let state = self.app_state.read(cx);
        let tokens = state.tokens();
        let locale = state.locale();
        let profile_cloned = state.connection_by_id(self.connection_id).cloned();
        let schema = self
            .schema_name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .or_else(|| {
                profile_cloned
                    .as_ref()
                    .and_then(|p| p.default_schema.as_deref())
            })
            .unwrap_or_else(|| DrawerMsg::FileConnDefaultSchema.get(locale))
            .to_string();
        let target_bar = div()
            .px(px(SPACE_MD))
            .py(px(SPACE_SM))
            .rounded(ThemeTokens::radius_md())
            .bg(ThemeTokens::color(tokens.surface_subtle))
            .border_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_SM))
            .child(connection_avatar(
                profile_cloned.as_ref().map(|p| p.db_type),
                profile_cloned.as_ref().map(|p| p.environment),
                18.0,
                &tokens,
            ))
            .child(
                div()
                    .text_size(px(FONT_MD))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(
                        profile_cloned
                            .as_ref()
                            .map(|p| p.name.clone())
                            .unwrap_or_else(|| DrawerMsg::FileConnUnavailable.get(locale).to_string()),
                    ),
            )
            .children(
                profile_cloned
                    .as_ref()
                    .map(|p| connection_env_badge(p.environment, &p.tags, &tokens)),
            )
            .children(
                profile_cloned
                    .as_ref()
                    .filter(|p| p.readonly)
                    .map(|_| readonly_badge_for(locale, &tokens)),
            )
            .children(
                profile_cloned
                    .as_ref()
                    .map(|p| db_type_badge_for(p.db_type, locale, &tokens)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_2XS))
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(
                        Icon::new(IconName::Database)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.primary)),
                    )
                    .child(schema),
            );

        let browse_prompt = DrawerMsg::FileBrowsePrompt.get(locale);
        let controls_locked = self.running || self.awaiting_confirm;

        let controls = div()
            .pb(px(SPACE_LG))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border))
            .flex()
            .flex_col()
            .gap(px(SPACE_MD))
            .flex_shrink_0()
            .child(target_bar)
            .child(labeled_field(
                DrawerMsg::FileFieldPath.get(locale),
                div()
                    .flex()
                    .items_center()
                    .gap(px(SPACE_SM))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.file_path_input).disabled(controls_locked)),
                    )
                    .child(
                        Button::new("sqlfile-browse")
                            .secondary()
                            .icon(IconName::FolderOpen)
                            .label(DrawerMsg::FileBrowseButton.get(locale))
                            .disabled(controls_locked)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.running || this.awaiting_confirm {
                                    return;
                                }
                                let rx = cx.prompt_for_paths(PathPromptOptions {
                                    files: true,
                                    directories: false,
                                    multiple: false,
                                    prompt: Some(browse_prompt.into()),
                                });
                                cx.spawn_in(window, async move |this, cx| {
                                    if let Ok(Ok(Some(paths))) = rx.await
                                        && let Some(first) = paths.into_iter().next()
                                    {
                                        let p = first.to_string_lossy().to_string();
                                        let _ = this.update_in(cx, |this, window, cx| {
                                            if !this.running && !this.awaiting_confirm {
                                                this.file_path_input.update(cx, |state, cx| {
                                                    state.set_value(p, window, cx);
                                                });
                                            }
                                        });
                                    }
                                })
                                .detach();
                            })),
                    )
                    .into_any_element(),
                None,
                &tokens,
            ))
            .child(
                form_row()
                    .child(labeled_field(
                        DrawerMsg::FileFieldTxMode.get(locale),
                        styled_form_select(&self.tx_mode_select, &tokens, false)
                            .id("sqlfile-tx-mode")
                            .disabled(controls_locked)
                            .into_any_element(),
                        None,
                        &tokens,
                    ))
                    .child(labeled_field(
                        DrawerMsg::FileFieldEofAction.get(locale),
                        styled_form_select(&self.eof_action_select, &tokens, false)
                            .id("sqlfile-eof-action")
                            .disabled(controls_locked)
                            .into_any_element(),
                        None,
                        &tokens,
                    )),
            )
            .children(self.status_notice.clone().map(|notice| {
                if self.running || self.awaiting_confirm {
                    let (fg, bg, border) = tokens.badge_tint(tokens.primary);
                    div()
                        .px(px(SPACE_LG))
                        .py(px(SPACE_SM))
                        .rounded(ThemeTokens::radius_md())
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(status_beacon(tokens.primary, 12.0, &tokens))
                        .child(div().text_size(px(FONT_SM)).text_color(fg).child(notice.text))
                        .into_any_element()
                } else {
                    inline_feedback_banner(!notice.is_error, notice.text, &tokens)
                        .into_any_element()
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(SPACE_SM))
                    .children(self.running.then(|| {
                        let cancelling = self.cancelling;
                        Button::new("sqlfile-cancel")
                            .danger()
                            .label(if cancelling {
                                DrawerMsg::FileCancelling.get(locale)
                            } else {
                                DrawerMsg::FileCancelButton.get(locale)
                            })
                            .disabled(cancelling)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                    }))
                    .child(
                        Button::new("sqlfile-run")
                            .primary()
                            .icon(IconName::Play)
                            .label(DrawerMsg::FileRunButton.get(locale))
                            .disabled(controls_locked)
                            .on_click(cx.listener(|this, _, _, cx| this.execute_file(cx))),
                    ),
            );

        let jobs_list = if self.recent_jobs.is_empty() {
            PanelEmpty::render(
                IconName::FileCode,
                DrawerMsg::FileEmptyJobs.get(locale),
                None,
                &tokens,
            )
            .into_any_element()
        } else {
            div()
                .id("sqlfile-jobs-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .children(self.recent_jobs.iter().map(|j| {
                            let status_up = j.status.trim().to_ascii_uppercase();
                            let (status_accent, row_bg) = match status_up.as_str() {
                                "SUCCESS" => (tokens.success, ThemeTokens::transparent()),
                                "RUNNING" | "QUEUED" | "PENDING" => (
                                    tokens.primary,
                                    ThemeTokens::color_alpha(
                                        tokens.primary,
                                        if tokens.mode.is_dark() { 0.08 } else { 0.05 },
                                    ),
                                ),
                                "CANCELLED" | "CANCELED" => (
                                    tokens.warning,
                                    ThemeTokens::color_alpha(
                                        tokens.warning,
                                        if tokens.mode.is_dark() { 0.08 } else { 0.05 },
                                    ),
                                ),
                                _ => (
                                    tokens.danger,
                                    ThemeTokens::color_alpha(
                                        tokens.danger,
                                        if tokens.mode.is_dark() { 0.09 } else { 0.05 },
                                    ),
                                ),
                            };
                            let progress_ratio = if j.statement_total > 0 {
                                ((j.statement_done as f32) / (j.statement_total as f32))
                                    .clamp(0.0, 1.0)
                            } else if status_up == "SUCCESS" {
                                1.0
                            } else {
                                0.0
                            };
                            div()
                                .relative()
                                .pl(px(SPACE_MD + 2.5))
                                .pr(px(SPACE_MD))
                                .py(px(SPACE_MD))
                                .bg(row_bg)
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border_subtle))
                                .flex()
                                .flex_col()
                                .gap(px(SPACE_XS))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top(px(4.0))
                                        .bottom(px(4.0))
                                        .w(px(2.5))
                                        .rounded(px(2.0))
                                        .bg(ThemeTokens::color(status_accent)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(FONT_MD))
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(j.file_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(SPACE_SM))
                                                .flex_shrink_0()
                                                .child(tinted_badge(
                                                    j.status.clone(),
                                                    status_accent,
                                                    &tokens,
                                                ))
                                                .child(
                                                    div()
                                                        .font_family(active_mono_font())
                                                        .text_size(px(FONT_SM))
                                                        .text_color(ThemeTokens::color(
                                                            tokens.text_secondary,
                                                        ))
                                                        .child(
                                                            i18n_drawers::format_job_statements_progress(
                                                                j.statement_done,
                                                                j.statement_total,
                                                                locale,
                                                            ),
                                                        ),
                                                ),
                                        ),
                                )
                                .children((j.statement_total > 0 || status_up == "RUNNING").then(
                                    || {
                                        let pct = if status_up == "RUNNING" && j.statement_total == 0
                                        {
                                            None
                                        } else {
                                            Some(
                                                if status_up == "RUNNING" {
                                                    progress_ratio.max(0.08)
                                                } else {
                                                    progress_ratio
                                                } * 100.0,
                                            )
                                        };
                                        div().w_full().child(progress_bar(
                                            SharedString::from(format!("sqlfile-prog-{}", j.id)),
                                            pct,
                                            status_accent,
                                            4.0,
                                        ))
                                    },
                                ))
                                .children(j.message.clone().map(|m| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.text_secondary))
                                        .child(m)
                                }))
                                .children(j.failed_start_line.map(|ln| {
                                    div()
                                        .text_size(px(FONT_SM))
                                        .text_color(ThemeTokens::color(tokens.danger))
                                        .child(i18n_drawers::format_failed_lines(
                                            ln,
                                            j.failed_end_line.unwrap_or(ln),
                                            j.failed_sql.as_deref().unwrap_or(""),
                                            locale,
                                        ))
                                }))
                        })),
                )
                .into_any_element()
        };

        let close_weak = cx.weak_entity();
        let on_close: OverlayCloseCallback = Rc::new(move |_, cx| {
            let _ = close_weak.update(cx, |this, cx| this.close(cx));
        });
        DrawerShell::new(
            "sql-file-drawer",
            IconName::FileCode,
            DrawerMsg::FileDrawerTitle.get(locale),
        )
        .locale(locale)
        .width(DRAWER_BROWSE_WIDTH)
        .focus_handle(self.focus_handle.clone())
        .on_close(on_close)
        .body(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .p(px(SPACE_XL))
                .flex()
                .flex_col()
                .gap(px(SPACE_LG))
                .child(controls)
                .child(jobs_list),
        )
        .render(window, &tokens)
        .into_any_element()
    }
}

fn stat_card(label: &str, value: i64, accent: u32, tokens: &ThemeTokens) -> impl IntoElement {
    div()
        .relative()
        .min_w_0()
        .overflow_hidden()
        .flex_1()
        .p(px(SPACE_LG))
        .rounded(ThemeTokens::radius_lg())
        .bg(ThemeTokens::color(tokens.surface_subtle))
        .border_1()
        .border_color(ThemeTokens::color(tokens.border_subtle))
        .flex()
        .flex_col()
        .gap(px(SPACE_2XS))
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(px(2.0))
                .bg(ThemeTokens::color(accent)),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(FONT_SM))
                .text_color(ThemeTokens::color(tokens.text_secondary))
                .child(label.to_string()),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(active_mono_font())
                .text_size(px(FONT_XL))
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(ThemeTokens::color(accent))
                .child(value.to_string()),
        )
}

/// Suggest a short, readable snippet name from the first meaningful line of SQL for `locale`.
pub fn suggest_snippet_name_for(sql: &str, locale: Locale) -> String {
    let meaningful = sql
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("--"))
        .or_else(|| sql.lines().map(str::trim).find(|line| !line.is_empty()))
        .unwrap_or("");
    let collapsed: String = meaningful.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return DrawerMsg::SnippetDefaultName.get(locale).to_string();
    }
    let char_count = trimmed.chars().count();
    if char_count <= 36 {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(35).collect();
        format!("{prefix}…")
    }
}

/// Suggest a short, readable snippet name from the first meaningful line of SQL using [`current_locale`].
pub fn suggest_snippet_name(sql: &str) -> String {
    suggest_snippet_name_for(sql, current_locale())
}

#[cfg(test)]
mod tests {
    use super::{FileStatusNotice, suggest_snippet_name, suggest_snippet_name_for};
    use crate::i18n::DrawerMsg;
    use zql_core::i18n::{Locale, contains_cjk};

    #[test]
    fn suggest_snippet_name_skips_leading_comments_and_truncates() {
        assert_eq!(
            suggest_snippet_name("-- daily check\n  SELECT   *  FROM orders;  "),
            "SELECT * FROM orders"
        );
        let long = format!("SELECT {} FROM t", "col_a, ".repeat(10));
        let suggested = suggest_snippet_name(&long);
        assert!(suggested.ends_with('…'));
        assert!(suggested.chars().count() <= 36);
        for &locale in Locale::ALL {
            let empty_name = suggest_snippet_name_for("   \n  ", locale);
            assert_eq!(empty_name, DrawerMsg::SnippetDefaultName.get(locale));
            if locale == Locale::En {
                assert!(!contains_cjk(&empty_name));
            }
        }
    }

    #[test]
    fn file_status_notice_uses_structured_error_flag_instead_of_substrings() {
        let ok = FileStatusNotice::ok("Execution failed to match anything? No, structured ok");
        assert!(!ok.is_error);
        let err = FileStatusNotice::err("Permission denied");
        assert!(err.is_error);
    }

    use super::*;
    use gpui_kit::{TestAppContext, base::Root, px, size, test::TestWindowExt as _};
    use std::sync::Mutex;
    use zql_core::{ConnectionRequest, DriverMode, Environment, ZqlError};
    use zql_dialects::DialectRegistry;
    use zql_store::{SqlFileExecutionRecord, Store};

    struct TempCleanup(std::path::PathBuf);
    impl Drop for TempCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_conn_req(name: &str, db_type: DbType, jdbc_url: &str) -> ConnectionRequest {
        ConnectionRequest {
            name: name.to_string(),
            db_type,
            jdbc_url: jdbc_url.to_string(),
            username: String::new(),
            password: None,
            environment: Environment::Dev,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: None,
        }
    }

    fn pump_until(
        cx: &mut TestAppContext,
        timeout: std::time::Duration,
        mut pred: impl FnMut(&mut TestAppContext) -> bool,
    ) {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            cx.run_until_parked();
            if pred(cx) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.run_until_parked();
        assert!(pred(cx), "condition not satisfied within {timeout:?}");
    }

    #[gpui_kit::test]
    fn sql_file_drawer_production_cancel_freezes_snapshot_clears_confirm_and_guards_generation(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let store = Arc::new(Store::open_in_memory("drawer-file-p1-1-test").unwrap());
        let conn = store
            .create_connection(&test_conn_req(
                "prod-db",
                DbType::Sqlite,
                "jdbc:sqlite::memory:",
            ))
            .unwrap();
        let engine = Arc::new(EngineHub::new(store.clone(), Arc::new(DialectRegistry::default())));

        let submitted: Arc<Mutex<Vec<SqlFileSubmitRequest>>> = Arc::new(Mutex::new(Vec::new()));
        let cancel_targets: Arc<Mutex<Vec<SqlFileCancelTarget>>> = Arc::new(Mutex::new(Vec::new()));
        let invalidated_events = Arc::new(Mutex::new(Vec::<(i64, Option<String>)>::new()));
        let gate_notify = Arc::new(tokio::sync::Notify::new());

        let submitted_hook = submitted.clone();
        let gate_for_hook = gate_notify.clone();
        let submit_hook: SqlFileSubmitHook = Arc::new(move |req: SqlFileSubmitRequest| {
            let submitted_hook = submitted_hook.clone();
            let gate_for_hook = gate_for_hook.clone();
            Box::pin(async move {
                submitted_hook.lock().unwrap().push(req.clone());
                if req.file_path == "slow-cancel.sql" {
                    gate_for_hook.notified().await;
                    return Err(ZqlError::new(409, ErrorCode::SqlCancelled, "cancelled"));
                }
                if req.production_confirmation.is_none() {
                    return Err(ZqlError::new(
                        412,
                        ErrorCode::ProductionConfirmationRequired,
                        "confirm prod",
                    ));
                }
                let tx_outcome = (req.transaction_mode == ScriptTransactionMode::Script
                    && req.end_of_file_action == ScriptEofAction::Rollback)
                    .then(|| "ROLLED_BACK".to_string());
                Ok(SqlFileExecutionRecord {
                    id: 77,
                    connection_id: req.connection_id,
                    connection_name: "prod-db".into(),
                    target_db_type: "SQLITE".into(),
                    file_name: req.file_path.clone(),
                    file_path: req.file_path,
                    file_size: 16,
                    checksum_sha256: String::new(),
                    detected_charset: "UTF-8".into(),
                    statement_delimiter: None,
                    processed_bytes: 16,
                    statement_total: 1,
                    statement_done: 1,
                    status: "SUCCESS".into(),
                    phase: None,
                    transaction_mode: "AUTOCOMMIT".into(),
                    end_of_file_action: "COMMIT".into(),
                    transaction_control_count: 0,
                    opaque_count: 0,
                    commit_count: 0,
                    rollback_count: 0,
                    last_commit_index: None,
                    transaction_outcome: tx_outcome,
                    cancel_requested: false,
                    failed_start_line: None,
                    failed_end_line: None,
                    failed_sql: None,
                    compilation_errors: None,
                    message: Some("ok".into()),
                    actor: "desktop".into(),
                    owner_agent_id: None,
                    started_at: Some(String::new()),
                    finished_at: Some(String::new()),
                    created_at: String::new(),
                })
            })
        });

        let cancel_targets_hook = cancel_targets.clone();
        let gate_for_cancel = gate_notify.clone();
        let cancel_hook: SqlFileCancelHook = Arc::new(move |target: SqlFileCancelTarget| {
            let cancel_targets_hook = cancel_targets_hook.clone();
            let gate_for_cancel = gate_for_cancel.clone();
            Box::pin(async move {
                cancel_targets_hook.lock().unwrap().push(target);
                gate_for_cancel.notify_one();
                true
            })
        });

        let mut drawer_slot = None;
        let mut state_slot = None;
        let inv_for_sub = invalidated_events.clone();
        let window = cx.open_window(size(px(1100.), px(720.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn.clone()];
                s
            });
            let inv = inv_for_sub.clone();
            let drawer = cx.new(|cx| {
                cx.subscribe(&state, move |_, _, ev: &WorkbenchEvent, _| {
                    if let WorkbenchEvent::MetadataInvalidated {
                        connection_id,
                        schema,
                    } = ev
                    {
                        inv.lock().unwrap().push((*connection_id, schema.clone()));
                    }
                })
                .detach();
                let mut d =
                    SqlFileExecutionDrawer::new(engine.clone(), state.clone(), window, cx)
                        .with_cancel_file(cancel_hook.clone());
                d.on_submit_file = Some(submit_hook.clone());
                d
            });
            drawer_slot = Some(drawer.clone());
            state_slot = Some(state);
            Root::new(drawer, window, cx)
        });
        let drawer = drawer_slot.unwrap();
        let state = state_slot.unwrap();

        // 1. Open drawer syncs AppState blocking overlay; frozen snapshot (default Autocommit + Rollback)
        //    survives UI edits during confirmation and STILL emits MetadataInvalidated on success!
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.open(conn.id, Some("main".into()), cx);
                d.file_path_input
                    .update(cx, |i, cx| i.set_value("frozen.sql", window, cx));
                d.tx_mode = ScriptTransactionMode::Autocommit;
                d.eof_action = ScriptEofAction::Rollback;
                d.execute_file(cx);
            });
        })
        .unwrap();

        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                drawer.read(cx).awaiting_confirm
                    && state.read(cx).pending_confirmation.is_some()
                    && state.read(cx).has_blocking_overlay()
            })
        });

        // Mutate live form fields while waiting for confirmation — confirmed retry MUST still send frozen snapshot!
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.file_path_input
                    .update(cx, |i, cx| i.set_value("mutated-after-submit.sql", window, cx));
                d.tx_mode = ScriptTransactionMode::Script;
                d.eof_action = ScriptEofAction::Commit;
            });
            state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(Some(zql_ui_shell::ConfirmationResult {
                        typed_text: "prod-db".into(),
                    }));
                }
                cx.notify();
            });
        })
        .unwrap();

        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                !drawer.read(cx).running
                    && !drawer.read(cx).awaiting_confirm
                    && submitted.lock().unwrap().len() == 2
            })
        });

        {
            let reqs = submitted.lock().unwrap();
            assert_eq!(reqs[1].file_path, "frozen.sql", "confirmed run must use frozen path");
            assert_eq!(reqs[1].transaction_mode, ScriptTransactionMode::Autocommit);
            assert_eq!(reqs[1].end_of_file_action, ScriptEofAction::Rollback);
            assert_eq!(reqs[1].production_confirmation.as_deref(), Some("prod-db"));
        }
        assert!(
            !invalidated_events.lock().unwrap().is_empty(),
            "default (Autocommit, Rollback) file execution must emit MetadataInvalidated"
        );

        // 2. Cancelling confirmation clears awaiting_confirm and "awaiting confirmation" notice
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.file_path_input
                    .update(cx, |i, cx| i.set_value("cancel-confirm.sql", window, cx));
                d.execute_file(cx);
            });
        })
        .unwrap();

        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                drawer.read(cx).awaiting_confirm && state.read(cx).pending_confirmation.is_some()
            })
        });

        cx.update(|cx| {
            state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(None);
                }
                cx.notify();
            });
        });

        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !drawer.read(cx).awaiting_confirm)
        });
        cx.update(|cx| {
            let locale = state.read(cx).locale();
            let notice = drawer.read(cx).status_notice.as_ref().unwrap();
            assert_eq!(notice.text, DrawerMsg::FileConfirmCancelled.get(locale));
            assert!(!notice.is_error);
        });

        // 3. Real cancel on production hook keeps running=true while cancelling, blocks concurrent resubmit,
        //    matches QUEUED jobs in store, and invokes on_cancel_file hook with job_id!
        let queued_rec = store
            .create_sql_file_execution(&SqlFileExecutionRecord {
                id: 0,
                connection_id: conn.id,
                connection_name: conn.name.clone(),
                target_db_type: "SQLITE".into(),
                file_name: "slow-cancel.sql".into(),
                file_path: "slow-cancel.sql".into(),
                file_size: 16,
                checksum_sha256: String::new(),
                detected_charset: "UTF-8".into(),
                statement_delimiter: None,
                transaction_mode: "AUTOCOMMIT".into(),
                end_of_file_action: "COMMIT".into(),
                transaction_control_count: 0,
                opaque_count: 0,
                commit_count: 0,
                rollback_count: 0,
                last_commit_index: None,
                transaction_outcome: None,
                status: "QUEUED".into(),
                phase: None,
                processed_bytes: 0,
                statement_total: 1,
                statement_done: 0,
                failed_start_line: None,
                failed_end_line: None,
                failed_sql: None,
                compilation_errors: None,
                message: None,
                cancel_requested: false,
                actor: "desktop".into(),
                owner_agent_id: None,
                started_at: None,
                finished_at: None,
                created_at: String::new(),
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.file_path_input
                    .update(cx, |i, cx| i.set_value("slow-cancel.sql", window, cx));
                d.execute_file(cx);
                // Reset baseline below queued_rec so immediate cancel matches the QUEUED record
                d.baseline_max_job_id = queued_rec.id - 1;
            });
        })
        .unwrap();

        pump_until(cx, std::time::Duration::from_secs(3), |_| {
            submitted
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.file_path == "slow-cancel.sql")
        });

        let submit_count_before_cancel = submitted.lock().unwrap().len();
        cx.update(|cx| {
            drawer.update(cx, |d, cx| {
                d.cancel(cx);
                // Must remain running until backend finishes so concurrent resubmits are blocked!
                assert!(d.running);
                assert!(d.cancelling);
                d.execute_file(cx);
            });
        });
        assert_eq!(
            submitted.lock().unwrap().len(),
            submit_count_before_cancel,
            "cannot resubmit while cancellation is still in flight"
        );

        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !drawer.read(cx).running && !drawer.read(cx).cancelling)
        });
        {
            let targets = cancel_targets.lock().unwrap();
            assert!(
                !targets.is_empty(),
                "production cancel must invoke on_cancel_file hook"
            );
            assert_eq!(
                targets[0].job_id,
                Some(queued_rec.id),
                "cancel must match QUEUED/PENDING jobs as well as RUNNING"
            );
        }

        // 4. P2: Rolled-back production run must NOT emit MetadataInvalidated
        let inv_before_rollback = invalidated_events.lock().unwrap().len();
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.file_path_input
                    .update(cx, |i, cx| i.set_value("dryrun-rollback.sql", window, cx));
                d.tx_mode = ScriptTransactionMode::Script;
                d.eof_action = ScriptEofAction::Rollback;
                d.execute_file(cx);
            });
        })
        .unwrap();
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| {
                drawer.read(cx).awaiting_confirm && state.read(cx).pending_confirmation.is_some()
            })
        });
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(Some(zql_ui_shell::ConfirmationResult {
                        typed_text: "prod-db".into(),
                    }));
                }
                cx.notify();
            });
        });
        pump_until(cx, std::time::Duration::from_secs(3), |cx| {
            cx.update(|cx| !drawer.read(cx).running && !drawer.read(cx).awaiting_confirm)
        });
        assert_eq!(
            invalidated_events.lock().unwrap().len(),
            inv_before_rollback,
            "ROLLED_BACK production execution must not emit MetadataInvalidated"
        );

        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| d.close(cx));
            assert!(!state.read(cx).has_blocking_overlay());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sql_file_drawer_standalone_large_file_respects_script_rollback_and_breakpoint_resume(
        cx: &mut TestAppContext,
    ) {
        cx.background_executor.allow_parking();
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let _rt_guard = rt.enter();

        let dir = std::env::temp_dir().join(format!(
            "zql-ui-sql-file-large-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = TempCleanup(dir.clone());
        let db_path = dir.join("large.sqlite");
        let jdbc_url = format!("jdbc:sqlite:{}", db_path.display());

        let store = Arc::new(Store::open_in_memory("drawer-file-standalone-test").unwrap());
        let conn = store
            .create_connection(&test_conn_req("sqlite-local", DbType::Sqlite, &jdbc_url))
            .unwrap();
        let engine = Arc::new(EngineHub::new(store.clone(), Arc::new(DialectRegistry::default())));

        // Create tables in real SQLite database
        rt.block_on(async {
            engine
                .sql
                .execute(
                    &SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "CREATE TABLE items (id INTEGER);".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
            engine
                .sql
                .execute(
                    &SqlExecuteRequest {
                        connection_id: conn.id,
                        sql: "CREATE TABLE scratch (id INTEGER);".into(),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .unwrap();
        });

        // Write >500 statements file for Script+Rollback / Script+Commit
        let script_file = dir.join("bulk_505.sql");
        let bulk_sql: String = (1..=505)
            .map(|i| format!("INSERT INTO items (id) VALUES ({i});\n"))
            .collect();
        std::fs::write(&script_file, bulk_sql).unwrap();

        let mut drawer_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1000.), px(680.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![conn.clone()];
                s
            });
            let drawer = cx.new(|cx| {
                SqlFileExecutionDrawer::new(engine.clone(), state.clone(), window, cx)
            });
            drawer_slot = Some(drawer.clone());
            state_slot = Some(state);
            Root::new(drawer, window, cx)
        });
        let drawer = drawer_slot.unwrap();
        let state = state_slot.unwrap();

        let count_items = || -> i64 {
            rt.block_on(async {
                let res = engine
                    .sql
                    .execute(
                        &SqlExecuteRequest {
                            connection_id: conn.id,
                            sql: "SELECT COUNT(*) FROM items".into(),
                            ..Default::default()
                        },
                        false,
                    )
                    .await
                    .unwrap();
                match &res.rows[0][0] {
                    zql_core::CellValue::Int(n) => *n,
                    other => panic!("unexpected count cell: {other:?}"),
                }
            })
        };

        // Case A: >500 statements in Script + Rollback mode -> must rollback all 505 inserts (0 rows!)
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.open(conn.id, None, cx);
                d.file_path_input.update(cx, |i, cx| {
                    i.set_value(script_file.to_string_lossy().to_string(), window, cx);
                });
                d.tx_mode = ScriptTransactionMode::Script;
                d.eof_action = ScriptEofAction::Rollback;
                d.execute_file(cx);
            });
        })
        .unwrap();
        pump_until(cx, std::time::Duration::from_secs(10), |cx| {
            cx.update(|cx| !drawer.read(cx).running && !drawer.read(cx).awaiting_confirm)
        });
        assert_eq!(count_items(), 0, ">500 Script+Rollback must leave 0 rows");

        // Case B: >500 statements in Autocommit mode with unscoped DELETE at index 501 -> resumes from breakpoint (502 rows, NOT 1003!)
        let resume_file = dir.join("resume_503.sql");
        let mut resume_sql = String::new();
        for i in 1..=501 {
            resume_sql.push_str(&format!("INSERT INTO items (id) VALUES ({i});\n"));
        }
        resume_sql.push_str("DELETE FROM scratch;\n");
        resume_sql.push_str("INSERT INTO items (id) VALUES (9999);\n");
        std::fs::write(&resume_file, resume_sql).unwrap();

        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.file_path_input.update(cx, |i, cx| {
                    i.set_value(resume_file.to_string_lossy().to_string(), window, cx);
                });
                d.tx_mode = ScriptTransactionMode::Autocommit;
                d.eof_action = ScriptEofAction::Commit;
                d.execute_file(cx);
            });
        })
        .unwrap();

        pump_until(cx, std::time::Duration::from_secs(10), |cx| {
            cx.update(|cx| {
                drawer.read(cx).awaiting_confirm && state.read(cx).pending_confirmation.is_some()
            })
        });
        assert_eq!(count_items(), 501, "statements 0..501 ran before unscoped pause");

        // Confirm unscoped mutation -> must resume at index 501 instead of re-running 0..501
        cx.update(|cx| {
            state.update(cx, |s, cx| {
                if let Some(pending) = s.pending_confirmation.take() {
                    pending.resolve(Some(zql_ui_shell::ConfirmationResult {
                        typed_text: String::new(),
                    }));
                }
                cx.notify();
            });
        });

        pump_until(cx, std::time::Duration::from_secs(10), |cx| {
            cx.update(|cx| !drawer.read(cx).running && !drawer.read(cx).awaiting_confirm)
        });
        assert_eq!(
            count_items(),
            502,
            "resuming after confirmation must execute from breakpoint, not restart from statement 0"
        );

        cx.update_window(window.into(), |_, window, _| window.remove_window())
            .unwrap();
    }

    #[gpui_kit::test]
    fn sql_history_drawer_paginates_records_and_renders_stats_tab_when_stats_none(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let store = Arc::new(Store::open_in_memory("drawer-history-p2-7-test").unwrap());
        let conn = store
            .create_connection(&test_conn_req(
                "hist-db",
                DbType::Sqlite,
                "jdbc:sqlite::memory:",
            ))
            .unwrap();
        for i in 1..=55 {
            store
                .insert_sql_history(
                    conn.id,
                    &format!("SELECT {i}"),
                    "QUERY",
                    "SUCCESS",
                    10 + i,
                    None,
                    "desktop",
                )
                .unwrap();
        }
        let engine = Arc::new(EngineHub::new(store, Arc::new(DialectRegistry::default())));

        let mut drawer_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1000.), px(680.)), |window, cx| {
            let state = cx.new(|_| AppState::new(None));
            let drawer =
                cx.new(|cx| SqlHistoryDrawer::new(engine.clone(), state.clone(), window, cx));
            drawer_slot = Some(drawer.clone());
            state_slot = Some(state);
            Root::new(drawer, window, cx)
        });
        let drawer = drawer_slot.unwrap();
        let state = state_slot.unwrap();

        cx.update(|cx| {
            drawer.update(cx, |d, cx| d.open(Some(conn.id), cx));
        });
        cx.run_until_parked();

        // First page: 50 items with has_more == true
        cx.update(|cx| {
            let d = drawer.read(cx);
            assert!(d.is_open());
            assert!(state.read(cx).has_blocking_overlay());
            assert_eq!(d.records.len(), HISTORY_PAGE_SIZE);
            assert!(d.has_more);
        });

        // Load second page: appends remaining 5 items and sets has_more == false
        cx.update(|cx| {
            drawer.update(cx, |d, cx| d.load_more(cx));
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let d = drawer.read(cx);
            assert_eq!(d.records.len(), 55);
            assert!(!d.has_more);
        });

        // P2-7: Switching to Stats tab when stats == None must render cleanly without hiding drawer
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.tab = HistoryDrawerTab::Stats;
                d.stats = None;
                d.loading_stats = false;
                cx.notify();
            });
            window.activate_window();
            window.render_frame(cx);
            assert!(drawer.read(cx).is_open());
            drawer.update(cx, |d, cx| d.close(cx));
            assert!(!state.read(cx).has_blocking_overlay());
            window.remove_window();
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn sql_snippet_drawer_close_and_delete_clear_editing_draft_and_use_tab_dialect(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(zql_ui_shell::register_keybindings);

        let store = Arc::new(Store::open_in_memory("drawer-snippet-p2-16-test").unwrap());
        let pg_conn = store
            .create_connection(&test_conn_req(
                "sidebar-pg",
                DbType::PostgreSql,
                "jdbc:postgresql://localhost:5432/demo",
            ))
            .unwrap();
        let mysql_conn = store
            .create_connection(&test_conn_req(
                "tab-mysql",
                DbType::MySql,
                "jdbc:mysql://localhost:3306/demo",
            ))
            .unwrap();
        let engine = Arc::new(EngineHub::new(store.clone(), Arc::new(DialectRegistry::default())));

        let mut drawer_slot = None;
        let mut state_slot = None;
        let window = cx.open_window(size(px(1000.), px(680.)), |window, cx| {
            let state = cx.new(|_| {
                let mut s = AppState::new(None);
                s.connections = vec![pg_conn.clone(), mysql_conn.clone()];
                // Sidebar active connection is PostgreSQL, while the SQL tab uses MySQL!
                s.active_connection_id = Some(pg_conn.id);
                s
            });
            let drawer =
                cx.new(|cx| SqlSnippetDrawer::new(engine.clone(), state.clone(), window, cx));
            drawer_slot = Some(drawer.clone());
            state_slot = Some(state);
            Root::new(drawer, window, cx)
        });
        let drawer = drawer_slot.unwrap();
        let state = state_slot.unwrap();

        // UI-10 + P1: Saving snippet uses SQL tab's connection dialect (MySQL), NOT sidebar's PostgreSQL,
        // and parses parameters with `SqlParameters::parse_for_dialect` (ignoring MySQL `# :note` comments!).
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.open_with_sql_for_connection(
                    Some(mysql_conn.id),
                    "SELECT 42 # :note".into(),
                    window,
                    cx,
                );
                d.save_snippet(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();

        let saved = store.list_sql_snippets(None, None).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].db_type.as_deref(),
            Some(DbType::MySql.code()),
            "snippet dialect must follow the SQL tab connection, not the sidebar connection"
        );
        assert!(
            saved[0].parameters_json.is_none(),
            "MySQL `# :note` comment must not be recorded as a snippet parameter"
        );
        let snippet_id = saved[0].id;

        // Also verify SQLite `SELECT '\' AS bs, :id` extracts `:id` parameter under dialect-aware parsing
        let sqlite_conn = store
            .create_connection(&test_conn_req(
                "tab-sqlite",
                DbType::Sqlite,
                "jdbc:sqlite::memory:",
            ))
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            state.update(cx, |s, _| s.connections.push(sqlite_conn.clone()));
            drawer.update(cx, |d, cx| {
                d.open_with_sql_for_connection(
                    Some(sqlite_conn.id),
                    "SELECT '\\' AS bs, :id".into(),
                    window,
                    cx,
                );
                d.save_snippet(window, cx);
            });
        })
        .unwrap();
        cx.run_until_parked();
        let saved_all = store.list_sql_snippets(None, None).unwrap();
        let sqlite_snip = saved_all
            .iter()
            .find(|s| s.db_type.as_deref() == Some(DbType::Sqlite.code()))
            .expect("sqlite snippet must be saved");
        assert_eq!(
            sqlite_snip.parameters_json.as_deref(),
            Some("[\"id\"]"),
            "SQLite backslash inside string must not swallow :id parameter"
        );

        // P2-16 (a): close_with_window clears editing_id and resets draft inputs
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.editing_id = Some(snippet_id);
                d.name_input
                    .update(cx, |i, cx| i.set_value("draft-name", window, cx));
                d.sql_input
                    .update(cx, |i, cx| i.set_value("SELECT 99;", window, cx));
                d.close_with_window(window, cx);
                assert!(d.editing_id.is_none());
                assert!(d.name_input.read(cx).value().is_empty());
                assert!(d.sql_input.read(cx).value().is_empty());
            });
            assert!(!state.read(cx).has_blocking_overlay());
        })
        .unwrap();

        // P2-16 (b): deleting the currently edited snippet clears editing_id and draft inputs
        cx.update_window(window.into(), |_, window, cx| {
            drawer.update(cx, |d, cx| {
                d.open_for_connection(Some(mysql_conn.id), cx);
                d.editing_id = Some(snippet_id);
                d.name_input
                    .update(cx, |i, cx| i.set_value("edited-before-delete", window, cx));
                d.sql_input
                    .update(cx, |i, cx| i.set_value("SELECT 100;", window, cx));
                d.delete_snippet(snippet_id, window, cx);
                assert!(d.editing_id.is_none());
                assert!(d.name_input.read(cx).value().is_empty());
                assert!(d.sql_input.read(cx).value().is_empty());
            });
            window.remove_window();
        })
        .unwrap();
    }
}
